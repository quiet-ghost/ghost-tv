//! Sessions in the OS credential store (Secret Service on Linux): the YouTube session cookie, the
//! Twitch tokens and the Twitch web session, each in its own entry; the shell's `ghost_kernel::Vault`
//! ([`Keyring`]). Read and written on a thread: D-Bus round trips don't belong on the UI thread.

use ghost_kernel::{Pending, VaultError, VaultKey};
use rune::Waker;
use rune::credentials::Credentials;
use std::sync::{LazyLock, mpsc};

/// One keyring entry.
pub type Slot = VaultKey;

pub const YOUTUBE: Slot = Slot { service: "ghost-tv.youtube-session", account: "youtube", what: "sign-in" };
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

/// The slot's secret, read now (on the calling thread: a D-Bus round trip).
fn read(slot: Slot, old: Option<&'static str>) -> Result<Option<String>, VaultError> {
    let store = store();
    let read = |service: &str| {
        store
            .read(service)
            .map_err(|e| VaultError { what: slot.what, detail: format!("{e:?}") })
            .map(|c| c.and_then(|c| String::from_utf8(c.secret().to_vec()).ok()))
    };
    match (read(slot.service), old) {
        (Ok(None), Some(old)) => read(old).inspect(|found| {
            if let Some(secret) = found
                && store.write(slot.service, slot.account, secret.as_bytes()).is_ok()
            {
                store.delete(old).ok();
            }
        }),
        (other, _) => other,
    }
}

pub fn save_slot(slot: Slot, secret: String) {
    std::thread::spawn(move || {
        if let Err(e) = store().write(slot.service, slot.account, secret.as_bytes()) {
            eprintln!("ghost-tv: the {} couldn't be saved to the keyring ({e:?}); it lasts until the app closes.", slot.what);
        }
    });
}

pub fn clear_slot(slot: Slot) {
    std::thread::spawn(move || {
        if let Err(e) = store().delete(slot.service) {
            eprintln!("ghost-tv: the saved {} couldn't be removed from the keyring ({e:?}).", slot.what);
        }
    });
}
