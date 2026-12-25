//! Which renderer draws on Windows: Direct3D while native video is on and works, else OpenGL. One takes over from
//! the other in the same player, so playback goes on.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::d3d::{self, Ended};
use crate::{Opened, Renderer, Shared, lock};

/// How often OpenGL is tried once Direct3D has stopped, and how far apart: a driver may be restarting.
const RESTARTS: u32 = 5;
const RESTART_WAIT: Duration = Duration::from_millis(500);

/// Draws until the player quits. `ready` hears whether the first renderer started; the ones after it start while
/// playing, long after the player did.
pub(crate) fn take_turns(shared: &Arc<Shared>, ready: mpsc::Sender<Result<(), String>>) {
    let mut ready = Some(ready);
    loop {
        let ended = d3d::run(shared, ready.as_ref());
        let started = match ended {
            Ended::Quit => return,
            Ended::Unused if ready.is_some() => crate::start_renderer(shared),
            Ended::Unused | Ended::TurnedOff | Ended::Lost => {
                if matches!(ended, Ended::Lost) {
                    eprintln!("mpv-surface: mpv's Direct3D renderer stopped; OpenGL draws the video from now on and playback goes on");
                }
                ready = None;
                let Some(started) = restart_opengl(shared) else { return };
                started
            }
        };
        if !crate::draw_with_opengl(shared, started, ready.take()) {
            return;
        }
    }
}

/// OpenGL's renderer, taking over from Direct3D's. None: the player quits.
fn restart_opengl(shared: &Shared) -> Option<Result<(Opened, Renderer), String>> {
    let mut started = crate::start_renderer(shared);
    for _ in 1..RESTARTS {
        if started.is_ok() {
            break;
        }
        let waited = shared.wake.wait_timeout_while(lock(&shared.ctl), RESTART_WAIT, |ctl| !ctl.quit);
        if waited.unwrap_or_else(|e| e.into_inner()).0.quit {
            return None;
        }
        started = crate::start_renderer(shared);
    }
    Some(started)
}