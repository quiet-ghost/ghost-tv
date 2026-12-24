//! The surfaces behind the window: the video's subsurface and a black backdrop under it, both below the window's own
//! surface, on the window's Wayland connection with an event queue of its own.
//!
//! [`Wayland`] stays on the UI thread and makes every request but the video surface's commits. [`VideoSurface`] goes to
//! the render thread, the only one that commits that surface.

use rune::raw_window_handle::{RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle};
use std::ffi::c_void;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::Arc;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};

const NOT_WAYLAND: &str = "the window isn't on Wayland";
/// The side (points) of the squares left out of the opaque region at the window's bottom corners, which
/// a frame the toolkit draws itself rounds.
const CORNER: i32 = 24;

/// The queue's handlers. Nothing these objects report is needed.
struct Events;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
delegate_noop!(Events: wl_compositor::WlCompositor);
delegate_noop!(Events: wl_subcompositor::WlSubcompositor);
delegate_noop!(Events: wl_subsurface::WlSubsurface);
delegate_noop!(Events: wl_region::WlRegion);
delegate_noop!(Events: wl_shm_pool::WlShmPool);
delegate_noop!(Events: wp_viewporter::WpViewporter);
delegate_noop!(Events: wp_viewport::WpViewport);
delegate_noop!(Events: ignore wl_shm::WlShm);
delegate_noop!(Events: ignore wl_surface::WlSurface);
delegate_noop!(Events: ignore wl_buffer::WlBuffer);

/// The video's surface and viewport, destroyed once neither thread holds them.
struct Video {
    surface: wl_surface::WlSurface,
    view: wp_viewport::WpViewport,
    conn: Connection,
}

impl Drop for Video {
    fn drop(&mut self) {
        self.view.destroy();
        self.surface.destroy();
        // A lost connection has already taken the objects with it.
        self.conn.flush().ok();
    }
}

/// The subsurface objects that put the surfaces on the window, and where they were last put.
struct Roles {
    /// None while the video is off the window and the backdrop stays.
    video: Option<wl_subsurface::WlSubsurface>,
    backdrop: wl_subsurface::WlSubsurface,
    at: Option<[i32; 2]>,
    hole: Option<[i32; 4]>,
}

/// UI thread only.
pub(super) struct Wayland {
    conn: Connection,
    queue: EventQueue<Events>,
    compositor: wl_compositor::WlCompositor,
    subcompositor: wl_subcompositor::WlSubcompositor,
    viewporter: wp_viewporter::WpViewporter,
    parent: wl_surface::WlSurface,
    video: Arc<Video>,
    backdrop: wl_surface::WlSurface,
    backdrop_view: wp_viewport::WpViewport,
    black: wl_buffer::WlBuffer,
    roles: Option<Roles>,
    /// The window's opaque region and the size it was made for.
    opaque: Option<([i32; 2], wl_region::WlRegion)>,
}

impl Wayland {
    /// Joins `window`'s own Wayland connection with an event queue of its own. Err when the window isn't on Wayland or
    /// the compositor lacks wl_subcompositor, wp_viewporter or wl_shm (say which).
    pub(super) fn open(window: &rune::WindowHandle) -> Result<(Self, VideoSurface), String> {
        let display = window
            .with_raw_display_handle(|d| match d.as_raw() {
                RawDisplayHandle::Wayland(h) => Some(h.display.as_ptr()),
                _ => None,
            })?
            .ok_or(NOT_WAYLAND)?;
        // SAFETY: the window's live `wl_display`, which outlives the event loop's windows; this and every clone of the
        // connection are dropped (or leaked) from `on_display_close`, before the display closes.
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
        let parent = parent_surface(&conn, window)?;
        let (globals, queue) = registry_queue_init::<Events>(&conn).map_err(|e| format!("reading the compositor's globals failed: {e}"))?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = bind(&globals, &qh, 4)?;
        let subcompositor: wl_subcompositor::WlSubcompositor = bind(&globals, &qh, 1)?;
        let viewporter: wp_viewporter::WpViewporter = bind(&globals, &qh, 1)?;
        let shm: wl_shm::WlShm = bind(&globals, &qh, 1)?;
        let pixel = black_pixel().map_err(|e| format!("making the backdrop's buffer failed: {e}"))?;
        let pool = shm.create_pool(pixel.as_fd(), 4, &qh, ());
        let black = pool.create_buffer(0, 1, 1, 4, wl_shm::Format::Xrgb8888, &qh, ());
        pool.destroy();

        // Input goes to the window, which is above.
        let empty = compositor.create_region(&qh, ());
        let everything = compositor.create_region(&qh, ());
        everything.add(0, 0, i32::MAX, i32::MAX);
        let surface = || {
            let surface = compositor.create_surface(&qh, ());
            surface.set_input_region(Some(&empty));
            surface.set_opaque_region(Some(&everything));
            let view = viewporter.get_viewport(&surface, &qh, ());
            (surface, view)
        };
        let (video_surface, video_view) = surface();
        let (backdrop, backdrop_view) = surface();
        empty.destroy();
        everything.destroy();
        conn.flush().map_err(|e| format!("sending to the compositor failed: {e}"))?;

        let video = Arc::new(Video { surface: video_surface, view: video_view, conn: conn.clone() });
        let handle = VideoSurface(video.clone());
        Ok((Self { conn, queue, compositor, subcompositor, viewporter, parent, video, backdrop, backdrop_view, black, roles: None, opaque: None }, handle))
    }

