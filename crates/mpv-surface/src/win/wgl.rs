//! A desktop GL context nobody sees, for libmpv's OpenGL render API on Windows, and the
//! `WGL_NV_DX_interop2` calls that let it render into a D3D11 texture.

use crate::gl::gl_fns;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetDC, HDC, ReleaseDC};
use windows::Win32::Graphics::OpenGL::{
    ChoosePixelFormat, HGLRC, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA,
    PIXELFORMATDESCRIPTOR, SetPixelFormat, wglCreateContext, wglDeleteContext, wglGetCurrentDC, wglGetProcAddress,
    wglMakeCurrent, wglShareLists,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_OWNDC, CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
};
use windows::core::{Error, PCSTR, PCWSTR, w};

const CLASS: PCWSTR = w!("mpv-surface-gl");

/// GL's entry points: `wglGetProcAddress` for GL 1.2 and later and for extensions (with a context
/// current), else opengl32's own exports, which hold GL 1.1 and which `wglGetProcAddress` won't
/// return.
///
/// # Safety
/// `name` is NUL-terminated.
pub unsafe fn proc_address(name: *const c_char) -> *mut c_void {
    // SAFETY: the caller passes a NUL-terminated name.
    let wgl = unsafe { wglGetProcAddress(PCSTR(name.cast())) }.map_or(ptr::null_mut(), |f| f as *mut c_void);
    // Drivers may answer 1, 2, 3 or -1 instead of null for what they don't have.
    if !matches!(wgl as usize, 0 | 1 | 2 | 3 | usize::MAX) {
        return wgl;
    }
    // SAFETY: as above; opengl32 is loaded, as the process imports WGL from it.
    unsafe { GetModuleHandleW(w!("opengl32.dll")) }
        .ok()
        // SAFETY: as above, on a loaded module.
        .and_then(|module| unsafe { GetProcAddress(module, PCSTR(name.cast())) })
        .map_or(ptr::null_mut(), |f| f as *mut c_void)
}

fn last_error(call: &str) -> String {
    format!("{call} failed: {}", Error::from_thread().message())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the default handling, with the arguments Windows passed.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// A GL context on a window nobody sees, current on the thread that made it, which must also be
/// the one that drops it.
pub struct Context {
    hwnd: HWND,
    hdc: HDC,
    glrc: HGLRC,
}

impl Context {
    /// Creates the context and makes it current on the calling thread. It's whatever GL the driver
    /// gives a legacy context: a compatibility profile, which libmpv's renderer takes.
    pub fn surfaceless() -> Result<Self, String> {
        register_class()?;
        // A message-only window gets no broadcast messages, which this thread (it never pumps
        // messages) would hold up; a driver that won't put GL on one gets a hidden window instead.
        let mut failed = Vec::new();
        for parent in [Some(HWND_MESSAGE), None] {
            match Self::on_window(parent) {
                Ok(context) => return Ok(context),
                Err(e) => failed.push(e),
            }
        }
        Err(format!("WGL couldn't make a GL context: {}", failed.join("; ")))
    }

    fn on_window(parent: Option<HWND>) -> Result<Self, String> {
        // SAFETY: plain Win32 calls with valid arguments. Everything made is owned by `context`,
        // whose Drop releases it on every error below.
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandle failed: {}", e.message()))?;
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CLASS,
                w!("mpv-surface"),
                WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                16,
                16,
                parent,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowEx failed: {}", e.message()))?;
            let mut context = Self { hwnd, hdc: HDC::default(), glrc: HGLRC::default() };
            context.hdc = GetDC(Some(hwnd));
            if context.hdc.is_invalid() {
                return Err("GetDC failed".into());
            }
            let pfd = PIXELFORMATDESCRIPTOR {
                nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                cAlphaBits: 8,
                iLayerType: PFD_MAIN_PLANE.0 as u8,
                ..Default::default()
            };
            let format = ChoosePixelFormat(context.hdc, &pfd);
            if format == 0 {
                return Err(last_error("ChoosePixelFormat"));
            }
            SetPixelFormat(context.hdc, format, &pfd).map_err(|e| format!("SetPixelFormat failed: {}", e.message()))?;
            context.glrc = wglCreateContext(context.hdc).map_err(|e| format!("wglCreateContext failed: {}", e.message()))?;
            wglMakeCurrent(context.hdc, context.glrc).map_err(|e| format!("wglMakeCurrent failed: {}", e.message()))?;
            Ok(context)
        }
    }
}

