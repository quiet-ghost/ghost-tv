//! How long a player takes to start, and how much time it loses while it plays, to compare native video
//! with the window drawing every frame:
//!
//!     cargo run --release -p mpv-surface --example playback_timing -- <clip> [--backend native|window] [--thread window|own]
//!         [--start-only] [--second <clip of another size>] [--shader-cache <folder>] [--samples <file.csv>] [--inside <WxH>] [--mpv-log <file>] [--libmpv <path>]
//!
//! Plays the clip on a loop in a window and prints one `timing <what> <milliseconds>` line each for: making the
//! player (`start`), from loading to handing over the first picture (`first-picture`) and to its being on the screen (`first-shown`), to `Playing` (`playing`) and to where the
//! clock would have been without any delay (`behind`); what three loops, twelve resizes of the video and nothing
//! at all lose against the wall clock (`lost-*`); the longest wait for a frame while resizing; and seeking and switching to `--second` (as a change of quality
//! does), until the clock moves on. A black frame isn't a picture, but can only be told from one where frames are
//! read back: on a GPU path the window's side may look quicker than it is. Native hands over nothing before mpv has
//! a frame. `--thread window` makes the player on the window's own thread, which can't
//! open its window meanwhile; the app makes it on a thread of its own. `--samples` keeps every sample.

use mpv_surface::{Glance, Moment, Native, Options, Phase, Player};
use rune::{App, AppSpec, Color, Cx, El, NativeSurface, SurfaceFit, Tx, Waker, col, el};
use std::fmt::Write as _;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

const SAMPLE: Duration = Duration::from_millis(5);

struct Args {
    clip: String,
    second: Option<String>,
    native: bool,
    on_window: bool,
    start_only: bool,
    shader_cache: Option<String>,
    samples: Option<String>,
    libmpv: Option<String>,
    mpv_log: Option<String>,
    /// The window's inside, in points.
    inside: [f32; 2],
}

fn args() -> Result<Args, String> {
    let mut out = Args { clip: String::new(), second: None, native: false, on_window: false, start_only: false, shader_cache: None, samples: None, libmpv: None, mpv_log: None, inside: [960.0, 540.0] };
    let mut it = rune::extra_args().iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} takes a value"));
        match a.as_str() {
            "--backend" => out.native = match value()?.as_str() {
                "native" => true,
                "window" => false,
                other => return Err(format!("--backend takes native or window, not {other}")),
            },
            "--thread" => out.on_window = match value()?.as_str() {
                "window" => true,
                "own" => false,
                other => return Err(format!("--thread takes window or own, not {other}")),
            },
            "--start-only" => out.start_only = true,
            "--second" => out.second = Some(value()?),
            "--shader-cache" => out.shader_cache = Some(value()?),
            "--samples" => out.samples = Some(value()?),
            "--mpv-log" => out.mpv_log = Some(value()?),
            "--inside" => {
                let size = value()?;
                out.inside = size.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])).ok_or_else(|| format!("--inside takes WxH, not {size}"))?;
            }
            "--libmpv" => out.libmpv = Some(value()?),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            clip => out.clip = clip.to_owned(),
        }
    }
    if out.clip.is_empty() { Err("a clip is needed; the top of examples/playback_timing.rs says how to run this".into()) } else { Ok(out) }
}

struct Run {
    args: Args,
    surface: NativeSurface,
    native: Option<Native>,
    player: Mutex<Option<Arc<Player>>>,
    size: Mutex<[u32; 2]>,
    /// How far the video is inset in the window, which is how its size is changed.
    inset: AtomicU32,
    relaid: AtomicBool,
    drawn: AtomicU32,
    passed: OnceLock<bool>,
    launched: Instant,
}

static RUN: OnceLock<Run> = OnceLock::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the player said at one moment, `at` seconds after the program started.
struct Sample {
    at: f64,
    time: f64,
    playing: bool,
    frames: u64,
    /// Frames the window drew so far, and whether native video was on the screen without them.
    drawn: u32,
    layered: bool,
    /// Every frame read back since the last sample was black: mpv draws one before it has a picture.
    black: bool,
}

