//! A desktop-GL context for libmpv's render API (surfaceless EGL, or EGL on a Wayland surface of
//! the window's; on Windows a hidden WGL one, `crate::win::wgl`), and the few GL calls the render
//! thread makes itself (an FBO to render into and a readback; `crate::readback` adds a pixel
//! buffer and a fence).

#[cfg(not(windows))]
use crate::ffi::*;
#[cfg(not(windows))]
use crate::native::{Place, wayland::VideoSurface};
use std::ffi::{CStr, c_char, c_void};
use std::ptr;
#[cfg(not(windows))]
use wayland_sys::{client::wl_proxy, egl::{WaylandEgl, wayland_egl_option, wl_egl_window}};

/// Resolves GL entry points with the context current: EGL's loader, or WGL's with opengl32's.
#[cfg(not(windows))]
pub(crate) use crate::ffi::eglGetProcAddress as proc_address;
#[cfg(windows)]
pub(crate) use crate::win::wgl::proc_address;
/// The render thread's GL context.
#[cfg(not(windows))]
pub use Egl as Context;
#[cfg(windows)]
pub use crate::win::wgl::Context;

pub const GL_FRAMEBUFFER: u32 = 0x8D40;
pub const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
pub const GL_TEXTURE_2D: u32 = 0x0DE1;
pub const GL_RGBA8: i32 = 0x8058;
pub const GL_RGBA: u32 = 0x1908;
pub const GL_BGRA: u32 = 0x80E1;
pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
pub const GL_PACK_ALIGNMENT: u32 = 0x0D05;
pub const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
pub const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
pub const GL_LINEAR: i32 = 0x2601;
pub const GL_READ_FRAMEBUFFER: u32 = 0x8CA8;
pub const GL_PIXEL_PACK_BUFFER: u32 = 0x88EB;
pub const GL_STREAM_READ: u32 = 0x88E1;
pub const GL_MAP_READ_BIT: u32 = 0x0001;
pub const GL_SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
pub const GL_ALREADY_SIGNALED: u32 = 0x911A;
pub const GL_CONDITION_SATISFIED: u32 = 0x911C;

