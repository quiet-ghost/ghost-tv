//! Chromium's cookie key on Windows. Chromium keeps an AES-256 key in the user-data folder's
//! `Local State` (`os_crypt.encrypted_key`: base64 of `DPAPI` and a blob only this Windows user
//! can unwrap) and encrypts cookie values (`v10`) with it. The app unwraps it here, in its own
//! process, and hands it to the worker that reads the cookies (the `cookie_key` request field).
//! `v20` values (app-bound encryption) need the browser's own elevation service: they are never
//! read, and the worker says so. On Linux the worker asks the keyring instead and there is no field.
//!
//! The key is read once per import or sign-in window ([`CookieKeyLoad`]), on a thread of its own:
//! the file read and DPAPI never run on the UI thread, and the requests only carry the result.

use base64::Engine as _;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

/// Chromium's AES-256 cookie key. Secret: `Debug` hides it, and it's cleared when dropped.
pub struct CookieKey([u8; 32]);

impl Drop for CookieKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl From<[u8; 32]> for CookieKey {
    fn from(bytes: [u8; 32]) -> Self {
        CookieKey(bytes)
    }
}

impl CookieKey {
    /// Lowercase hex, for the worker request only. Built in one allocation of its final size, so
    /// the caller can clear the only copy.
    fn hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut hex = String::with_capacity(64);
        for b in self.0.iter() {
            hex.push(char::from(DIGITS[usize::from(b >> 4)]));
            hex.push(char::from(DIGITS[usize::from(b & 0x0f)]));
        }
        hex
    }
}

impl fmt::Debug for CookieKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CookieKey(…)")
    }
}

/// What a request tells the worker about a profile's cookie key (its `cookie_key` field): the
/// key, or why there's none. Secret: `Debug` hides the key; clones share it, cleared when the last
/// one drops.
#[derive(Clone)]
pub enum CookieKeyField {
    Key(Arc<CookieKey>),
    Unavailable(CookieKeyError),
}

impl CookieKeyField {
    /// The wire form. No file or OS access. Secret: the key's hex is moved into the value, its
    /// only copy; whoever sends it clears that string once it's written (`/key`).
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            CookieKeyField::Key(key) => {
                let mut fields = serde_json::Map::new();
                fields.insert("kind".to_owned(), serde_json::Value::from("aes256_gcm"));
                fields.insert("key".to_owned(), serde_json::Value::String(key.hex()));
                serde_json::Value::Object(fields)
            }
            CookieKeyField::Unavailable(e) => serde_json::json!({ "kind": "unavailable", "reason": e.wire() }),
        }
    }
}

impl fmt::Debug for CookieKeyField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CookieKeyField::Key(_) => f.write_str("Key(…)"),
            CookieKeyField::Unavailable(e) => f.debug_tuple("Unavailable").field(e).finish(),
        }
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

/// How long a sign-in window's key read waits before trying again while its browser hasn't
/// written the key yet.
#[cfg_attr(not(windows), allow(dead_code))]
const RETRY: Duration = Duration::from_millis(500);

/// What the reading thread reports. The key crosses the channel behind an `Arc`, so its bytes
/// aren't copied into the channel's buffer.
enum Progress {
    /// Not there yet (the sign-in window's browser is starting): read again shortly.
    Retrying(CookieKeyError),
    Done(Result<Arc<CookieKey>, CookieKeyError>),
}

/// A profile's cookie key, read once on a thread of its own. Dropping it stops a read that's
/// still waiting for the browser to write the key.
pub struct CookieKeyLoad {
    /// None once the read has finished.
    progress: Option<mpsc::Receiver<Progress>>,
    /// Why the last try found no key, while it's tried again.
    latest: Option<CookieKeyError>,
    done: Option<CookieKeyField>,
    stop: Arc<AtomicBool>,
}

impl CookieKeyLoad {
    /// For an import from the Chromium profile `dir`: one read; `wake` runs once it's done.
    /// None off Windows, where the worker reads the key from the keyring itself.
    pub fn import(dir: &Path, wake: impl FnOnce() + Send + 'static) -> Option<Self> {
        #[cfg(windows)]
        {
            Some(Self::spawn(dir.to_path_buf(), |d| read_key(d, crate::win::unprotect), None, wake))
        }
        #[cfg(not(windows))]
        {
            let _ = (dir, wake);
            None
        }
    }

    /// For the sign-in window's user-data folder `dir`: its browser writes `Local State` only once
    /// it's up, so a missing file or key is read again until it's there, for as long as the
    /// window may stay open. None off Windows.
    pub fn sign_in(dir: &Path) -> Option<Self> {
        #[cfg(windows)]
        {
            Some(Self::spawn(dir.to_path_buf(), |d| read_key(d, crate::win::unprotect), Some(RETRY), || {}))
        }
        #[cfg(not(windows))]
        {
            let _ = dir;
            None
        }
    }

