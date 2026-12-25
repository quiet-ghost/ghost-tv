//! Proves native video in a real Rune window on Windows, from what's on the screen: the layer shows
//! the picture while the window draws nothing, playback goes on through resizing, minimising,
//! closing to the tray and forced failures, and no hand-over puts an old picture up. CI runs it (`scripts/windows/native-video-check.ts`) on a runner with no
//! GPU, so on D3D12's and D3D11's software adapter (WARP).
//!
//!     cargo run -p mpv-surface --features faults --example native_check -- <clip>
//!         [--scenario layer|fault|end|quit|switch] [--expect native|drawn|opengl] [--secs N] [--shot <path.bmp>]
//!         [--libmpv <path>]
//!
//! `<clip>` is 40 s of 16:9 with a green top half, a blue bottom half, a white block moving sideways
//! across the middle and, near the bottom, a white bar that grows from nothing to the full width:
//! read off the screen, it tells how old the picture is. `layer` checks the healthy path. The others
//! but `quit` are run with `MPV_SURFACE_FAULT` set. `fault`: playback has to go on for `--secs` seconds
//! and end up as `--expect` says (`drawn` and `opengl` both mean the window draws the video; the log
//! says which renderer). `end`: the clip's end still has to be reported. `quit`: the player has to
//! drop, and the app quit, while the window is closed to the tray. `switch`: native starts turned off, as
//! where nobody chose it, and is turned on and off while the clip plays; with `--expect opengl` turning
//! it on fails and playback has to go on, and with `--expect drawn` it hangs, which has to be said, and the app has
//! to quit all the same. Exits 1 if a check failed, 3 if it
//! ran too long.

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
    use mpv_surface::{Moment, Native, Options, Phase, Player, Unusable};
    use rune::{App, AppHandle, AppSpec, Color, Cx, El, FrameOutcome, NativeSurface, SurfaceFit, Tx, Waker, col, el};
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetClientRect, GetWindowRect, HWND_TOPMOST, IsIconic, IsWindowVisible, SET_WINDOW_POS_FLAGS,
        SW_MINIMIZE, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SetForegroundWindow, SetWindowPos, ShowWindowAsync,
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
    /// How long the clip is, and so what its full bar stands for.
    const CLIP_SECS: f64 = 40.0;
    /// How far behind the player's clock a picture on the screen may be.
    const LAG: f64 = 1.0;
    /// The same just after a second minimised, where Windows first shows what the window last drew, and while
    /// OpenGL starts, where the last picture stands still.
    const RESTORED: f64 = 2.0;
    const STANDING_STILL: f64 = 3.0;
    /// How far a picture may fall behind one already shown: the bar's resolution, and a little.
    const BACK: f64 = 0.5;
    /// How far ahead of the clock the bar may read before the read is taken for a wrong one.
    const MISREAD: f64 = 0.1;
    /// How long the screen may be black, one read after another: while the window only changes its size or
    /// renderer, while Windows animates it back onto the screen, and while the device is lost and OpenGL starts.
    const BLINK: Duration = Duration::from_millis(150);
    const APPEARING: Duration = Duration::from_millis(400);
    const RESTARTING: Duration = Duration::from_secs(2);
    /// How often the screen is read while the video changes hands.
    const SAMPLE: Duration = Duration::from_millis(15);
    /// Where `end` starts the clip.
    const END_FROM: &str = "start=28";

    #[derive(Clone, Copy, PartialEq)]
    enum Scenario {
        Layer,
        Fault,
        End,
        Quit,
        Switch,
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
                    "end" => Scenario::End,
                    "quit" => Scenario::Quit,
                    "switch" => Scenario::Switch,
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
            return Err("usage: native_check <clip> [--scenario layer|fault|end|quit|switch] [--expect native|drawn|opengl] [--secs N] [--shot <path.bmp>] [--libmpv <path>]".into());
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
    /// Closes and reopens the window as ghost-tv's close button and tray do.
    static HANDLE: OnceLock<AppHandle<()>> = OnceLock::new();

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
        native.turn(args.scenario != Scenario::Switch);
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
        let app = installer
            .install(app)
            .on_frame_encoded(|frame| {
                if frame.outcome() == FrameOutcome::Drawn && let Some(run) = RUN.get() {
                    run.drawn.fetch_add(1, Ordering::Relaxed);
                }
            })
            // As ghost-tv does, so that closing the window hides it and the player goes on.
            .keep_running();
        HANDLE.set(app.handle()).ok();
        app.run();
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
            if let Some(handle) = HANDLE.get() {
                handle.wake();
            }
            // Only reached if the app stays.
            std::thread::sleep(Duration::from_secs(10));
            println!("FAIL quit: still running 10 s after the checks");
            std::process::exit(1);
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
        // At the top: the clip's bar is read along the bottom.
        let button = el().pin(Some(20.0), Some(20.0), None, None).size(80.0, 32.0).radius(8.0).fill(colour(BUTTON_HEX));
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
    #[derive(Clone)]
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

    /// What a read of the whole window shows where the video is.
    enum Seen {
        /// The clip, this far into it by its bar.
        Clip(f64),
        Black,
        /// The window's background, or anything else.
        Other,
    }

    /// `rect`: the video as last laid out. The picture is measured from its own edges, as the screen can be a
    /// frame behind the layout.
    fn seen(shot: &Shot, rect: [i32; 4]) -> Seen {
        let [x, y, w, h] = rect;
        let middle = x + w / 2;
        if black(shot.at(middle, y + h * 3 / 10)) {
            return Seen::Black;
        }
        let top = (0..shot.height).find(|&j| green(shot.at(middle, j)));
        let bottom = (0..shot.height).rev().find(|&j| blue(shot.at(middle, j)));
        let Some((top, bottom)) = top.zip(bottom).filter(|(top, bottom)| bottom > top) else { return Seen::Other };
        let high = bottom - top + 1;
        let row = top + high * 3 / 10;
        if !green(shot.at(middle, row)) {
            return Seen::Other;
        }
        let left = (0..middle).rev().find(|&i| !green(shot.at(i, row))).map_or(0, |i| i + 1);
        let right = (middle..shot.width).find(|&i| !green(shot.at(i, row))).unwrap_or(shot.width);
        // The bar's middle is row 80 of the clip's 90. Its first pixels may be blurred by the scaling.
        let bar = top + high * 8 / 9;
        let mut end = left;
        for i in left..right {
            if white(shot.at(i, bar)) {
                end = i + 1;
            } else if i > left + 2 {
                break;
            }
        }
        Seen::Clip(f64::from(end - left) / f64::from((right - left).max(1)) * CLIP_SECS)
    }

    fn clock(player: &Player) -> Option<f64> {
        player.property("time-pos").and_then(|t| t.parse().ok())
    }

    /// How old the pictures on the screen were over one hand-over.
    #[derive(Default)]
    struct Ages {
        /// Reads that showed the clip and could be timed.
        clips: u32,
        black: u32,
        other: u32,
        /// Since when every read has been black.
        dark: Option<Instant>,
        longest_dark: Duration,
        /// Seconds behind the player's clock at worst, and ahead of it.
        behind: f64,
        ahead: f64,
        /// The newest picture shown, and how far behind it a later one fell at worst.
        newest: Option<f64>,
        back: f64,
        /// The bar's time in the first picture of the clip.
        first: Option<f64>,
        /// The first picture that was too old.
        stale: Option<Shot>,
        error: Option<String>,
    }

    impl Ages {
        /// Reads the window's inside and judges it; None while the window isn't on screen.
        fn look(&mut self, run: &Run, window: Window, player: &Player) -> Option<Shot> {
            if !window.on_screen() {
                self.dark = None;
                return None;
            }
            // Before the read, so the picture is never timed against a later clock.
            let at = clock(player);
            let [width, height] = window.inside();
            let shot = match window.capture([0, 0, width, height]) {
                Ok(shot) => shot,
                Err(e) => {
                    self.error = Some(e);
                    return None;
                }
            };
            let rect = lock(&run.laid).rect;
            match seen(&shot, rect) {
                Seen::Black => {
                    self.black += 1;
                    let since = *self.dark.get_or_insert_with(Instant::now);
                    self.longest_dark = self.longest_dark.max(since.elapsed());
                }
                Seen::Other => {
                    self.other += 1;
                    self.dark = None;
                }
                Seen::Clip(shown) => {
                    self.dark = None;
                    self.first.get_or_insert(shown);
                    if let Some(at) = at {
                        self.clips += 1;
                        // The clip loops.
                        let mut lag = (at - shown).rem_euclid(CLIP_SECS);
                        if lag > CLIP_SECS / 2.0 {
                            lag -= CLIP_SECS;
                        }
                        self.behind = self.behind.max(lag);
                        self.ahead = self.ahead.max(-lag);
                        // Nothing can be shown before its time: a bar ahead of the clock was read while the
                        // picture was being stretched to a new size, and says nothing about the next one.
                        if lag > -MISREAD {
                            let back = self.newest.map_or(0.0, |newest| (newest - shown).rem_euclid(CLIP_SECS));
                            if back > 0.0 && back < CLIP_SECS / 2.0 {
                                self.back = self.back.max(back);
                            } else {
                                self.newest = Some(shown);
                            }
                        }
                        if (lag > LAG || self.back > BACK) && self.stale.is_none() {
                            self.stale = Some(shot.clone());
                        }
                    }
                }
            }
            Some(shot)
        }

        fn follow(&mut self, run: &Run, window: Window, player: &Player, time: Duration) {
            let until = Instant::now() + time;
            while Instant::now() < until {
                self.look(run, window, player);
                std::thread::sleep(SAMPLE);
            }
        }

        fn detail(&self) -> String {
            let error = self.error.as_ref().map(|e| format!("; {e}")).unwrap_or_default();
            format!(
                "{:.2} s behind the clock and {:.2} s behind an earlier picture at worst ({:.2} s ahead) over {} reads; {} black, {} ms in a row; {} without the clip{error}",
                self.behind,
                self.back,
                self.ahead,
                self.clips,
                self.black,
                self.longest_dark.as_millis(),
                self.other,
            )
        }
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

        fn minimised(self) -> bool {
            // SAFETY: a window of this process; the call takes no pointers.
            unsafe { IsIconic(self.0) }.as_bool()
        }

        fn visible(self) -> bool {
            // SAFETY: as above.
            unsafe { IsWindowVisible(self.0) }.as_bool()
        }

        fn on_screen(self) -> bool {
            self.visible() && !self.minimised()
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
        /// The first too-old picture of a failed check, saved rather than the newest.
        bad: Option<Shot>,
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

        /// `lag`: how far behind the clock a picture may have been. `dark`: how long the screen may have been
        /// black in one go.
        fn ages(&mut self, name: &str, ages: Ages, lag: f64, dark: Duration) {
            let ok = ages.clips >= 5 && ages.behind <= lag && ages.back <= BACK && ages.longest_dark <= dark;
            if !self.check(name, ok, ages.detail()) && self.bad.is_none() {
                self.bad = ages.stale;
            }
        }

        fn save(&self, path: &Path) {
            let Some(shot) = self.bad.as_ref().or(self.last.as_ref()) else { return };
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
            let over = shot.at(x + px(40.0), y + px(36.0));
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
                    let now = clock(&player);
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

    /// A silent sound track as long as the clip, beside it: with one the clock goes on without a picture.
    fn write_silence(clip: &str) -> std::io::Result<String> {
        const RATE: u32 = 8000;
        let samples = RATE * CLIP_SECS as u32;
        let mut wav = Vec::with_capacity(44 + samples as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + samples).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        // PCM, one channel, 8 bits.
        for half in [1u16, 1] {
            wav.extend_from_slice(&half.to_le_bytes());
        }
        for word in [RATE, RATE] {
            wav.extend_from_slice(&word.to_le_bytes());
        }
        for half in [1u16, 8] {
            wav.extend_from_slice(&half.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&samples.to_le_bytes());
        wav.resize(44 + samples as usize, 128);
        let path = format!("{clip}.wav");
        std::fs::write(&path, wav)?;
        Ok(path)
    }

    fn start(run: &Run, notify: Waker) -> Result<Arc<Player>, String> {
        let looped = run.args.scenario != Scenario::End;
        let mut options = vec![("mute", "yes"), ("ao", "null"), ("hwdec", "auto-safe")];
        if looped {
            options.push(("loop-file", "inf"));
        }
        let silence;
        if run.args.scenario == Scenario::Switch && run.args.expect == Expect::Drawn {
            silence = write_silence(&run.args.clip).map_err(|e| format!("the clip's sound couldn't be written: {e}"))?;
            options.push(("audio-files", silence.as_str()));
        }
        let options = Options { options: options.into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect() };
        let player = Arc::new(Player::with_native(run.surface.clone(), &options, notify, Some(run.native.clone()))?);
        {
            let mut laid = lock(&run.laid);
            player.set_size(laid.size());
            laid.player = Some(player.clone());
        }
        if looped {
            player.load(&run.args.clip)?;
        } else {
            player.command(&["loadfile", &run.args.clip, "replace", "-1", END_FROM])?;
        }
        Ok(player)
    }

    fn check(run: &'static Run, notify: Waker, report: &mut Report) {
        let player = match start(run, notify) {
            Ok(player) => player,
            Err(e) => {
                report.check("the player starts", false, e);
                return;
            }
        };
        let Some(window) = Window::find(Duration::from_secs(20)) else {
            report.check("the window opens", false, "no window with the check's title");
            return;
        };
        window.front();
        match run.args.scenario {
            Scenario::Layer => {
                let watch = Watch::start(player.clone(), 0.25);
                let presented = layer(run, window, &player, report);
                if presented {
                    tray(run, window, &player, &watch, report);
                }
                watch.finish(report);
                // After the watch: the clock starts over.
                if presented {
                    next_video(run, window, &player, report);
                }
            }
            Scenario::Fault => {
                let watch = Watch::start(player.clone(), 1.0);
                fault(run, window, &player, &watch, report);
                watch.finish(report);
            }
            Scenario::End => end(&player, report),
            Scenario::Quit => quit(run, window, player, report),
            Scenario::Switch => {
                let watch = Watch::start(player.clone(), 1.0);
                match run.args.expect {
                    Expect::Native => switch(run, window, &player, report),
                    Expect::OpenGl => switch_fails(run, window, &player, report),
                    Expect::Drawn => switch_hangs(run, window, &player, &watch, report),
                }
                watch.finish(report);
            }
        }
        if let Some(why) = run.surface.last_error() {
            println!("note: the surface reports: {why}");
        }
    }

    /// Frames are on the layer again, at the size the element has now; then watched a little longer.
    fn presents(run: &Run, window: Window, player: &Player, not: Option<[u32; 2]>, limit: Duration, ages: &mut Ages) -> (bool, String) {
        player.take_stats();
        let until = Instant::now() + limit;
        let (ok, seen) = loop {
            ages.follow(run, window, player, Duration::from_millis(200));
            let stats = player.take_stats();
            let size = lock(&run.laid).size();
            let seen = format!("presenting {}, {} native frames {} at {:?}, the element is {size:?}", run.native.presenting(), stats.frames, stats.native, stats.size);
            let fits = stats.size[0].abs_diff(size[0]) <= 2 && stats.size[1].abs_diff(size[1]) <= 2;
            if window.on_screen() && not != Some(size) && run.native.presenting() && stats.native && stats.frames > 0 && fits {
                break (true, seen);
            }
            if Instant::now() >= until {
                break (false, seen);
            }
        };
        ages.follow(run, window, player, Duration::from_millis(500));
        (ok, seen)
    }

    /// False when the layer never presented.
    fn layer(run: &Run, window: Window, player: &Player, report: &mut Report) -> bool {
        let started = Instant::now();
        let presenting = wait(Duration::from_secs(20), || run.native.presenting());
        if !report.check("(a) the layer presents", presenting, format!("after {:.1} s", started.elapsed().as_secs_f32())) {
            report.see(window).ok();
            return false;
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
        let at = clock(player);
        let bar = report.see(window).ok().map(|shot| seen(shot, lock(&run.laid).rect));
        let bar = match bar {
            Some(Seen::Clip(secs)) => Some(secs),
            _ => None,
        };
        let timed = at.zip(bar).is_some_and(|(at, bar)| (at - bar).abs() <= LAG);
        report.check("(c) the bar keeps the clock's time", timed, format!("bar {bar:.1?} s, clock {at:.1?} s"));

        let original = window.size();
        let was = lock(&run.laid).size();
        let mut ages = Ages::default();
        window.resize([original[0] + 160, original[1] + 90], SWP_ASYNCWINDOWPOS);
        let (ok, seen) = presents(run, window, player, Some(was), Duration::from_secs(5), &mut ages);
        report.check("(d) presents again at the new size", ok, seen);
        report.ages("(d) never an old picture on the way", ages, LAG, BLINK);
        picture(run, window, report, "(d) the picture at the new size", true);

        let mut ages = Ages::default();
        churn(run, window, player, original, &mut ages, report);
        let (ok, seen) = presents(run, window, player, None, Duration::from_secs(5), &mut ages);
        report.check("(e) presents again once the size holds", ok, seen);
        report.ages("(e) never an old picture while resizing", ages, LAG, BLINK);

        // SAFETY: a window of this process; the call takes no pointers.
        unsafe { ShowWindowAsync(window.0, SW_MINIMIZE) }.ok().ok();
        std::thread::sleep(Duration::from_secs(1));
        let minimised = window.minimised();
        let mut ages = Ages::default();
        // SAFETY: as above.
        unsafe { ShowWindowAsync(window.0, SW_RESTORE) }.ok().ok();
        ages.follow(run, window, player, Duration::from_millis(200));
        window.front();
        let (ok, seen) = presents(run, window, player, None, Duration::from_secs(5), &mut ages);
        report.check("(f) presents again after being minimised", minimised && ok, format!("minimised {minimised}; {seen}"));
        report.ages("(f) never an old picture on the way back", ages, RESTORED, APPEARING);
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
        true
    }

    /// Closes the window as its close button does. With ghost-tv's tray showing, Rune hides it and the app
    /// keeps running.
    fn close_to_tray(window: Window, report: &mut Report, name: &str) -> bool {
        let Some(handle) = HANDLE.get() else { return report.check(name, false, "no handle to the app") };
        handle.close();
        let hidden = wait(Duration::from_secs(3), || !window.visible());
        report.check(name, hidden, format!("the window is visible: {}", window.visible()))
    }

    /// Unlike ghost-tv, which stops the video then, playback goes on while closed here.
    fn tray(run: &Run, window: Window, player: &Player, watch: &Watch, report: &mut Report) {
        if !close_to_tray(window, report, "(h) closes to the tray") {
            return;
        }
        let at = watch.time();
        std::thread::sleep(Duration::from_secs(2));
        let moved = (watch.time() - at).rem_euclid(CLIP_SECS);
        report.check("(h) playback goes on while closed", (1.0..10.0).contains(&moved), format!("the clock moved {moved:.2} s in 2 s"));
        let Some(handle) = HANDLE.get() else { return };
        let mut ages = Ages::default();
        let opened = Instant::now();
        // As the tray's Open does.
        handle.open();
        while !window.on_screen() && opened.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(SAMPLE);
        }
        window.front();
        let (ok, seen) = presents(run, window, player, None, Duration::from_secs(8).saturating_sub(opened.elapsed()), &mut ages);
        report.check("(h) presents again when reopened", ok, seen);
        report.ages("(h) never an old picture on reopening", ages, LAG, APPEARING);
        picture(run, window, report, "(h) the reopened picture", true);
    }

    /// Stops and loads as ghost-player's `stop()` and `play()` do: the stopped video must stay off the screen.
    fn next_video(run: &Run, window: Window, player: &Player, report: &mut Report) {
        if let Err(e) = player.command(&["stop"]) {
            report.check("(i) stop", false, e);
            return;
        }
        run.surface.clear();
        // The window needs a frame of its own to take the picture off.
        let stopped = Instant::now();
        let (mut gone, mut reads, mut back) = (None, 0, 0);
        while match gone {
            None => stopped.elapsed() < Duration::from_millis(500),
            Some(at) => stopped.elapsed() < at + Duration::from_millis(500),
        } {
            let [x, y, w, h] = lock(&run.laid).rect;
            if let Ok(shot) = report.see(window) {
                let shows = green(shot.at(x + w / 2, y + h * 3 / 10)) || blue(shot.at(x + w / 2, y + h * 7 / 10));
                if gone.is_some() {
                    reads += 1;
                    back += u32::from(shows);
                } else if !shows {
                    gone = Some(stopped.elapsed());
                }
                if back == 1 {
                    break;
                }
            }
            std::thread::sleep(SAMPLE);
        }
        let ok = gone.is_some() && back == 0 && reads > 5;
        report.check("(i) a stopped video stays off the screen", ok, format!("gone after {:?}; back in {back} of {reads} reads after that", gone.map(|g| g.as_millis())));

        let mut ages = Ages::default();
        player.set_property("pause", "no").ok();
        if let Err(e) = player.load(&run.args.clip) {
            report.check("(i) load", false, e);
            return;
        }
        let (ok, seen) = presents(run, window, player, None, Duration::from_secs(10), &mut ages);
        report.check("(i) the next load presents", ok, seen);
        // Ahead of the clock too: that's the stopped video's picture under the new one's clock.
        let fresh = ages.first.is_some_and(|secs| secs <= 2.0) && ages.ahead <= LAG && ages.behind <= LAG;
        report.check("(i) and starts clean", fresh, format!("first picture {:.1?} s in; {}", ages.first, ages.detail()));
    }

    /// Resizes in steps while reading one spot of the video, which must never show the hole or the
    /// window behind it for long.
    fn churn(run: &Run, window: Window, player: &Player, original: [i32; 2], ages: &mut Ages, report: &mut Report) {
        const STEPS: i32 = 24;
        let scale = lock(&run.laid).scale;
        // Within the video's green half at every size, clear of the block.
        let y = (130.0 * scale).round() as i32;
        let (mut step, mut reads, mut bad, mut in_a_row, mut longest) = (0, 0, 0, 0, 0);
        let mut next = Instant::now();
        while step <= STEPS || Instant::now() < next {
            if step <= STEPS && Instant::now() >= next {
                // Down from the larger size to the first one, and up again.
                let k = if step == STEPS { 0 } else { (step - STEPS / 2).abs() };
                window.resize([original[0] + k * 13, original[1] + k * 7], SWP_ASYNCWINDOWPOS);
                step += 1;
                next = Instant::now() + Duration::from_millis(90);
            }
            if let Some(shot) = ages.look(run, window, player) {
                let p = shot.at(shot.width / 2, y);
                reads += 1;
                if black(p) || background(p) || white(p) {
                    bad += 1;
                    in_a_row += 1;
                    longest = longest.max(in_a_row);
                    if in_a_row == 3 {
                        report.last = Some(shot);
                    }
                } else {
                    in_a_row = 0;
                }
            }
            std::thread::sleep(SAMPLE);
        }
        let detail = format!("{bad} of {reads} reads were black, background or white, {longest} in a row at most{}", ages.error.as_ref().map(|e| format!("; {e}")).unwrap_or_default());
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

        // With these a layer that shows the video stops doing so; the others never have one, or keep it.
        let fault = std::env::var("MPV_SURFACE_FAULT").unwrap_or_default();
        // Direct3D starts again in the middle of the video, or OpenGL does.
        let lost = fault == "lost" || fault == "moved";
        let mut ages = (lost || fault == "present").then(Ages::default);
        let (mut armed, mut switched) = (false, None::<Instant>);
        let until = Instant::now() + Duration::from_secs(run.args.secs);
        // A slow runner may reach the fault late: the switch is watched for a while past it.
        let latest = Instant::now() + Duration::from_secs(20);
        let (mut last_frame, mut longest, mut since, mut skipped) = (Instant::now(), Duration::ZERO, Duration::ZERO, 0);
        while Instant::now() < until || (ages.is_some() && Instant::now() < latest && switched.is_none_or(|at| at.elapsed() < Duration::from_secs(3))) {
            std::thread::sleep(if ages.is_some() { SAMPLE } else { Duration::from_millis(50) });
            if let Some(ages) = &mut ages {
                let presenting = run.native.presenting();
                if armed {
                    ages.look(run, window, player);
                    if !presenting {
                        switched.get_or_insert_with(Instant::now);
                    }
                } else if presenting {
                    // Judged from the first current picture on the layer: before the layer it's start-up.
                    let mut now = Ages::default();
                    now.look(run, window, player);
                    armed = now.clips > 0 && now.behind <= LAG / 2.0;
                }
            }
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
        if let Some(ages) = ages {
            report.check("the switch from the layer was watched", switched.is_some(), format!("a current picture on the layer first {armed}, then off it {}", switched.is_some()));
            let (lag, dark) = if lost { (STANDING_STILL, RESTARTING) } else { (LAG, BLINK) };
            report.ages("never an old picture through the switch", ages, lag, dark);
        }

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

    /// Frames come from the renderer that should draw now: natively on the layer, or drawn by the window.
    fn settles(run: &Run, window: Window, player: &Player, native: bool, ages: &mut Ages) -> (bool, String) {
        let started = Instant::now();
        player.take_stats();
        loop {
            ages.follow(run, window, player, Duration::from_millis(200));
            let stats = player.take_stats();
            let ok = run.native.presenting() == native && stats.frames > 0 && stats.native == native;
            if ok || started.elapsed() > Duration::from_secs(20) {
                let seen = format!("after {:.1} s: presenting {}, {} frames, on the layer {}", started.elapsed().as_secs_f32(), run.native.presenting(), stats.frames, stats.native);
                ages.follow(run, window, player, Duration::from_millis(1500));
                return (ok, seen);
            }
        }
    }

    /// The app's switch, pressed while the clip plays and while it's paused.
    fn switch(run: &Run, window: Window, player: &Player, report: &mut Report) {
        let (ok, seen) = settles(run, window, player, false, &mut Ages::default());
        report.check("(a) turned off, the window draws the video", ok, seen);
        picture(run, window, report, "(a) the picture", true);
        for (name, on) in [("(b) turned on", true), ("(c) turned off again", false)] {
            let mut ages = Ages::default();
            player.turn_native(on);
            let (ok, seen) = settles(run, window, player, on, &mut ages);
            report.check(&format!("{name}, the video changes hands"), ok, seen);
            report.ages(&format!("{name}, never an old picture"), ages, STANDING_STILL, RESTARTING);
            picture(run, window, report, &format!("{name}, the picture"), true);
        }
        // Quicker than either renderer starts, and so that each start and hand-over is met at another moment.
        for gap in [5, 30, 60, 100, 150, 250] {
            for on in [false, true, false, true] {
                player.turn_native(on);
                std::thread::sleep(Duration::from_millis(gap));
            }
            let (ok, seen) = settles(run, window, player, true, &mut Ages::default());
            report.check(&format!("(d) pressed four times {gap} ms apart, the last one counts"), ok, seen);
        }
        picture(run, window, report, "(d) the picture", true);

        player.set_property("pause", "yes").ok();
        std::thread::sleep(Duration::from_millis(700));
        let held = block(run, window, report);
        // Two frames of the clip.
        let near = lock(&run.laid).rect[2].unsigned_abs() / 40;
        for (name, on) in [("(e) turned off while paused", false), ("(f) turned on while paused", true)] {
            player.turn_native(on);
            let moved = wait(Duration::from_secs(20), || run.native.presenting() == on);
            std::thread::sleep(Duration::from_secs(1));
            picture(run, window, report, &format!("{name}, the picture"), true);
            let now = block(run, window, report);
            let same = held.zip(now).is_some_and(|(a, b)| a.abs_diff(b) <= near);
            report.check(&format!("{name}, it stays where it was"), moved && same, format!("presenting {}, the block at {held:?}, then {now:?}", run.native.presenting()));
        }
        player.set_property("pause", "no").ok();
        let (ok, seen) = settles(run, window, player, true, &mut Ages::default());
        report.check("(g) and it plays on", ok, seen);
    }

    /// Direct3D doesn't start when it's turned on, either time.
    fn switch_fails(run: &Run, window: Window, player: &Player, report: &mut Report) {
        settles(run, window, player, false, &mut Ages::default());
        for name in ["the first time", "tried again"] {
            let mut ages = Ages::default();
            player.turn_native(true);
            let failed = wait(Duration::from_secs(20), || run.native.unusable() == Some(Unusable::Failed));
            report.check(&format!("{name}, it says it failed"), failed, format!("{:?}", run.native.unusable()));
            let (ok, seen) = settles(run, window, player, false, &mut ages);
            report.check(&format!("{name}, the window draws on"), ok, seen);
            report.ages(&format!("{name}, never an old picture"), ages, STANDING_STILL, RESTARTING);
            picture(run, window, report, &format!("{name}, the picture"), true);
            player.turn_native(false);
        }
    }

    /// Direct3D never answers when it's turned on: the thread that draws is gone with it.
    fn switch_hangs(run: &Run, window: Window, player: &Player, watch: &Watch, report: &mut Report) {
        settles(run, window, player, false, &mut Ages::default());
        player.turn_native(true);
        report.check("turned on, it's starting", run.native.starting(), "asked at once");
        let at = watch.time();
        let started = Instant::now();
        let said = wait(Duration::from_secs(20), || run.native.unusable() == Some(Unusable::Stuck));
        report.check("it says it's stuck", said && !run.native.starting(), format!("{:?} after {:.1} s", run.native.unusable(), started.elapsed().as_secs_f32()));
        let moved = (watch.time() - at).rem_euclid(CLIP_SECS);
        report.check("the sound goes on meanwhile", moved > 4.0, format!("{moved:.1} s"));
        picture(run, window, report, "the last picture stays", true);
        for on in [false, true] {
            player.turn_native(on);
        }
        report.check("turning it off and on doesn't pretend to help", run.native.unusable() == Some(Unusable::Stuck) && !run.native.starting(), format!("{:?}", run.native.unusable()));
    }

    /// The clip's end after the fault, with no loop and no seek that would bring a lost one back.
    fn end(player: &Player, report: &mut Report) {
        let started = Instant::now();
        let (mut phase, mut reached) = (Phase::Idle, 0.0_f64);
        wait(Duration::from_secs(25), || {
            reached = clock(player).map_or(reached, |t| reached.max(t));
            phase = player.status().phase;
            matches!(phase, Phase::Ended | Phase::Failed(_))
        });
        let detail = format!("{phase:?} {:.1} s after the start, the clock reached {reached:.1} s", started.elapsed().as_secs_f32());
        report.check("the end is reported, and not early", phase == Phase::Ended && reached >= 38.0, detail);
    }

    /// Drops the player on the window's thread while the window is closed, as quitting from the tray does.
    fn quit(run: &'static Run, window: Window, player: Arc<Player>, report: &mut Report) {
        let presenting = wait(Duration::from_secs(20), || run.native.presenting());
        if !report.check("the layer presents", presenting, format!("presenting {presenting}")) {
            report.see(window).ok();
            return;
        }
        // Past the 30th frame on the layer, when the player says native is in use.
        std::thread::sleep(Duration::from_secs(2));
        report.see(window).ok();
        if !close_to_tray(window, report, "closes to the tray") {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
        drop(player);
        let Some(handle) = HANDLE.get() else { return };
        let (done, dropped) = mpsc::channel();
        handle.update(move |_: &mut (), _| {
            let player = lock(&run.laid).player.take();
            let last = player.as_ref().is_some_and(|p| Arc::strong_count(p) == 1);
            let started = Instant::now();
            drop(player);
            done.send((started.elapsed(), last)).ok();
        });
        let Ok((took, last)) = dropped.recv_timeout(Duration::from_secs(10)) else {
            // The window's thread is stuck, so the app can't be asked to quit.
            println!("FAIL dropping the player while closed: not back after 10 s");
            std::process::exit(1);
        };
        let detail = format!("{:.2} s, the last owner {last}", took.as_secs_f32());
        report.check("dropping the player while closed returns", last && took < Duration::from_secs(3), detail);
    }
}
