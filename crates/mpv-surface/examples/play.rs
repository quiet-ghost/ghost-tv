//! Plays a local file through the embedded player, the way the app does, and says which frame path
//! carries it:
//!
//!     cargo run -p mpv-surface --example play -- <file> [--secs N] [--headless] [--pipe] [--libmpv <path>]
//!
//! Opens a window showing the video and prints a line a second: mpv's state, frames pushed, and
//! whether they stay on the GPU (`gpu-only`) or are read back (`readback`). The player also logs
//! the path it picks on stderr. `--secs N` quits after N seconds, exiting 1 if no frame reached
//! the surface or mpv failed. `--headless` opens no window (frames are then read back: the GPU-only
//! path needs Rune's window), for machines without a display such as CI, and also fails unless
//! the frames show a picture that changes and doesn't go black after the first one (so play a clip
//! that moves). `--pipe` feeds the file to
//! mpv through a pipe (`Player::load_pipe`), as the Twitch relay feeds Streamlink's output.
//! Windows: `--libmpv` names libmpv-2.dll or its folder (default: beside this executable;
//! `MPV_SURFACE_LIBMPV` works too).
//! Set `MPV_SURFACE_READBACK=1` to force the readback path.

use mpv_surface::{Glance, Options, Phase, Player, Stats};
use rune::{AppSpec, Cx, El, NativeSurface, SurfaceFit, Tx, Waker, col, el};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Args {
    file: String,
    secs: Option<f64>,
    headless: bool,
    pipe: bool,
    libmpv: Option<String>,
}

fn args() -> Result<Args, String> {
    let mut out = Args { file: String::new(), secs: None, headless: false, pipe: false, libmpv: None };
    let mut it = rune::extra_args().iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--headless" => out.headless = true,
            "--pipe" => out.pipe = true,
            "--secs" => out.secs = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--secs takes a number")?),
            "--libmpv" => out.libmpv = Some(it.next().ok_or("--libmpv takes a path")?.clone()),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            file => out.file = file.to_owned(),
        }
    }
    if out.file.is_empty() {
        return Err("usage: play <file> [--secs N] [--headless] [--pipe] [--libmpv <path>]".into());
    }
    Ok(out)
}

/// What a second of playback looked like; `frames` counts toward the verdict. Returns the phase
/// and the frames read back in that second, at a glance.
fn report(at: Duration, player: &Player, frames: &mut u64) -> (Phase, Vec<Glance>) {
    let stats: Stats = player.take_stats();
    let status = player.status();
    *frames += stats.frames;
    let path = if stats.frames == 0 { "-" } else if stats.zero_copy { "gpu-only" } else { "readback" };
    eprintln!(
        "play: t={:>4.1}s {:?} pushed {} frames ({} skipped) at {}x{} path {path} hwdec {} pos {:.1}s",
        at.as_secs_f32(), status.phase, stats.frames, stats.skipped, stats.size[0], stats.size[1], status.hwdec, status.time,
    );
    (status.phase, stats.glances)
}

fn verdict(frames: u64, phase: &Phase) -> ExitCode {
    if let Phase::Failed(why) = phase {
        eprintln!("play: FAILED: mpv: {why}");
        ExitCode::FAILURE
    } else if frames == 0 {
        eprintln!("play: FAILED: no frame reached the surface");
        ExitCode::FAILURE
    } else {
        eprintln!("play: OK: {frames} frames reached the surface");
        ExitCode::SUCCESS
    }
}

