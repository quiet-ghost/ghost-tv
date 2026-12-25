//! Starting the render thread: how long the player waits for it, and its hold on the window's GPU
//! meanwhile.

use crate::{Ctl, Notify, lock};
use std::sync::Mutex;
use std::time::Duration;

/// How long a start without a `Native` may take before it's left behind (Windows never gives up).
/// Longer than `START_WAIT`: nothing else could draw instead, and software drivers compile slowly.
pub(crate) const OFFSCREEN_WAIT: Duration = Duration::from_secs(30);

/// Why a start that was left behind failed.
pub(crate) fn timed_out(limit: Duration) -> String {
    format!("mpv's renderer didn't start within {} s", limit.as_secs())
}

/// A render thread's hold on the window's GPU ([`rune::hold_gpu`]), let go once the thread is out of the
/// driver.
pub(crate) struct StartHold<'a, H> {
    pub(crate) held: Option<H>,
    pub(crate) ctl: &'a Mutex<Ctl>,
    pub(crate) notify: &'a Notify,
}

impl<H> StartHold<'_, H> {
    /// The start returned. An abandoned thread goes straight on to tear down in the driver, so it
    /// holds on until it ends.
    pub(crate) fn start_returned(&mut self) {
        if !lock(self.ctl).quit {
            self.release();
        }
    }

    fn release(&mut self) {
        let Some(held) = self.held.take() else { return };
        drop(held);
        // An abandoned thread wakes the window itself, its start's wake being long gone. Asked after
        // letting go, so abandoning in between isn't missed. Windows holds nothing back.
        if !cfg!(windows) && lock(self.ctl).quit {
            (self.notify)();
        }
    }
}

impl<H> Drop for StartHold<'_, H> {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_start_that_says_nothing_within_its_limit_is_left_behind() {
        use crate::{Handle, Player, Shared, lock};
        use std::sync::{Arc, mpsc};
        use std::time::Duration;
        // No mpv: a player with no threads never calls it.
        let shared = Arc::new(Shared {
            mpv: Handle(std::ptr::null_mut()),
            surface: rune::NativeSurface::new(),
            ctl: Default::default(),
            wake: Default::default(),
            status: Default::default(),
            stats: Default::default(),
            notify: Arc::new(|| {}),
            native: None,
            #[cfg(windows)]
            swap: Default::default(),
        });
        let player = Player { shared: shared.clone(), render: None, events: None };
        let (_still_starting, ready) = mpsc::channel();
        assert!(player.answered_in_time(ready, Duration::from_millis(1)).is_none());
        assert!(lock(&shared.ctl).quit, "a render thread that comes back stops before it draws");
    }

    #[test]
    fn a_start_that_returns_in_time_lets_go_of_the_gpu_at_once_and_wakes_nothing() {
        use super::{Ctl, Notify, StartHold, lock};
        use std::sync::{Arc, Mutex};
        let (gpu, wakes) = (Arc::new(()), Arc::new(Mutex::new(0)));
        let counted = wakes.clone();
        let notify: Notify = Arc::new(move || *lock(&counted) += 1);
        let ctl = Mutex::new(Ctl::default());
        let mut hold = StartHold { held: Some(gpu.clone()), ctl: &ctl, notify: &notify };
        hold.start_returned();
        assert_eq!(Arc::strong_count(&gpu), 1);
        // The player is dropped later: that's no abandonment.
        lock(&ctl).quit = true;
        drop(hold);
        assert_eq!(*lock(&wakes), 0);
    }

    #[cfg(not(windows))]
    #[test]
    fn an_abandoned_start_holds_the_gpu_until_its_thread_ends_then_wakes_the_window() {
        use super::{Ctl, Notify, StartHold, lock};
        use std::sync::{Arc, Mutex};
        let (gpu, wakes) = (Arc::new(()), Arc::new(Mutex::new(Vec::new())));
        let (held, seen) = (Arc::downgrade(&gpu), wakes.clone());
        let notify: Notify = Arc::new(move || lock(&seen).push(held.strong_count()));
        let ctl = Mutex::new(Ctl::default());
        let mut hold = StartHold { held: Some(gpu.clone()), ctl: &ctl, notify: &notify };
        lock(&ctl).quit = true;
        hold.start_returned();
        assert_eq!(Arc::strong_count(&gpu), 2, "still in the driver, tearing down");
        assert!(lock(&wakes).is_empty());
        drop(hold);
        assert_eq!(*lock(&wakes), [1], "woken once, the GPU already let go");
    }
}