    /// The window was made again: later shows attach to the new one.
    pub(super) fn adopt(&mut self, window: &rune::WindowHandle) -> Result<(), String> {
        self.hide();
        self.parent = parent_surface(&self.conn, window)?;
        Ok(())
    }

    /// Puts a black backdrop over `hole` and the video's top-left at `video` (points), both under the window, from the
    /// window's next commit; None takes the video off and leaves the backdrop. Sends nothing when nothing changed.
    /// False when the window's surface is gone, so nothing is under it.
    pub(super) fn show(&mut self, video: Option<[i32; 2]>, hole: [i32; 4]) -> bool {
        if !self.parent.is_alive() {
            self.hide();
            return false;
        }
        let qh = self.queue.handle();
        let roles = self.roles.get_or_insert_with(|| {
            // Left synchronised: the backdrop's state lands with the window's own commit.
            let under = self.subcompositor.get_subsurface(&self.backdrop, &self.parent, &qh, ());
            under.place_below(&self.parent);
            Roles { video: None, backdrop: under, at: None, hole: None }
        });
        if let Some(at) = video {
            let over = roles.video.get_or_insert_with(|| {
                let over = self.subcompositor.get_subsurface(&self.video.surface, &self.parent, &qh, ());
                // Straight below the window, so above the backdrop.
                over.place_below(&self.parent);
                // Its frames show as the render thread commits them, without waiting for the window.
                over.set_desync();
                over
            });
            if roles.at != Some(at) {
                over.set_position(at[0], at[1]);
                roles.at = Some(at);
            }
        } else if let Some(over) = roles.video.take() {
            over.destroy();
            roles.at = None;
        }
        if roles.hole != Some(hole) {
            let [x, y, width, height] = hole;
            roles.backdrop.set_position(x, y);
            if roles.hole.is_none_or(|[.., w, h]| [w, h] != [width, height]) {
                self.backdrop.attach(Some(&self.black), 0, 0);
                self.backdrop_view.set_destination(width.max(1), height.max(1));
                self.backdrop.damage_buffer(0, 0, 1, 1);
                self.backdrop.commit();
            }
            roles.hole = Some(hole);
        }
        true
    }

    /// Takes both off the window: destroys the subsurface objects (the surfaces stay). No-op when hidden.
    pub(super) fn hide(&mut self) {
        if let Some(roles) = self.roles.take() {
            if let Some(video) = roles.video {
                video.destroy();
            }
            roles.backdrop.destroy();
        }
    }

    /// `whole`: nothing is under the window, so all of it but its bottom corners is opaque; else none of it is.
    /// `size` is the window's, in points. Lands with the window's next commit. To be sent for every frame, as
    /// winit resets the region on each resize.
    pub(super) fn set_opaque(&mut self, whole: bool, size: [i32; 2]) {
        if !self.parent.is_alive() {
            return;
        }
        if !whole {
            self.parent.set_opaque_region(None);
            return;
        }
        if self.opaque.as_ref().is_none_or(|(made, _)| *made != size) {
            let region = self.compositor.create_region(&self.queue.handle(), ());
            for [x, y, width, height] in opaque_rects(size) {
                region.add(x, y, width, height);
            }
            if let Some((_, old)) = self.opaque.replace((size, region)) {
                old.destroy();
            }
        }
        if let Some((_, region)) = &self.opaque {
            self.parent.set_opaque_region(Some(region));
        }
    }

    /// Drops queued events of these surfaces without blocking or reading the socket.
    pub(super) fn dispatch(&mut self) {
        // A broken connection is the window's to report.
        self.queue.dispatch_pending(&mut Events).ok();
    }

    /// Whether `adapter` can present a premultiplied-alpha window here (asked with a surface that is never shown).
    pub(super) fn see_through(&self, instance: &wgpu::Instance, adapter: &wgpu::Adapter) -> bool {
        let probe = self.compositor.create_surface(&self.queue.handle(), ());
        let premultiplied = premultiplies(&self.conn, &probe, instance, adapter);
        probe.destroy();
        premultiplied
    }
}

