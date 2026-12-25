//! The render thread's way onto the app's window: mpv draws into the default framebuffer of the
//! Wayland surface under it.

use std::ffi::{c_int, c_void};
use std::ptr;
use std::sync::Arc;

use super::present::{self, Target};
use super::{Native, Place};
use crate::ffi::*;
use crate::gl::{Egl, WindowTarget};
use crate::{Shared, error_string};

/// Frames on the window's own surface.
pub(crate) type Presenter = present::Presenter<WindowTarget>;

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
    made.inspect_err(|why| native.give_up(why.as_str())).ok()
}

impl Target for WindowTarget {
    const SURFACE: &'static str = "a Wayland subsurface under the window";

    fn fit(&mut self, place: Place) -> Result<(), String> {
        WindowTarget::fit(self, place);
        Ok(())
    }

    fn render(&mut self, rctx: *mut mpv_render_context, place: Place) -> Result<(), String> {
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
        Ok(())
    }

    fn swap(&mut self) -> Result<(), String> {
        WindowTarget::swap(self)
    }
}

impl Presenter {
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

    /// The window's surface can't be used any more: says so, lets go of it, and leaves
    /// `context` current without it.
    pub(crate) fn abandon(self, context: &Egl, why: &str) -> Result<(), String> {
        let Self { native, target, .. } = self;
        native.give_up(why);
        drop(target);
        context.surfaceless_current()
    }
}
