//! Twitch without a window (docs/architecture-plan.md §4): the account's device sign-in as a pure
//! state machine ([`auth`]: the code, hourly validation, refreshes), the tokens and scopes, the
//! Helix client and its models and paging ([`helix`]), the twitch.tv web session Streamlink plays
//! with ([`web`]), and channels by name ([`channel`]).
//!
//! No rune crate (scripts/arch-check.ts rule 3): the Twitch module draws it, and the host daemon
//! (§10, H2) can run the same state machine. Side effects come back as values (`auth::Effect`,
//! `web::Effect`), and calls go out through closures, so tests drive every flow without Twitch.

#![forbid(unsafe_code)]

pub mod auth;
pub mod channel;
pub mod helix;
pub mod web;

pub use channel::{card_key, channel_in, channel_video, live_video, valid_login};

/// Wakes the window when a call's answer arrives (the same type as `rune::Waker`).
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;