fn start(args: &Args, surface: &NativeSurface, notify: mpv_surface::Notify) -> Result<Player, String> {
    #[cfg(windows)]
    mpv_surface::load_libmpv(args.libmpv.as_deref().map(std::path::Path::new))?;
    #[cfg(not(windows))]
    if args.libmpv.is_some() {
        return Err("--libmpv is for Windows; Linux links the system libmpv".into());
    }
    let options = Options { options: vec![("mute".into(), "yes".into())] };
    let player = Player::new(surface.clone(), &options, notify)?;
    player.set_size([1280, 720]);
    if args.pipe {
        let mut file = std::fs::File::open(&args.file).map_err(|e| format!("{}: {e}", args.file))?;
        let (reader, mut writer) = std::io::pipe().map_err(|e| format!("couldn't open a pipe: {e}"))?;
        // Closing the write end at the end of the file is the stream's end, as when a relay exits.
        std::thread::spawn(move || std::io::copy(&mut file, &mut writer));
        player.load_pipe(reader.into(), "")?;
    } else {
        player.load(&args.file)?;
    }
    Ok(player)
}

fn headless(args: &Args) -> ExitCode {
    let surface = NativeSurface::new();
    let player = match start(args, &surface, Arc::new(|| {})) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("play: FAILED: the player didn't start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    let secs = args.secs.unwrap_or(5.0);
    let (mut frames, mut phase, mut glances) = (0, Phase::Idle, Vec::new());
    while started.elapsed().as_secs_f64() < secs {
        std::thread::sleep(Duration::from_secs(1));
        let seen;
        (phase, seen) = report(started.elapsed(), &player, &mut frames);
        glances.extend(seen);
        if matches!(phase, Phase::Failed(_)) {
            break;
        }
    }
    if let Some(why) = surface.last_error() {
        eprintln!("play: the surface reports: {why}");
    }
    if frames > 0 && !matches!(phase, Phase::Failed(_)) {
        match Glance::check_moving(&glances) {
            Ok(n) => eprintln!("play: the picture read back changed {n} times"),
            Err(e) => {
                eprintln!("play: FAILED: the picture is wrong: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    verdict(frames, &phase)
}

struct Play {
    args: Result<Args, String>,
    surface: NativeSurface,
    player: Option<Player>,
    started: Option<Instant>,
    last: Option<Instant>,
    frames: u64,
    phase: Phase,
    done: bool,
}

fn init() -> Play {
    Play {
        args: args(),
        surface: NativeSurface::new(),
        player: None,
        started: None,
        last: None,
        frames: 0,
        phase: Phase::Idle,
        done: false,
    }
}

fn setup(s: &mut Play, waker: Waker) {
    s.surface.set_waker(waker.clone());
    let started = match &s.args {
        Ok(args) => start(args, &s.surface, waker),
        Err(e) => Err(e.clone()),
    };
    match started {
        Ok(p) => s.player = Some(p),
        Err(e) => {
            eprintln!("play: FAILED: the player didn't start: {e}");
            s.done = true;
        }
    }
}

fn poll(s: &mut Play, _: f64, tx: &mut Tx) -> bool {
    tx.wake_after(Duration::from_millis(1000));
    let now = Instant::now();
    let started = *s.started.get_or_insert(now);
    if s.done {
        tx.quit();
        return false;
    }
    if s.last.is_some_and(|t| now - t < Duration::from_millis(950)) {
        return false;
    }
    s.last = Some(now);
    if let Some(player) = s.player.as_ref() {
        s.phase = report(now - started, player, &mut s.frames).0;
    }
    let secs = s.args.as_ref().ok().and_then(|a| a.secs);
    if secs.is_some_and(|secs| (now - started).as_secs_f64() >= secs) {
        verdict(s.frames, &s.phase);
        s.player = None;
        s.done = true;
        tx.quit();
    }
    true
}

fn view(s: &Play, _: &mut Cx<Play>) -> El {
    col().w_full().h_full().fill(rune::Color::BLACK).child(el().key("video").w_full().h_full().native_surface(&s.surface, SurfaceFit::Fit))
}

fn main() -> ExitCode {
    let args = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("play: {e}");
            return ExitCode::FAILURE;
        }
    };
    if args.headless {
        return headless(&args);
    }
    rune::run(AppSpec { setup: Some(setup), poll: Some(poll), ..AppSpec::new("ghost-tv player check", (1280.0, 720.0), init, view) });
    ExitCode::SUCCESS
}
