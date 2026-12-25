//! Proves native video in a real Rune window on Windows, from what's on the screen: the layer shows
//! the picture while the window draws nothing, and playback goes on through resizing, minimising
//! and forced failures. CI runs it (`scripts/windows/native-video-check.ts`) on a runner with no
//! GPU, so on D3D12's and D3D11's software adapter (WARP).
//!
//!     cargo run -p mpv-surface --features faults --example native_check -- <clip>
//!         [--scenario layer|fault] [--expect native|drawn|opengl] [--secs N] [--shot <path.bmp>] [--libmpv <path>]
//!
//! `<clip>` is 16:9 with a green top half, a blue bottom half and a white block moving sideways
//! across the middle. `layer` checks the healthy path. `fault` is run with `MPV_SURFACE_FAULT` set:
//! playback has to go on for `--secs` seconds and end up as `--expect` says (`drawn` and `opengl`
//! both mean the window draws the video; the log says which renderer). Exits 1 if a check failed,
//! 3 if it ran too long.

// Allowlisted with the crate: reading the screen and moving the window are Win32 calls. Every block says why it holds.
#![allow(unsafe_code)]

#[cfg(not(windows))]
fn main() {
    println!("native_check is for Windows, where native video draws with Direct3D. Nothing was checked.");
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    check::main()
}