/// Samples the player until told otherwise.
struct Watch<'a> {
    run: &'a Run,
    player: &'a Player,
    seen: Vec<Sample>,
}

impl Watch<'_> {
    fn sample(&mut self) -> &Sample {
        std::thread::sleep(SAMPLE);
        let status = self.player.status();
        let stats = self.player.take_stats();
        let black = !stats.glances.is_empty() && stats.glances.iter().all(Glance::black);
        self.seen.push(Sample { at: self.run.launched.elapsed().as_secs_f64(), time: status.time, playing: status.phase == Phase::Playing, frames: stats.frames, drawn: self.run.drawn.load(Ordering::Acquire), layered: self.run.native.as_ref().is_some_and(Native::presenting), black });
        &self.seen[self.seen.len() - 1]
    }

    /// Samples until `done`; the seconds it took from `since`, or None after 15 s.
    fn until(&mut self, since: Instant, mut done: impl FnMut(&Sample) -> bool) -> Option<f64> {
        let limit = Instant::now() + Duration::from_secs(15);
        while Instant::now() < limit {
            if done(self.sample()) {
                return Some(since.elapsed().as_secs_f64());
            }
        }
        None
    }

    /// Seconds of the clip that didn't play while `during` ran for `secs`, for a clip `length` long that loops.
    fn lost(&mut self, length: f64, secs: f64, mut during: impl FnMut(f64)) -> f64 {
        // From one step of the clock to another, as it moves a frame at a time.
        let mut last = self.step();
        let from = last.0;
        let mut played = 0.0;
        while last.0 - from < secs {
            during(last.0 - from);
            let next = self.step();
            let ahead = next.1 - last.1;
            played += if ahead < -length / 2.0 { ahead + length } else { ahead };
            last = next;
        }
        last.0 - from - played
    }

    /// When the clock next moves, and where to. Gives up after 5 s.
    fn step(&mut self) -> (f64, f64) {
        let was = self.player.status().time;
        for _ in 0..1000 {
            let now = self.sample();
            if now.time != was {
                return (now.at, now.time);
            }
        }
        (self.run.launched.elapsed().as_secs_f64(), was)
    }
}

fn say(what: &str, seconds: Option<f64>) -> Result<(), String> {
    let seconds = seconds.ok_or_else(|| format!("{what}: nothing within 15 s"))?;
    println!("timing {what} {:.0}", seconds * 1000.0);
    Ok(())
}

fn start(run: &Run, waker: Waker) -> Result<Arc<Player>, String> {
    let mut options = vec![("mute", "yes"), ("ao", "null"), ("hwdec", "auto-safe"), ("loop-file", "inf")];
    if let Some(dir) = &run.args.shader_cache {
        options.push(("gpu-shader-cache-dir", dir));
    }
    if let Some(file) = &run.args.mpv_log {
        options.extend([("log-file", file.as_str()), ("msg-level", "all=debug")]);
    }
    let options = Options { options: options.into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect() };
    let started = Instant::now();
    let player = Arc::new(Player::with_native(run.surface.clone(), &options, waker, run.native.clone())?);
    say("start", Some(started.elapsed().as_secs_f64()))?;
    player.set_size(*lock(&run.size));
    *lock(&run.player) = Some(player.clone());
    Ok(player)
}

fn measure(run: &Run, player: &Player) -> Result<(), String> {
    let mut watch = Watch { run, player, seen: Vec::new() };
    let measured = steps(run, player, &mut watch);
    if let Some(path) = &run.args.samples {
        let mut text = String::from("at,time,playing,frames,drawn,layered\n");
        for s in &watch.seen {
            writeln!(text, "{:.3},{:.3},{},{},{},{}", s.at, s.time, u8::from(s.playing), s.frames, s.drawn, u8::from(s.layered)).ok();
        }
        std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    }
    measured
}

