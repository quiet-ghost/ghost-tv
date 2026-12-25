//! Minimal hand-written bindings: libmpv's client and OpenGL render API (`client.h`, `render.h`,
//! `render_gl.h`, client API 2.x) and the handful of EGL 1.5 calls the render thread's context needs.
//! On Windows the functions come from `libmpv-2.dll` at run time (`crate::win::libmpv`), with the
//! same names, and there is no EGL.
#![allow(non_camel_case_types, dead_code)]

#[cfg(not(windows))]
use std::ffi::c_double;
use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
pub struct mpv_handle {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct mpv_render_context {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct mpv_render_param {
    pub kind: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_init_params {
    pub get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct mpv_opengl_fbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

#[repr(C)]
pub struct mpv_event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_event_property {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct mpv_event_end_file {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

pub const MPV_ERROR_OPTION_NOT_FOUND: c_int = -5;

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;
pub const MPV_FORMAT_NODE: c_int = 6;
pub const MPV_FORMAT_NODE_ARRAY: c_int = 7;
pub const MPV_FORMAT_NODE_MAP: c_int = 8;

/// `mpv_node` (client.h): a value of `format`, the matching union member set.
#[repr(C)]
pub struct mpv_node {
    pub u: mpv_node_u,
    pub format: c_int,
}

#[repr(C)]
pub union mpv_node_u {
    pub string: *mut c_char,
    pub flag: c_int,
    pub int64: i64,
    pub double_: f64,
    /// `MPV_FORMAT_NODE_ARRAY` and `MPV_FORMAT_NODE_MAP`.
    pub list: *mut mpv_node_list,
    pub ba: *mut c_void,
}

/// `mpv_node_list` (client.h): `num` values, and for a map as many keys.
#[repr(C)]
pub struct mpv_node_list {
    pub num: c_int,
    pub values: *mut mpv_node,
    pub keys: *mut *mut c_char,
}

pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_COMMAND_REPLY: c_int = 5;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_IDLE: c_int = 11;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_STOP: c_int = 2;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
pub const MPV_RENDER_PARAM_NEXT_FRAME_INFO: c_int = 11;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_PARAM_SKIP_RENDERING: c_int = 13;
pub const MPV_RENDER_PARAM_DRM_DISPLAY_V2: c_int = 16;
/// `render_d3d11.h`; a libmpv built without Direct3D 11 refuses the API type.
#[cfg(windows)]
pub const MPV_RENDER_PARAM_D3D11_INIT_PARAMS: c_int = 21;
#[cfg(windows)]
pub const MPV_RENDER_PARAM_D3D11_FBO: c_int = 22;
pub const MPV_ERROR_NOT_IMPLEMENTED: c_int = -19;
pub const MPV_RENDER_UPDATE_FRAME: u64 = 1;

/// `mpv_render_frame_info` (render.h): the next frame's flags and display time, in
/// `mpv_get_time_us` microseconds (0 for a redraw, or when video is timed to the display).
#[repr(C)]
#[derive(Default)]
pub struct mpv_render_frame_info {
    pub flags: u64,
    pub target_time: i64,
}

pub const MPV_RENDER_API_TYPE_OPENGL: &std::ffi::CStr = c"opengl";
#[cfg(windows)]
pub const MPV_RENDER_API_TYPE_D3D11: &std::ffi::CStr = c"d3d11";

/// `mpv_d3d11_init_params` (render_d3d11.h): the `ID3D11Device` mpv renders on, which it references itself.
#[cfg(windows)]
#[repr(C)]
pub struct mpv_d3d11_init_params {
    pub device: *mut c_void,
}

/// `mpv_d3d11_fbo` (render_d3d11.h): the `ID3D11Texture2D` to render into, used only during the call.
#[cfg(windows)]
#[repr(C)]
pub struct mpv_d3d11_fbo {
    pub tex: *mut c_void,
}

/// `mpv_opengl_drm_params_v2` (render_gl.h). mpv's VA-API interop reads only `render_fd`.
#[cfg(not(windows))]
#[repr(C)]
pub struct mpv_opengl_drm_params_v2 {
    pub fd: c_int,
    pub crtc_id: c_int,
    pub connector_id: c_int,
    pub atomic_request_ptr: *mut *mut c_void,
    pub render_fd: c_int,
}

#[cfg(windows)]
pub use crate::win::libmpv::*;

#[cfg(not(windows))]
#[link(name = "mpv")]
unsafe extern "C" {
    pub fn mpv_create() -> *mut mpv_handle;
    pub fn mpv_initialize(ctx: *mut mpv_handle) -> c_int;
    pub fn mpv_terminate_destroy(ctx: *mut mpv_handle);
    pub fn mpv_error_string(error: c_int) -> *const c_char;
    pub fn mpv_free(data: *mut c_void);
    pub fn mpv_set_option_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int;
    pub fn mpv_set_property_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int;
    pub fn mpv_command(ctx: *mut mpv_handle, args: *mut *const c_char) -> c_int;
    pub fn mpv_get_property(ctx: *mut mpv_handle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
    pub fn mpv_get_property_string(ctx: *mut mpv_handle, name: *const c_char) -> *mut c_char;
    pub fn mpv_observe_property(ctx: *mut mpv_handle, userdata: u64, name: *const c_char, format: c_int) -> c_int;
    pub fn mpv_wait_event(ctx: *mut mpv_handle, timeout: c_double) -> *mut mpv_event;
    pub fn mpv_wakeup(ctx: *mut mpv_handle);
    pub fn mpv_get_time_us(ctx: *mut mpv_handle) -> i64;

    pub fn mpv_render_context_create(
        res: *mut *mut mpv_render_context,
        mpv: *mut mpv_handle,
        params: *mut mpv_render_param,
    ) -> c_int;
    pub fn mpv_render_context_set_update_callback(
        ctx: *mut mpv_render_context,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
    pub fn mpv_render_context_update(ctx: *mut mpv_render_context) -> u64;
    pub fn mpv_render_context_render(ctx: *mut mpv_render_context, params: *mut mpv_render_param) -> c_int;
    pub fn mpv_render_context_get_info(ctx: *mut mpv_render_context, param: mpv_render_param) -> c_int;
    pub fn mpv_render_context_free(ctx: *mut mpv_render_context);
}

#[cfg(not(windows))]
pub use egl::*;

#[cfg(not(windows))]
mod egl {
    use std::ffi::{c_char, c_void};

    pub type EGLDisplay = *mut c_void;
    pub type EGLConfig = *mut c_void;
    pub type EGLContext = *mut c_void;
    pub type EGLSurface = *mut c_void;
    pub type EGLint = i32;
    pub type EGLAttrib = isize;

    pub const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;
    pub const EGL_PLATFORM_WAYLAND_KHR: u32 = 0x31D8;
    pub const EGL_VERSION: EGLint = 0x3054;
    pub const EGL_WINDOW_BIT: EGLint = 0x0004;
    pub const EGL_ALPHA_SIZE: EGLint = 0x3021;
    pub const EGL_BLUE_SIZE: EGLint = 0x3022;
    pub const EGL_GREEN_SIZE: EGLint = 0x3023;
    pub const EGL_RED_SIZE: EGLint = 0x3024;
    pub const EGL_NONE: EGLint = 0x3038;
    pub const EGL_DONT_CARE: EGLint = -1;
    pub const EGL_SURFACE_TYPE: EGLint = 0x3033;
    pub const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
    pub const EGL_OPENGL_BIT: EGLint = 0x0008;
    pub const EGL_OPENGL_API: u32 = 0x30A2;
    pub const EGL_CONTEXT_MAJOR_VERSION: EGLint = 0x3098;
    pub const EGL_CONTEXT_MINOR_VERSION: EGLint = 0x30FB;
    pub const EGL_CONTEXT_OPENGL_PROFILE_MASK: EGLint = 0x30FD;
    pub const EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT: EGLint = 0x1;
    pub const EGL_DEVICE_EXT: EGLint = 0x322C;
    pub const EGL_DRM_RENDER_NODE_FILE_EXT: EGLint = 0x3377;

    #[link(name = "EGL")]
    unsafe extern "C" {
        pub fn eglGetPlatformDisplay(platform: u32, native: *mut c_void, attribs: *const EGLAttrib) -> EGLDisplay;
        pub fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> u32;
        pub fn eglTerminate(dpy: EGLDisplay) -> u32;
        pub fn eglBindAPI(api: u32) -> u32;
        pub fn eglChooseConfig(
            dpy: EGLDisplay,
            attribs: *const EGLint,
            configs: *mut EGLConfig,
            size: EGLint,
            count: *mut EGLint,
        ) -> u32;
        pub fn eglGetConfigAttrib(dpy: EGLDisplay, config: EGLConfig, attribute: EGLint, value: *mut EGLint) -> u32;
        pub fn eglQueryString(dpy: EGLDisplay, name: EGLint) -> *const c_char;
        pub fn eglCreatePlatformWindowSurface(dpy: EGLDisplay, config: EGLConfig, window: *mut c_void, attribs: *const EGLAttrib) -> EGLSurface;
        pub fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> u32;
        pub fn eglSwapInterval(dpy: EGLDisplay, interval: EGLint) -> u32;
        pub fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> u32;
        pub fn eglCreateContext(dpy: EGLDisplay, config: EGLConfig, share: EGLContext, attribs: *const EGLint) -> EGLContext;
        pub fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> u32;
        pub fn eglMakeCurrent(dpy: EGLDisplay, draw: EGLSurface, read: EGLSurface, ctx: EGLContext) -> u32;
        pub fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
        pub fn eglGetError() -> EGLint;
    }
}