#[cfg(windows)]
mod check {
    use mpv_surface::{Moment, Native, Options, Phase, Player};
    use rune::{App, AppSpec, Color, Cx, El, FrameOutcome, NativeSurface, SurfaceFit, Tx, Waker, col, el};
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetClientRect, GetWindowRect, HWND_TOPMOST, IsIconic, SET_WINDOW_POS_FLAGS, SW_MINIMIZE,
        SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
        SetWindowPos, ShowWindowAsync,
    };
    use windows::core::{HSTRING, PCWSTR};

    const TITLE: &str = "mpv-surface native check";
    const SIZE: (f32, f32) = (720.0, 480.0);
    const INSET: f32 = 40.0;
    const CORNER: f32 = 24.0;
    /// Nothing in the clip comes near it.
    const BACKGROUND: [u8; 3] = [0x7a, 0x3c, 0x96];
    const BACKGROUND_HEX: &str = "#7a3c96";
    const BUTTON_HEX: &str = "#e01010";
    const WATCHDOG: Duration = Duration::from_secs(90);

    #[derive(Clone, Copy, PartialEq)]
    enum Scenario {
        Layer,
        Fault,
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Expect {
        Native,
        Drawn,
        OpenGl,
    }

    struct Args {
        clip: String,
        scenario: Scenario,
        expect: Expect,
        secs: u64,
        shot: Option<PathBuf>,
        libmpv: Option<String>,
    }

    fn args() -> Result<Args, String> {
        let mut out = Args { clip: String::new(), scenario: Scenario::Layer, expect: Expect::Native, secs: 8, shot: None, libmpv: None };
        let mut it = rune::extra_args().iter();
        while let Some(a) = it.next() {
            let mut value = || it.next().cloned().ok_or_else(|| format!("{a} takes a value"));
            match a.as_str() {
                "--scenario" => out.scenario = match value()?.as_str() {
                    "layer" => Scenario::Layer,
                    "fault" => Scenario::Fault,
                    other => return Err(format!("unknown scenario {other}")),
                },
                "--expect" => out.expect = match value()?.as_str() {
                    "native" => Expect::Native,
                    "drawn" => Expect::Drawn,
                    "opengl" => Expect::OpenGl,
                    other => return Err(format!("unknown end state {other}")),
                },
                "--secs" => out.secs = value()?.parse().map_err(|_| "--secs takes whole seconds".to_owned())?,
                "--shot" => out.shot = Some(value()?.into()),
                "--libmpv" => out.libmpv = Some(value()?),
                flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
                clip => out.clip = clip.to_owned(),
            }
        }
        if out.clip.is_empty() {
            return Err("usage: native_check <clip> [--scenario layer|fault] [--expect native|drawn|opengl] [--secs N] [--shot <path.bmp>] [--libmpv <path>]".into());
        }
        Ok(out)
    }

    /// The video element as last laid out, in device pixels of the window's inside.
    #[derive(Default)]
    struct Laid {
        rect: [i32; 4],
        scale: f32,
        player: Option<Arc<Player>>,
    }

    impl Laid {
        fn size(&self) -> [u32; 2] {
            [self.rect[2].max(0) as u32, self.rect[3].max(0) as u32]
        }
    }

    struct Run {
        args: Args,
        surface: NativeSurface,
        native: Native,
        laid: Mutex<Laid>,
        /// Frames the window drew.
        drawn: AtomicU64,
        passed: OnceLock<bool>,
    }

    static RUN: OnceLock<Run> = OnceLock::new();

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(moment: Moment) {
        println!("moment: {moment:?}");
    }

    pub fn main() -> ExitCode {
        let failed = |why: String| {
            println!("FAIL start: {why}");
            ExitCode::FAILURE
        };
        let args = match args() {
            Ok(args) => args,
            Err(e) => return failed(e),
        };
        if let Err(e) = mpv_surface::load_libmpv(args.libmpv.as_deref().map(Path::new)) {
            return failed(e);
        }
        let native = match Native::for_session(true, true, tell) {
            Ok(native) => native,
            Err(e) => return failed(format!("no native video in this session: {e}")),
        };
        let installer = native.clone();
        let run = Run { args, surface: NativeSurface::new(), native, laid: Mutex::default(), drawn: AtomicU64::new(0), passed: OnceLock::new() };
        if RUN.set(run).is_err() {
            return failed("started twice".into());
        }
        std::thread::spawn(|| {
            std::thread::sleep(WATCHDOG);
            println!("FAIL watchdog: still running after {} s", WATCHDOG.as_secs());
            std::process::exit(3);
        });
        let app = App::new(AppSpec { setup: Some(setup), poll: Some(poll), ..AppSpec::new(TITLE, SIZE, init, view) });
        installer
            .install(app)
            .on_frame_encoded(|frame| {
                if frame.outcome() == FrameOutcome::Drawn && let Some(run) = RUN.get() {
                    run.drawn.fetch_add(1, Ordering::Relaxed);
                }
            })
            .run();
        match RUN.get().and_then(|run| run.passed.get()) {
            Some(true) => ExitCode::SUCCESS,
            Some(false) => ExitCode::FAILURE,
            None => failed("the window closed before the checks finished".into()),
        }
    }

    fn init() {}

    fn setup(_: &mut (), waker: Waker) {
        let Some(run) = RUN.get() else { return };
        run.surface.set_waker(waker.clone());
        // Off the window's thread, as the app starts its player: the checks move and read that window.
        std::thread::spawn(move || {
            let mut report = Report::default();
            check(run, waker.clone(), &mut report);
            if let Some(path) = &run.args.shot {
                report.save(path);
            }
            println!("{}", if report.failed == 0 { "native_check: OK".to_owned() } else { format!("native_check: {} checks failed", report.failed) });
            run.passed.set(report.failed == 0).ok();
            waker();
        });
    }

    fn poll(_: &mut (), _: f64, tx: &mut Tx) -> bool {
        let Some(run) = RUN.get() else { return false };
        if run.passed.get().is_some() {
            let player = lock(&run.laid).player.take();
            drop(player);
            tx.quit();
        }
        false
    }

    fn view(_: &(), _: &mut Cx<()>) -> El {
        let Some(run) = RUN.get() else { return col() };
        let colour = |hex| rune::color::hex(hex).unwrap_or(Color::BLACK);
        let button = el().pin(Some(20.0), None, None, Some(20.0)).size(80.0, 32.0).radius(8.0).fill(colour(BUTTON_HEX));
        let video = el()
            .key("video")
            .aspect_fit(16.0 / 9.0)
            .radius(CORNER)
            .fill(Color::BLACK)
            .native_surface(&run.surface, SurfaceFit::Fit)
            .on_layout_tx(|_: &mut (), r: [f32; 4], tx| {
                laid_out(r, tx.scale());
                tx.live_only();
            })
            .child(button);
        col().w_full().h_full().padding(INSET).fill(colour(BACKGROUND_HEX)).child(video)
    }

    fn laid_out(r: [f32; 4], scale: f32) {
        let Some(run) = RUN.get() else { return };
        let mut laid = lock(&run.laid);
        laid.rect = r.map(|v| (v * scale).round() as i32);
        laid.scale = scale;
        if let Some(player) = &laid.player {
            player.set_size(laid.size());
        }
    }

    /// Pixels read from the screen, top row first.
    struct Shot {
        width: i32,
        height: i32,
        bgra: Vec<u8>,
    }

    impl Shot {
        /// Red, green, blue; black outside the picture.
        fn at(&self, x: i32, y: i32) -> [u8; 3] {
            if x < 0 || y < 0 || x >= self.width || y >= self.height {
                return [0; 3];
            }
            let i = ((y * self.width + x) * 4) as usize;
            match self.bgra.get(i..i + 3) {
                Some(&[b, g, r]) => [r, g, b],
                _ => [0; 3],
            }
        }

        fn bmp(&self) -> Vec<u8> {
            let pixels = self.bgra.len() as u32;
            let mut out = Vec::with_capacity(54 + self.bgra.len());
            out.extend_from_slice(b"BM");
            for word in [54 + pixels, 0, 54, 40, self.width as u32, (-self.height) as u32] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&[1, 0, 32, 0]);
            for word in [0, pixels, 0, 0, 0, 0] {
                out.extend_from_slice(&u32::to_le_bytes(word));
            }
            out.extend_from_slice(&self.bgra);
            out
        }
    }

    fn green(p: [u8; 3]) -> bool {
        p[1] > 170 && p[0] < 100 && p[2] < 100
    }

    fn blue(p: [u8; 3]) -> bool {
        p[2] > 170 && p[0] < 100 && p[1] < 100
    }

    fn red(p: [u8; 3]) -> bool {
        p[0] > 170 && p[1] < 80 && p[2] < 80
    }

    fn white(p: [u8; 3]) -> bool {
        p.iter().all(|&c| c > 180)
    }

    fn black(p: [u8; 3]) -> bool {
        p.iter().all(|&c| c < 40)
    }

    fn background(p: [u8; 3]) -> bool {
        p.iter().zip(BACKGROUND).all(|(&a, b)| a.abs_diff(b) <= 12)
    }

    #[derive(Clone, Copy)]
    struct Window(HWND);

    impl Window {
        fn find(limit: Duration) -> Option<Self> {
            let title = HSTRING::from(TITLE);
            let mut found = None;
            wait(limit, || {
                // SAFETY: a null class and a NUL-terminated title that outlives the call.
                found = unsafe { FindWindowW(PCWSTR::null(), &title) }.ok().map(Self);
                found.is_some()
            });
            found
        }

        fn place(self, above: Option<HWND>, at: [i32; 2], size: [i32; 2], flags: SET_WINDOW_POS_FLAGS) {
            // SAFETY: a window of this process; the call takes no pointers.
            if let Err(e) = unsafe { SetWindowPos(self.0, above, at[0], at[1], size[0], size[1], flags) } {
                println!("note: the window couldn't be moved: {e}");
            }
        }

        /// On screen and over everything, so the screen shows it.
        fn front(self) {
            self.place(Some(HWND_TOPMOST), [40, 30], [0, 0], SWP_NOSIZE);
            // SAFETY: as above. Refusal is fine: topmost is what matters.
            unsafe { SetForegroundWindow(self.0) }.ok().ok();
        }

        /// The outer size.
        fn size(self) -> [i32; 2] {
            let mut r = RECT::default();
            // SAFETY: a window of this process and a local rect.
            unsafe { GetWindowRect(self.0, &mut r) }.ok();
            [r.right - r.left, r.bottom - r.top]
        }

        fn resize(self, size: [i32; 2], flags: SET_WINDOW_POS_FLAGS) {
            self.place(None, [0, 0], size, flags | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }

        fn inside(self) -> [i32; 2] {
            let mut r = RECT::default();
            // SAFETY: as above.
            unsafe { GetClientRect(self.0, &mut r) }.ok();
            [r.right, r.bottom]
        }

        /// What the screen shows at `[x, y, width, height]` of the window's inside.
        fn capture(self, area: [i32; 4]) -> Result<Shot, String> {
            let [x, y, width, height] = area;
            if width <= 0 || height <= 0 {
                return Err("the window has no inside to read".into());
            }
            let mut origin = POINT::default();
            // SAFETY: a window of this process and a local point.
            if !unsafe { ClientToScreen(self.0, &mut origin) }.as_bool() {
                return Err("the window's place on the screen couldn't be read".into());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: the screen's DC, released below.
            let screen = unsafe { GetDC(None) };
            // SAFETY: a DC compatible with it, deleted below.
            let memory = unsafe { CreateCompatibleDC(Some(screen)) };
            let mut bits = std::ptr::null_mut();
            // SAFETY: a 32-bit top-down description; `bits` receives the section's own memory.
            let made = unsafe { CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) };
            let copied = made.map_err(|e| format!("no bitmap for the screen: {e}")).and_then(|bitmap| {
                // SAFETY: the bitmap is selected only into this DC, on this thread.
                let before = unsafe { SelectObject(memory, bitmap.into()) };
                // SAFETY: both DCs are live, and the destination is `width` by `height`.
                let blit = unsafe { BitBlt(memory, 0, 0, width, height, Some(screen), origin.x + x, origin.y + y, SRCCOPY) };
                let read = blit.map_err(|e| format!("the screen couldn't be read: {e}")).map(|()| {
                    // SAFETY: no preconditions; the pixels are complete once GDI's batch has run.
                    unsafe { GdiFlush() }.ok().ok();
                    // SAFETY: the section holds width * height 32-bit pixels until the bitmap is deleted below.
                    unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4) }.to_vec()
                });
                // SAFETY: the object that was selected before goes back, then the bitmap is free to delete.
                unsafe { SelectObject(memory, before) };
                // SAFETY: created above and selected nowhere.
                unsafe { DeleteObject(bitmap.into()) }.ok().ok();
                read
            });
            // SAFETY: created above.
            unsafe { DeleteDC(memory) }.ok().ok();
            // SAFETY: gotten above.
            unsafe { ReleaseDC(None, screen) };
            copied.map(|bgra| Shot { width, height, bgra })
        }
    }

    /// Looks every 20 ms until `done` or `limit`.
    fn wait(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + limit;
        loop {
            if done() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[derive(Default)]
    struct Report {
        failed: u32,
        /// The newest picture of the whole window.
        last: Option<Shot>,
    }

    impl Report {
        fn check(&mut self, name: &str, ok: bool, detail: impl std::fmt::Display) -> bool {
            println!("{} {name}: {detail}", if ok { "ok  " } else { "FAIL" });
            if !ok {
                self.failed += 1;
            }
            ok
        }

        fn see(&mut self, window: Window) -> Result<&Shot, String> {
            let [width, height] = window.inside();
            let shot = window.capture([0, 0, width, height])?;
            Ok(self.last.insert(shot))
        }

        fn save(&self, path: &Path) {
            let Some(shot) = &self.last else { return };
            if let Err(e) = std::fs::write(path, shot.bmp()) {
                println!("note: {} couldn't be written: {e}", path.display());
            }
        }
    }

    /// What the video element shows. `button`: the parts around the video are checked too.
    fn picture_is_right(shot: &Shot, rect: [i32; 4], scale: f32, button: bool) -> (bool, String) {
        let [x, y, w, h] = rect;
        let px = |points: f32| (points * scale).round() as i32;
        let top = shot.at(x + w / 2, y + h * 3 / 10);
        let bottom = shot.at(x + w / 2, y + h * 7 / 10);
        let mut ok = green(top) && blue(bottom);
        let mut detail = format!("top {top:?} bottom {bottom:?}");
        if button {
            let over = shot.at(x + px(40.0), y + h - px(36.0));
            let corner = shot.at(x + px(2.0), y + px(2.0));
            // Proves the corner differs because it's rounded, not because the video is narrower.
            let edge = shot.at(x + px(2.0), y + h * 3 / 10);
            ok &= red(over) && background(corner) && green(edge);
            detail += &format!(" button {over:?} corner {corner:?} left edge {edge:?}");
        }
        (ok, detail)
    }

    /// Waits a moment for the compositor to show the right picture.
    fn picture(run: &Run, window: Window, report: &mut Report, name: &str, button: bool) -> bool {
        let mut seen = (false, "the screen couldn't be read".to_owned());
        wait(Duration::from_secs(3), || {
            let (rect, scale) = {
                let laid = lock(&run.laid);
                (laid.rect, laid.scale)
            };
            seen = match report.see(window) {
                Ok(shot) => picture_is_right(shot, rect, scale, button),
                Err(e) => (false, e),
            };
            seen.0
        });
        report.check(name, seen.0, seen.1)
    }

    /// Where the white block is, across the video's middle row.
    fn block(run: &Run, window: Window, report: &mut Report) -> Option<i32> {
        let [x, y, w, h] = lock(&run.laid).rect;
        let shot = report.see(window).ok()?;
        let lit: Vec<i32> = (x..x + w).filter(|&i| white(shot.at(i, y + h / 2))).collect();
        (!lit.is_empty()).then(|| lit.iter().sum::<i32>() / lit.len() as i32)
    }

    /// What playback did meanwhile, looked at every 50 ms.
    #[derive(Default)]
    struct Trail {
        time: Option<f64>,
        back: Option<String>,
        stopped: Option<Phase>,
    }

    struct Watch {
        trail: Arc<Mutex<Trail>>,
        stop: Arc<AtomicBool>,
        thread: std::thread::JoinHandle<()>,
    }

    impl Watch {
        /// `slack`: how far the clock may step back.
        fn start(player: Arc<Player>, slack: f64) -> Self {
            let trail: Arc<Mutex<Trail>> = Arc::default();
            let stop: Arc<AtomicBool> = Arc::default();
            let (seen, stopping) = (trail.clone(), stop.clone());
            let thread = std::thread::spawn(move || {
                while !stopping.load(Ordering::Acquire) {
                    let now = player.property("time-pos").and_then(|t| t.parse::<f64>().ok());
                    let phase = player.status().phase;
                    let mut trail = lock(&seen);
                    if matches!(phase, Phase::Failed(_) | Phase::Ended) {
                        trail.stopped.get_or_insert(phase);
                    }
                    if let (Some(was), Some(now)) = (trail.time, now) {
                        // The 40 s clip loops.
                        let looped = was > 38.0 && now < 2.0;
                        let restarted = now < 0.05 && was > 0.3;
                        if !looped && (now < was - slack || restarted) {
                            trail.back.get_or_insert_with(|| format!("from {was:.2} s to {now:.2} s"));
                        }
                    }
                    trail.time = now.or(trail.time);
                    drop(trail);
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            Self { trail, stop, thread }
        }

        fn time(&self) -> f64 {
            lock(&self.trail).time.unwrap_or(0.0)
        }

        fn finish(self, report: &mut Report) {
            self.stop.store(true, Ordering::Release);
            self.thread.join().ok();
            let trail = lock(&self.trail);
            report.check("the clock never went back", trail.back.is_none(), trail.back.clone().unwrap_or_else(|| format!("at {:.1} s", trail.time.unwrap_or(0.0))));
            report.check("playback never failed or ended", trail.stopped.is_none(), format!("{:?}", trail.stopped));
        }
    }

    fn start(run: &Run, notify: Waker) -> Result<Arc<Player>, String> {
        let options = [("mute", "yes"), ("ao", "null"), ("loop-file", "inf"), ("hwdec", "auto-safe")];
        let options = Options { options: options.map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec() };
        let player = Arc::new(Player::with_native(run.surface.clone(), &options, notify, Some(run.native.clone()))?);
        {
            let mut laid = lock(&run.laid);
            player.set_size(laid.size());
            laid.player = Some(player.clone());
        }
        player.load(&run.args.clip)?;
        Ok(player)
    }

    fn check(run: &Run, notify: Waker, report: &mut Report) {
        let player = match start(run, notify) {
            Ok(player) => player,
            Err(e) => {
                report.check("the player starts", false, e);
                return;
            }
        };
        let slack = if run.args.scenario == Scenario::Layer { 0.25 } else { 1.0 };
        let watch = Watch::start(player.clone(), slack);
        let Some(window) = Window::find(Duration::from_secs(20)) else {
            report.check("the window opens", false, "no window with the check's title");
            return watch.finish(report);
        };
        window.front();
        match run.args.scenario {
            Scenario::Layer => layer(run, window, &player, report),
            Scenario::Fault => fault(run, window, &player, &watch, report),
        }
        if let Some(why) = run.surface.last_error() {
            println!("note: the surface reports: {why}");
        }
        watch.finish(report);
    }

    /// Frames are on the layer again, at the size the element has now.
    fn presents(run: &Run, player: &Player, not: Option<[u32; 2]>) -> (bool, String) {
        let mut seen = String::new();
        player.take_stats();
        let ok = wait(Duration::from_secs(5), || {
            std::thread::sleep(Duration::from_millis(200));
            let stats = player.take_stats();
            let size = lock(&run.laid).size();
            seen = format!("presenting {}, {} native frames {} at {:?}, the element is {size:?}", run.native.presenting(), stats.frames, stats.native, stats.size);
            let fits = stats.size[0].abs_diff(size[0]) <= 2 && stats.size[1].abs_diff(size[1]) <= 2;
            not != Some(size) && run.native.presenting() && stats.native && stats.frames > 0 && fits
        });
        (ok, seen)
    }

    fn layer(run: &Run, window: Window, player: &Player, report: &mut Report) {
        let started = Instant::now();
        let presenting = wait(Duration::from_secs(20), || run.native.presenting());
        if !report.check("(a) the layer presents", presenting, format!("after {:.1} s", started.elapsed().as_secs_f32())) {
            report.see(window).ok();
            return;
        }

        std::thread::sleep(Duration::from_millis(500));
        player.take_stats();
        let before = run.drawn.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(2));
        let stats = player.take_stats();
        let drawn = run.drawn.load(Ordering::Relaxed) - before;
        report.check("(b) the frames go to the layer", stats.native && stats.frames >= 40, format!("{} frames in 2 s, native {}, at {:?}", stats.frames, stats.native, stats.size));
        report.check("(b) the window draws nothing meanwhile", before > 0 && drawn <= 6, format!("{drawn} frames in 2 s, {before} before"));

        picture(run, window, report, "(c) the picture, the button over it and the rounded corner", true);
        let first = block(run, window, report);
        std::thread::sleep(Duration::from_millis(200));
        let second = block(run, window, report);
        let moved = first.zip(second).is_some_and(|(a, b)| a.abs_diff(b) > 4);
        report.check("(c) the picture moves", moved, format!("the block at {first:?}, then {second:?}"));

        let original = window.size();
        let was = lock(&run.laid).size();
        window.resize([original[0] + 160, original[1] + 90], SET_WINDOW_POS_FLAGS(0));
        let (ok, seen) = presents(run, player, Some(was));
        report.check("(d) presents again at the new size", ok, seen);
        picture(run, window, report, "(d) the picture at the new size", true);

        // Read first: the window's thread takes the lock while it resizes.
        let scale = lock(&run.laid).scale;
        churn(window, original, scale, report);
        let (ok, seen) = presents(run, player, None);
        report.check("(e) presents again once the size holds", ok, seen);

        // SAFETY: a window of this process; the call takes no pointers.
        unsafe { ShowWindowAsync(window.0, SW_MINIMIZE) }.ok().ok();
        std::thread::sleep(Duration::from_secs(1));
        // SAFETY: as above.
        let minimised = unsafe { IsIconic(window.0) }.as_bool();
        // SAFETY: as above.
        unsafe { ShowWindowAsync(window.0, SW_RESTORE) }.ok().ok();
        std::thread::sleep(Duration::from_millis(200));
        window.front();
        let (ok, seen) = presents(run, player, None);
        report.check("(f) presents again after being minimised", minimised && ok, format!("minimised {minimised}; {seen}"));
        picture(run, window, report, "(f) the picture after being restored", true);

        if let Err(e) = player.set_property("pause", "yes") {
            report.check("(g) pause", false, e);
        }
        std::thread::sleep(Duration::from_millis(700));
        let held = block(run, window, report);
        std::thread::sleep(Duration::from_millis(500));
        let still = block(run, window, report);
        let same = held.zip(still).is_some_and(|(a, b)| a.abs_diff(b) <= 2);
        report.check("(g) paused, the picture stays on the layer", same && run.native.presenting(), format!("presenting {}, the block at {held:?}, then {still:?}", run.native.presenting()));
        picture(run, window, report, "(g) the paused picture", true);
        if let Err(e) = player.command(&["seek", "1.1", "relative+exact"]) {
            report.check("(g) seek", false, e);
        }
        let mut now = still;
        let changed = wait(Duration::from_secs(5), || {
            now = block(run, window, report);
            still.zip(now).is_some_and(|(a, b)| a.abs_diff(b) > 4)
        });
        report.check("(g) a seek while paused shows a new frame", changed, format!("the block at {still:?}, then {now:?}"));
        player.set_property("pause", "no").ok();
        std::thread::sleep(Duration::from_millis(500));
    }

    /// Resizes in steps while reading one spot of the video, which must never show the hole or the
    /// window behind it for long.
    fn churn(window: Window, original: [i32; 2], scale: f32, report: &mut Report) {
        const STEPS: i32 = 24;
        // Within the video's green half at every size, clear of the block.
        let y = (130.0 * scale).round() as i32;
        let (mut step, mut reads, mut bad, mut run, mut longest) = (0, 0, 0, 0, 0);
        let mut next = Instant::now();
        let mut failure = None;
        while step <= STEPS || Instant::now() < next {
            if step <= STEPS && Instant::now() >= next {
                // Down from the larger size to the first one, and up again.
                let k = if step == STEPS { 0 } else { (step - STEPS / 2).abs() };
                window.resize([original[0] + k * 13, original[1] + k * 7], SWP_ASYNCWINDOWPOS);
                step += 1;
                next = Instant::now() + Duration::from_millis(90);
            }
            let x = window.inside()[0] / 2;
            match window.capture([x, y, 1, 1]) {
                Ok(shot) => {
                    let p = shot.at(0, 0);
                    reads += 1;
                    if black(p) || background(p) || white(p) {
                        bad += 1;
                        run += 1;
                        if run == 3 {
                            report.see(window).ok();
                        }
                        longest = longest.max(run);
                    } else {
                        run = 0;
                    }
                }
                Err(e) => failure = Some(e),
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let detail = format!("{bad} of {reads} reads were black, background or white, {longest} in a row at most{}", failure.map(|e| format!("; {e}")).unwrap_or_default());
        report.check("(e) no flash while resizing", reads > 20 && longest <= 2, detail);
    }

    fn fault(run: &Run, window: Window, player: &Player, watch: &Watch, report: &mut Report) {
        let started = Instant::now();
        // Longer than the player's own start-up limit, for a renderer that hangs.
        let playing = wait(Duration::from_secs(30), || {
            std::thread::sleep(Duration::from_millis(200));
            player.take_stats().frames > 0
        });
        if !report.check("playback starts", playing, format!("first frames after {:.1} s", started.elapsed().as_secs_f32())) {
            report.see(window).ok();
            return;
        }

        let until = Instant::now() + Duration::from_secs(run.args.secs);
        let (mut last_frame, mut longest, mut since, mut skipped) = (Instant::now(), Duration::ZERO, Duration::ZERO, 0);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            let stats = player.take_stats();
            skipped += stats.skipped;
            if stats.frames > 0 {
                last_frame = Instant::now();
            }
            if last_frame.elapsed() > longest {
                (longest, since) = (last_frame.elapsed(), last_frame - started);
            }
        }
        let detail = format!("{:.1} s at most, {:.1} s in; {skipped} skipped as the window hadn't read the ones before", longest.as_secs_f32(), since.as_secs_f32());
        report.check("frames never stopped for long", longest < Duration::from_secs(5), detail);

        let at = watch.time();
        player.take_stats();
        std::thread::sleep(Duration::from_secs(2));
        let stats = player.take_stats();
        let mut moved = watch.time() - at;
        if moved < -30.0 {
            moved += 40.0;
        }
        report.check("frames keep coming", stats.frames >= 20, format!("{} frames in 2 s at {:?}", stats.frames, stats.size));
        report.check("the clock moves", moved >= 1.0, format!("{moved:.2} s in 2 s"));
        picture(run, window, report, "the window shows the clip", false);

        let presenting = run.native.presenting();
        let ends_native = run.args.expect == Expect::Native;
        let ok = presenting == ends_native && stats.native == ends_native;
        report.check("the end state", ok, format!("expected {:?}; presenting {presenting}, frames on the layer {}", run.args.expect, stats.native));
    }
}
