//! Signing in to a site through a real browser, for any service: a throwaway sign-in window
//! ([`SignIn`]) or a profile the person already uses ([`detect`] finds them, the YouTube worker
//! reads their cookies). YouTube and Twitch both sign in this way, so it's shared rather than
//! either's (docs/architecture-plan.md §4). A read is asked and answered as typed messages
//! ([`ReadSession`], [`SessionRead`]), so the service that needs a session needn't know who reads it.
//!
//! Platform seam: browser locations and the private folder mode are Linux's today;
//! Windows' come with its milestone.

#![forbid(unsafe_code)]

mod browsers;
mod session;
mod signin;

pub use browsers::*;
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
