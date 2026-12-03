//! Sessions in the OS credential store (the Secret Service on Linux, Credential Manager on
//! Windows): the YouTube session cookie, the Twitch tokens and the Twitch web session, each in its
//! own entry; the shell's `ghost_kernel::Vault` ([`Keyring`]). Read and written on a thread: the
//! store's round trips don't belong on the UI thread.
//!
//! The slots below are every entry the viewer keeps; their service names are the entries' names
//! in the store (Credential Manager's "target"), so anything else that reads them uses these.
//! On Windows a secret larger than an entry holds is split into parts ([`split`]).

mod split;

use ghost_kernel::host::VAULT_STORE;
use ghost_kernel::{Pending, VaultError, VaultKey};
use rune::Waker;
use rune::credentials::Credentials;
use rune::credentials::CredentialError;
use split::{Outcome, SplitError};
use std::fmt;
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError, mpsc};

/// One keyring entry.
pub type Slot = VaultKey;

pub const YOUTUBE: Slot = Slot { service: "ghost-tv.youtube-session", account: "youtube", what: "YouTube sign-in" };
/// The Twitch account's tokens (JSON; `twitch_core::helix::Tokens`), handed to the Twitch module.
pub const TWITCH: Slot = Slot { service: "ghost-tv.twitch-session", account: "twitch", what: "Twitch sign-in" };
/// The twitch.tv web session Streamlink plays with (JSON; `twitch_core::web::Session`).
pub const TWITCH_WEB: Slot = Slot { service: "ghost-tv.twitch-web-session", account: "twitch-web", what: "Twitch web session" };

/// The OS keyring as the shell's [`ghost_kernel::Vault`]: what modules read and write secrets
/// through.
pub struct Keyring;

impl ghost_kernel::Vault for Keyring {
    fn load(&self, key: VaultKey, waker: Waker) -> Pending<Result<Option<String>, VaultError>> {
        Pending::spawn(waker, move || read(key, None))
    }

    fn save(&self, key: VaultKey, secret: String) {
        save_slot(key, secret);
    }

    fn clear(&self, key: VaultKey) {
        clear_slot(key);
    }
}
/// Where builds before the rename kept the YouTube session; moved over on first read.
const OLD_YOUTUBE_SERVICE: &str = "streamlink-yt-gui.youtube-session";

/// The OS keyring. Unit tests get an empty in-memory store instead, so signing out in a test
/// never deletes the sessions saved on the machine running it; so does a debug run with
/// `GHOST_TV_KEYRING=memory` (`ghost_kernel::host::keyring_in_memory`), one store for the run.
fn store() -> Credentials {
    static RUN: LazyLock<Option<Credentials>> = LazyLock::new(|| ghost_kernel::host::keyring_in_memory().then(Credentials::memory));
    match &*RUN {
        _ if cfg!(test) => Credentials::memory(),
        Some(memory) => memory.clone(),
        None => Credentials::system(),
    }
}

/// The largest secret one entry holds: Credential Manager's limit on Windows (the in-memory
/// store keeps it too, so a test or `GHOST_TV_KEYRING=memory` run splits as a real one would).
const LIMIT: Option<usize> = if cfg!(windows) { Some(split::BLOB_LIMIT) } else { None };

/// One store operation at a time in this process, so two saves of a slot never interleave their
/// parts and a read never sees a save half done.
fn exclusive() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The stored YouTube cookie header, if any; delivered through the receiver, then `waker` runs.
pub fn load(waker: Waker) -> mpsc::Receiver<Result<Option<String>, String>> {
    load_slot(YOUTUBE, Some(OLD_YOUTUBE_SERVICE), waker)
}

pub fn save(cookie: String) {
    save_slot(YOUTUBE, cookie);
}

pub fn clear() {
    clear_slot(YOUTUBE);
}

/// The slot's secret, if any (moving it over from `old`, an earlier service name).
pub fn load_slot(slot: Slot, old: Option<&'static str>, waker: Waker) -> mpsc::Receiver<Result<Option<String>, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        tx.send(read(slot, old).map_err(|e| e.to_string())).ok();
        waker();
    });
    rx
}

/// The slot's secret, read now (on the calling thread: a round trip to the store).
fn read(slot: Slot, old: Option<&'static str>) -> Result<Option<String>, VaultError> {
    read_in(&store(), LIMIT, slot, old)
}

