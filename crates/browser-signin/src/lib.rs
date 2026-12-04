//! Signing in to a site through a real browser, for any service: a throwaway sign-in window
//! ([`SignIn`]) or a profile the person already uses ([`detect`] finds them, the YouTube worker
//! reads their cookies). YouTube and Twitch both sign in this way, so it's shared rather than
//! either's (docs/architecture-plan.md §4). A read is asked and answered as typed messages
//! ([`ReadSession`], [`SessionRead`]), so the service that needs a session needn't know who reads it.
//!
//! Platform seam: profile folders and the sign-in browser are found per platform (`browsers`,
//! `signin`); ghost-tv's own folders come from `ghost_sys::dirs`, the browsers' from their own
//! variables. On Windows the app also unwraps Chromium's cookie key with DPAPI ([`CookieKeyLoad`]);
//! on Linux the worker asks the keyring. The only `unsafe` is the Windows calls in `win`.

#![allow(unsafe_code)]

mod browsers;
mod cookie_key;
mod session;
mod signin;
#[cfg(windows)]
mod win;

pub use browsers::*;
pub use cookie_key::*;
pub use session::*;
pub use signin::*;

/// A site whose session is read from a browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Site {
    YouTube,
    Twitch,
}

impl Site {
    /// The YouTube worker's name for it.
    pub fn wire(self) -> &'static str {
        match self {
            Site::YouTube => "youtube",
            Site::Twitch => "twitch",
        }
    }
}