impl Drop for Wayland {
    fn drop(&mut self) {
        self.hide();
        if let Some((_, region)) = self.opaque.take() {
            region.destroy();
        }
        self.backdrop_view.destroy();
        self.backdrop.destroy();
        self.black.destroy();
        self.subcompositor.destroy();
        self.viewporter.destroy();
        // A lost connection has already taken the objects with it.
        self.conn.flush().ok();
    }
}

/// All of a `size` window but the [`CORNER`] squares at its bottom corners, as x, y, width, height. None
/// is empty: a compositor may take a negative size for a huge one.
fn opaque_rects([width, height]: [i32; 2]) -> Vec<[i32; 4]> {
    let above = height - CORNER;
    let rects = [[0, 0, width, above], [CORNER, above.max(0), width - 2 * CORNER, height.min(CORNER)]];
    rects.into_iter().filter(|&[.., w, h]| w > 0 && h > 0).collect()
}

/// The video's surface for the render thread.
pub(crate) struct VideoSurface(Arc<Video>);

impl VideoSurface {
    /// The window's `wl_display`.
    pub(crate) fn display(&self) -> *mut c_void {
        self.0.conn.backend().display_ptr().cast()
    }

    /// The video's `wl_surface`, live as long as `self`.
    pub(crate) fn surface(&self) -> *mut c_void {
        self.0.surface.id().as_ptr().cast()
    }

    /// The size it shows at (points), from its next commit (wp_viewport destination).
    pub(crate) fn fit(&self, points: [i32; 2]) {
        self.0.view.set_destination(points[0].max(1), points[1].max(1));
    }
}

/// The window's own surface, as a proxy on `conn`.
fn parent_surface(conn: &Connection, window: &rune::WindowHandle) -> Result<wl_surface::WlSurface, String> {
    window.with_raw_handle(|w| {
        let RawWindowHandle::Wayland(handle) = w.as_raw() else { return Err(NOT_WAYLAND.to_string()) };
        // SAFETY: the live window's `wl_surface`. Its owner marks it dead on destroying it, after which requests naming
        // it are refused rather than sent.
        let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), handle.surface.as_ptr().cast()) };
        id.and_then(|id| wl_surface::WlSurface::from_id(conn, id)).map_err(|_| "the window's surface can't be used".to_string())
    })?
}

fn bind<I>(globals: &GlobalList, qh: &QueueHandle<Events>, version: u32) -> Result<I, String>
where
    I: Proxy + 'static,
    Events: Dispatch<I, ()>,
{
    globals.bind(qh, version..=version, ()).map_err(|e| format!("the compositor lacks {} version {version}: {e}", I::interface().name))
}

/// One opaque black XRGB pixel in a memfd whose size can't change under the compositor.
fn black_pixel() -> std::io::Result<OwnedFd> {
    // SAFETY: a NUL-terminated name and valid flags.
    let fd = unsafe { libc::memfd_create(c"mpv-surface-backdrop".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a new descriptor that nothing else owns.
    let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    file.write_all(&[0, 0, 0, 0xff])?;
    // SAFETY: an open memfd that allows sealing; F_ADD_SEALS takes an int.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SHRINK | libc::F_SEAL_GROW) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(file.into())
}

fn premultiplies(conn: &Connection, probe: &wl_surface::WlSurface, instance: &wgpu::Instance, adapter: &wgpu::Adapter) -> bool {
    let display = NonNull::new(conn.backend().display_ptr().cast::<c_void>());
    let surface = NonNull::new(probe.id().as_ptr().cast::<c_void>());
    let (Some(display), Some(surface)) = (display, surface) else { return false };
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display))),
        raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(surface)),
    };
    // SAFETY: the display and the probe's `wl_surface` both outlive the surface, which is dropped on return.
    let Ok(made) = (unsafe { instance.create_surface_unsafe(target) }) else { return false };
    made.get_capabilities(adapter).alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied)
}

#[cfg(test)]
mod tests {
    use super::opaque_rects;

    #[test]
    fn the_opaque_region_leaves_out_the_bottom_corners() {
        assert_eq!(opaque_rects([800, 600]), [[0, 0, 800, 576], [24, 576, 752, 24]]);
        assert_eq!(opaque_rects([40, 600]), [[0, 0, 40, 576]]);
        assert_eq!(opaque_rects([800, 10]), [[24, 0, 752, 10]]);
        assert!(opaque_rects([10, 10]).is_empty());
        assert!(opaque_rects([0, 0]).is_empty());
    }
}