    /// Reads with `read` on a thread; `retry`: the pause between tries while the key isn't there.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn spawn(
        dir: PathBuf,
        read: impl Fn(&Path) -> Result<CookieKey, CookieKeyError> + Send + 'static,
        retry: Option<Duration>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Self {
        let (tx, progress) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            let mut latest = None;
            let result = loop {
                match (read(&dir), retry) {
                    (Err(e @ (CookieKeyError::NoLocalState | CookieKeyError::NoKey)), Some(pause)) if started.elapsed() < crate::TIMEOUT => {
                        if latest != Some(e) {
                            latest = Some(e);
                            tx.send(Progress::Retrying(e)).ok();
                        }
                        std::thread::sleep(pause);
                        if stopped.load(Ordering::Relaxed) {
                            return;
                        }
                    }
                    (result, _) => break result.map(Arc::new),
                }
            };
            if let Err(e) = &result {
                static LOGGED: AtomicU8 = AtomicU8::new(0);
                if first_time(&LOGGED, *e) {
                    eprintln!("ghost-tv: couldn't read the browser's cookie key from its Local State ({}); the read will say so", e.wire());
                }
            }
            if tx.send(Progress::Done(result)).is_ok() {
                wake();
            }
        });
        Self { progress: Some(progress), latest: None, done: None, stop }
    }

    /// The key, or why there's none, once the read has finished; None while it's still reading.
    pub fn get(&mut self) -> Option<CookieKeyField> {
        while let Some(rx) = &self.progress {
            match rx.try_recv() {
                Ok(Progress::Retrying(e)) => self.latest = Some(e),
                Ok(Progress::Done(result)) => {
                    self.done = Some(result.map_or_else(CookieKeyField::Unavailable, CookieKeyField::Key));
                    self.progress = None;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The thread ended without an answer (it gave up waiting): what it last saw.
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.done = Some(CookieKeyField::Unavailable(self.latest.unwrap_or(CookieKeyError::NoLocalState)));
                    self.progress = None;
                }
            }
        }
        self.done.clone()
    }

    /// What to tell the worker now, for a last read that can't wait: the key, else why it isn't
    /// read yet.
    pub fn now(&mut self) -> CookieKeyField {
        self.get().unwrap_or(CookieKeyField::Unavailable(self.latest.unwrap_or(CookieKeyError::NoLocalState)))
    }
}

impl Drop for CookieKeyLoad {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Whether `e` is new to `logged` (one bit per reason), so each reason logs once per run.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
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
        let field = CookieKeyField::Key(Arc::new(read));
        assert_eq!(format!("{field:?}"), "Key(…)");
        let wire = field.to_json();
        assert_eq!(wire["kind"], "aes256_gcm");
        assert_eq!(wire["key"], "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// Polls `load` until its read has finished, for at most a few seconds.
    fn finished(load: &mut CookieKeyLoad) -> Option<CookieKeyField> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(field) = load.get() {
                return Some(field);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn a_sign_in_reads_the_key_once_it_is_written_and_only_once() {
        let dir = scratch();
        let unwrapped = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = unwrapped.clone();
        let (woke_tx, woke) = mpsc::channel();
        let read = move |d: &Path| {
            read_key(d, |blob| {
                counted.fetch_add(1, Ordering::SeqCst);
                fake_unprotect(blob)
            })
        };
        let mut load = CookieKeyLoad::spawn(dir.clone(), read, Some(Duration::from_millis(5)), move || {
            woke_tx.send(()).ok();
        });
        // The browser hasn't written Local State yet: still reading, and a last read says why.
        std::thread::sleep(Duration::from_millis(50));
        assert!(load.get().is_none());
        assert!(matches!(load.now(), CookieKeyField::Unavailable(CookieKeyError::NoLocalState)));
        let key: Vec<u8> = (0u8..32).collect();
        std::fs::write(dir.join("Local State"), local_state(&key.iter().rev().copied().collect::<Vec<_>>())).expect("write");
        assert!(matches!(finished(&mut load), Some(CookieKeyField::Key(_))));
        assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok(), "woken once read");
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(load.get(), Some(CookieKeyField::Key(_))));
        assert_eq!(unwrapped.load(Ordering::SeqCst), 1, "unwrapped once, not per ask");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn an_import_reads_once_and_says_why_there_is_no_key() {
        let dir = scratch();
        let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = tries.clone();
        let read = move |d: &Path| {
            counted.fetch_add(1, Ordering::SeqCst);
            read_key(d, fake_unprotect)
        };
        let mut load = CookieKeyLoad::spawn(dir.join("Default"), read, None, || {});
        assert!(matches!(finished(&mut load), Some(CookieKeyField::Unavailable(CookieKeyError::NoLocalState))));
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        // A key Windows won't unwrap isn't retried, even for a sign-in window.
        std::fs::write(dir.join("Local State"), local_state(&[1; 32])).expect("write");
        let mut refused = CookieKeyLoad::spawn(dir.clone(), |d| read_key(d, |_| Err(CookieKeyError::UnprotectFailed)), Some(Duration::from_millis(5)), || {});
        assert!(matches!(finished(&mut refused), Some(CookieKeyField::Unavailable(CookieKeyError::UnprotectFailed))));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn nothing_to_read_off_windows() {
        assert_eq!(CookieKeyLoad::import(Path::new("/nonexistent"), || {}).is_some(), cfg!(windows));
        assert_eq!(CookieKeyLoad::sign_in(Path::new("/nonexistent")).is_some(), cfg!(windows));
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
        assert_eq!(
            CookieKeyField::Unavailable(CookieKeyError::UnprotectFailed).to_json(),
            serde_json::json!({ "kind": "unavailable", "reason": "unprotect_failed" })
        );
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

    #[cfg(windows)]
    #[test]
    fn round_trips_a_key_protected_for_this_user() {
        let dir = scratch();
        let key: Vec<u8> = (100u8..132).collect();
        let blob = crate::win::protect(&key).expect("CryptProtectData");
        std::fs::write(dir.join("Local State"), local_state(&blob)).expect("write");
        let read = read_key(&dir.join("Default"), crate::win::unprotect).expect("a key");
        assert_eq!(read.0.as_slice(), key.as_slice());
        let mut load = CookieKeyLoad::import(&dir.join("Default"), || {}).expect("a read on Windows");
        assert!(matches!(finished(&mut load), Some(CookieKeyField::Key(_))));
        // Garbage isn't a blob DPAPI accepts.
        assert_eq!(crate::win::unprotect(b"not a dpapi blob").err(), Some(CookieKeyError::UnprotectFailed));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
