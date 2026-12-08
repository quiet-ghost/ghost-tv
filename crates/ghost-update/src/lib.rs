//! ghost-tv's updater: checks the signed release feed and replaces the app in place (the
//! AppImage on Linux, the install folder on Windows), and keeps yt-dlp and Streamlink current from
//! the signed tools list ([`tools`]). The app draws its UI.
//!
//! Parts are adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

#![forbid(unsafe_code)]

pub mod appimage;
pub mod decide;
mod error;
pub mod feed;
pub mod folder;
pub mod http;
pub mod install;
pub mod install_mark;
pub mod keys;
pub mod marker;
pub mod service;
pub mod state;
pub mod status;
pub mod tools;
pub mod version;

pub use decide::{Bucket, Decision, Method, Next, Offer, Policy};
pub use error::{Fetch, UpdateError};
pub use feed::{Feed, FeedError, Target, Transport};
pub use install::{Install, Manual, Restart};
pub use keys::{KeyError, KeyRole, Keys, SignatureError, ToolsKeys};
pub use marker::Start;
pub use service::{Command, Config, Event, Service};
pub use status::{Notice, Status};
pub use version::{Version, VersionError};

pub const APP: &str = "ghost-tv";
pub const CHANNEL: &str = "stable";

/// Keeps working when the repository is re-created public: same owner and name.
pub const FEED_URL: &str = "https://github.com/quiet-ghost/ghost-tv/releases/latest/download/stable.json";

pub const RELEASES_URL: &str = "https://github.com/quiet-ghost/ghost-tv/releases/latest";

/// Debug builds only: a test feed (loopback allowed), which also turns the updater on.
pub const FEED_OVERRIDE_VAR: &str = "GHOST_TV_UPDATE_FEED";