macro_rules! gl_fns {
    ($table:ident { $($name:ident : fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        #[allow(non_snake_case)]
        pub struct $table { $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl $table {
            /// Every function, resolved with the context current.
            pub fn load() -> Result<Self, String> {
                Ok(Self { $($name: {
                    let name = concat!(stringify!($name), "\0");
                    // SAFETY: a NUL-terminated name; the platform's loader resolves core GL entry
                    // points (EGL 1.5 does; on Windows opengl32 answers for GL 1.1).
                    let p = unsafe { $crate::gl::proc_address(name.as_ptr().cast()) };
                    if p.is_null() { return Err(format!("GL function {} is missing", stringify!($name))); }
                    // SAFETY: the pointer is the named GL function, whose C signature is the one declared.
                    unsafe { std::mem::transmute::<*mut std::ffi::c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }
                },)* })
            }
        }
    };
}
#[cfg(windows)]
pub(crate) use gl_fns;

gl_fns! { Gl {
    glGenFramebuffers: fn(i32, *mut u32);
    glDeleteFramebuffers: fn(i32, *const u32);
    glBindFramebuffer: fn(u32, u32);
    glGenTextures: fn(i32, *mut u32);
    glDeleteTextures: fn(i32, *const u32);
    glBindTexture: fn(u32, u32);
    glTexImage2D: fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    glTexParameteri: fn(u32, u32, i32);
    glFramebufferTexture2D: fn(u32, u32, u32, u32, i32);
    glCheckFramebufferStatus: fn(u32) -> u32;
    glPixelStorei: fn(u32, i32);
    glReadPixels: fn(i32, i32, i32, i32, u32, u32, *mut c_void);
    glFlush: fn();
    glGetError: fn() -> u32;
    glViewport: fn(i32, i32, i32, i32);
    glClearColor: fn(f32, f32, f32, f32);
    glClear: fn(u32);
} }

// What `crate::readback` needs past the table above: a pixel buffer and a fence (GL 3.2). Loaded
// apart, so a context without them still plays through the plain readback.
gl_fns! { GlBuffer {
    glGenBuffers: fn(i32, *mut u32);
    glBindBuffer: fn(u32, u32);
    glBufferData: fn(u32, isize, *const c_void, u32);
    glMapBufferRange: fn(u32, isize, isize, u32) -> *mut c_void;
    glUnmapBuffer: fn(u32) -> u8;
    glDeleteBuffers: fn(i32, *const u32);
    glFenceSync: fn(u32, u32) -> *const c_void;
    glClientWaitSync: fn(*const c_void, u32, u64) -> u32;
    glDeleteSync: fn(*const c_void);
} }

impl Gl {
    /// Fills `fbo` with one colour (RGBA bytes).
    #[cfg(not(windows))]
    pub fn clear(&self, fbo: u32, size: [u32; 2], rgba: [u8; 4]) {
        let [r, g, b, a] = rgba.map(|c| f32::from(c) / 255.0);
        // SAFETY: GL calls on the current context with a framebuffer it made.
        unsafe {
            (self.glBindFramebuffer)(GL_FRAMEBUFFER, fbo);
            (self.glViewport)(0, 0, size[0] as i32, size[1] as i32);
            (self.glClearColor)(r, g, b, a);
            (self.glClear)(GL_COLOR_BUFFER_BIT);
        }
    }
}

// GL_EXT_memory_object(_fd) and GL_EXT_semaphore(_fd): GL sharing memory and sync with Vulkan.
#[cfg(not(windows))]
gl_fns! { GlInterop {
    glCreateMemoryObjectsEXT: fn(i32, *mut u32);
    glMemoryObjectParameterivEXT: fn(u32, u32, *const i32);
    glImportMemoryFdEXT: fn(u32, u64, u32, i32);
    glTexStorageMem2DEXT: fn(u32, i32, u32, i32, i32, u32, u64);
    glDeleteMemoryObjectsEXT: fn(i32, *const u32);
    glGenSemaphoresEXT: fn(i32, *mut u32);
    glImportSemaphoreFdEXT: fn(u32, u32, i32);
    glSignalSemaphoreEXT: fn(u32, u32, *const u32, u32, *const u32, *const u32);
    glWaitSemaphoreEXT: fn(u32, u32, *const u32, u32, *const u32, *const u32);
    glDeleteSemaphoresEXT: fn(i32, *const u32);
} }

#[cfg(not(windows))]
const GL_HANDLE_TYPE_OPAQUE_FD_EXT: u32 = 0x9586;
#[cfg(not(windows))]
const GL_DEDICATED_MEMORY_OBJECT_EXT: u32 = 0x9581;
#[cfg(not(windows))]
const GL_TEXTURE_TILING_EXT: u32 = 0x9580;
#[cfg(not(windows))]
const GL_OPTIMAL_TILING_EXT: i32 = 0x9584;
#[cfg(not(windows))]
const GL_LAYOUT_TRANSFER_SRC_EXT: u32 = 0x9592;

/// A Vulkan image imported into GL as a render target.
#[cfg(not(windows))]
pub struct SharedTarget {
    memory: u32,
    pub tex: u32,
    pub fbo: u32,
}

#[cfg(not(windows))]
impl GlInterop {
    /// Imports Vulkan memory (an opaque fd, which GL takes) holding an optimal-tiled RGBA image of
    /// `size`, as a texture with a framebuffer.
    pub fn import_image(&self, gl: &Gl, fd: std::os::fd::OwnedFd, bytes: u64, size: [u32; 2]) -> Result<SharedTarget, String> {
        use std::os::fd::IntoRawFd;
        let (mut memory, mut tex, mut fbo) = (0, 0, 0);
        // SAFETY: GL calls on the current context; GL owns `fd` once imported.
        unsafe {
            (self.glCreateMemoryObjectsEXT)(1, &mut memory);
            (self.glMemoryObjectParameterivEXT)(memory, GL_DEDICATED_MEMORY_OBJECT_EXT, &1);
            (self.glImportMemoryFdEXT)(memory, bytes, GL_HANDLE_TYPE_OPAQUE_FD_EXT, fd.into_raw_fd());
            (gl.glGenTextures)(1, &mut tex);
            (gl.glBindTexture)(GL_TEXTURE_2D, tex);
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_TILING_EXT, GL_OPTIMAL_TILING_EXT);
            (self.glTexStorageMem2DEXT)(GL_TEXTURE_2D, 1, GL_RGBA8 as u32, size[0] as i32, size[1] as i32, memory, 0);
            (gl.glGenFramebuffers)(1, &mut fbo);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, fbo);
            (gl.glFramebufferTexture2D)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            let status = (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER);
            let error = (gl.glGetError)();
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, 0);
            let target = SharedTarget { memory, tex, fbo };
            if status != GL_FRAMEBUFFER_COMPLETE || error != 0 {
                self.release(gl, target);
                return Err(format!("GL can't render into the shared Vulkan image (framebuffer {status:#x}, error {error:#x})"));
            }
            Ok(target)
        }
    }

    pub fn release(&self, gl: &Gl, target: SharedTarget) {
        // SAFETY: names this context made.
        unsafe {
            (gl.glDeleteFramebuffers)(1, &target.fbo);
            (gl.glDeleteTextures)(1, &target.tex);
            (self.glDeleteMemoryObjectsEXT)(1, &target.memory);
        }
    }

    /// Imports a Vulkan semaphore (an opaque fd, which GL takes).
    pub fn import_semaphore(&self, fd: std::os::fd::OwnedFd) -> u32 {
        use std::os::fd::IntoRawFd;
        let mut sem = 0;
        // SAFETY: GL calls on the current context; GL owns `fd` once imported.
        unsafe {
            (self.glGenSemaphoresEXT)(1, &mut sem);
            (self.glImportSemaphoreFdEXT)(sem, GL_HANDLE_TYPE_OPAQUE_FD_EXT, fd.into_raw_fd());
        }
        sem
    }

    pub fn delete_semaphore(&self, sem: u32) {
        // SAFETY: a semaphore this context made.
        unsafe { (self.glDeleteSemaphoresEXT)(1, &sem) };
    }

    /// GL's work so far on `target` is done: signal `sem`, leaving the image for a transfer read.
    pub fn signal(&self, gl: &Gl, sem: u32, target: &SharedTarget) {
        let layout = GL_LAYOUT_TRANSFER_SRC_EXT;
        // SAFETY: live semaphore and texture; one texture and one layout.
        unsafe {
            (self.glSignalSemaphoreEXT)(sem, 0, ptr::null(), 1, &target.tex, &layout);
            (gl.glFlush)();
        }
    }

    /// GL waits for Vulkan's blit (`sem`) before rendering into `target` again. Vulkan hands the
    /// image back in the layout it got it in.
    pub fn wait(&self, sem: u32, target: &SharedTarget) {
        let layout = GL_LAYOUT_TRANSFER_SRC_EXT;
        // SAFETY: as above.
        unsafe { (self.glWaitSemaphoreEXT)(sem, 0, ptr::null(), 1, &target.tex, &layout) };
    }
}

