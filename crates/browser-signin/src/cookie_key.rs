//! Chromium's cookie key on Windows. Chromium keeps an AES-256 key in the user-data folder's
//! `Local State` (`os_crypt.encrypted_key`: base64 of `DPAPI` and a blob only this Windows user
//! can unwrap) and encrypts cookie values (`v10`) with it. The app unwraps it here, in its own
//! process, and hands it to the worker that reads the cookies (the `cookie_key` request field).
//! `v20` values (app-bound encryption) need the browser's own elevation service: they are never
//! read, and the worker says so. On Linux the worker asks the keyring instead and there is no field.

use base64::Engine as _;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use zeroize::{Zeroize, Zeroizing};

/// Chromium's AES-256 cookie key. Secret: `Debug` hides it, and it's cleared when dropped.
pub struct CookieKey([u8; 32]);

impl Drop for CookieKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl CookieKey {
    /// Lowercase hex, for the worker request only.
    fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl fmt::Debug for CookieKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CookieKey(…)")
    }
}

/// Why a profile's cookie key couldn't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieKeyError {
    /// No `Local State` beside the profile (the browser hasn't run there yet).
    NoLocalState,
    /// `Local State` is unreadable or not what Chromium writes.
    BadLocalState,
    /// `Local State` holds no `os_crypt.encrypted_key`.
    NoKey,
    /// Windows refused to unwrap the key for this user (another user's or machine's profile).
    UnprotectFailed,
}

impl CookieKeyError {
    /// The worker's name for it.
    pub fn wire(self) -> &'static str {
        match self {
            CookieKeyError::NoLocalState => "no_local_state",
            CookieKeyError::BadLocalState => "bad_local_state",
            CookieKeyError::NoKey => "no_key",
            CookieKeyError::UnprotectFailed => "unprotect_failed",
        }
    }
}

/// The `cookie_key` request field for the Chromium profile or user-data folder `dir`. None off
/// Windows, where the worker reads the key from the keyring itself.
pub fn cookie_key_field(dir: &Path) -> Option<serde_json::Value> {
    #[cfg(windows)]
    {
        Some(field(&read_key(dir, crate::win::unprotect)))
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// The wire form of a key read.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn field(read: &Result<CookieKey, CookieKeyError>) -> serde_json::Value {
    match read {
        Ok(key) => serde_json::json!({ "kind": "aes256_gcm", "key": key.hex() }),
        Err(e) => {
            static LOGGED: AtomicU8 = AtomicU8::new(0);
            if first_time(&LOGGED, *e) {
                eprintln!("ghost-tv: couldn't read the browser's cookie key from its Local State ({}); the import will say so", e.wire());
            }
            serde_json::json!({ "kind": "unavailable", "reason": e.wire() })
        }
    }
}

/// Whether `e` is new to `logged` (one bit per reason). The sign-in window is asked every couple
/// of seconds and its browser writes `Local State` only once it's up, so each reason logs once.
fn first_time(logged: &AtomicU8, e: CookieKeyError) -> bool {
    let bit = 1 << e as u8;
    logged.fetch_or(bit, Ordering::Relaxed) & bit == 0
}

/// The key for `dir`: its `Local State` (in `dir`, else its parent, the user-data folder of a
/// profile folder), unwrapped with `unprotect`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn read_key(dir: &Path, unprotect: impl FnOnce(&[u8]) -> Result<Vec<u8>, CookieKeyError>) -> Result<CookieKey, CookieKeyError> {
    let path = std::iter::once(dir).chain(dir.parent()).map(|d| d.join("Local State")).find(|p| p.is_file()).ok_or(CookieKeyError::NoLocalState)?;
    let text = std::fs::read_to_string(&path).map_err(|_| CookieKeyError::BadLocalState)?;
    let blob = dpapi_blob(&text)?;
    let key = Zeroizing::new(unprotect(&blob)?);
    <[u8; 32]>::try_from(key.as_slice()).map(CookieKey).map_err(|_| CookieKeyError::BadLocalState)
}

