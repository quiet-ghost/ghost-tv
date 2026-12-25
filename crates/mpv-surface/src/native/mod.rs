//! Native video presentation, the default on Linux Wayland: libmpv draws straight into a Wayland
//! subsurface under the app's window, and the window's frame is cleared where the video is, so
//! whatever is drawn after it stays over the video and input stays the window's. While the video's
//! place moves, or the surface can't be used, Rune draws the frames (offscreen). Elsewhere
//! [`Native`] can't be made.
//!
//! [`Native`] joins the UI thread (the window's hooks and the compositor) to the render thread.
//! Its own lock is never held together with the player's `ctl`.

#[cfg(not(windows))]
mod place;
#[cfg(not(windows))]
mod punch;
#[cfg(not(windows))]
pub(crate) mod render;
#[cfg(not(windows))]
pub(crate) mod wayland;

#[cfg(not(windows))]
pub(crate) use place::Place;

#[cfg(not(windows))]
use crate::{Shared, lock};
#[cfg(not(windows))]
use place::Ask;
#[cfg(not(windows))]
use std::cell::RefCell;
#[cfg(not(windows))]
use std::ffi::OsStr;
#[cfg(not(windows))]
use std::path::Path;
#[cfg(not(windows))]
use std::rc::Rc;
#[cfg(not(windows))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(windows))]
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
#[cfg(not(windows))]
use std::time::Duration;

/// How long the render thread waits for the window to open.
#[cfg(not(windows))]
const OPEN_WAIT: Duration = Duration::from_secs(10);
/// How long closing the display waits for the render thread to let go of it.
#[cfg(not(windows))]
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// Kernel drivers of graphics devices that only a virtual machine or a test setup has.
#[cfg(not(windows))]
const VIRTUAL_DRIVERS: [&str; 4] = ["virtio-pci", "virtio_gpu", "vmwgfx", "vgem"];
/// Devices that are virtual whatever their driver is called: the kernel may name one for its bus, or give none.
#[cfg(not(windows))]
const VIRTUAL_DEVICES: [&str; 2] = ["vgem", "vkms"];

/// What [`Native`] tells an app that keeps count of starts a graphics driver ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// The video is about to go to the window's surface for the first time.
    FirstShow,
    /// It showed there, or native was given up without harm.
    Shown,
    /// Starting on the window's surface hung.
    Hung,
    /// The window itself is drawn by a software Vulkan driver, which a see-through window can't avoid once a frame needs the GPU.
    Software,
    /// The window's GPU drew a frame and went on to the next, so its see-through surface works.
    Drew,
}

/// The native video backend of one app window and its player. Clones share it.
#[cfg(not(windows))]
#[derive(Clone)]
pub struct Native(Arc<Link>);

/// This platform has no native video backend, so there are no values of this type.
#[cfg(windows)]
#[derive(Clone)]
pub enum Native {}

/// What the UI and render threads know of each other. `S` is the window's video surface, `P` the player.
#[cfg(not(windows))]
struct Link<S = wayland::VideoSurface, P = Shared> {
    state: Mutex<State<S, P>>,
    changed: Condvar,
    presenting: AtomicBool,
    /// Say when the backend is in use.
    announce: bool,
    /// The app's ear.
    app: fn(Moment),
    /// The last of `FirstShow` and `Shown` told. Held while telling, so that one thread's `Shown` can't
    /// overtake another's `FirstShow`.
    told: Mutex<Option<Moment>>,
}

#[cfg(not(windows))]
struct State<S, P> {
    window: Window<S>,
    /// A render thread has the surface, so the display connection must outlive it.
    held: bool,
    /// The last ask, for a player that connects after it.
    ask: Option<Place>,
    shown: Option<Place>,
    drawn: u64,
    player: Weak<P>,
}

#[cfg(not(windows))]
enum Window<S> {
    Waiting,
    /// Open, its surface not yet taken.
    Attached(S),
    Taken,
    Unusable(String),
    Closed,
}

#[cfg(not(windows))]
impl<S, P> Link<S, P> {
    fn new() -> Self {
        let state = State { window: Window::Waiting, held: false, ask: None, shown: None, drawn: 0, player: Weak::new() };
        let (changed, presenting) = (Condvar::new(), AtomicBool::new(false));
        Self { state: Mutex::new(state), changed, presenting, announce: false, app: |_| {}, told: Mutex::new(None) }
    }

