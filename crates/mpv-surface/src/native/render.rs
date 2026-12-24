//! The render thread's way onto the app's window: mpv draws into the default framebuffer of the
//! Wayland surface under it, and each frame is swapped in when it's due.

use std::ffi::{c_int, c_void};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Moment, Native, Place};
use crate::ffi::*;
use crate::gl::{Egl, WindowTarget};
use crate::{Shared, error_string, lock, ms, next_frame_time};

/// A display time further ahead than this (microseconds) isn't waited for.
const LONGEST_WAIT_US: i64 = 200_000;
/// The frame after which the backend says it's in use: by then mpv knows its decoder.
const LOG_AFTER: u32 = 30;

/// Tells the app, when dropped, that the render thread has let go of its display.
pub(crate) struct Released(Native);

impl Drop for Released {
    fn drop(&mut self) {
        self.0.renderer_gone();
    }
}

/// A context on the app's window and the presenter for its surface. None, with the reason said,
/// when the window has none to give. Drop the presenter first and the [`Released`] last.
pub(crate) fn window_context(native: &Native) -> Option<(Released, Egl, Presenter)> {
    let made = native.wait_for_window().and_then(|video| {
        // Before the context: a failure to make it leaves nothing on the display either.
        let released = Released(native.clone());
        let (context, target) = Egl::wayland(video)?;
        Ok((released, context, Presenter::new(native.clone(), target)))
    });
    made.inspect_err(|why| native.give_up(why)).ok()
}

/// Frames on the window's own surface.
pub(crate) struct Presenter {
    native: Native,
    target: WindowTarget,
    /// The place of the frame on the surface, while frames go there.
    shown: Option<Place>,
    swapped: u32,
}

impl Presenter {
    pub(crate) fn new(native: Native, target: WindowTarget) -> Self {
        Self { native, target, shown: None, swapped: 0 }
    }

    /// Lets the app ask `shared`'s render thread for frames on the window.
    pub(crate) fn connect(&self, shared: &Arc<Shared>) {
        self.native.connect(shared);
    }

    /// False once native has been given up, by either thread.
    pub(crate) fn in_use(&self) -> bool {
        self.native.0.usable()
    }

    pub(crate) fn announces(&self) -> bool {
        self.native.announces()
    }

    pub(crate) fn shown(&self) -> Option<Place> {
        self.shown
    }

    /// Frames go to Rune from here on.
    pub(crate) fn rest(&mut self) {
        self.shown = None;
    }

    /// Renders mpv's picture at `place` and shows it when it's due. `fresh`: mpv has a new frame
    /// (its display time is asked before rendering). Nothing is shown if the place changes first.
    pub(crate) fn present(&mut self, shared: &Shared, rctx: *mut mpv_render_context, place: Place, fresh: bool) -> Result<(), String> {
        self.target.fit(place);
        let shows_at = if fresh { next_frame_time(rctx, &shared.mpv) } else { None };
        let t0 = Instant::now();
        let [w, h] = place.pixels;
        let mut fbo = mpv_opengl_fbo { fbo: 0, w: w as c_int, h: h as c_int, internal_format: 0 };
        // The default framebuffer's row 0 is the bottom of the picture.
        let mut flip: c_int = 1;
        // Not mpv's wait: this thread waits itself, so a new place or quitting cuts it short.
        let mut block: c_int = 0;
        let mut params = [
            mpv_render_param { kind: MPV_RENDER_PARAM_OPENGL_FBO, data: (&raw mut fbo).cast::<c_void>() },
            mpv_render_param { kind: MPV_RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            mpv_render_param { kind: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
            mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
        ];
        // SAFETY: the render context on its own thread, its GL context current on the window's
        // surface; the params' values outlive the call and end with INVALID.
        let rc = unsafe { mpv_render_context_render(rctx, params.as_mut_ptr()) };
        if rc < 0 {
            return Err(format!("mpv couldn't draw into the window's surface: {}", error_string(rc)));
        }
        let render = t0.elapsed();
        if !wait_to_show(shared, place, shows_at) {
            return Ok(());
        }
        let t1 = Instant::now();
        self.target.swap()?;
        let swap = t1.elapsed();
        {
            let mut stats = lock(&shared.stats);
            stats.frames += 1;
            stats.render_ms.push(ms(render));
            stats.readback_ms.push(ms(swap));
            stats.size = place.pixels;
            stats.zero_copy = true;
            stats.native = true;
        }
        self.swapped = self.swapped.saturating_add(1);
        if self.swapped == LOG_AFTER {
            self.native.tell(Moment::Shown);
            if self.native.announces() {
                let hwdec = lock(&shared.status).hwdec.clone();
                let decoder = match hwdec.as_str() {
                    "" | "no" => "software",
                    name => name,
                };
                eprintln!("mpv-surface: video backend in use: native (libmpv draws into a Wayland subsurface under the window; decoder {decoder}), {w}x{h}");
            }
        }
        let moved = self.shown.replace(place) != Some(place);
        self.native.presented(place);
        if moved {
            (shared.notify)();
        }
        Ok(())
    }

    /// The window's surface can't be used any more: says so, lets go of it, and leaves
    /// `context` current without it.
    pub(crate) fn abandon(self, context: &Egl, why: &str) -> Result<(), String> {
        let Self { native, target, .. } = self;
        native.give_up(why);
        drop(target);
        context.surfaceless_current()
    }
}

/// Waits until `shows_at` (`mpv_get_time_us` microseconds). False, at once, when the player
/// quits or the picture is wanted somewhere else.
fn wait_to_show(shared: &Shared, place: Place, shows_at: Option<i64>) -> bool {
    // SAFETY: a live handle.
    let now_us = unsafe { mpv_get_time_us(shared.mpv.0) };
    let ahead = shows_at.map(|at| at - now_us).filter(|ahead| (0..=LONGEST_WAIT_US).contains(ahead));
    let until = Instant::now() + Duration::from_micros(ahead.unwrap_or(0) as u64);
    let mut ctl = lock(&shared.ctl);
    loop {
        if ctl.quit || ctl.native != Some(place) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        ctl = shared.wake.wait_timeout(ctl, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}
