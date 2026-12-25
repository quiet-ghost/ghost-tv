//! libmpv on Windows, loaded at run time from `libmpv-2.dll`: nothing links against it at build
//! time, and no system mpv is used (see [`crate::win_plan::libmpv_candidates`]). Each export gets
//! a wrapper with the name and signature `ffi` declares on Linux, so the player's code is the same
//! on both. Before a DLL is loaded the wrappers fail as values: an mpv error code, a null handle,
//! a shutdown event.

use crate::ffi::{mpv_event, mpv_handle, mpv_render_context, mpv_render_param, MPV_EVENT_SHUTDOWN, mpv_node};
use crate::win_plan::{LIBMPV_ENV, check_client_api, libmpv_candidates, libmpv_load_error};
use std::ffi::{c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::OnceLock;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
};
use windows::core::{HSTRING, PCSTR};

/// `MPV_ERROR_UNINITIALIZED` (client.h): what a call returns before libmpv is loaded.
const NOT_LOADED: c_int = -3;

/// The loaded DLL's exports. Set once; the DLL stays loaded until the process exits.
static API: OnceLock<Api> = OnceLock::new();
/// The file Windows loaded it from, as it reports it.
static LOADED: OnceLock<PathBuf> = OnceLock::new();

/// Where the loaded libmpv is, as Windows reports the module's file: `None` before [`load`].
pub fn loaded() -> Option<&'static Path> {
    LOADED.get().map(PathBuf::as_path)
}

/// Loads libmpv unless it already is: from `path` (the DLL, or a folder holding it) when given,
/// else from [`LIBMPV_ENV`], else beside the executable. The first DLL loaded stays for the
/// process. [`crate::Player::new`] calls this with no path.
pub fn load(path: Option<&Path>) -> Result<(), String> {
    if API.get().is_some() {
        return Ok(());
    }
    let explicit = path.map(std::path::absolute).transpose().map_err(|e| format!("libmpv path: {e}"))?;
    let env = std::env::var_os(LIBMPV_ENV);
    let exe = std::env::current_exe().ok();
    let mut tried: Vec<(PathBuf, String)> = Vec::new();
    for candidate in libmpv_candidates(explicit.as_deref(), env.as_deref(), exe.as_deref()) {
        match open(&candidate) {
            Ok((api, file)) => {
                // Another thread may have loaded one meanwhile; either serves.
                if API.set(api).is_ok() {
                    LOADED.set(file).ok();
                }
                return Ok(());
            }
            Err(why) => tried.push((candidate, why)),
        }
    }
    Err(libmpv_load_error(&tried))
}

fn open(path: &Path) -> Result<(Api, PathBuf), String> {
    // SAFETY: loads a DLL by absolute path; its own imports resolve from its folder and the system
    // folders, never the current directory or PATH. Its initialisers are libmpv's own.
    let module = unsafe {
        LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)
    }
    .map_err(|e| e.message())?;
    let api = Api::resolve(module).and_then(|api| {
        // SAFETY: a plain query with no arguments, on the export just resolved.
        check_client_api(unsafe { (api.mpv_client_api_version)() })?;
        Ok(api)
    });
    let api = match api {
        Ok(api) => api,
        Err(e) => {
            // SAFETY: the module loaded above, unused by anything else.
            unsafe { FreeLibrary(module) }.ok();
            return Err(e);
        }
    };
    let mut name = vec![0u16; 32_768];
    // SAFETY: the module loaded above, which stays loaded; the call writes at most `name.len()` units
    // and returns how many it wrote, the whole buffer's length when the name didn't fit.
    let len = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
    let file = if len == 0 || len >= name.len() { path.to_path_buf() } else { PathBuf::from(String::from_utf16_lossy(&name[..len])) };
    Ok((api, file))
}

/// Declares the exports (name, arguments, return type and the value a call returns before libmpv
/// is loaded) once, for the table and for the wrappers.
macro_rules! libmpv {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)? = $unloaded:expr;)*) => {
        struct Api {
            mpv_client_api_version: unsafe extern "C" fn() -> u32,
            $($name: unsafe extern "C" fn($($ty),*) $(-> $ret)?,)*
        }

        impl Api {
            fn resolve(module: HMODULE) -> Result<Self, String> {
                Ok(Self {
                    mpv_client_api_version: resolve!(module, mpv_client_api_version, fn() -> u32),
                    $($name: resolve!(module, $name, fn($($ty),*) $(-> $ret)?),)*
                })
            }
        }

        $(
            /// libmpv's export of the same name, through the DLL [`load`] opened.
            ///
            /// # Safety
            /// As libmpv's headers state for this function.
            pub unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
                match API.get() {
                    // SAFETY: the caller upholds libmpv's contract for this call.
                    Some(api) => unsafe { (api.$name)($($arg),*) },
                    None => $unloaded,
                }
            }
        )*
    };
}