    /// Passes `moment` on. `FirstShow` and `Shown` go once each: the first only while the surface is
    /// usable, the second only after it.
    fn tell(&self, moment: Moment) {
        let mut told = lock(&self.told);
        match moment {
            Moment::FirstShow if told.is_none() && self.usable() => *told = Some(moment),
            Moment::Shown if *told == Some(Moment::FirstShow) => *told = Some(moment),
            Moment::FirstShow | Moment::Shown => return,
            Moment::Hung | Moment::Software | Moment::Drew => {}
        }
        (self.app)(moment);
    }

    fn state(&self) -> MutexGuard<'_, State<S, P>> {
        lock(&self.state)
    }

    fn waiting(&self) -> bool {
        matches!(self.state().window, Window::Waiting)
    }

    fn usable(&self) -> bool {
        matches!(self.state().window, Window::Attached(_) | Window::Taken)
    }

    /// Returns once the window has opened, turned out unusable or closed, or after `limit`.
    fn wait_opened(&self, limit: Duration) {
        drop(self.changed.wait_timeout_while(self.state(), limit, |s| matches!(s.window, Window::Waiting)));
    }

    fn attach(&self, surface: S) {
        let mut state = self.state();
        if matches!(state.window, Window::Waiting) {
            state.window = Window::Attached(surface);
            self.changed.notify_all();
        }
    }

    fn take(&self, timeout: Duration) -> Result<S, String> {
        let waited = self.changed.wait_timeout_while(self.state(), timeout, |s| matches!(s.window, Window::Waiting));
        let mut state = waited.unwrap_or_else(|e| e.into_inner()).0;
        match std::mem::replace(&mut state.window, Window::Taken) {
            Window::Attached(surface) => {
                state.held = true;
                Ok(surface)
            }
            other => {
                let why = match &other {
                    Window::Unusable(why) => why.clone(),
                    Window::Closed => "the window closed".into(),
                    Window::Waiting => format!("the window didn't open within {} s", timeout.as_secs()),
                    Window::Taken | Window::Attached(_) => "the window's video surface is already in use".into(),
                };
                state.window = other;
                Err(why)
            }
        }
    }

    /// True the first time, unless the display has closed: the fallback is worth saying once.
    fn fail(&self, why: &str) -> bool {
        let mut state = self.state();
        state.shown = None;
        self.presenting.store(false, Ordering::Release);
        if matches!(state.window, Window::Unusable(_) | Window::Closed) {
            return false;
        }
        state.window = Window::Unusable(why.into());
        self.changed.notify_all();
        true
    }

    /// Records an ask and returns the player to steer, so that its lock is taken after this one is released.
    fn ask(&self, ask: Option<Place>) -> Option<Arc<P>> {
        let mut state = self.state();
        state.ask = ask;
        state.shown = None;
        state.player.upgrade()
    }

    /// The last ask, and whether the display has closed.
    fn wanted(&self) -> (Option<Place>, bool) {
        let state = self.state();
        (state.ask, matches!(state.window, Window::Closed))
    }

    fn presented(&self, place: Place) {
        self.state().shown = Some(place);
    }

    fn drew(&self) {
        let mut state = self.state();
        state.drawn += 1;
        state.shown = None;
        self.changed.notify_all();
    }

    /// True once more than `after` frames have been handed to Rune, waiting up to `limit`. False at
    /// once without a player, as nothing would draw one.
    fn wait_drawn(&self, after: u64, limit: Duration) -> bool {
        let state = self.state();
        if state.player.strong_count() == 0 {
            return false;
        }
        let waited = self.changed.wait_timeout_while(state, limit, |s| s.drawn <= after && s.player.strong_count() > 0);
        waited.unwrap_or_else(|e| e.into_inner()).0.drawn > after
    }

    fn seen(&self) -> (bool, Option<Place>, u64) {
        let state = self.state();
        (matches!(state.window, Window::Attached(_) | Window::Taken), state.shown, state.drawn)
    }

    fn release(&self) {
        let mut state = self.state();
        state.held = false;
        state.shown = None;
        state.player = Weak::new();
        self.presenting.store(false, Ordering::Release);
        self.changed.notify_all();
    }

    fn close(&self) -> Option<Arc<P>> {
        let mut state = self.state();
        state.window = Window::Closed;
        state.shown = None;
        self.presenting.store(false, Ordering::Release);
        self.changed.notify_all();
        state.player.upgrade()
    }

    /// False when the render thread still has the surface after `timeout`.
    fn wait_released(&self, timeout: Duration) -> bool {
        let waited = self.changed.wait_timeout_while(self.state(), timeout, |s| s.held);
        !waited.unwrap_or_else(|e| e.into_inner()).0.held
    }
}