/// The DPAPI blob in a `Local State` file's text.
fn dpapi_blob(local_state: &str) -> Result<Vec<u8>, CookieKeyError> {
    let json: serde_json::Value = serde_json::from_str(local_state).map_err(|_| CookieKeyError::BadLocalState)?;
    let encoded = match json.pointer("/os_crypt/encrypted_key") {
        None => return Err(CookieKeyError::NoKey),
        Some(v) => v.as_str().ok_or(CookieKeyError::BadLocalState)?,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| CookieKeyError::BadLocalState)?;
    bytes.strip_prefix(b"DPAPI").filter(|b| !b.is_empty()).map(<[u8]>::to_vec).ok_or(CookieKeyError::BadLocalState)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch() -> PathBuf {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("ghost-tv-cookie-key-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(dir.join("Default")).expect("mkdir");
        dir
    }

    fn local_state(blob: &[u8]) -> String {
        let encoded = base64::engine::general_purpose::STANDARD.encode([b"DPAPI".as_slice(), blob].concat());
        format!(r#"{{"os_crypt":{{"encrypted_key":"{encoded}","app_bound_encrypted_key":"QVBQQg=="}},"profile":{{}}}}"#)
    }

    /// A stand-in for DPAPI: the "blob" is the key reversed.
    fn fake_unprotect(blob: &[u8]) -> Result<Vec<u8>, CookieKeyError> {
        Ok(blob.iter().rev().copied().collect())
    }

    #[test]
    fn reads_the_key_beside_a_profile_and_hides_it() {
        let dir = scratch();
        let key: Vec<u8> = (0u8..32).collect();
        let blob: Vec<u8> = key.iter().rev().copied().collect();
        std::fs::write(dir.join("Local State"), local_state(&blob)).expect("write");
        let read = read_key(&dir.join("Default"), fake_unprotect).expect("a key");
        assert_eq!(read.hex(), "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        assert_eq!(format!("{read:?}"), "CookieKey(…)");
        // The user-data folder itself (the sign-in window's) works too.
        assert!(read_key(&dir, fake_unprotect).is_ok());
        let wire = field(&Ok(read));
        assert_eq!(wire["kind"], "aes256_gcm");
        assert_eq!(wire["key"].as_str().map(str::len), Some(64));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn says_why_there_is_no_key() {
        let dir = scratch();
        let profile = dir.join("Default");
        assert_eq!(read_key(&profile, fake_unprotect).err(), Some(CookieKeyError::NoLocalState));
        for (text, why) in [
            ("not json", CookieKeyError::BadLocalState),
            (r#"{"profile":{}}"#, CookieKeyError::NoKey),
            (r#"{"os_crypt":{"encrypted_key":42}}"#, CookieKeyError::BadLocalState),
            (r#"{"os_crypt":{"encrypted_key":"%%%"}}"#, CookieKeyError::BadLocalState),
            // Base64 of "XXXXXabc": no DPAPI prefix.
            (r#"{"os_crypt":{"encrypted_key":"WFhYWFhhYmM="}}"#, CookieKeyError::BadLocalState),
        ] {
            std::fs::write(dir.join("Local State"), text).expect("write");
            assert_eq!(read_key(&profile, fake_unprotect).err(), Some(why), "{text}");
        }
        // A key of the wrong length, and DPAPI refusing.
        std::fs::write(dir.join("Local State"), local_state(&[1, 2, 3])).expect("write");
        assert_eq!(read_key(&profile, fake_unprotect).err(), Some(CookieKeyError::BadLocalState));
        assert_eq!(read_key(&profile, |_| Err(CookieKeyError::UnprotectFailed)).err(), Some(CookieKeyError::UnprotectFailed));
        assert_eq!(field(&Err(CookieKeyError::UnprotectFailed)), serde_json::json!({ "kind": "unavailable", "reason": "unprotect_failed" }));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn each_reason_is_logged_once() {
        let logged = AtomicU8::new(0);
        assert!(first_time(&logged, CookieKeyError::NoKey));
        assert!(!first_time(&logged, CookieKeyError::NoKey));
        assert!(first_time(&logged, CookieKeyError::UnprotectFailed));
        assert!(!first_time(&logged, CookieKeyError::UnprotectFailed));
    }

    #[test]
    fn no_field_off_windows() {
        assert_eq!(cookie_key_field(Path::new("/nonexistent")).is_some(), cfg!(windows));
    }

    #[cfg(windows)]
    #[test]
    fn round_trips_a_key_protected_for_this_user() {
        let dir = scratch();
        let key: Vec<u8> = (100u8..132).collect();
        let blob = crate::win::protect(&key).expect("CryptProtectData");
        std::fs::write(dir.join("Local State"), local_state(&blob)).expect("write");
        let read = read_key(&dir.join("Default"), crate::win::unprotect).expect("a key");
        assert_eq!(read.0.as_slice(), key.as_slice());
        let wire = cookie_key_field(&dir.join("Default")).expect("a field on Windows");
        assert_eq!(wire["kind"], "aes256_gcm");
        // Garbage isn't a blob DPAPI accepts.
        assert_eq!(crate::win::unprotect(b"not a dpapi blob").err(), Some(CookieKeyError::UnprotectFailed));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