impl Context {
    /// A second context sharing this one's objects (textures, buffers, programs, fences; not
    /// framebuffers or vertex arrays), on the same window, not current. It must be dropped before
    /// this one.
    pub fn share(&self) -> Result<SharedContext, String> {
        // SAFETY: this live DC, whose pixel format is set; the new context has no objects yet,
        // as wglShareLists requires, and is deleted here if sharing fails.
        unsafe {
            let side = wglCreateContext(self.hdc).map_err(|e| format!("wglCreateContext (second context) failed: {}", e.message()))?;
            if let Err(e) = wglShareLists(self.glrc, side) {
                wglDeleteContext(side).ok();
                return Err(format!("wglShareLists failed: {}", e.message()));
            }
            Ok(SharedContext { hdc: self.hdc, main: self.glrc, side })
        }
    }
}

/// A context sharing objects with the render thread's ([`Context::share`]), for GL work of ours
/// that mpv's context shouldn't see. [`Self::enter`] makes it current and [`Self::leave`] makes
/// the render thread's current again. Its GL entry points are the render thread's: same window,
/// pixel format and driver.
pub struct SharedContext {
    hdc: HDC,
    main: HGLRC,
    side: HGLRC,
}

impl SharedContext {
    pub fn enter(&self) -> Result<(), String> {
        // SAFETY: the live DC and context `Context::share` made, on the render thread.
        unsafe { wglMakeCurrent(self.hdc, self.side) }.map_err(|e| format!("wglMakeCurrent couldn't switch to the readback's GL context: {}", e.message()))
    }

    pub fn leave(&self) -> Result<(), String> {
        // SAFETY: the render thread's live DC and context.
        unsafe { wglMakeCurrent(self.hdc, self.main) }.map_err(|e| format!("wglMakeCurrent couldn't switch back to mpv's GL context: {}", e.message()))
    }
}

impl Drop for SharedContext {
    fn drop(&mut self) {
        // SAFETY: the context `Context::share` made, deleted once, on the thread that made it.
        unsafe { wglDeleteContext(self.side) }.ok();
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: the window, DC and context this value made, on the thread that made them,
        // released once.
        unsafe {
            if !self.glrc.is_invalid() {
                wglMakeCurrent(HDC::default(), HGLRC::default()).ok();
                wglDeleteContext(self.glrc).ok();
            }
            if !self.hdc.is_invalid() {
                ReleaseDC(Some(self.hwnd), self.hdc);
            }
            DestroyWindow(self.hwnd).ok();
        }
    }
}

fn register_class() -> Result<(), String> {
    // SAFETY: registers a class whose procedure is the default one; a second registration fails
    // harmlessly with ERROR_CLASS_ALREADY_EXISTS.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandle failed: {}", e.message()))?;
        let class = WNDCLASSW {
            style: CS_OWNDC,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            let error = Error::from_thread();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(format!("RegisterClass failed: {}", error.message()));
            }
        }
    }
    Ok(())
}

gl_fns! { Extensions {
    wglGetExtensionsStringARB: fn(*mut c_void) -> *const c_char;
} }

/// The current context's WGL extensions, space-separated; empty when the driver can't say.
pub fn extensions() -> String {
    let Ok(ext) = Extensions::load() else { return String::new() };
    // SAFETY: a query on the current context's DC; the driver owns the returned string.
    let list = unsafe { (ext.wglGetExtensionsStringARB)(wglGetCurrentDC().0) };
    if list.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string the driver keeps for the context's life.
    unsafe { CStr::from_ptr(list) }.to_string_lossy().into_owned()
}