/// Tells the render thread where its frames go, and to stop when the display is closing.
#[cfg(not(windows))]
fn steer(shared: &Shared, native: Option<Place>, quit: bool) {
    let mut ctl = lock(&shared.ctl);
    ctl.native = native;
    ctl.quit |= quit;
    shared.wake.notify_all();
}

#[cfg(not(windows))]
impl Native {
    /// Err says why this session can't have it. `announce`: also print the line that says it is in use.
    /// `tell` is called from any of the threads involved.
    pub fn for_session(announce: bool, tell: fn(Moment)) -> Result<Self, String> {
        let var = std::env::var_os;
        if !on_wayland(var("WAYLAND_DISPLAY").as_deref(), var("WAYLAND_SOCKET").as_deref()) {
            return Err("this isn't a Wayland session".into());
        }
        // With only a software Vulkan driver, Rune keeps an opaque window on its CPU painter, but
        // the video's slot moves a see-through one to that driver, which costs far more CPU.
        if !real_gpu(&render_drivers(Path::new("/sys/class/drm"))) {
            return Err("there's no graphics card here to draw with".into());
        }
        Ok(Self::new(announce, tell))
    }

    fn new(announce: bool, tell: fn(Moment)) -> Self {
        Self(Arc::new(Link { announce, app: tell, ..Link::new() }))
    }

    pub(crate) fn tell(&self, moment: Moment) {
        self.0.tell(moment);
    }

    pub(crate) fn announces(&self) -> bool {
        self.0.announce
    }

    /// Returns once the window has opened, turned out unusable or closed, or after [`OPEN_WAIT`].
    pub(crate) fn wait_opened(&self) {
        self.0.wait_opened(OPEN_WAIT);
    }

    /// True once more than `after` frames have reached Rune, waiting up to `limit`.
    fn wait_drawn(&self, after: u64, limit: Duration) -> bool {
        self.0.wait_drawn(after, limit)
    }

    /// Makes the app's window see-through, attaches the video surface to it when it opens (each time
    /// it opens), punches frames, and takes everything off the display before it closes. Replaces the
    /// app's window options, compositor, `on_window` and `on_display_close`.
    pub fn install<S: 'static>(&self, app: rune::App<S>) -> rune::App<S> {
        let window: Rc<RefCell<Option<wayland::Wayland>>> = Rc::default();
        let (opening, closing) = (self.clone(), self.clone());
        let (opened, closed) = (window.clone(), window.clone());
        app.window_options(rune::WindowOptions { transparent: true, ..Default::default() })
            .compositor(punch::Punch::new(self.clone(), window))
            .on_window(move |handle| opening.window_opened(&mut opened.borrow_mut(), handle))
            .on_display_close(move || closing.display_closing(closed.borrow_mut().take()))
    }

    /// The hole's element, for the player's element to hold right after its picture, covering it; the
    /// caller rounds it like the player. `picture`: there is a picture to show.
    pub fn slot(&self, picture: bool) -> rune::El {
        let data = [if picture { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0];
        rune::effect(punch::MARK).effect_data(data).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    }

    /// The surface shows the video now, so a frame of it redraws nothing in the window.
    pub fn presenting(&self) -> bool {
        self.0.presenting.load(Ordering::Acquire)
    }

    fn window_opened(&self, window: &mut Option<wayland::Wayland>, handle: &rune::WindowHandle) {
        if let Some(open) = window {
            if let Err(why) = open.adopt(handle) {
                self.give_up(&why);
            }
        } else if self.0.waiting() {
            match wayland::Wayland::open(handle) {
                Ok((open, surface)) => {
                    *window = Some(open);
                    self.0.attach(surface);
                }
                Err(why) => self.give_up(&why),
            }
        }
    }

    fn display_closing(&self, window: Option<wayland::Wayland>) {
        if let Some(shared) = self.0.close() {
            let mut ctl = lock(&shared.ctl);
            ctl.quit = true;
            shared.wake.notify_all();
        }
        if !self.0.wait_released(CLOSE_WAIT) {
            eprintln!("mpv-surface: the video renderer didn't let go of the display in time; the app closes anyway and leaves the video surface to the system");
            // The renderer's EGL display still uses this connection's objects.
            std::mem::forget(window);
        }
    }

    /// Waits for the window's video surface, which is handed over once.
    pub(crate) fn wait_for_window(&self) -> Result<wayland::VideoSurface, String> {
        self.0.take(OPEN_WAIT)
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

    /// Unusable from now on; the first call says why playback stays offscreen.
    pub(crate) fn give_up(&self, why: &str) {
        if self.0.fail(why) {
            eprintln!("mpv-surface: video backend in use: offscreen (native isn't available: {why}); playback is unchanged");
        }
        // Giving up is orderly, so the start did no harm.
        self.tell(Moment::Shown);
    }

    pub(crate) fn renderer_gone(&self) {
        self.0.release();
    }

    fn ask(&self, ask: Ask) {
        let native = match ask {
            Ask::Native(place) => Some(place),
            Ask::Drawn => None,
        };
        if let Some(shared) = self.0.ask(native) {
            steer(&shared, native, false);
        }
    }

    /// Whether the backend is usable, what the surface shows, and the frames handed to Rune.
    fn seen(&self) -> (bool, Option<Place>, u64) {
        self.0.seen()
    }

    /// Rune lets go of its copy of the picture while the surface shows the video.
    fn clear_drawn(&self) {
        let player = self.0.state().player.upgrade();
        if let Some(shared) = player {
            shared.surface.clear();
        }
    }

    fn set_presenting(&self, on: bool) {
        // The render thread may have given up since the UI last looked.
        self.0.presenting.store(on && self.0.usable(), Ordering::Release);
    }
}

/// `display` and `socket` are `WAYLAND_DISPLAY` and `WAYLAND_SOCKET`: either one set makes winit use Wayland.
#[cfg(not(windows))]
fn on_wayland(display: Option<&OsStr>, socket: Option<&OsStr>) -> bool {
    [display, socket].into_iter().flatten().any(|value| !value.is_empty())
}

/// The device's and the driver's name of each render node under `drm`; None where one can't be read.
#[cfg(not(windows))]
fn render_drivers(drm: &Path) -> Vec<(Option<String>, Option<String>)> {
    let Ok(entries) = std::fs::read_dir(drm) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"renderD"))
        .map(|entry| {
            let device = entry.path().join("device");
            (link_name(&device), link_name(&device.join("driver")))
        })
        .collect()
}

