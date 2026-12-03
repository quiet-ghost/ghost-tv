//! `cargo run -p mpv-surface --example headless -- <file> [--frames N] [--hwdec MODE] [--secs S] [--size WxH]`:
//! plays a file through ghost-tv's real render path (surfaceless EGL, libmpv's OpenGL render API,
//! frames pushed to a Rune `NativeSurface`) with no window, and fails unless N frames arrive within
//! S seconds. Frames read back must show a picture that changes and doesn't go black after the
//! first one, so `<file>` must be a clip that moves. CI runs it against the LGPL runtime build
//! (`.github/workflows/runtime.yml`) on Mesa's software renderer; set `MPV_SURFACE_READBACK=1`
//! there, since the GPU-only path needs Vulkan.

use mpv_surface::{Glance, Options, Phase, Player};
use rune::NativeSurface;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(file) = args.first().filter(|a| !a.starts_with("--")).cloned() else {
        eprintln!("usage: headless <file> [--frames N] [--hwdec MODE] [--secs S] [--size WxH]");
        return ExitCode::from(2);
    };
    let want: u64 = arg(&args, "--frames").and_then(|s| s.parse().ok()).unwrap_or(30);
    let secs: u64 = arg(&args, "--secs").and_then(|s| s.parse().ok()).unwrap_or(30);
    let hwdec = arg(&args, "--hwdec").unwrap_or_else(|| "auto-safe".into());
    let size = arg(&args, "--size").and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]))).unwrap_or([320, 180]);
    match run(&file, want, Duration::from_secs(secs), &hwdec, size) {
        Ok(summary) => {
            println!("headless: OK: {summary}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("headless: FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(file: &str, want: u64, limit: Duration, hwdec: &str, size: [u32; 2]) -> Result<String, String> {
    let options = Options { options: vec![("hwdec".into(), hwdec.into()), ("ao".into(), "null".into())] };
    let player = Player::new(NativeSurface::new(), &options, Arc::new(|| {}))?;
    for name in ["mpv-version", "ffmpeg-version"] {
        println!("{name}: {}", player.property(name).unwrap_or_default());
    }
    player.set_size(size);
    player.load(file)?;
    let started = Instant::now();
    let (mut frames, mut zero_copy, mut glances) = (0, false, Vec::new());
    while frames < want {
        if started.elapsed() > limit {
            return Err(format!("{frames} of {want} frames reached the surface in {}s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
        let stats = player.take_stats();
        frames += stats.frames;
        zero_copy |= stats.zero_copy;
        glances.extend(stats.glances);
        match player.status().phase {
            Phase::Failed(e) => return Err(format!("playback failed: {e}")),
            Phase::Ended if frames < want => {
                return Err(format!("the file ended after {frames} frames, expected {want}"));
            }
            _ => {}
        }
    }
    let status = player.status();
    let pictures = if zero_copy {
        "pictures not checked on the GPU-only path".to_owned()
    } else {
        format!("the picture changed {} times", Glance::check_moving(&glances).map_err(|e| format!("the picture is wrong: {e}"))?)
    };
    Ok(format!(
        "{frames} frames in {:.1}s, video {:?}, hwdec '{}', {}, {pictures}",
        started.elapsed().as_secs_f32(),
        status.video_size,
        status.hwdec,
        if zero_copy { "GPU-only path" } else { "readback path" }
    ))
}
