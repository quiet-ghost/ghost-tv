//! Native video presentation: libmpv draws beneath the app's window, and the window's frame is cleared
//! where the video is, so whatever is drawn after it stays over the video and input stays the window's.
//! While the video's place moves, or native can't be used, Rune draws the frames (offscreen).
//!
//! On Linux Wayland, where it's the default, mpv draws into a Wayland subsurface. On Windows mpv's
//! Direct3D 11 renderer draws into a composition layer that Rune shows.
//!
//! [`Native`] joins the UI thread (the window's hooks and the compositor) to the render thread.
//! Its own lock is never held together with the player's `ctl`.

mod link;
mod present;
mod refusal;
#[cfg(not(windows))]
mod place;
#[cfg(not(windows))]
mod punch;
#[cfg(not(windows))]
pub(crate) mod render;
#[cfg(not(windows))]
pub(crate) mod wayland;
#[cfg(windows)]
pub(crate) mod d3d;
#[cfg(windows)]
pub(crate) mod swap;
#[cfg(windows)]
pub(crate) mod turns;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub(crate) use place::Place;
#[cfg(windows)]
pub(crate) use windows::Place;

pub use refusal::{Refusal, Unusable};
use link::Link;
use std::sync::Arc;
#[cfg(not(windows))]
use crate::lock;
#[cfg(not(windows))]
use link::steer;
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
use std::sync::atomic::Ordering;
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
    /// Windows: Direct3D's renderer started, at the start or when native was turned on, or was given up without harm.
    Started,
}

/// Whether native was turned on or off since the render thread looked, once it may act on it.
pub(crate) fn turned(shared: &crate::Shared, ctl: &crate::Ctl) -> Option<bool> {
    #[cfg(windows)]
    if swap::under_way(shared) {
        return None;
    }
    #[cfg(not(windows))]
    let _ = shared;
    ctl.turn
}

/// The native video backend of one app window and its player. Clones share it.
#[derive(Clone)]
pub struct Native(Arc<Link>);

#[cfg(not(windows))]
impl Native {
    /// Err says why this session can't have it. `asked`: someone asked for native by name, which only Windows
    /// treats differently. `announce`: also print the line that says it is in use. `tell` is called from any of
    /// the threads involved.
    pub fn for_session(_asked: bool, announce: bool, tell: fn(Moment)) -> Result<Self, Refusal> {
        let var = std::env::var_os;
        if !on_wayland(var("WAYLAND_DISPLAY").as_deref(), var("WAYLAND_SOCKET").as_deref()) {
            return Err(Refusal::new(Unusable::NotWayland, "this isn't a Wayland session"));
        }
        // With only a software Vulkan driver, Rune keeps an opaque window on its CPU painter, but
        // the video's slot moves a see-through one to that driver, which costs far more CPU.
        if !real_gpu(&render_drivers(Path::new("/sys/class/drm"))) {
            return Err(Refusal::new(Unusable::GraphicsCard, "there's no graphics card here to draw with"));
        }
        Ok(Self::new(announce, tell))
    }

    fn new(announce: bool, tell: fn(Moment)) -> Self {
        Self(Arc::new(Link::telling(announce, tell)))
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
    /// caller rounds it like the player. `picture`: there is a picture to show. None where Rune punches the
    /// video's surface itself.
    pub fn slot(&self, picture: bool) -> Option<rune::El> {
        let data = [if picture { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0];
        Some(rune::effect(punch::MARK).effect_data(data).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
    }

    /// The surface shows the video now, so a frame of it redraws nothing in the window.
    pub fn presenting(&self) -> bool {
        self.0.presenting.load(Ordering::Acquire)
    }

    fn window_opened(&self, window: &mut Option<wayland::Wayland>, handle: &rune::WindowHandle) {
        if let Some(open) = window {
            if let Err(why) = open.adopt(handle) {
                self.give_up(why);
            }
        } else if self.0.waiting() {
            match wayland::Wayland::open(handle) {
                Ok((open, surface)) => {
                    *window = Some(open);
                    self.0.attach(surface);
                }
                Err(why) => self.give_up(Refusal::new(Unusable::Desktop, why)),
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

#[cfg(all(test, not(windows)))]
mod tests {
    use super::{on_wayland, real_gpu};
    use std::ffi::OsStr;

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
}