fn read_in(store: &dyn split::Entries, limit: Option<usize>, slot: Slot, old: Option<&'static str>) -> Result<Option<String>, VaultError> {
    let _one = exclusive();
    let read = |service: &str| {
        split::read(store, service)
            .map_err(|e| VaultError { what: slot.what, detail: detail(&e) })
            .map(|secret| secret.and_then(|s| String::from_utf8(s).ok()))
    };
    match (read(slot.service), old) {
        (Ok(None), Some(old)) => read(old).inspect(|found| {
            if let Some(secret) = found
                && split::write(store, slot.service, slot.account, secret.as_bytes(), limit).is_ok()
            {
                store.delete(old).ok();
            }
        }),
        (other, _) => other,
    }
}

/// A store error as the read error's detail: Rune's own variant names, as before, for errors
/// from the store.
fn detail(e: &SplitError) -> String {
    match e {
        SplitError::Store(e) => format!("{e:?}"),
        other => other.to_string(),
    }
}

pub fn save_slot(slot: Slot, secret: String) {
    std::thread::spawn(move || {
        let result = save_in(&store(), LIMIT, slot, &secret);
        report(|r| r.saved(slot, result));
    });
}

pub fn clear_slot(slot: Slot) {
    std::thread::spawn(move || {
        let result = clear_in(&store(), LIMIT, slot);
        report(|r| r.cleared(result));
    });
}

fn save_in(store: &dyn split::Entries, limit: Option<usize>, slot: Slot, secret: &str) -> Result<(), WriteError> {
    let _one = exclusive();
    match split::write(store, slot.service, slot.account, secret.as_bytes(), limit) {
        Ok(Outcome::Clean) => Ok(()),
        Ok(Outcome::Leftovers(e)) => {
            // Saved; the parts left behind are never read and go with the next save or sign-out.
            eprintln!("ghost-tv: the {} was saved, but parts of an earlier save couldn't be removed ({e}).", slot.what);
            Ok(())
        }
        Err(cause) => Err(WriteError::Save { slot, cause }),
    }
}

fn clear_in(store: &dyn split::Entries, limit: Option<usize>, slot: Slot) -> Result<(), WriteError> {
    let _one = exclusive();
    match split::delete(store, slot.service, limit) {
        Ok(Outcome::Clean) => Ok(()),
        Ok(Outcome::Leftovers(cause)) => Err(WriteError::Leftovers { slot, cause }),
        Err(cause) => Err(WriteError::Clear { slot, cause }),
    }
}

/// A secret that couldn't be saved or removed. Its message names the secret and says what still
/// works; it never holds the secret itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    Save { slot: Slot, cause: SplitError },
    /// The slot's entry is still there: the next launch signs in with it.
    Clear { slot: Slot, cause: SplitError },
    /// Signed out (the slot's entry is gone), but some of its parts are left.
    Leftovers { slot: Slot, cause: CredentialError },
}

impl WriteError {
    fn slot(&self) -> Slot {
        match self {
            Self::Save { slot, .. } | Self::Clear { slot, .. } | Self::Leftovers { slot, .. } => *slot,
        }
    }
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Save { slot, cause } => write!(
                f,
                "Your {} couldn't be saved to {VAULT_STORE} ({cause}). Playback still works and you stay signed in until ghost-tv closes; next launch it will ask you to sign in again.",
                slot.what
            ),
            Self::Clear { slot, cause } => write!(
                f,
                "Your {} couldn't be removed from {VAULT_STORE} ({cause}). You're signed out until ghost-tv closes, but the next launch signs in with it again; to stay signed out, delete the entry named {} in {VAULT_STORE}.",
                slot.what, slot.service
            ),
            Self::Leftovers { slot, cause } => write!(
                f,
                "You're signed out of your {}, but some of its saved data is still in {VAULT_STORE} ({cause}). It's removed on the next sign-in or sign-out; to remove it now, delete the entries named {}.part-* in {VAULT_STORE}.",
                slot.what, slot.service
            ),
        }
    }
}

impl std::error::Error for WriteError {}

/// A failed save or sign-out for the window: every one is reported; `toast` only for the first of
/// its kind for its slot, so a store that stays down doesn't toast on every renewed session.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub error: WriteError,
    pub toast: bool,
}

/// Failures waiting for the window, and which (slot, kind) already toasted this run.
#[derive(Default)]
struct Reports {
    failed: Vec<Failure>,
    toasted: Vec<(&'static str, std::mem::Discriminant<WriteError>)>,
}

impl Reports {
    /// A save of `slot` ended; one that worked lets the slot's failures toast again.
    fn saved(&mut self, slot: Slot, result: Result<(), WriteError>) -> bool {
        if result.is_ok() {
            self.toasted.retain(|(service, _)| *service != slot.service);
        }
        self.cleared(result)
    }

