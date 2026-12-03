//! The Windows calls std has no safe API for: DPAPI, to unwrap Chromium's cookie key for the
//! signed-in user, and the registry's App Paths, to find installed browsers.

use crate::cookie_key::CookieKeyError;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroize;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData};
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

/// DPAPI's output: a buffer the call allocated, freed with `LocalFree` when dropped.
struct LocalBlob(CRYPT_INTEGER_BLOB);

impl LocalBlob {
    fn empty() -> Self {
        Self(CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() })
    }

    fn bytes(&mut self) -> &mut [u8] {
        if self.0.pbData.is_null() {
            return &mut [];
        }
        // SAFETY: DPAPI set `pbData` to a buffer of `cbData` bytes it allocated, alive until drop
        // and only reached through this `&mut self`.
        unsafe { std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for LocalBlob {
    fn drop(&mut self) {
        // It can hold the unwrapped key: cleared before the memory goes back.
        self.bytes().zeroize();
        if !self.0.pbData.is_null() {
            // SAFETY: `pbData` came from DPAPI's LocalAlloc and is freed once, here.
            unsafe { LocalFree(self.0.pbData.cast()) };
        }
    }
}

fn input(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB, CookieKeyError> {
    let len = u32::try_from(data.len()).map_err(|_| CookieKeyError::BadLocalState)?;
    // DPAPI only reads its input; the pointer is `*mut` in the struct's declaration.
    Ok(CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr().cast_mut() })
}

/// Unwraps a blob DPAPI protected for the current user, without UI.
pub fn unprotect(blob: &[u8]) -> Result<Vec<u8>, CookieKeyError> {
    let data = input(blob)?;
    let mut out = LocalBlob::empty();
    // SAFETY: `data` points at `blob`, alive for the call; the optional pointers are null, which
    // the API allows; `out.0` receives a buffer `LocalBlob` frees.
    let ok = unsafe {
        CryptUnprotectData(&data, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out.0)
    };
    if ok == 0 {
        // Logged once: the sign-in window's profile is asked every couple of seconds.
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            eprintln!("ghost-tv: Windows couldn't unprotect the browser's cookie key: {}", std::io::Error::last_os_error());
        }
        return Err(CookieKeyError::UnprotectFailed);
    }
    Ok(out.bytes().to_vec())
}

/// Protects `data` for the current user, as Chromium does, for the round-trip test.
#[cfg(test)]
pub fn protect(data: &[u8]) -> Result<Vec<u8>, CookieKeyError> {
    use windows_sys::Win32::Security::Cryptography::CryptProtectData;
    let data = input(data)?;
    let mut out = LocalBlob::empty();
    // SAFETY: as in `unprotect`: `data` is alive for the call, optional pointers null, `out.0`
    // receives a buffer `LocalBlob` frees.
    let ok = unsafe {
        CryptProtectData(&data, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out.0)
    };
    if ok == 0 { Err(CookieKeyError::UnprotectFailed) } else { Ok(out.bytes().to_vec()) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The registry's App Paths entry for `exe` (current user first, then the machine): the path
/// installers register for it, without quotes.
pub fn app_path(exe: &str) -> Option<PathBuf> {
    let key = wide(&format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}"));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| default_value(root, &key))
}

/// A key's default string value. `RRF_RT_REG_SZ` also takes `REG_EXPAND_SZ` values, expanded
/// (asking for `RRF_RT_REG_EXPAND_SZ` itself would need `RRF_NOEXPAND`).
fn default_value(root: HKEY, key: &[u16]) -> Option<PathBuf> {
    let flags = RRF_RT_REG_SZ;
    let mut size: u32 = 0;
    // SAFETY: `key` is NUL-terminated and alive for the call; a null value name means the
    // default value; with a null buffer the call only writes the size it needs to `size`.
    let status = unsafe { RegGetValueW(root, key.as_ptr(), std::ptr::null(), flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) };
    if status != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: as above, and `buf` holds `size` bytes for the call to fill.
    let status = unsafe { RegGetValueW(root, key.as_ptr(), std::ptr::null(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16(&buf[..len]).ok()?;
    let text = text.trim().trim_matches('"');
    (!text.is_empty()).then(|| PathBuf::from(text))
}