/// `GL_TEXTURE_2D` for `wglDXRegisterObjectNV`.
const GL_TEXTURE_2D: u32 = 0x0DE1;
/// GL only writes the texture, and each frame overwrites all of it.
const WGL_ACCESS_WRITE_DISCARD_NV: u32 = 0x0002;

gl_fns! { DxInterop {
    wglDXOpenDeviceNV: fn(*mut c_void) -> *mut c_void;
    wglDXCloseDeviceNV: fn(*mut c_void) -> i32;
    wglDXRegisterObjectNV: fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void;
    wglDXUnregisterObjectNV: fn(*mut c_void, *mut c_void) -> i32;
    wglDXLockObjectsNV: fn(*mut c_void, i32, *mut *mut c_void) -> i32;
    wglDXUnlockObjectsNV: fn(*mut c_void, i32, *mut *mut c_void) -> i32;
} }

/// A D3D11 device opened for GL (`wglDXOpenDeviceNV`). Dropped with the GL context current.
pub struct Interop {
    fns: DxInterop,
    device: *mut c_void,
}

/// A D3D11 texture GL renders into as `tex`. GL may only touch it while locked.
pub struct Shared {
    object: *mut c_void,
    pub tex: u32,
    locked: bool,
}

impl Interop {
    /// Opens `d3d11_device` (a raw `ID3D11Device`) for the current GL context. Fails when the
    /// driver lacks the extension or GL runs on another GPU.
    pub fn open(d3d11_device: *mut c_void) -> Result<Self, String> {
        let fns = DxInterop::load()?;
        // SAFETY: a live D3D11 device, with the GL context current.
        let device = unsafe { (fns.wglDXOpenDeviceNV)(d3d11_device) };
        if device.is_null() {
            return Err(last_error("wglDXOpenDeviceNV (is GL on another GPU than Rune?)"));
        }
        Ok(Self { fns, device })
    }

    /// Makes `gl_tex` (a name from glGenTextures, no storage yet) the D3D11 texture `texture`,
    /// unlocked.
    pub fn register(&self, texture: *mut c_void, gl_tex: u32) -> Result<Shared, String> {
        // SAFETY: a live texture on the opened device and an unused GL texture name.
        let object = unsafe { (self.fns.wglDXRegisterObjectNV)(self.device, texture, gl_tex, GL_TEXTURE_2D, WGL_ACCESS_WRITE_DISCARD_NV) };
        if object.is_null() {
            return Err(last_error("wglDXRegisterObjectNV"));
        }
        Ok(Shared { object, tex: gl_tex, locked: false })
    }

    /// Hands `shared` to GL.
    pub fn lock(&self, shared: &mut Shared) -> Result<(), String> {
        let mut objects = [shared.object];
        // SAFETY: one object registered on this device.
        if unsafe { (self.fns.wglDXLockObjectsNV)(self.device, 1, objects.as_mut_ptr()) } == 0 {
            return Err(last_error("wglDXLockObjectsNV"));
        }
        shared.locked = true;
        Ok(())
    }

    /// Hands `shared` back to D3D11, with GL's rendering into it ordered before D3D11's use.
    pub fn unlock(&self, shared: &mut Shared) -> Result<(), String> {
        let mut objects = [shared.object];
        // SAFETY: as above.
        if unsafe { (self.fns.wglDXUnlockObjectsNV)(self.device, 1, objects.as_mut_ptr()) } == 0 {
            return Err(last_error("wglDXUnlockObjectsNV"));
        }
        shared.locked = false;
        Ok(())
    }

    /// Unregisters `shared`; its GL texture name is the caller's to delete.
    pub fn unregister(&self, mut shared: Shared) {
        if shared.locked {
            self.unlock(&mut shared).ok();
        }
        // SAFETY: an object registered on this device, unregistered once.
        unsafe { (self.fns.wglDXUnregisterObjectNV)(self.device, shared.object) };
    }
}

impl Drop for Interop {
    fn drop(&mut self) {
        // SAFETY: the device this value opened, closed once, with the GL context current.
        unsafe { (self.fns.wglDXCloseDeviceNV)(self.device) };
    }
}
