//! What the window's thread and the render thread know of each other ([`Link`]): where frames are wanted, what
//! is shown and how many reached Rune. Its lock is never held together with the player's `ctl`.

use super::{Moment, Native, Place, Refusal, Unusable};
use crate::{Shared, lock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

/// What the window shows the video on, which the render thread takes: on Windows the layer is its own to make.
#[cfg(not(windows))]
pub(super) type Surface = super::wayland::VideoSurface;
#[cfg(windows)]
pub(super) type Surface = ();

/// What the UI and render threads know of each other. `S` is the window's video surface, `P` the player.
pub(super) struct Link<S = Surface, P = Shared> {
    state: Mutex<State<S, P>>,
    changed: Condvar,
    pub(super) presenting: AtomicBool,
    /// Say when the backend is in use.
    announce: bool,
    /// The app's ear.
    app: fn(Moment),
    /// The last of `FirstShow` and `Shown` told. Held while telling, so that one thread's `Shown` can't
    /// overtake another's `FirstShow`.
    told: Mutex<Option<Moment>>,
    /// Native was asked for by name, which allows it where it's slow.
    #[cfg(windows)]
    pub(super) asked: bool,
    #[cfg(windows)]
    pub(super) layers: Mutex<Layers<rune::native_surface::LayerSurface, std::os::windows::io::OwnedHandle>>,
}

#[cfg_attr(windows, allow(dead_code))]
pub(super) struct State<S, P> {
    /// Off, nothing is shown on the surface or asked of it, whatever its state.
    on: bool,
    window: Window<S>,
    /// How often native was turned on while playing, on Windows, and how many of those the renderer has answered.
    turned_on: u64,
    answered: u64,
    /// A render thread has the surface, so the display connection must outlive it.
    held: bool,
    /// The last ask, for a player that connects after it.
    ask: Option<Place>,
    shown: Option<Place>,
    drawn: u64,
    /// Rune's surface holds the newest picture, not only the layer.
    #[cfg(any(windows, test))]
    surface_newest: bool,
    pub(super) player: Weak<P>,
}

#[cfg_attr(windows, allow(dead_code))]
enum Window<S> {
    Waiting,
    /// Open, its surface not yet taken.
    Attached(S),
    Taken,
    Unusable(Refusal),
    Closed,
}

impl<S, P> State<S, P> {
    /// On, and with a surface to show the video on.
    fn usable(&self) -> bool {
        self.on && matches!(self.window, Window::Attached(_) | Window::Taken)
    }
}

impl<S, P> Link<S, P> {
    pub(super) fn new() -> Self {
        let state = State {
            on: true,
            window: Window::Waiting,
            turned_on: 0,
            answered: 0,
            held: false,
            ask: None,
            shown: None,
            drawn: 0,
            #[cfg(any(windows, test))]
            surface_newest: false,
            player: Weak::new(),
        };
        Self {
            state: Mutex::new(state),
            changed: Condvar::new(),
            presenting: AtomicBool::new(false),
            announce: false,
            app: |_| {},
            told: Mutex::new(None),
            #[cfg(windows)]
            asked: false,
            #[cfg(windows)]
            layers: Mutex::new(Layers::new()),
        }
    }

    /// [`Link::new`] telling `app` what happens.
    pub(super) fn telling(announce: bool, app: fn(Moment)) -> Self {
        Self { announce, app, ..Self::new() }
    }

    /// Passes `moment` on. `FirstShow` and `Shown` go once each: the first only while the surface is
    /// usable, the second only after it. Whether it was passed on.
    pub(super) fn tell(&self, moment: Moment) -> bool {
        let mut told = lock(&self.told);
        match moment {
            Moment::FirstShow if told.is_none() && self.usable() => *told = Some(moment),
            Moment::Shown if *told == Some(Moment::FirstShow) => *told = Some(moment),
            Moment::FirstShow | Moment::Shown => return false,
            Moment::Started => {
                let mut state = self.state();
                state.answered = state.turned_on;
                self.changed.notify_all();
            }
            Moment::Hung | Moment::Software | Moment::Drew => {}
        }
        (self.app)(moment);
        true
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State<S, P>> {
        lock(&self.state)
    }

    pub(super) fn usable(&self) -> bool {
        self.state().usable()
    }

    /// Why the surface can't be used, once that is known.
    pub(super) fn unusable(&self) -> Option<Unusable> {
        match &self.state().window {
            Window::Unusable(refusal) => Some(refusal.reason),
            Window::Waiting | Window::Attached(_) | Window::Taken | Window::Closed => None,
        }
    }

    /// Turned on, and the renderer hasn't said yet whether it started.
    pub(super) fn starting(&self) -> bool {
        let state = self.state();
        state.answered != state.turned_on && !matches!(state.window, Window::Unusable(_))
    }

    pub(super) fn turn(&self, on: bool) {
        let mut state = self.state();
        state.on = on;
        if !on {
            state.shown = None;
            self.presenting.store(false, Ordering::Release);
        }
    }

    pub(super) fn attach(&self, surface: S) {
        let mut state = self.state();
        if matches!(state.window, Window::Waiting) {
            state.window = Window::Attached(surface);
            self.changed.notify_all();
        }
    }

    /// True the first time, unless the display has closed: the fallback is worth saying once.
    pub(super) fn fail(&self, refusal: impl Into<Refusal>) -> bool {
        let mut state = self.state();
        state.shown = None;
        self.presenting.store(false, Ordering::Release);
        if matches!(state.window, Window::Unusable(_) | Window::Closed) {
            return false;
        }
        state.window = Window::Unusable(refusal.into());
        self.changed.notify_all();
        true
    }

    /// Records an ask and returns the player to steer, so that its lock is taken after this one is released.
    pub(super) fn ask(&self, ask: Option<Place>) -> Option<Arc<P>> {
        let mut state = self.state();
        state.ask = ask;
        state.shown = None;
        state.player.upgrade()
    }

    /// The last ask, and whether the display has closed.
    pub(super) fn wanted(&self) -> (Option<Place>, bool) {
        let state = self.state();
        (state.ask, matches!(state.window, Window::Closed))
    }

    pub(super) fn presented(&self, place: Place) {
        let mut state = self.state();
        state.shown = Some(place);
        #[cfg(any(windows, test))]
        {
            state.surface_newest = false;
        }
    }

    pub(super) fn drew(&self) {
        let mut state = self.state();
        state.drawn += 1;
        state.shown = None;
        #[cfg(any(windows, test))]
        {
            state.surface_newest = true;
        }
        self.changed.notify_all();
    }

    pub(super) fn release(&self) {
        let mut state = self.state();
        state.held = false;
        state.shown = None;
        state.player = Weak::new();
        self.presenting.store(false, Ordering::Release);
        self.changed.notify_all();
    }
}

/// Handing the window's surface to the render thread and getting it back, and watching it from the UI's side.
/// On Windows there is nothing to hand over.
#[cfg_attr(windows, allow(dead_code))]
impl<S, P> Link<S, P> {
    pub(super) fn waiting(&self) -> bool {
        matches!(self.state().window, Window::Waiting)
    }

    /// Returns once the window has opened, turned out unusable or closed, or after `limit`.
    pub(super) fn wait_opened(&self, limit: Duration) {
        drop(self.changed.wait_timeout_while(self.state(), limit, |s| matches!(s.window, Window::Waiting)));
    }

    pub(super) fn take(&self, timeout: Duration) -> Result<S, String> {
        let waited = self.changed.wait_timeout_while(self.state(), timeout, |s| matches!(s.window, Window::Waiting));
        let mut state = waited.unwrap_or_else(|e| e.into_inner()).0;
        match std::mem::replace(&mut state.window, Window::Taken) {
            Window::Attached(surface) => {
                state.held = true;
                Ok(surface)
            }
            other => {
                let why = match &other {
                    Window::Unusable(refusal) => refusal.why.clone(),
                    Window::Closed => "the window closed".into(),
                    Window::Waiting => format!("the window didn't open within {} s", timeout.as_secs()),
                    Window::Taken | Window::Attached(_) => "the window's video surface is already in use".into(),
                };
                state.window = other;
                Err(why)
            }
        }
    }

    /// True once more than `after` frames have been handed to Rune, waiting up to `limit`. False at
    /// once without a player, as nothing would draw one.
    pub(super) fn wait_drawn(&self, after: u64, limit: Duration) -> bool {
        let state = self.state();
        if state.player.strong_count() == 0 {
            return false;
        }
        let waited = self.changed.wait_timeout_while(state, limit, |s| s.drawn <= after && s.player.strong_count() > 0);
        waited.unwrap_or_else(|e| e.into_inner()).0.drawn > after
    }

    pub(super) fn seen(&self) -> (bool, Option<Place>, u64) {
        let state = self.state();
        (state.usable(), state.shown, state.drawn)
    }

    pub(super) fn close(&self) -> Option<Arc<P>> {
        let mut state = self.state();
        state.window = Window::Closed;
        state.shown = None;
        self.presenting.store(false, Ordering::Release);
        self.changed.notify_all();
        state.player.upgrade()
    }

    /// False when the render thread still has the surface after `timeout`.
    pub(super) fn wait_released(&self, timeout: Duration) -> bool {
        let waited = self.changed.wait_timeout_while(self.state(), timeout, |s| s.held);
        !waited.unwrap_or_else(|e| e.into_inner()).0.held
    }
}

/// The window's side of a layer, which asks on every frame and is answered at once.
#[cfg(any(windows, test))]
impl<S, P> Link<S, P> {
    /// Before being turned on again: a failure that may not come back is forgotten, and the app hears of the next
    /// show as of the first.
    pub(super) fn try_again(&self, surface: S) {
        *lock(&self.told) = None;
        let mut state = self.state();
        match &state.window {
            Window::Unusable(refusal) if refusal.reason.lasts() => return,
            Window::Unusable(_) => state.window = Window::Attached(surface),
            Window::Waiting | Window::Attached(_) | Window::Taken | Window::Closed => {}
        }
        state.turned_on += 1;
    }

    /// Waits up to `limit` for the renderer to answer every time native was turned on. False: it hasn't, or it's
    /// already known that it won't.
    pub(super) fn wait_answered(&self, limit: Duration) -> bool {
        let stuck = |s: &State<S, P>| matches!(&s.window, Window::Unusable(refusal) if refusal.reason == Unusable::Stuck);
        let waited = self.changed.wait_timeout_while(self.state(), limit, |s| s.answered != s.turned_on && !stuck(s));
        let state = waited.unwrap_or_else(|e| e.into_inner()).0;
        state.answered == state.turned_on
    }

    /// [`Link::ask`] for an ask that differs from the last: an ask repeated every frame must not forget what
    /// was shown. None also when it doesn't differ.
    pub(super) fn ask_changed(&self, ask: Option<Place>) -> Option<Arc<P>> {
        if self.state().ask == ask {
            return None;
        }
        self.ask(ask)
    }

    /// Whether the surface is usable and shows frames of `pixels`.
    pub(super) fn shows(&self, pixels: [u32; 2]) -> bool {
        let state = self.state();
        state.usable() && state.shown.is_some_and(|place| place.pixels == pixels)
    }

    /// What an ask for `pixels` is told: shown, a renderer connected, native refused. Sets `presenting` to the
    /// first, under the lock a failure takes.
    pub(super) fn answer(&self, pixels: Option<[u32; 2]>) -> (bool, bool, bool) {
        let state = self.state();
        let usable = state.usable();
        let showing = usable && pixels.is_some() && state.shown.map(|place| place.pixels) == pixels;
        self.presenting.store(showing, Ordering::Release);
        (showing, state.player.strong_count() > 0, !usable)
    }

    /// Whether Rune's surface holds the newest picture.
    pub(super) fn holds_newest(&self) -> bool {
        self.state().surface_newest
    }

    /// Once the window has asked for no layer: waits up to `limit` until its surface holds the newest picture.
    /// False at once without a player, as nothing would push one.
    pub(super) fn wait_taken_back(&self, limit: Duration) -> bool {
        let state = self.state();
        if state.surface_newest {
            return true;
        }
        if state.ask.is_some() || state.player.strong_count() == 0 {
            return false;
        }
        let waited = self.changed.wait_timeout_while(state, limit, |s| !s.surface_newest && s.player.strong_count() > 0);
        waited.unwrap_or_else(|e| e.into_inner()).0.surface_newest
    }
}

/// The layer the window may be told of, and the handles of those that are gone. Only the window's thread
/// closes them: it uses a handle right after asking for it.
#[cfg(any(windows, test))]
pub(super) struct Layers<I, H> {
    current: Option<I>,
    gone: Vec<H>,
}

#[cfg(any(windows, test))]
impl<I: Copy, H> Layers<I, H> {
    pub(super) const fn new() -> Self {
        Self { current: None, gone: Vec::new() }
    }

    pub(super) fn set(&mut self, layer: I) {
        self.current = Some(layer);
    }

    /// The current layer is gone; `handle` waits to be closed.
    pub(super) fn park(&mut self, handle: H) {
        self.current = None;
        self.gone.push(handle);
    }

    /// The current layer, and the gone ones' handles for the caller to close once it holds no lock.
    pub(super) fn take(&mut self) -> (Option<I>, Vec<H>) {
        (self.current, std::mem::take(&mut self.gone))
    }
}

/// Tells the render thread where its frames go, and to stop when the display is closing.
pub(super) fn steer(shared: &Shared, native: Option<Place>, quit: bool) {
    let mut ctl = lock(&shared.ctl);
    ctl.native = native;
    // An ask taken back and made again before the render thread looked would otherwise go unnoticed.
    #[cfg(windows)]
    {
        ctl.asked = true;
    }
    ctl.quit |= quit;
    shared.wake.notify_all();
}

impl Native {
    /// Whether the app was told: `FirstShow` and `Shown` go once.
    pub(crate) fn tell(&self, moment: Moment) -> bool {
        self.0.tell(moment)
    }

    pub(crate) fn announces(&self) -> bool {
        self.0.announce
    }

    /// The player asks steer from now on, starting with the last one.
    pub(crate) fn connect(&self, shared: &Arc<Shared>) {
        self.0.state().player = Arc::downgrade(shared);
        loop {
            let wanted = self.0.wanted();
            steer(shared, wanted.0, wanted.1);
            // An ask made meanwhile may have reached the player before this older one.
            if self.0.wanted() == wanted {
                break;
            }
        }
    }

    pub(crate) fn presented(&self, place: Place) {
        self.0.presented(place);
    }

    pub(crate) fn drew(&self) {
        self.0.drew();
    }

    #[cfg(windows)]
    pub(crate) fn holds_newest(&self) -> bool {
        self.0.holds_newest()
    }

    /// Turns native on or off without restarting playback. It starts on. Once a player has it, turn it through
    /// [`crate::Player::turn_native`]. On Windows turning it on also tries again after a failure.
    pub fn turn(&self, on: bool) {
        #[cfg(windows)]
        if on {
            self.0.try_again(());
        }
        // Turning it off is orderly, so a first show that was under way did no harm.
        if !on {
            self.tell(Moment::Shown);
        }
        self.0.turn(on);
    }

    /// Windows: it was turned on while playing, and whether it works isn't known yet.
    pub fn starting(&self) -> bool {
        self.0.starting()
    }

    pub fn is_on(&self) -> bool {
        self.0.state().on
    }

    /// Why it can't be used in this run, once that is known. It says nothing of whether it's on.
    pub fn unusable(&self) -> Option<Unusable> {
        self.0.unusable()
    }

    /// Unusable from now on; the first call says why playback stays offscreen.
    pub(crate) fn give_up(&self, refusal: impl Into<Refusal>) {
        let refusal = refusal.into();
        let why = refusal.why.clone();
        if self.0.fail(refusal) {
            eprintln!("mpv-surface: video backend in use: offscreen (native isn't available: {why}); playback is unchanged");
        }
        // Giving up is orderly, so the start did no harm.
        self.tell(Moment::Shown);
    }

    pub(crate) fn renderer_gone(&self) {
        self.0.release();
    }
}

#[cfg(test)]
mod tests {
    use super::{Layers, Link, Moment, Place, Refusal, Unusable};
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    const LONG: Duration = Duration::from_secs(30);

    #[cfg(not(windows))]
    fn place(width: u32) -> Place {
        Place { points: [0, 0, width as i32, 90], pixels: [width, 90] }
    }

    #[cfg(windows)]
    fn place(width: u32) -> Place {
        Place { pixels: [width, 90] }
    }

    fn waiter(link: &Arc<Link<u8>>) -> std::thread::JoinHandle<Result<u8, String>> {
        let link = link.clone();
        std::thread::spawn(move || link.take(LONG))
    }

    #[test]
    fn waiting_ends_when_the_window_becomes_unusable() {
        let link = Arc::new(Link::<u8>::new());
        let waiting = waiter(&link);
        assert!(link.fail("there is no Wayland window"));
        assert_eq!(waiting.join().ok(), Some(Err("there is no Wayland window".to_owned())));
        assert!(!link.fail("something later"), "said once");
        assert_eq!(link.take(LONG), Err("there is no Wayland window".to_owned()), "the first reason stays");
        link.attach(1);
        assert!(!link.usable(), "a window that opens afterwards changes nothing");
    }

    #[test]
    fn waiting_ends_when_the_display_closes() {
        let link = Arc::new(Link::<u8>::new());
        let waiting = waiter(&link);
        assert!(link.close().is_none(), "no player connected");
        assert!(waiting.join().is_ok_and(|taken| taken.is_err()));
        assert!(!link.fail("too late"), "nothing to fall back from once closed");
        assert!(link.wanted().1);
        assert!(link.wait_released(Duration::ZERO), "nothing was handed over");
    }

    #[test]
    fn a_surface_is_handed_over_once_and_held_until_released() {
        let link = Link::<u8>::new();
        assert!(link.take(Duration::ZERO).is_err(), "not open yet");
        assert!(link.waiting(), "giving up on the wait is the caller's to say");
        link.attach(7);
        assert!(link.usable());
        assert_eq!(link.take(LONG), Ok(7));
        assert!(link.take(LONG).is_err());
        assert!(link.usable(), "a second taker leaves the first its surface");
        link.close();
        assert!(!link.wait_released(Duration::ZERO));
        link.release();
        assert!(link.wait_released(Duration::ZERO));
    }

    #[test]
    fn an_ask_forgets_what_was_shown_and_drawn_frames_are_counted() {
        let link = Link::<u8>::new();
        link.attach(1);
        assert_eq!(link.seen(), (true, None, 0));
        assert!(link.ask(Some(place(160))).is_none(), "no player to steer yet");
        assert_eq!(link.wanted(), (Some(place(160)), false), "kept for the player that connects");
        link.presented(place(160));
        assert_eq!(link.seen(), (true, Some(place(160)), 0));
        link.ask(Some(place(320)));
        assert_eq!(link.seen(), (true, None, 0), "the old size no longer counts");
        link.presented(place(320));
        link.ask(None);
        assert_eq!(link.seen(), (true, None, 0));
        link.presented(place(320));
        link.drew();
        link.drew();
        assert_eq!(link.seen(), (true, None, 2));
    }

    #[test]
    fn a_drawn_frame_from_another_thread_ends_the_wait() {
        let link = Arc::new(Link::<u8, u8>::new());
        assert!(!link.wait_drawn(0, LONG), "no player to draw one");
        let player = Arc::new(0);
        link.state().player = Arc::downgrade(&player);
        assert!(!link.wait_drawn(0, Duration::from_millis(1)), "timed out");
        let drawing = link.clone();
        let drawn = std::thread::spawn(move || drawing.drew());
        assert!(link.wait_drawn(0, LONG));
        assert!(drawn.join().is_ok());
    }

    #[test]
    fn a_repeated_ask_keeps_what_was_shown() {
        let link = Link::<u8, u8>::new();
        link.attach(1);
        let player = Arc::new(0);
        link.state().player = Arc::downgrade(&player);
        assert!(link.ask_changed(Some(place(160))).is_some(), "a new ask steers the player");
        link.presented(place(160));
        assert!(link.ask_changed(Some(place(160))).is_none());
        assert!(link.shows([160, 90]));
        assert!(!link.shows([320, 90]), "another size isn't showing");
        assert_eq!(link.answer(Some([160, 90])), (true, true, false));
        assert!(link.presenting.load(Ordering::Acquire));
        assert!(link.ask_changed(Some(place(320))).is_some());
        assert_eq!(link.answer(Some([320, 90])), (false, true, false));
        assert!(!link.presenting.load(Ordering::Acquire));
        link.presented(place(320));
        assert_eq!(link.answer(None), (false, true, false), "asking for no layer shows none");
    }

    #[test]
    fn taking_back_waits_until_the_surface_holds_the_newest_picture() {
        let link = Arc::new(Link::<u8, u8>::new());
        link.attach(1);
        link.ask_changed(Some(place(160)));
        link.ask_changed(None);
        assert!(!link.wait_taken_back(LONG), "no player to push one");
        let player = Arc::new(0);
        link.state().player = Arc::downgrade(&player);
        link.ask_changed(Some(place(160)));
        link.presented(place(160));
        assert!(!link.holds_newest());
        assert!(!link.wait_taken_back(LONG), "the layer is still wanted");
        link.ask_changed(None);
        assert!(!link.wait_taken_back(Duration::from_millis(1)), "only the layer has it");
        let drawing = link.clone();
        let drawn = std::thread::spawn(move || drawing.drew());
        assert!(link.wait_taken_back(LONG));
        assert!(drawn.join().is_ok());
    }

    #[test]
    fn a_picture_pushed_before_the_ask_changed_is_not_waited_for() {
        let link = Link::<u8, u8>::new();
        link.attach(1);
        let player = Arc::new(0);
        link.state().player = Arc::downgrade(&player);
        link.ask_changed(Some(place(160)));
        link.presented(place(160));
        link.drew();
        link.ask_changed(None);
        assert!(link.holds_newest());
        assert!(link.wait_taken_back(LONG));
    }

    #[test]
    fn a_refused_layer_says_so_and_shows_nothing() {
        let link = Link::<u8, u8>::new();
        link.attach(1);
        link.ask_changed(Some(place(160)));
        link.presented(place(160));
        assert_eq!(link.answer(Some([160, 90])), (true, false, false), "no renderer connected");
        assert!(link.fail("the window can't show it"));
        assert!(!link.shows([160, 90]));
        link.presented(place(160));
        assert_eq!(link.answer(Some([160, 90])), (false, false, true));
        assert!(!link.presenting.load(Ordering::Acquire));
    }

    #[test]
    fn a_gone_layers_handle_is_closed_by_whoever_takes_it() {
        let handle = Arc::new(());
        let mut layers = Layers::<u64, Arc<()>>::new();
        layers.set(1);
        let (current, gone) = layers.take();
        assert_eq!((current, gone.len()), (Some(1), 0));
        layers.park(handle.clone());
        assert_eq!(Arc::strong_count(&handle), 2, "kept open until someone takes it");
        let (current, gone) = layers.take();
        assert_eq!((current, gone.len()), (None, 1));
        drop(gone);
        assert_eq!(Arc::strong_count(&handle), 1);
        layers.set(2);
        assert_eq!(layers.take().0, Some(2));
    }

    thread_local! {
        static TOLD: RefCell<Vec<Moment>> = const { RefCell::new(Vec::new()) };
    }

    #[test]
    fn a_first_show_and_its_end_are_told_once_in_that_order() {
        let record: fn(Moment) = |moment| TOLD.with_borrow_mut(|told| told.push(moment));
        let link = Link::<u8> { app: record, ..Link::new() };
        link.tell(Moment::FirstShow);
        link.tell(Moment::Shown);
        assert!(TOLD.take().is_empty(), "no surface to show on yet, so nothing to end");
        link.attach(1);
        for _ in 0..2 {
            link.tell(Moment::FirstShow);
        }
        link.fail("a frame couldn't be shown");
        for _ in 0..2 {
            link.tell(Moment::Shown);
        }
        link.tell(Moment::FirstShow);
        link.tell(Moment::Hung);
        assert_eq!(TOLD.take(), [Moment::FirstShow, Moment::Shown, Moment::Hung]);
    }

    #[test]
    fn turned_off_it_shows_nothing_and_turned_on_it_is_as_before() {
        let link = Link::<u8, u8>::new();
        link.attach(1);
        link.ask(Some(place(160)));
        link.presented(place(160));
        link.presenting.store(true, Ordering::Release);
        link.turn(false);
        assert!(!link.usable() && !link.presenting.load(Ordering::Acquire));
        assert_eq!(link.seen(), (false, None, 0));
        assert_eq!(link.answer(Some([160, 90])), (false, false, true), "the window takes the video back");
        assert!(!link.tell(Moment::FirstShow), "nothing is about to show");
        assert_eq!(link.unusable(), None, "off isn't a failure");
        link.turn(true);
        assert!(link.usable());
        link.presented(place(160));
        assert_eq!(link.seen(), (true, Some(place(160)), 0));
    }

    #[test]
    fn a_failure_keeps_its_reason_while_off() {
        let link = Link::<u8>::new();
        link.attach(1);
        link.turn(false);
        assert!(link.fail(Refusal::new(Unusable::GraphicsCard, "Vulkan runs in software here")));
        link.turn(true);
        assert!(!link.usable());
        assert_eq!(link.unusable(), Some(Unusable::GraphicsCard));
        assert_eq!(link.take(LONG), Err("Vulkan runs in software here".to_owned()));
    }

    #[test]
    fn trying_again_forgets_a_failure_but_not_a_window_that_can_t() {
        let link = Link::<u8>::new();
        link.attach(1);
        assert!(link.tell(Moment::FirstShow));
        assert!(link.fail("a frame couldn't be shown"));
        assert_eq!(link.unusable(), Some(Unusable::Failed));
        link.try_again(2);
        assert!(link.usable());
        assert!(link.tell(Moment::FirstShow), "the next show counts as a first one");
        for lasting in [Unusable::Window, Unusable::Hung, Unusable::Stuck] {
            let link = Link::<u8>::new();
            link.attach(1);
            link.fail(Refusal::new(lasting, "only another run changes it"));
            link.try_again(3);
            assert_eq!(link.unusable(), Some(lasting));
            assert!(!link.starting(), "nothing is under way");
        }
    }

    #[test]
    fn turning_on_waits_for_the_renderer_s_answer() {
        let link = Arc::new(Link::<u8>::new());
        link.attach(1);
        assert!(link.wait_answered(Duration::ZERO), "nobody asked");
        link.try_again(1);
        link.try_again(1);
        assert!(link.starting() && !link.wait_answered(Duration::from_millis(1)));
        let answering = link.clone();
        let answered = std::thread::spawn(move || answering.tell(Moment::Started));
        assert!(link.wait_answered(LONG), "one answer is for both");
        assert!(answered.join().is_ok() && !link.starting());
        link.try_again(1);
        link.fail(Refusal::new(Unusable::Stuck, "it didn't start in time"));
        assert!(!link.starting());
        assert!(!link.wait_answered(LONG), "known at once, without the wait");
        link.tell(Moment::Started);
        assert!(link.wait_answered(LONG), "it came back after all");
    }

    #[test]
    fn falling_back_stops_presenting() {
        let link = Link::<u8>::new();
        link.attach(1);
        link.presented(place(160));
        link.presenting.store(true, Ordering::Release);
        assert!(link.fail("a frame couldn't be shown"));
        assert!(!link.presenting.load(Ordering::Acquire));
        assert_eq!(link.seen(), (false, None, 0));
    }
}