macro_rules! resolve {
    ($module:expr, $name:ident, fn($($ty:ty),*) $(-> $ret:ty)?) => {{
        // SAFETY: a NUL-terminated export name on a loaded module.
        let p = unsafe { GetProcAddress($module, PCSTR(concat!(stringify!($name), "\0").as_ptr())) }
            .ok_or_else(|| format!("it has no {} (not libmpv 2.x?)", stringify!($name)))?;
        // SAFETY: the export is libmpv's function of this name, whose C signature is the one
        // client.h or render.h declares.
        unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($ty),*) $(-> $ret)?>(p) }
    }};
}

/// Returned by `mpv_wait_event` before libmpv is loaded, so an event loop ends at once.
struct Shutdown(mpv_event);
// SAFETY: never written; its only pointer is null.
unsafe impl Sync for Shutdown {}
static SHUTDOWN: Shutdown = Shutdown(mpv_event { event_id: MPV_EVENT_SHUTDOWN, error: 0, reply_userdata: 0, data: ptr::null_mut() });

libmpv! {
    fn mpv_create() -> *mut mpv_handle = ptr::null_mut();
    fn mpv_initialize(ctx: *mut mpv_handle) -> c_int = NOT_LOADED;
    fn mpv_terminate_destroy(ctx: *mut mpv_handle) = ();
    fn mpv_error_string(error: c_int) -> *const c_char = c"libmpv is not loaded".as_ptr();
    fn mpv_free(data: *mut c_void) = ();
    fn mpv_set_option_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int = NOT_LOADED;
    fn mpv_set_property_string(ctx: *mut mpv_handle, name: *const c_char, data: *const c_char) -> c_int = NOT_LOADED;
    fn mpv_command(ctx: *mut mpv_handle, args: *mut *const c_char) -> c_int = NOT_LOADED;
    fn mpv_command_ret(ctx: *mut mpv_handle, args: *mut *const c_char, result: *mut mpv_node) -> c_int = NOT_LOADED;
    fn mpv_free_node_contents(node: *mut mpv_node) = ();
    fn mpv_command_async(ctx: *mut mpv_handle, userdata: u64, args: *mut *const c_char) -> c_int = NOT_LOADED;
    fn mpv_get_property_string(ctx: *mut mpv_handle, name: *const c_char) -> *mut c_char = ptr::null_mut();
    fn mpv_observe_property(ctx: *mut mpv_handle, userdata: u64, name: *const c_char, format: c_int) -> c_int = NOT_LOADED;
    fn mpv_wait_event(ctx: *mut mpv_handle, timeout: c_double) -> *mut mpv_event = (&raw const SHUTDOWN.0).cast_mut();
    fn mpv_get_time_us(ctx: *mut mpv_handle) -> i64 = 0;
    fn mpv_render_context_create(res: *mut *mut mpv_render_context, mpv: *mut mpv_handle, params: *mut mpv_render_param) -> c_int = NOT_LOADED;
    fn mpv_render_context_set_update_callback(ctx: *mut mpv_render_context, callback: Option<unsafe extern "C" fn(*mut c_void)>, callback_ctx: *mut c_void) = ();
    fn mpv_render_context_update(ctx: *mut mpv_render_context) -> u64 = 0;
    fn mpv_render_context_render(ctx: *mut mpv_render_context, params: *mut mpv_render_param) -> c_int = NOT_LOADED;
    fn mpv_render_context_get_info(ctx: *mut mpv_render_context, param: mpv_render_param) -> c_int = NOT_LOADED;
    fn mpv_render_context_free(ctx: *mut mpv_render_context) = ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_dll_is_an_error_naming_where_it_looked() {
        let dir = std::env::temp_dir().join("mpv-surface-no-libmpv-here");
        let e = load(Some(&dir)).unwrap_err();
        assert!(e.contains("mpv-surface-no-libmpv-here") && e.contains("libmpv-2.dll"), "{e}");
    }

    #[test]
    fn calls_before_libmpv_loads_fail_as_values() {
        if API.get().is_some() {
            return;
        }
        // SAFETY: the unloaded fallbacks touch nothing.
        unsafe {
            assert!(mpv_create().is_null());
            assert_eq!(mpv_initialize(ptr::null_mut()), NOT_LOADED);
            assert_eq!((*mpv_wait_event(ptr::null_mut(), 0.0)).event_id, MPV_EVENT_SHUTDOWN);
            assert_eq!(crate::gl::from_cstr(mpv_error_string(-1)), "libmpv is not loaded");
        }
    }
}