    fn cleared(&mut self, result: Result<(), WriteError>) -> bool {
        let Err(error) = result else { return false };
        let key = (error.slot().service, std::mem::discriminant(&error));
        let toast = !self.toasted.contains(&key);
        if toast {
            self.toasted.push(key);
        }
        self.failed.push(Failure { error, toast });
        true
    }

    fn take(&mut self) -> Vec<Failure> {
        std::mem::take(&mut self.failed)
    }
}

static REPORTS: Mutex<Reports> = Mutex::new(Reports { failed: Vec::new(), toasted: Vec::new() });
static WAKER: OnceLock<Waker> = OnceLock::new();

fn reports() -> std::sync::MutexGuard<'static, Reports> {
    REPORTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wakes the window when a save or sign-out fails, so [`take_failures`] shows it soon.
pub fn wake_on_failure(waker: Waker) {
    WAKER.set(waker).ok();
}

/// Saves and sign-outs that failed since the last call.
pub fn take_failures() -> Vec<Failure> {
    reports().take()
}

fn report(record: impl FnOnce(&mut Reports) -> bool) {
    let failed = {
        let mut reports = reports();
        let failed = record(&mut reports);
        if failed && let Some(f) = reports.failed.last() {
            eprintln!("ghost-tv: {}", f.error);
        }
        failed
    };
    if failed && let Some(waker) = WAKER.get() {
        waker();
    }
}

#[cfg(test)]
mod tests {
    use super::split::tests::Fake;
    use super::split::{BLOB_LIMIT, MAX_PARTS};
    use super::*;

    const WINDOWS: Option<usize> = Some(BLOB_LIMIT);

    /// A YouTube cookie header of `len` bytes.
    fn cookie(len: usize) -> String {
        let mut c = String::from("SAPISID=abc; LOGIN_INFO=");
        while c.len() < len {
            c.push('x');
        }
        c
    }

    #[test]
    fn every_slot_has_its_own_ghost_tv_entry() {
        let slots = [YOUTUBE, TWITCH, TWITCH_WEB];
        for s in slots {
            assert!(s.service.starts_with("ghost-tv."), "{}", s.service);
            // No slot's name could be taken for another slot's part.
            assert!(slots.iter().all(|o| o == &s || !o.service.starts_with(&format!("{}.part-", s.service))));
        }
        assert_eq!(slots.map(|s| s.service), ["ghost-tv.youtube-session", "ghost-tv.twitch-session", "ghost-tv.twitch-web-session"]);
    }

    #[test]
    fn a_youtube_session_larger_than_an_entry_saves_and_reads_back_on_windows() {
        for len in [BLOB_LIMIT - 1, BLOB_LIMIT, BLOB_LIMIT + 1, 4_000, 65_536] {
            let fake = Fake::default();
            let c = cookie(len);
            assert_eq!(save_in(&fake, WINDOWS, YOUTUBE, &c), Ok(()));
            assert_eq!(read_in(&fake, WINDOWS, YOUTUBE, None), Ok(Some(c)), "{len} bytes");
        }
    }

