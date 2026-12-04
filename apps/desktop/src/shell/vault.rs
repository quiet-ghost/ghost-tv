//! Sessions in the OS credential store (the Secret Service on Linux, Credential Manager on
//! Windows): the YouTube session cookie, the Twitch tokens and the Twitch web session, each in its
//! own entry; the shell's `ghost_kernel::Vault` ([`Keyring`]). Read and written off the UI thread
//! (the store's round trips don't belong there); writes go through one thread, in the order they
//! were asked for.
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
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError, mpsc};
use zeroize::Zeroizing;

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
    submit(Write::Save(slot, Zeroizing::new(secret)));
}

pub fn clear_slot(slot: Slot) {
    submit(Write::Clear(slot));
}

/// When the app quits (not when its window closes into the tray): waits a moment for the saves
/// and sign-outs asked for so far, so a session renewed or a sign-out just before quitting still
/// reaches the store. One stuck longer (a store waiting on an unlock prompt) ends with the
/// process, leaving the old secret or the new one, never a mix. Waits once per run: a quit can
/// pass more than one quit hook.
pub fn on_quit() {
    static WAITED: AtomicBool = AtomicBool::new(false);
    if !WAITED.swap(true, Ordering::Relaxed) && !WRITER.flush(std::time::Duration::from_secs(1)) {
        eprintln!(
            "ghost-tv: a session save or sign-out was still running at exit and may not have reached {VAULT_STORE}; the next launch uses what it holds."
        );
    }
}

/// Every save and sign-out goes through one writer, so they reach the store in the order they
/// were asked for: the latest wins, and a sign-out after a save always ends signed out.
static WRITER: Writer<fn(Write)> = Writer::new(write_to_store);

fn write_to_store(write: Write) {
    match write.run(&store(), LIMIT) {
        Done::Saved(slot, result) => report(|r| r.saved(slot, result)),
        Done::Cleared(_, result) => report(|r| r.cleared(result)),
    }
}

fn submit(write: Write) {
    #[cfg(test)]
    tests::request(&write);
    if let Err(Unstarted { write, error }) = WRITER.submit(write) {
        // Not a store error, but the store wasn't reached: the message still says what's kept.
        let cause = SplitError::Store(CredentialError::Failed(format!("couldn't start the thread that writes to it: {error}")));
        match write {
            Write::Save(slot, _) => report(|r| r.saved(slot, Err(WriteError::Save { slot, cause }))),
            Write::Clear(slot) => report(|r| r.cleared(Err(WriteError::Clear { slot, cause }))),
        }
    }
}

/// A save or sign-out waiting for the writer. No `Debug`: it holds the secret.
enum Write {
    Save(Slot, Zeroizing<String>),
    Clear(Slot),
}

/// How a [`Write`] went.
#[derive(Debug, PartialEq, Eq)]
enum Done {
    Saved(Slot, Result<(), WriteError>),
    Cleared(Slot, Result<(), WriteError>),
}

impl Write {
    /// Runs the write. A store call that panics is a failed write of its slot, so the writes
    /// queued after it still run.
    fn run(self, store: &dyn split::Entries, limit: Option<usize>) -> Done {
        // A fixed cause, not the panic's message: that could quote what was being written.
        let panicked = || SplitError::Store(CredentialError::Failed("the credential store call stopped unexpectedly".into()));
        match self {
            Self::Save(slot, secret) => Done::Saved(
                slot,
                catch_unwind(AssertUnwindSafe(|| save_in(store, limit, slot, &secret)))
                    .unwrap_or_else(|_| Err(WriteError::Save { slot, cause: panicked() })),
            ),
            Self::Clear(slot) => Done::Cleared(
                slot,
                catch_unwind(AssertUnwindSafe(|| clear_in(store, limit, slot)))
                    .unwrap_or_else(|_| Err(WriteError::Clear { slot, cause: panicked() })),
            ),
        }
    }
}

enum Job {
    Write(Write),
    /// Answered once every job before it is done.
    Mark(mpsc::Sender<()>),
}

/// A write the writer's thread couldn't be started for.
struct Unstarted {
    write: Write,
    error: std::io::Error,
}

/// One thread running writes one at a time, in the order they were submitted. Started on the
/// first write; started again if it ever stopped.
struct Writer<F> {
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    run: F,
}

