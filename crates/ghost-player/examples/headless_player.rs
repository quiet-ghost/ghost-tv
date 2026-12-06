//! `cargo run -p ghost-player --example headless_player -- <clip> [--frames N] [--secs S]`: starts the player
//! with the options the app uses (`ghost_player::mpv_options`, after mpv-surface's defaults), with
//! no window, plays `<clip>` and fails unless N frames reach the surface within S seconds. The
//! packaged builds' checks run it against the libmpv they bundle, which mpv-surface's own
//! `headless` example (its defaults only) can't vouch for.

use mpv_surface::{Phase, Player};
use rune::NativeSurface;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn arg(args: &[String], name: &str) -> Option<u64> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(clip) = args.first().filter(|a| !a.starts_with("--")) else {
        eprintln!("usage: headless_player <clip> [--frames N] [--secs S]");
        return ExitCode::from(2);
    };
    match play(clip, arg(&args, "--frames").unwrap_or(30), Duration::from_secs(arg(&args, "--secs").unwrap_or(30))) {
        Ok(summary) => {
            println!("ghost-player headless: OK: {summary}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("ghost-player headless: FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}

fn play(clip: &str, want: u64, limit: Duration) -> Result<String, String> {
    let mut options = ghost_player::mpv_options();
    // No sound device on a runner.
    options.options.push(("ao".into(), "null".into()));
    let player = Player::new(NativeSurface::new(), &options, Arc::new(|| {})).map_err(|e| format!("the player didn't start: {e}"))?;
    println!("mpv-version: {}", player.property("mpv-version").unwrap_or_default());
    player.set_size([320, 180]);
    player.load(clip)?;
    let started = Instant::now();
    let mut frames = 0;
    while frames < want {
        if started.elapsed() > limit {
            return Err(format!("{frames} of {want} frames reached the surface in {}s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
        frames += player.take_stats().frames;
        match player.status().phase {
            Phase::Failed(e) => return Err(format!("playback failed: {e}")),
            Phase::Ended if frames < want => return Err(format!("the clip ended after {frames} frames, expected {want}")),
            _ => {}
        }
    }
    Ok(format!("{frames} frames in {:.1}s with ghost-tv's options", started.elapsed().as_secs_f32()))
}
