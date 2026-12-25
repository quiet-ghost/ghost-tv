//! [`Native`] on Windows: libmpv's Direct3D 11 renderer (`d3d`) draws into a composition layer that Rune shows
//! beneath its interface. Rune asks for the layer on the window's thread ([`AppLayer`]) while the video's place
//! holds still; the rest of the time the same renderer draws frames that Rune draws.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rune::NativeSurface;
use rune::native_surface::{AppLayer, LayerStatus};

use super::link::{Link, steer};
use super::{Moment, Native, Refusal, Unusable};
use crate::lock;

/// How long the window's frame waits for the picture when it takes the video back.
const TAKE_BACK: Duration = Duration::from_millis(50);

/// What mpv renders on the layer, in device pixels. Where it goes is Rune's business.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub pixels: [u32; 2],
}

impl Native {
    /// Never Err here: whether the graphics adapter will do is the render thread's to find out, as this runs
    /// on the window's thread at launch. `asked`: someone asked for native by name, which also allows a
    /// software adapter and Remote Desktop. `announce`: also print the line that says it is in use. `tell` is
    /// called from any of the threads involved.
    pub fn for_session(asked: bool, announce: bool, tell: fn(Moment)) -> Result<Self, Refusal> {
        let mut link = Link::telling(announce, tell);
        link.asked = asked;
        // No window to wait for: the layer is the renderer's to make.
        link.attach(());
        Ok(Self(Arc::new(link)))
    }

    /// The window needs nothing: the renderer hands Rune its layer. It counts as drawn here, as nothing
    /// later says so.
    pub fn install<S: 'static>(&self, app: rune::App<S>) -> rune::App<S> {
        self.tell(Moment::Drew);
        app
    }

    /// Rune punches the video's surface itself.
    pub fn slot(&self, _picture: bool) -> Option<rune::El> {
        None
    }

    /// The layer shows the video now, so a frame of it redraws nothing in the window.
    pub fn presenting(&self) -> bool {
        self.0.presenting.load(Ordering::Acquire)
    }

    /// There is no window to wait for.
    pub(crate) fn wait_opened(&self) {
        self.0.wait_opened(Duration::ZERO);
    }

    pub(super) fn asked(&self) -> bool {
        self.0.asked
    }
}

impl AppLayer for Native {
    fn ask(&self, size: Option<(u32, u32)>) -> LayerStatus {
        let pixels = size.map(|(w, h)| [w, h]);
        // Before the render thread hears of it, so a driver that ends the app there is counted.
        if pixels.is_some() {
            self.tell(Moment::FirstShow);
        }
        let place = pixels.map(|pixels| Place { pixels });
        if let Some(shared) = self.0.ask_changed(place) {
            steer(&shared, place, false);
        }
        let (surface, gone) = lock(&self.0.layers).take();
        // Closed here and nowhere else: Rune uses a handle right after asking for it, on this thread.
        drop(gone);
        let (showing, running, refused) = self.0.answer(pixels);
        LayerStatus { surface, showing, running, refused }
    }

    fn showing(&self, (w, h): (u32, u32)) -> bool {
        self.0.shows([w, h])
    }

    fn take_back(&self, _surface: &NativeSurface) {
        // The render thread pushes it: only that thread may use mpv's renderer.
        self.0.wait_taken_back(TAKE_BACK);
    }

    fn refused(&self, why: &str) {
        self.give_up(Refusal::new(Unusable::Window, why));
        // The render thread draws for the window from now on, without waiting to be asked.
        if let Some(shared) = self.0.ask_changed(None) {
            steer(&shared, None, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn native() -> Native {
        Native::for_session(false, false, |_| {}).unwrap()
    }

    #[test]
    fn without_a_renderer_nothing_runs_until_refused() {
        let native = native();
        let status = native.ask(Some((160, 90)));
        assert_eq!((status.surface, status.showing, status.running, status.refused), (None, false, false, false));
        native.refused("the window can't show it");
        let status = native.ask(Some((160, 90)));
        assert_eq!((status.showing, status.running, status.refused), (false, false, true));
        assert!(!native.presenting());
    }

    #[test]
    fn turned_off_the_window_is_refused_and_turned_on_it_is_asked_again() {
        let native = native();
        native.turn(false);
        assert!(native.ask(Some((160, 90))).refused);
        native.turn(true);
        assert!(!native.ask(Some((160, 90))).refused);
        native.give_up("mpv's Direct3D renderer failed to start");
        assert_eq!(native.unusable(), Some(Unusable::Failed));
        native.turn(true);
        assert_eq!(native.unusable(), None, "a fresh try");
        native.refused("the window can't show it");
        native.turn(true);
        assert_eq!(native.unusable(), Some(Unusable::Window), "the same window still can't");
    }

    #[test]
    fn taking_back_returns_at_once_without_a_renderer() {
        let native = native();
        native.ask(Some((160, 90)));
        native.ask(None);
        let started = Instant::now();
        native.take_back(&NativeSurface::new());
        assert!(started.elapsed() < TAKE_BACK);
    }

    #[test]
    fn an_unchanged_ask_keeps_what_was_shown() {
        let native = native();
        native.ask(Some((160, 90)));
        native.presented(Place { pixels: [160, 90] });
        assert!(native.ask(Some((160, 90))).showing);
        assert!(native.showing((160, 90)) && native.presenting());
        assert!(!native.ask(Some((320, 180))).showing);
        assert!(!native.presenting());
    }
}