fn steps(run: &Run, player: &Player, watch: &mut Watch) -> Result<(), String> {
    // A frame drawn before there was a file isn't the clip's.
    player.take_stats();
    let loaded = Instant::now();
    player.load(&run.args.clip)?;
    let (mut first, mut playing) = (None, None);
    let moving = watch.until(loaded, |s| {
        let now = loaded.elapsed().as_secs_f64();
        if s.frames > 0 && !s.black && player.status().video_size.is_some() {
            first.get_or_insert(now);
        }
        if s.playing {
            playing.get_or_insert(now);
        }
        first.is_some() && playing.is_some() && s.time > 0.0
    });
    say("first-picture", first)?;
    say("playing", playing)?;
    let Some(length) = player.status().duration.filter(|l| *l > 1.0 && moving.is_some()) else {
        return Err("the clip didn't play, or is too short".into());
    };
    let (at, time) = watch.step();
    say("behind", Some(at - (loaded - run.launched).as_secs_f64() - time))?;
    let drawn = watch.seen.iter().find(|s| s.frames > 0 && !s.black).map_or(0, |s| s.drawn);

    // The window may still be moving to its GPU: what that costs shows in `behind` and here.
    say("lost-at-first", Some(watch.lost(length, 3.0, |_| {})))?;
    // On the screen, not only handed over: on the layer, or in a frame the window drew since.
    let from = (loaded - run.launched).as_secs_f64();
    let shown = |s: &Sample| s.layered || s.drawn > drawn;
    if !watch.seen.iter().any(shown) {
        watch.until(Instant::now(), shown);
    }
    say("first-shown", watch.seen.iter().find(|s| shown(s)).map(|s| s.at - from))?;
    if let Some(native) = &run.native
        && watch.until(Instant::now(), |_| native.presenting()).is_none()
    {
        return Err("native video isn't showing, so there's nothing to compare".into());
    }
    if run.args.start_only {
        return Ok(());
    }
    say("lost-in-loops", Some(watch.lost(length, length * 3.0 + 0.5, |_| {})))?;
    let (mut resizes, before) = (0, watch.seen.len());
    say("lost-in-resizes", Some(watch.lost(length, 4.0, |at| {
        if resizes < 12 && at >= f64::from(resizes) * 0.25 {
            resizes += 1;
            run.inset.store(resizes % 4 * 20, Ordering::Release);
            run.relaid.store(true, Ordering::Release);
        }
    })))?;

    let frames: Vec<f64> = watch.seen[before..].iter().filter(|s| s.frames > 0).map(|s| s.at).collect();
    say("longest-in-resizes", frames.windows(2).map(|pair| pair[1] - pair[0]).max_by(f64::total_cmp))?;

    let mut worst = Some(0.0_f64);
    for to in [0.6, 0.2, 0.7, 0.3].map(|part| part * length) {
        let asked = Instant::now();
        player.command(&["seek", &format!("{to:.3}"), "absolute+exact"])?;
        let mut frames = 0;
        let took = watch.until(asked, |s| {
            frames += if s.black { 0 } else { s.frames };
            frames > 0 && s.time > to && s.time < to + 1.0
        });
        worst = worst.zip(took).map(|(a, b)| a.max(b));
    }
    say("seek", worst)?;

    if let Some(second) = &run.args.second {
        let was = player.status().video_size;
        let to = 0.4 * length;
        let asked = Instant::now();
        player.command(&["loadfile", second, "replace", "-1", &format!("start={to:.2}")])?;
        let mut frames = 0;
        let took = watch.until(asked, |s| {
            let other = player.status().video_size.is_some_and(|now| Some(now) != was);
            frames += if other && !s.black { s.frames } else { 0 };
            frames > 0 && s.time > to
        });
        say("switch", took)?;
    }
    let status = player.status();
    let native = run.native.as_ref().map_or("off", |native| if native.presenting() { "presenting" } else { "not presenting" });
    println!("ended native {native}, decoder {:?}, {} dropped, {} dropped by the decoder", status.hwdec, status.dropped_frames, status.decoder_dropped_frames);
    Ok(())
}

