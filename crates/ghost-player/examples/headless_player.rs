//! `cargo run -p ghost-player --example headless_player -- <clip> [--frames N] [--secs S]`: starts the player
//! with the options the app uses (`ghost_player::mpv_options`, after mpv-surface's defaults), with
//! no window, plays `<clip>` and fails unless N frames reach the surface within S seconds, showing
//! a picture that isn't black and changes (`mpv_surface::play_headless`). The
//! packaged builds' checks run it against the libmpv they bundle, which mpv-surface's own
//! `headless` example (its defaults only) can't vouch for.

use mpv_surface::Player;
use rune::NativeSurface;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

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
    // Which DLL Windows loaded (beside the exe, or MPV_SURFACE_LIBMPV), as the process reports it.
    #[cfg(windows)]
    println!("libmpv loaded from: {}", mpv_surface::libmpv_loaded_from().map(|p| p.display().to_string()).unwrap_or_default());
    player.set_size([320, 180]);
    mpv_surface::play_headless(&player, clip, want, limit).map(|summary| format!("{summary}, with ghost-tv's options"))
}