    #[test]
    fn without_a_limit_each_slot_stays_one_entry_under_its_name() {
        let fake = Fake::default();
        assert_eq!(save_in(&fake, None, YOUTUBE, &cookie(6_000)), Ok(()));
        assert_eq!(save_in(&fake, None, TWITCH, r#"{"access_token":"a","refresh_token":"r"}"#), Ok(()));
        let names: Vec<String> = fake.map.borrow().keys().cloned().collect();
        assert_eq!(names, ["ghost-tv.twitch-session", "ghost-tv.youtube-session"]);
        assert_eq!(fake.map.borrow()["ghost-tv.youtube-session"], cookie(6_000).into_bytes());
    }

    #[test]
    fn sign_out_leaves_no_youtube_entries_and_keeps_twitch() {
        let fake = Fake::default();
        save_in(&fake, WINDOWS, YOUTUBE, &cookie(9_000)).expect("saved");
        save_in(&fake, WINDOWS, TWITCH, "{}").expect("saved");
        assert_eq!(clear_in(&fake, WINDOWS, YOUTUBE), Ok(()));
        let names: Vec<String> = fake.map.borrow().keys().cloned().collect();
        assert_eq!(names, ["ghost-tv.twitch-session"]);
        assert_eq!(read_in(&fake, WINDOWS, YOUTUBE, None), Ok(None));
    }

    #[test]
    fn a_failed_save_names_the_secret_says_playback_works_and_keeps_the_old_one() {
        let fake = Fake::default();
        let old = cookie(3_000);
        save_in(&fake, WINDOWS, YOUTUBE, &old).expect("saved");
        fake.fail_write.set(Some(4));
        let secret = cookie(7_000);
        let e = save_in(&fake, WINDOWS, YOUTUBE, &secret).expect_err("the first write fails");
        assert_eq!(e, WriteError::Save { slot: YOUTUBE, cause: SplitError::Store(CredentialError::Failed("CredWriteW failed (1312)".into())) });
        let message = e.to_string();
        assert_eq!(
            message,
            format!(
                "Your YouTube sign-in couldn't be saved to {VAULT_STORE} (credential store failed: CredWriteW failed (1312)). Playback still works and you stay signed in until ghost-tv closes; next launch it will ask you to sign in again."
            )
        );
        assert_no_secret(&e);
        assert_eq!(read_in(&fake, WINDOWS, YOUTUBE, None), Ok(Some(old)));
    }

    /// Neither the message nor `Debug` shows any of the test cookie.
    fn assert_no_secret(e: &WriteError) {
        for shown in [e.to_string(), format!("{e:?}")] {
            assert!(!shown.contains("LOGIN_INFO") && !shown.contains("SAPISID") && !shown.contains("xxxx"), "{shown}");
        }
    }

    #[test]
    fn a_session_too_large_to_keep_says_so() {
        let fake = Fake::default();
        let bytes = MAX_PARTS * BLOB_LIMIT + 1;
        let e = save_in(&fake, WINDOWS, YOUTUBE, &cookie(bytes)).expect_err("too large");
        assert!(e.to_string().starts_with(&format!(
            "Your YouTube sign-in couldn't be saved to {VAULT_STORE} (it is {bytes} bytes, more than the 81920 it can keep). Playback still works"
        )));
    }

    #[test]
    fn a_sign_out_that_cant_remove_the_entry_says_the_next_launch_signs_in_again() {
        let fake = Fake::default();
        save_in(&fake, WINDOWS, YOUTUBE, &cookie(6_000)).expect("saved");
        fake.fail_delete.set(true);
        let e = clear_in(&fake, WINDOWS, YOUTUBE).expect_err("delete fails");
        assert_eq!(e, WriteError::Clear { slot: YOUTUBE, cause: SplitError::Store(CredentialError::Denied) });
        assert_eq!(
            e.to_string(),
            format!(
                "Your YouTube sign-in couldn't be removed from {VAULT_STORE} (access to the credential store was denied). You're signed out until ghost-tv closes, but the next launch signs in with it again; to stay signed out, delete the entry named ghost-tv.youtube-session in {VAULT_STORE}."
            )
        );
        assert_no_secret(&e);
    }

    #[test]
    fn a_sign_out_that_leaves_parts_says_you_are_signed_out_and_names_them() {
        let fake = Fake::default();
        save_in(&fake, WINDOWS, YOUTUBE, &cookie(6_000)).expect("saved");
        fake.fail_part_delete.set(true);
        let e = clear_in(&fake, WINDOWS, YOUTUBE).expect_err("parts stay");
        assert_eq!(e, WriteError::Leftovers { slot: YOUTUBE, cause: CredentialError::Denied });
        assert_eq!(
            e.to_string(),
            format!(
                "You're signed out of your YouTube sign-in, but some of its saved data is still in {VAULT_STORE} (access to the credential store was denied). It's removed on the next sign-in or sign-out; to remove it now, delete the entries named ghost-tv.youtube-session.part-* in {VAULT_STORE}."
            )
        );
        assert_no_secret(&e);
        assert_eq!(read_in(&fake, WINDOWS, YOUTUBE, None), Ok(None), "signed out for good");
    }

    #[test]
    fn a_damaged_split_session_reads_as_an_error_not_a_session() {
        let fake = Fake::default();
        save_in(&fake, WINDOWS, YOUTUBE, &cookie(6_000)).expect("saved");
        fake.map.borrow_mut().remove("ghost-tv.youtube-session.part-a2");
        let e = read_in(&fake, WINDOWS, YOUTUBE, None).expect_err("damaged");
        assert_eq!(e.detail, "one of its parts is missing");
    }

    /// A read error ends in a signed-out notice, never a sign-out that clears the store (see
    /// `app::poll_catalog` and twitch-core's `restored`), so a newer build's session survives.
    #[test]
    fn a_session_saved_by_a_newer_ghost_tv_reads_as_an_error_and_is_kept() {
        let fake = Fake::default();
        fake.map.borrow_mut().insert(YOUTUBE.service.into(), b"ghost-tv-split v2 a 3 7000 abc".to_vec());
        let e = read_in(&fake, WINDOWS, YOUTUBE, Some(OLD_YOUTUBE_SERVICE)).expect_err("a newer layout");
        assert_eq!(
            e.to_string(),
            format!(
                "The saved YouTube sign-in couldn't be read from {VAULT_STORE} (a newer ghost-tv saved it, and it is left as it is; update ghost-tv to use it, or sign in again). Sign in again."
            )
        );
        assert_eq!(fake.map.borrow().len(), 1, "left in place");
    }

    #[test]
    fn an_old_youtube_entry_moves_to_the_new_name() {
        let fake = Fake::default();
        assert_eq!(split::write(&fake, OLD_YOUTUBE_SERVICE, "youtube", b"SID=1", None), Ok(Outcome::Clean));
        assert_eq!(read_in(&fake, None, YOUTUBE, Some(OLD_YOUTUBE_SERVICE)), Ok(Some("SID=1".into())));
        let names: Vec<String> = fake.map.borrow().keys().cloned().collect();
        assert_eq!(names, ["ghost-tv.youtube-session"]);
    }

    fn save_failed(slot: Slot) -> Result<(), WriteError> {
        Err(WriteError::Save { slot, cause: SplitError::Store(CredentialError::Denied) })
    }

    #[test]
    fn a_store_that_stays_down_toasts_once_per_slot_and_kind_until_a_save_works() {
        let mut r = Reports::default();
        let toasts = |r: &mut Reports| r.take().iter().map(|f| f.toast).collect::<Vec<_>>();
        // Renewed sessions keep failing: every failure is reported, the first one toasts.
        for _ in 0..3 {
            assert!(r.saved(YOUTUBE, save_failed(YOUTUBE)));
        }
        assert_eq!(toasts(&mut r), [true, false, false]);
        // Another slot, and another kind for the same slot, toast once of their own.
        assert!(r.saved(TWITCH, save_failed(TWITCH)));
        assert!(r.cleared(Err(WriteError::Clear { slot: YOUTUBE, cause: SplitError::Store(CredentialError::Denied) })));
        assert!(r.saved(TWITCH, save_failed(TWITCH)));
        assert_eq!(toasts(&mut r), [true, true, false]);
        // A save that works re-arms its slot only.
        assert!(!r.saved(YOUTUBE, Ok(())));
        assert!(r.saved(YOUTUBE, save_failed(YOUTUBE)));
        assert!(r.saved(TWITCH, save_failed(TWITCH)));
        assert_eq!(toasts(&mut r), [true, false]);
        // A sign-out that works doesn't.
        assert!(!r.cleared(Ok(())));
        assert!(r.saved(YOUTUBE, save_failed(YOUTUBE)));
        assert_eq!(toasts(&mut r), [false]);
    }

    #[test]
    fn failures_wait_for_the_window_then_go() {
        report(|r| r.saved(TWITCH_WEB, save_failed(TWITCH_WEB)));
        report(|r| r.cleared(Ok(())));
        let is_ours = |f: &Failure| f.error.slot() == TWITCH_WEB;
        assert_eq!(take_failures().iter().filter(|f| is_ours(f)).count(), 1);
        assert_eq!(take_failures().iter().filter(|f| is_ours(f)).count(), 0);
    }

    /// Credential Manager itself: a split secret under a throwaway name is written, read back and
    /// deleted, leaving nothing.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes to this PC's Credential Manager (under a throwaway name it deletes); CI's Windows job runs it with --ignored"]
    fn credential_manager_keeps_a_split_secret_and_deletes_every_part() {
        /// Deletes every name the test may have written, whatever failed.
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let store = Credentials::system();
                for name in split::every_name(&self.0) {
                    store.delete(&name).ok();
                }
            }
        }
        let store = Credentials::system();
        assert!(store.is_persistent(), "the test needs the real Credential Manager, not Rune's in-memory store");
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let service = format!("ghost-tv.test-{}-{nanos}", std::process::id());
        let _cleanup = Cleanup(service.clone());
        let secret = cookie(6_000);
        assert_eq!(split::write(&store, &service, "test", secret.as_bytes(), LIMIT), Ok(Outcome::Clean));
        assert_eq!(split::read(&store, &service), Ok(Some(secret.into_bytes())));
        let small = cookie(100);
        assert_eq!(split::write(&store, &service, "test", small.as_bytes(), LIMIT), Ok(Outcome::Clean));
        assert_eq!(split::read(&store, &service), Ok(Some(small.into_bytes())));
        assert_eq!(split::delete(&store, &service, LIMIT), Ok(Outcome::Clean));
        assert_eq!(split::read(&store, &service), Ok(None));
        for name in split::every_name(&service) {
            assert_eq!(store.read(&name).map(|c| c.is_some()), Ok(false), "{name} is left");
        }
    }
}
