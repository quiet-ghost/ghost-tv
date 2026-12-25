//! Which renderer draws on Windows: Direct3D while native video is on and works, else OpenGL. One takes over from
//! the other in the same player, so playback goes on.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::d3d::{self, Ended};
use super::{Moment, Refusal, Unusable};
use crate::{Opened, Renderer, START_WAIT, Shared, lock};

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

/// Native was turned on: says so if Direct3D doesn't answer, as nobody waits for it once the player has started.
/// Its thread is stuck in the driver then, and nothing else may use mpv's renderer.
pub(crate) fn watch_start(shared: &Arc<Shared>) {
    let Some(native) = shared.native.clone().filter(super::Native::starting) else { return };
    let shared = shared.clone();
    let watch = move || {
        if native.0.wait_answered(START_WAIT) {
            return;
        }
        native.give_up(Refusal::new(Unusable::Stuck, format!("it didn't start within {} s of being turned on", START_WAIT.as_secs())));
        native.tell(Moment::Hung);
        (shared.notify)();
    };
    if let Err(e) = std::thread::Builder::new().name("mpv-native-start".into()).spawn(watch) {
        eprintln!("mpv-surface: nothing watches whether Direct3D starts: {e}");
    }
}

/// Before the render thread is joined: false when it's stuck in a start that will never end.
pub(crate) fn can_join(shared: &Shared) -> bool {
    shared.native.as_ref().is_none_or(|native| native.0.wait_answered(START_WAIT))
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
