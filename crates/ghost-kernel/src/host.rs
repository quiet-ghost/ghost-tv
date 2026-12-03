//! What the shell provides modules, as object-safe traits: a module's code takes `&mut dyn Host`
//! (from [`crate::Shell::host`]) and never names the type behind it. The app registers that type
//! once ([`crate::Builder::host`]); in P1 it is the app's own state, until P2/P3 move navigation
//! and toasts into the shell's slots.
//!
//! Nothing here is tied to one OS: the vault is whatever credential store the app plugs in
//! (Secret Service on Linux, the Credential Manager on Windows).

use std::fmt;
use std::sync::mpsc;

use rune::Waker;

/// Switching modes and going back.
pub trait Navigation {
    /// The active mode's id ([`crate::registry::ModeEntry::id`]).
    fn mode(&self) -> &'static str;
    /// Switches to the mode with `id`, showing its first page; an unknown id does nothing.
    fn set_mode(&mut self, id: &str);
    /// Back a page (Alt+←); `false` when there is nowhere to go.
    fn go_back(&mut self) -> bool;
}

/// The window's overlays (menus, the palette, dialogs).
pub trait Overlays {
    fn overlay_open(&self) -> bool;
    /// Closes whatever overlay is open.
    fn close_overlays(&mut self);
}

/// Short confirmations at the bottom of the window.
pub trait Feedback {
    fn toast(&mut self, message: String);
}

/// The app's saved preferences (small files, written behind).
pub trait SettingsStore {
    /// Something saved changed: write it soon (the store batches writes).
    fn changed(&mut self);
    /// Writes what's pending now (on close).
    fn flush(&mut self);
}

/// Background work: the window's waker, so a thread's result wakes `poll`.
pub trait Tasks {
    /// `None` until the window is set up, and in headless runs (scenes, tests).
    fn waker(&self) -> Option<Waker>;
}

/// One entry in the OS credential store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultKey {
    pub service: &'static str,
    pub account: &'static str,
    /// What the person calls it, for messages ("Twitch sign-in").
    pub what: &'static str,
}

/// A vault read that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultError {
    pub what: &'static str,
    /// The store's own words.
    pub detail: String,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "The saved {} couldn't be read from {} ({}). Sign in again.", self.what, VAULT_STORE, self.detail)
    }
}

/// The OS credential store as messages name it.
pub const VAULT_STORE: &str = if cfg!(windows) { "Windows Credential Manager" } else { "the keyring" };

impl std::error::Error for VaultError {}

/// `GHOST_TV_KEYRING=memory`: secrets for this run only, in memory, never the OS credential store
/// (isolated test runs, which must not touch or prompt for the person's keyring). Debug builds only;
/// a release build always uses the OS store.
pub const KEYRING_ENV: &str = "GHOST_TV_KEYRING";

/// Whether this run keeps secrets in memory ([`KEYRING_ENV`]).
pub fn keyring_in_memory() -> bool {
    in_memory(std::env::var(KEYRING_ENV).ok().as_deref(), cfg!(debug_assertions))
}

/// [`keyring_in_memory`] for a given value and build.
pub fn in_memory(value: Option<&str>, debug_build: bool) -> bool {
    debug_build && value == Some("memory")
}

/// Secrets in the OS credential store, read and written off the UI thread.
pub trait Vault {
    /// The entry's secret, if any; arrives through the result, then `waker` runs.
    fn load(&self, key: VaultKey, waker: Waker) -> Pending<Result<Option<String>, VaultError>>;
    fn save(&self, key: VaultKey, secret: String);
    fn clear(&self, key: VaultKey);
}

/// Everything a module asks of the shell.
pub trait Host: Navigation + Overlays + Feedback + Tasks {
    fn vault(&self) -> &dyn Vault;
    fn settings(&mut self) -> &mut dyn SettingsStore;
}

/// A result being worked out on another thread.
pub struct Pending<T> {
    rx: mpsc::Receiver<T>,
}

impl<T: Send + 'static> Pending<T> {
    /// Runs `work` on a thread; when it's done its result waits here and `waker` runs.
    pub fn spawn(waker: Waker, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // The receiver may be gone (the window closed): nobody is waiting, so nothing is lost.
            tx.send(work()).ok();
            waker();
        });
        Self { rx }
    }
}

impl<T> Pending<T> {
    /// Already worked out.
    pub fn ready(value: T) -> Self {
        let (tx, rx) = mpsc::channel();
        // The receiver is right here, so the send can't fail.
        tx.send(value).ok();
        Self { rx }
    }

    /// The result, once (`None` while it's still being worked out, and after it was taken).
    pub fn take(&self) -> Option<T> {
        self.rx.try_recv().ok()
    }
}

impl<T> fmt::Debug for Pending<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pending")
    }
}