/// The last component of where the link at `path` points.
#[cfg(not(windows))]
fn link_name(path: &Path) -> Option<String> {
    Some(std::fs::read_link(path).ok()?.file_name()?.to_string_lossy().into_owned())
}

/// A name that can't be read counts as a real card's.
#[cfg(not(windows))]
fn real_gpu(nodes: &[(Option<String>, Option<String>)]) -> bool {
    let listed = |name: &Option<String>, list: &[&str]| name.as_deref().is_some_and(|name| list.contains(&name));
    nodes.iter().any(|(device, driver)| !listed(device, &VIRTUAL_DEVICES) && !listed(driver, &VIRTUAL_DRIVERS))
}

#[cfg(windows)]
impl Native {
    /// Err says why this session can't have it.
    pub fn for_session(_announce: bool, _tell: fn(Moment)) -> Result<Self, String> {
        Err("the native video backend needs Linux with Wayland".into())
    }

    pub fn install<S: 'static>(&self, _app: rune::App<S>) -> rune::App<S> {
        match *self {}
    }

    pub fn slot(&self, _picture: bool) -> rune::El {
        match *self {}
    }

    pub fn presenting(&self) -> bool {
        match *self {}
    }

    pub(crate) fn drew(&self) {
        match *self {}
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::{Link, Moment, Place, on_wayland, real_gpu};
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    const LONG: Duration = Duration::from_secs(30);

    fn place(width: u32) -> Place {
        Place { points: [0, 0, width as i32, 90], pixels: [width, 90] }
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
    fn a_wayland_session_has_either_variable_set() {
        let set = Some(OsStr::new("wayland-1"));
        let empty = Some(OsStr::new(""));
        assert!(on_wayland(set, None));
        assert!(on_wayland(None, set));
        assert!(on_wayland(empty, set));
        assert!(!on_wayland(None, None));
        assert!(!on_wayland(empty, empty));
    }

    #[test]
    fn a_graphics_card_is_any_render_node_that_is_not_virtual() {
        let real = |nodes: &[(&str, Option<&str>)]| {
            real_gpu(&nodes.iter().map(|&(device, driver)| (Some(device.to_owned()), driver.map(str::to_owned))).collect::<Vec<_>>())
        };
        assert!(!real(&[]));
        assert!(!real(&[("virtio0", Some("virtio_gpu")), ("0000:00:01.0", Some("virtio-pci")), ("0000:00:02.0", Some("vmwgfx"))]));
        assert!(!real(&[("vgem", Some("faux_driver")), ("vkms", Some("faux_driver"))]));
        assert!(!real(&[("vgem", None), ("vkms", None)]));
        assert!(real(&[("vgem", Some("faux_driver")), ("0000:00:02.0", Some("i915"))]));
        assert!(real(&[("0000:00:02.0", None)]), "a card whose driver can't be read");
        assert!(real_gpu(&[(None, None)]));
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
