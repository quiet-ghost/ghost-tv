//! The channel a card's video comes from.

use crate::{Platform, Video};

/// A channel to open: YouTube's channel page by id, or a Twitch channel's by login.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    YouTube(String),
    Twitch(String),
}

impl Video {
    /// The video's channel, when the feed names it (every Twitch stream does).
    pub fn channel(&self) -> Option<Channel> {
        match &self.platform {
            Platform::TwitchLive { login } => Some(Channel::Twitch(login.clone())),
            Platform::YouTube => self.channel_id.clone().map(Channel::YouTube),
        }
    }
}