/// A desktop GL 3.3 core context on EGL: surfaceless (no window, no display server), or on a
/// Wayland surface.
#[cfg(not(windows))]
pub struct Egl {
    display: EGLDisplay,
    context: EGLContext,
    /// False when the display was initialised before this context: terminating it would end the other user's too.
    owns_display: bool,
}

/// Initialises `display` and binds desktop OpenGL on this thread.
///
/// # Safety
/// `display` came from `eglGetPlatformDisplay`.
#[cfg(not(windows))]
unsafe fn initialize(display: EGLDisplay) -> Result<(), String> {
    let (mut major, mut minor) = (0, 0);
    // SAFETY: the caller's display, and out-pointers to locals.
    unsafe {
        if eglInitialize(display, &mut major, &mut minor) == 0 {
            return Err(format!("eglInitialize failed (error {:#x})", eglGetError()));
        }
        if eglBindAPI(EGL_OPENGL_API) == 0 {
            return Err(format!("EGL can't bind desktop OpenGL (error {:#x})", eglGetError()));
        }
    }
    Ok(())
}

/// A 3.3 core context, not yet current.
///
/// # Safety
/// `display` is initialised and `config` is one of its configs.
#[cfg(not(windows))]
unsafe fn core_context(display: EGLDisplay, config: EGLConfig) -> Result<EGLContext, String> {
    let attribs = [
        EGL_CONTEXT_MAJOR_VERSION, 3,
        EGL_CONTEXT_MINOR_VERSION, 3,
        EGL_CONTEXT_OPENGL_PROFILE_MASK, EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT,
        EGL_NONE,
    ];
    // SAFETY: the caller's display and config, and an EGL_NONE-terminated list.
    let context = unsafe { eglCreateContext(display, config, ptr::null_mut(), attribs.as_ptr()) };
    if context.is_null() {
        // SAFETY: reads this thread's error.
        return Err(format!("eglCreateContext failed (error {:#x})", unsafe { eglGetError() }));
    }
    Ok(context)
}