fn setup(_: &mut (), waker: Waker) {
    let Some(run) = RUN.get() else { return };
    run.surface.set_waker(waker.clone());
    let begun = run.args.on_window.then(|| start(run, waker.clone()));
    std::thread::spawn(move || {
        let done = begun.unwrap_or_else(|| start(run, waker.clone())).and_then(|player| measure(run, &player));
        if let Err(e) = &done {
            println!("FAIL {e}");
        }
        run.passed.set(done.is_ok()).ok();
        waker();
    });
}

fn poll(_: &mut (), _: f64, tx: &mut Tx) -> bool {
    let Some(run) = RUN.get() else { return false };
    if run.passed.get().is_some() {
        let player = lock(&run.player).take();
        drop(player);
        tx.quit();
    }
    // The resizes are asked for on another thread.
    tx.wake_after(Duration::from_millis(50));
    run.relaid.swap(false, Ordering::AcqRel)
}

fn view(_: &(), _: &mut Cx<()>) -> El {
    let Some(run) = RUN.get() else { return col() };
    let video = el().key("video").w_full().h_full().fill(Color::BLACK).native_surface(&run.surface, SurfaceFit::Fit).on_layout_tx(|_: &mut (), r: [f32; 4], tx| {
        let Some(run) = RUN.get() else { return };
        let size = [r[2], r[3]].map(|side| (side * tx.scale()).round().max(1.0) as u32);
        *lock(&run.size) = size;
        if let Some(player) = lock(&run.player).as_ref() {
            player.set_size(size);
        }
        tx.live_only();
    });
    let picture = if cfg!(windows) { video } else { over(video, run) };
    col().w_full().h_full().padding(run.inset.load(Ordering::Acquire) as f32).fill(Color::BLACK).child(picture)
}

/// On Wayland the video shows through a hole over the player's element.
fn over(video: El, run: &Run) -> El {
    match run.native.as_ref().and_then(|native| native.slot(run.surface.latest().is_some() || native.presenting())) {
        Some(slot) => video.child(slot),
        None => video,
    }
}

fn main() -> ExitCode {
    let args = match args() {
        Ok(args) => args,
        Err(e) => {
            eprintln!("playback_timing: {e}");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(windows)]
    if let Err(e) = mpv_surface::load_libmpv(args.libmpv.as_deref().map(std::path::Path::new)) {
        eprintln!("playback_timing: {e}");
        return ExitCode::FAILURE;
    }
    #[cfg(not(windows))]
    if args.libmpv.is_some() {
        eprintln!("playback_timing: --libmpv is for Windows; Linux links the system libmpv");
        return ExitCode::FAILURE;
    }
    let tell: fn(Moment) = |_| {};
    let native = match args.native.then(|| Native::for_session(true, true, tell)).transpose() {
        Ok(native) => native,
        Err(e) => {
            eprintln!("playback_timing: no native video in this session: {e}");
            return ExitCode::FAILURE;
        }
    };
    let installer = native.clone();
    let inside = args.inside;
    let run = Run {
        args,
        surface: NativeSurface::new(),
        native,
        player: Mutex::default(),
        size: Mutex::new(inside.map(|side| side as u32)),
        inset: AtomicU32::new(0),
        relaid: AtomicBool::new(false),
        drawn: AtomicU32::new(0),
        passed: OnceLock::new(),
        launched: Instant::now(),
    };
    if RUN.set(run).is_err() {
        return ExitCode::FAILURE;
    }
    let app = App::new(AppSpec { setup: Some(setup), poll: Some(poll), ..AppSpec::new("ghost-tv playback timing", (inside[0], inside[1]), || (), view) });
    let app = app.on_frame_encoded(|frame| {
        if frame.outcome() == rune::FrameOutcome::Drawn && let Some(run) = RUN.get() {
            run.drawn.fetch_add(1, Ordering::AcqRel);
        }
    });
    match installer {
        Some(native) => native.install(app).run(),
        None => app.run(),
    }
    if RUN.get().and_then(|run| run.passed.get()) == Some(&true) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
