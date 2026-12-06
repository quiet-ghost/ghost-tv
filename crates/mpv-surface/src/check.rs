//! The headless playback check that the examples, and through them CI and the packaged builds,
//! run: frames must reach the surface and, where they're read back, show a picture that isn't
//! black and changes.

use std::time::{Duration, Instant};

use crate::{Glance, Phase, Player};

/// Plays `file` on `player` (configured, sized, with no window) until `want` frames have reached
/// its surface, within `limit`. On the readback path the frames read back must not all be black
/// and must change ([`Glance::check_moving`]); the GPU-only path keeps its frames on the GPU, so
/// they aren't checked. Returns a summary line.
pub fn play_headless(player: &Player, file: &str, want: u64, limit: Duration) -> Result<String, String> {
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