/// An 8-bit RGB window config for desktop GL, without alpha when there is one: compositors can skip
/// what is under an opaque buffer.
///
/// # Safety
/// `display` is initialised.
#[cfg(not(windows))]
unsafe fn window_config(display: EGLDisplay) -> Result<EGLConfig, String> {
    let attribs = [
        EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT,
        EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
        EGL_RED_SIZE, 8,
        EGL_GREEN_SIZE, 8,
        EGL_BLUE_SIZE, 8,
        EGL_NONE,
    ];
    // SAFETY: an EGL_NONE-terminated list; the array holds the `count` configs EGL is told it has
    // room for, and every config queried is one EGL wrote there.
    unsafe {
        let mut count = 0;
        if eglChooseConfig(display, attribs.as_ptr(), ptr::null_mut(), 0, &mut count) == 0 || count < 1 {
            return Err(format!("EGL has no desktop-GL window config (error {:#x})", eglGetError()));
        }
        let mut configs: Vec<EGLConfig> = vec![ptr::null_mut(); count as usize];
        if eglChooseConfig(display, attribs.as_ptr(), configs.as_mut_ptr(), count, &mut count) == 0 {
            return Err(format!("eglChooseConfig failed (error {:#x})", eglGetError()));
        }
        configs.truncate(count.max(0) as usize);
        // The size attributes are minimums and deeper configs sort first, so each one is checked.
        let has = |config: EGLConfig, attribute: EGLint, want: EGLint| {
            let mut value = -1;
            eglGetConfigAttrib(display, config, attribute, &mut value) != 0 && value == want
        };
        let rgb8: Vec<EGLConfig> = configs.into_iter().filter(|&c| [EGL_RED_SIZE, EGL_GREEN_SIZE, EGL_BLUE_SIZE].into_iter().all(|a| has(c, a, 8))).collect();
        rgb8.iter().copied().find(|&c| has(c, EGL_ALPHA_SIZE, 0)).or_else(|| rgb8.first().copied()).ok_or_else(|| "EGL has no 8-bit RGB window config".to_string())
    }
}

