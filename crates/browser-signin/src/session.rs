//! Reading a site's session from a browser, as typed messages between whoever needs it (a
//! service's module) and whoever reads browsers (the YouTube worker today). The asker emits a
//! [`ReadSession`] (a kernel intent) with a fresh [`ticket`]; the reader answers with a
//! [`SessionRead`] carrying the same ticket. Neither knows the other: Twitch's perks read
//! browsers without depending on the YouTube module (docs/architecture-plan.md §11 rule 2).

use crate::{Profile, Site};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

/// A fresh ticket, telling one read's answer from another's. Never 0; unique in the process.
pub fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Where to read the session from.
#[derive(Clone, Debug)]
pub enum ReadFrom {
    /// A profile the person uses ([`crate::detect`]), read once.
    Profile(Profile),
    /// The sign-in window's throwaway profile (`--user-data-dir`), asked until it has signed in,
    /// with its cookie key where the app reads it (Windows; `Debug` hides the key).
    Window { profile_dir: String, cookie_key: Option<crate::CookieKeyField> },
}

/// Read `site`'s session `from` a browser; the answer is a [`SessionRead`] with `ticket`.
/// Not taken (the kernel's `emit` returns false): nothing can read browsers now.
#[derive(Clone, Debug)]
pub struct ReadSession {
    pub ticket: u64,
    pub site: Site,
    pub from: ReadFrom,
}

/// What a browser read found.
#[derive(Clone, PartialEq, Eq)]
pub enum SessionAnswer {
    /// Waiting on the keyring's unlock prompt for the browser's cookie key: more comes later.
    KeyringPrompt,
    /// The session: a cookie header or token. Secret (`Debug` hides it).
    Found(String),
    /// Not signed in there (yet).
    Nothing,
    /// The read failed; the reader's words, for the person.
    Failed(String),
}

impl fmt::Debug for SessionAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionAnswer::KeyringPrompt => f.write_str("KeyringPrompt"),
            SessionAnswer::Found(_) => f.write_str("Found(…)"),
            SessionAnswer::Nothing => f.write_str("Nothing"),
            SessionAnswer::Failed(m) => f.debug_tuple("Failed").field(m).finish(),
        }
    }
}

/// A [`ReadSession`]'s answer (a kernel intent too: the asker takes its own tickets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRead {
    pub ticket: u64,
    pub answer: SessionAnswer,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tickets_are_fresh_and_found_sessions_stay_out_of_debug() {
        let (a, b) = (ticket(), ticket());
        assert!(a != 0 && b != a);
        let read = SessionRead { ticket: a, answer: SessionAnswer::Found("secret-token".into()) };
        assert!(!format!("{read:?}").contains("secret-token"));
    }

    #[test]
    fn a_window_read_keeps_its_cookie_key_out_of_debug() {
        let key = crate::CookieKeyField::Key(std::sync::Arc::new(crate::CookieKey::from([0xab; 32])));
        let read = ReadSession { ticket: 1, site: Site::Twitch, from: ReadFrom::Window { profile_dir: "/run/p".into(), cookie_key: Some(key) } };
        let shown = format!("{read:?}");
        assert!(!shown.contains("abab") && !shown.contains("171"), "{shown}");
    }
}