impl<F: Fn(Write) + Clone + Send + 'static> Writer<F> {
    const fn new(run: F) -> Self {
        Self { jobs: Mutex::new(None), run }
    }

    fn submit(&self, write: Write) -> Result<(), Unstarted> {
        // Held while sending, so two submits are queued in the order they took it.
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        let job = match jobs.as_ref() {
            Some(tx) => match tx.send(Job::Write(write)) {
                Ok(()) => return Ok(()),
                Err(mpsc::SendError(job)) => job,
            },
            None => Job::Write(write),
        };
        let (tx, rx) = mpsc::channel();
        let run = self.run.clone();
        let started = std::thread::Builder::new().name("ghost-tv-vault".into()).spawn(move || {
            for job in rx {
                match job {
                    Job::Write(write) => run(write),
                    Job::Mark(done) => {
                        done.send(()).ok();
                    }
                }
            }
        });
        match started {
            Ok(_) => {
                // The thread holds the receiver until this sender is dropped, so this can't fail.
                tx.send(job).ok();
                *jobs = Some(tx);
                Ok(())
            }
            Err(error) => match job {
                Job::Write(write) => Err(Unstarted { write, error }),
                Job::Mark(_) => Ok(()),
            },
        }
    }

    fn flush(&self, timeout: std::time::Duration) -> bool {
        let (done, wait) = mpsc::channel();
        {
            let jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(tx) = jobs.as_ref() else { return true };
            if tx.send(Job::Mark(done)).is_err() {
                return true;
            }
        }
        wait.recv_timeout(timeout).is_ok()
    }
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
pub(crate) mod tests {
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

    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Condvar};
    use std::time::Duration;

    /// A save or sign-out asked of the vault, by the slot's service name.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Requested {
        Save(&'static str, String),
        Clear(&'static str),
    }

    thread_local! {
        static REQUESTED: RefCell<Vec<Requested>> = const { RefCell::new(Vec::new()) };
    }

    /// Kept per thread, so each test sees only what it asked for.
    pub(super) fn request(write: &Write) {
        let r = match write {
            Write::Save(slot, secret) => Requested::Save(slot.service, secret.as_str().to_owned()),
            Write::Clear(slot) => Requested::Clear(slot.service),
        };
        REQUESTED.with_borrow_mut(|all| all.push(r));
    }

    /// The saves and sign-outs this thread asked for since the last call, in order: the writer
    /// runs them in that order, so the last one for a slot is what the store ends with.
    pub fn requested() -> Vec<Requested> {
        REQUESTED.with_borrow_mut(std::mem::take)
    }

    /// Long enough never to be reached unless the writer is stuck; nothing waits on it to order.
    const STUCK: Duration = Duration::from_secs(20);

    /// A store threads share. While held, each write or delete waits at the door, and the test
    /// can wait until one is there; `fail_next` fails the next one through, `panic_next` panics in
    /// it.
    #[derive(Default)]
    struct Gated {
        map: Mutex<BTreeMap<String, Vec<u8>>>,
        door: Mutex<Door>,
        turn: Condvar,
    }

    #[derive(Default)]
    struct Door {
        held: bool,
        waiting: usize,
        fail_next: bool,
        panic_next: bool,
    }

    impl Gated {
        fn door(&self) -> std::sync::MutexGuard<'_, Door> {
            self.door.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
            self.map.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn pass(&self) -> Result<(), CredentialError> {
            let mut door = self.door();
            door.waiting += 1;
            self.turn.notify_all();
            while door.held {
                door = self.turn.wait(door).unwrap_or_else(PoisonError::into_inner);
            }
            door.waiting -= 1;
            if std::mem::take(&mut door.panic_next) {
                drop(door);
                panic!("the fake store panics");
            }
            if std::mem::take(&mut door.fail_next) { Err(CredentialError::Denied) } else { Ok(()) }
        }

        fn hold(&self) {
            self.door().held = true;
        }

        fn release(&self) {
            self.door().held = false;
            self.turn.notify_all();
        }

        /// Returns once a write or delete is waiting at the held door.
        fn one_waiting(&self) {
            let mut door = self.door();
            while door.waiting == 0 {
                door = self.turn.wait(door).unwrap_or_else(PoisonError::into_inner);
            }
        }

        fn fail_next(&self) {
            self.door().fail_next = true;
        }

        fn panic_next(&self) {
            self.door().panic_next = true;
        }

        fn stored(&self, slot: Slot) -> Option<String> {
            self.map().get(slot.service).map(|s| String::from_utf8_lossy(s).into_owned())
        }
    }

    impl split::Entries for Gated {
        fn read(&self, target: &str) -> Result<Option<Vec<u8>>, CredentialError> {
            Ok(self.map().get(target).cloned())
        }

        fn write(&self, target: &str, _: &str, blob: &[u8]) -> Result<(), CredentialError> {
            self.pass()?;
            self.map().insert(target.to_owned(), blob.to_vec());
            Ok(())
        }

        fn delete(&self, target: &str) -> Result<(), CredentialError> {
            self.pass()?;
            self.map().remove(target);
            Ok(())
        }
    }

    /// A writer onto `store` (one entry per secret, as on Linux), and how each write went, in
    /// the order they ran.
    fn writer(store: &Arc<Gated>) -> (Writer<impl Fn(Write) + Clone + Send + 'static>, mpsc::Receiver<Done>) {
        let (tx, done) = mpsc::channel();
        let store = Arc::clone(store);
        (Writer::new(move |w: Write| {
            tx.send(w.run(&*store, None)).ok();
        }), done)
    }

    fn save(w: &Writer<impl Fn(Write) + Clone + Send + 'static>, slot: Slot, secret: &str) {
        assert!(w.submit(Write::Save(slot, Zeroizing::new(secret.into()))).is_ok());
    }

    fn clear(w: &Writer<impl Fn(Write) + Clone + Send + 'static>, slot: Slot) {
        assert!(w.submit(Write::Clear(slot)).is_ok());
    }

    fn finished(done: &mpsc::Receiver<Done>) -> Vec<Done> {
        done.try_iter().collect()
    }

    #[test]
    fn of_two_saves_the_later_one_is_kept_when_the_first_is_slow() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        store.hold();
        save(&w, YOUTUBE, "SID=old");
        store.one_waiting();
        save(&w, YOUTUBE, "SID=new");
        store.release();
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(YOUTUBE).as_deref(), Some("SID=new"));
        assert_eq!(finished(&done), [Done::Saved(YOUTUBE, Ok(())), Done::Saved(YOUTUBE, Ok(()))]);
    }

    #[test]
    fn a_sign_out_after_a_slow_save_ends_signed_out() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        store.hold();
        save(&w, YOUTUBE, "SID=1");
        store.one_waiting();
        clear(&w, YOUTUBE);
        store.release();
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(YOUTUBE), None);
        assert!(store.map().is_empty());
        assert_eq!(finished(&done), [Done::Saved(YOUTUBE, Ok(())), Done::Cleared(YOUTUBE, Ok(()))]);
    }

    #[test]
    fn a_save_after_a_slow_sign_out_is_kept() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        save(&w, TWITCH, "{}");
        assert!(w.flush(STUCK));
        store.hold();
        clear(&w, TWITCH);
        store.one_waiting();
        save(&w, TWITCH, r#"{"access_token":"a"}"#);
        store.release();
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(TWITCH).as_deref(), Some(r#"{"access_token":"a"}"#));
        assert_eq!(finished(&done), [Done::Saved(TWITCH, Ok(())), Done::Cleared(TWITCH, Ok(())), Done::Saved(TWITCH, Ok(()))]);
    }

    #[test]
    fn another_slot_waits_only_for_the_write_in_progress() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        store.hold();
        save(&w, YOUTUBE, "SID=1");
        store.one_waiting();
        save(&w, TWITCH_WEB, r#"{"auth_token":"t"}"#);
        clear(&w, TWITCH);
        // One store operation at a time: nothing else has run while the first is held.
        assert!(store.map().is_empty());
        assert!(finished(&done).is_empty());
        store.release();
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(YOUTUBE).as_deref(), Some("SID=1"));
        assert_eq!(store.stored(TWITCH_WEB).as_deref(), Some(r#"{"auth_token":"t"}"#));
        assert_eq!(
            finished(&done),
            [Done::Saved(YOUTUBE, Ok(())), Done::Saved(TWITCH_WEB, Ok(())), Done::Cleared(TWITCH, Ok(()))]
        );
    }

    #[test]
    fn a_failed_write_is_reported_and_the_ones_after_it_still_run() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        store.hold();
        save(&w, YOUTUBE, "SID=1");
        store.one_waiting();
        store.fail_next();
        clear(&w, YOUTUBE);
        save(&w, TWITCH, "{}");
        store.release();
        assert!(w.flush(STUCK));
        let denied = SplitError::Store(CredentialError::Denied);
        assert_eq!(
            finished(&done),
            [
                Done::Saved(YOUTUBE, Err(WriteError::Save { slot: YOUTUBE, cause: denied })),
                Done::Cleared(YOUTUBE, Ok(())),
                Done::Saved(TWITCH, Ok(())),
            ]
        );
        assert_eq!(store.stored(YOUTUBE), None);
        // The writer is still there for the next one.
        save(&w, YOUTUBE, "SID=2");
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(YOUTUBE).as_deref(), Some("SID=2"));
    }

    #[test]
    fn a_writer_whose_thread_stopped_starts_another() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        // A sender whose receiver is gone, as if the thread had stopped.
        *w.jobs.lock().unwrap_or_else(PoisonError::into_inner) = Some(mpsc::channel().0);
        save(&w, YOUTUBE, "SID=1");
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(YOUTUBE).as_deref(), Some("SID=1"));
        assert_eq!(finished(&done), [Done::Saved(YOUTUBE, Ok(()))]);
    }

    #[test]
    fn a_store_call_that_panics_is_a_reported_failure_and_the_queue_goes_on() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        save(&w, YOUTUBE, "SID=old");
        assert!(w.flush(STUCK));
        store.hold();
        save(&w, YOUTUBE, "SID=new");
        store.one_waiting();
        store.panic_next();
        clear(&w, YOUTUBE);
        save(&w, TWITCH, "{}");
        store.release();
        assert!(w.flush(STUCK));
        let failed = WriteError::Save {
            slot: YOUTUBE,
            cause: SplitError::Store(CredentialError::Failed("the credential store call stopped unexpectedly".into())),
        };
        assert_eq!(
            finished(&done),
            [
                Done::Saved(YOUTUBE, Ok(())),
                Done::Saved(YOUTUBE, Err(failed.clone())),
                Done::Cleared(YOUTUBE, Ok(())),
                Done::Saved(TWITCH, Ok(())),
            ]
        );
        assert_eq!(store.stored(YOUTUBE), None, "the sign-out queued behind it still ran");
        assert_eq!(store.stored(TWITCH).as_deref(), Some("{}"));
        assert!(Reports::default().saved(YOUTUBE, Err(failed.clone())), "reported as a failed save");
        assert!(!failed.to_string().contains("panics") && !failed.to_string().contains("SID"));
    }

    #[test]
    fn flush_after_the_writer_thread_ended_returns_at_once_and_the_next_write_starts_another() {
        let store = Arc::new(Gated::default());
        let (w, done) = writer(&store);
        *w.jobs.lock().unwrap_or_else(PoisonError::into_inner) = Some(mpsc::channel().0);
        assert!(w.flush(Duration::ZERO), "nothing left to wait for");
        save(&w, TWITCH, "{}");
        assert!(w.flush(STUCK));
        assert_eq!(finished(&done), [Done::Saved(TWITCH, Ok(()))]);
    }

    /// The app's own entry points reach the shared writer in the order they were called; tests
    /// store into a throwaway in-memory store (`store`), never the machine's.
    #[test]
    fn save_slot_and_clear_slot_queue_on_the_shared_writer_in_order() {
        save_slot(TWITCH, r#"{"access_token":"a"}"#.into());
        clear_slot(TWITCH);
        save_slot(TWITCH, r#"{"access_token":"b"}"#.into());
        assert_eq!(
            requested(),
            [
                Requested::Save(TWITCH.service, r#"{"access_token":"a"}"#.into()),
                Requested::Clear(TWITCH.service),
                Requested::Save(TWITCH.service, r#"{"access_token":"b"}"#.into()),
            ]
        );
        assert!(WRITER.flush(STUCK), "the shared writer ran them");
    }

    #[test]
    fn exit_waits_for_pending_writes_but_not_on_a_stuck_one() {
        let store = Arc::new(Gated::default());
        let (w, _done) = writer(&store);
        assert!(w.flush(Duration::ZERO), "nothing started, nothing to wait for");
        store.hold();
        save(&w, YOUTUBE, "SID=1");
        store.one_waiting();
        assert!(!w.flush(Duration::from_millis(10)), "gives up on a write that doesn't finish");
        store.release();
        assert!(w.flush(STUCK));
        assert_eq!(store.stored(YOUTUBE).as_deref(), Some("SID=1"));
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
