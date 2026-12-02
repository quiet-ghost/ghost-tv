//! Which service the window is browsing: search, the guide and feeds are per mode. (Which
//! service a card plays from is `media_core::Platform`.)

use serde::{Deserialize, Serialize};

/// The service the window browses: search, the guide and feeds are per mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    YouTube,
    Twitch,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Mode::YouTube, Mode::Twitch];

    /// Its id in the shell's mode registry.
    pub fn id(self) -> &'static str {
        match self {
            Mode::YouTube => "youtube",
            Mode::Twitch => "twitch",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::YouTube => "YouTube",
            Mode::Twitch => "Twitch",
        }
    }
}

impl Mode {
    /// The site a sign-in for this mode reads.
    pub fn site(self) -> browser_signin::Site {
        match self {
            Mode::YouTube => browser_signin::Site::YouTube,
            Mode::Twitch => browser_signin::Site::Twitch,
        }
    }
}