#[cfg(not(windows))]
impl Egl {
    /// Creates the context and makes it current on the calling thread.
    pub fn surfaceless() -> Result<Self, String> {
        // SAFETY: plain EGL calls with valid, EGL_NONE-terminated attribute lists.
        unsafe {
            let display = eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, ptr::null_mut(), ptr::null());
            if display.is_null() {
                return Err(format!("EGL has no surfaceless display (error {:#x})", eglGetError()));
            }
            initialize(display)?;
            let attribs = [EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT, EGL_SURFACE_TYPE, EGL_DONT_CARE, EGL_NONE];
            let mut config: EGLConfig = ptr::null_mut();
            let mut count = 0;
            if eglChooseConfig(display, attribs.as_ptr(), &mut config, 1, &mut count) == 0 || count < 1 {
                return Err(format!("EGL has no desktop-GL config (error {:#x})", eglGetError()));
            }
            let context = core_context(display, config)?;
            if eglMakeCurrent(display, ptr::null_mut(), ptr::null_mut(), context) == 0 {
                eglDestroyContext(display, context);
                return Err(format!("eglMakeCurrent (surfaceless) failed (error {:#x})", eglGetError()));
            }
            Ok(Self { display, context, owns_display: true })
        }
    }

    /// A desktop-GL 3.3 core context on the window's own Wayland display, current on its video surface.
    pub(crate) fn wayland(video: VideoSurface) -> Result<(Self, WindowTarget), String> {
        let lib = wayland_egl_option().ok_or("libwayland-egl could not be loaded")?;
        // SAFETY: `video` holds a live wl_display and wl_surface; attribute lists are
        // EGL_NONE-terminated; each handle is checked before use, and `egl` and `target` free what
        // was made on every early return (the target first, as locals drop in reverse).
        unsafe {
            let display = eglGetPlatformDisplay(EGL_PLATFORM_WAYLAND_KHR, video.display(), ptr::null());
            if display.is_null() {
                return Err(format!("EGL has no Wayland display (error {:#x})", eglGetError()));
            }
            // EGL hands out one display per wl_display, so the window's renderer may already use this one.
            let owns_display = eglQueryString(display, EGL_VERSION).is_null();
            let mut egl = Self { display, context: ptr::null_mut(), owns_display };
            initialize(display)?;
            let config = window_config(display)?;
            egl.context = core_context(display, config)?;
            let window = (lib.wl_egl_window_create)(video.surface().cast::<wl_proxy>(), 1, 1);
            if window.is_null() {
                return Err("wl_egl_window_create failed".into());
            }
            let surface = eglCreatePlatformWindowSurface(display, config, window.cast(), ptr::null());
            if surface.is_null() {
                let error = eglGetError();
                (lib.wl_egl_window_destroy)(window);
                return Err(format!("eglCreatePlatformWindowSurface failed (error {error:#x})"));
            }
            let target = WindowTarget { lib, display, surface, window, video, size: None };
            if eglMakeCurrent(display, surface, surface, egl.context) == 0 {
                return Err(format!("eglMakeCurrent on the video surface failed (error {:#x})", eglGetError()));
            }
            // Any other interval makes a swap wait for a frame callback, which a hidden window never gets.
            if eglSwapInterval(display, 0) == 0 {
                return Err(format!("eglSwapInterval failed (error {:#x})", eglGetError()));
            }
            Ok((egl, target))
        }
    }

    /// Current without a surface, for when the window's can't be used any more.
    pub(crate) fn surfaceless_current(&self) -> Result<(), String> {
        // SAFETY: the live display and context this value created.
        unsafe {
            if eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), self.context) == 0 {
                return Err(format!("eglMakeCurrent (surfaceless) failed (error {:#x})", eglGetError()));
            }
        }
        Ok(())
    }

    /// The render node of the GPU this context runs on (`/dev/dri/renderD128`), when EGL says
    /// (`EGL_EXT_device_query` and `EGL_EXT_device_drm_render_node`).
    pub fn render_node(&self) -> Option<String> {
        let ext = EglDevice::load().ok()?;
        let mut device: EGLAttrib = 0;
        // SAFETY: EGL queries on this live display and on the device it returns; the string is
        // EGL's, copied below before anything can free it.
        let node = unsafe {
            if (ext.eglQueryDisplayAttribEXT)(self.display, EGL_DEVICE_EXT, &mut device) == 0 || device == 0 {
                return None;
            }
            (ext.eglQueryDeviceStringEXT)(device as *mut c_void, EGL_DRM_RENDER_NODE_FILE_EXT)
        };
        (!node.is_null()).then(|| from_cstr(node))
    }
}

// EGL_EXT_device_query: which GPU an EGL display runs on.
#[cfg(not(windows))]
gl_fns! { EglDevice {
    eglQueryDisplayAttribEXT: fn(EGLDisplay, EGLint, *mut EGLAttrib) -> u32;
    eglQueryDeviceStringEXT: fn(*mut c_void, EGLint) -> *const c_char;
} }

/// What mpv needs to open a VA-API display on the render thread's GPU: with libmpv's render API
/// there's no X11 or Wayland display to open one from, and without it `hwdec=auto` decodes with
/// `vaapi-copy`, which copies every decoded picture through system memory.
#[cfg(not(windows))]
pub struct VaDisplay {
    _node: std::fs::File,
    pub params: Box<mpv_opengl_drm_params_v2>,
}

#[cfg(not(windows))]
impl VaDisplay {
    /// None on NVIDIA's driver, which decodes with nvdec and needs no display: one there would
    /// only load its VA-API shim (and CUDA with it), about 140 MB, for nothing.
    pub fn open(egl: &Egl) -> Option<Self> {
        use std::os::fd::AsRawFd;
        let path = egl.render_node()?;
        let name = path.rsplit('/').next()?;
        let driver = std::fs::read_link(format!("/sys/class/drm/{name}/device/driver")).ok()?;
        if driver.file_name().is_some_and(|d| d == "nvidia") {
            return None;
        }
        let node = std::fs::OpenOptions::new().read(true).write(true).open(&path).ok()?;
        let params = Box::new(mpv_opengl_drm_params_v2 { fd: -1, crtc_id: -1, connector_id: -1, atomic_request_ptr: ptr::null_mut(), render_fd: node.as_raw_fd() });
        Some(Self { _node: node, params })
    }
}

