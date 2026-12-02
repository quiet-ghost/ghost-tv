//! The media model YouTube and Twitch share (docs/architecture-plan.md §4): a card's [`Video`] and
//! the [`Platform`] it plays from and the [`Channel`] it's on, a paged list's [`Paging`], the
//! [`Quality`] to play at, the play [`Queue`], and what was opened recently ([`Visit`]). Headless: no rune, no I/O.
//!
//! Intents, for the kernel's `Shell::emit` (plain types, so this crate stays rune-free):
//! [`OpenChat`]. `OpenChannel` comes when a module other than the card's owner opens channels;
//! until then the cards' handlers open [`Channel`]s.

#![forbid(unsafe_code)]

mod channel;
mod intent;
mod paging;
mod quality;
mod queue;
mod video;
mod visits;

pub use channel::Channel;
pub use intent::OpenChat;
pub use paging::Paging;
pub use quality::Quality;
pub use queue::{AlreadyQueued, Queue};
pub use video::{Platform, Video};
pub use visits::{VISITS, Visit, Visited, now_ms, remember};