#[cfg(not(windows))]
impl Drop for Egl {
    fn drop(&mut self) {
        // SAFETY: the display and context this value created, released once.
        unsafe {
            eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            if !self.context.is_null() {
                eglDestroyContext(self.display, self.context);
            }
            if self.owns_display {
                eglTerminate(self.display);
            }
        }
    }
}

/// The video surface as GL's default framebuffer (0), row 0 at the bottom (mpv renders with FLIP_Y = 1).
/// Stays on the render thread, and is dropped before the [`Egl`] it came from.
#[cfg(not(windows))]
pub(crate) struct WindowTarget {
    lib: &'static WaylandEgl,
    display: EGLDisplay,
    surface: EGLSurface,
    window: *mut wl_egl_window,
    video: VideoSurface,
    /// Buffer pixels and shown points, once set.
    size: Option<([u32; 2], [i32; 2])>,
}

#[cfg(not(windows))]
impl WindowTarget {
    /// Sizes the buffers and what they show at to `place`, from the next swap.
    pub(crate) fn fit(&mut self, place: Place) {
        let [_, _, width, height] = place.points;
        let size = (place.pixels, [width, height]);
        if self.size == Some(size) {
            return;
        }
        // SAFETY: the live window this value owns.
        unsafe { (self.lib.wl_egl_window_resize)(self.window, place.pixels[0] as i32, place.pixels[1] as i32, 0, 0) };
        self.video.fit([width, height]);
        self.size = Some(size);
    }

    /// Shows what was rendered. Never waits for the compositor.
    pub(crate) fn swap(&self) -> Result<(), String> {
        // SAFETY: the live display and surface; the context is current on it on this thread.
        unsafe {
            if eglSwapBuffers(self.display, self.surface) == 0 {
                return Err(format!("eglSwapBuffers failed (error {:#x})", eglGetError()));
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
impl Drop for WindowTarget {
    fn drop(&mut self) {
        // SAFETY: the surface and window this value owns, released once and in that order; the
        // surface is not current when destroyed.
        unsafe {
            eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            eglDestroySurface(self.display, self.surface);
            (self.lib.wl_egl_window_destroy)(self.window);
        }
    }
}

/// libmpv's `get_proc_address`: the platform's loader resolves both extension and core GL
/// functions.
pub unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: mpv passes a NUL-terminated name.
    unsafe { proc_address(name) }
}

/// The colour target mpv renders into, sized to the element's device pixels.
pub struct Target {
    pub fbo: u32,
    pub tex: u32,
    pub size: [u32; 2],
}

impl Target {
    pub fn new(gl: &Gl, size: [u32; 2]) -> Result<Self, String> {
        let (mut fbo, mut tex) = (0, 0);
        // SAFETY: GL calls on the current context with out-pointers to locals.
        unsafe {
            (gl.glGenTextures)(1, &mut tex);
            (gl.glBindTexture)(GL_TEXTURE_2D, tex);
            (gl.glTexImage2D)(GL_TEXTURE_2D, 0, GL_RGBA8, size[0] as i32, size[1] as i32, 0, GL_RGBA, GL_UNSIGNED_BYTE, ptr::null());
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            (gl.glGenFramebuffers)(1, &mut fbo);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, fbo);
            (gl.glFramebufferTexture2D)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            let status = (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                (gl.glDeleteFramebuffers)(1, &fbo);
                (gl.glDeleteTextures)(1, &tex);
                return Err(format!("render target {}x{} is incomplete (status {status:#x})", size[0], size[1]));
            }
        }
        Ok(Self { fbo, tex, size })
    }

    pub fn delete(self, gl: &Gl) {
        // SAFETY: names this target created, on the context that created them.
        unsafe {
            (gl.glDeleteFramebuffers)(1, &self.fbo);
            (gl.glDeleteTextures)(1, &self.tex);
        }
    }
}

pub fn cstr(s: &str) -> std::ffi::CString {
    std::ffi::CString::new(s.replace('\0', "")).unwrap_or_default()
}

pub fn from_cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string owned by the caller for this call.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
