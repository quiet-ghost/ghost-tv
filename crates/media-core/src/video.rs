//! A card's video or stream, and the service it plays from. YouTube is the default everywhere, so
//! the worker's videos and saved queues read as YouTube unchanged.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Video {
    pub video_id: String,
    pub title: String,
    pub author: String,
    pub duration: String,
    pub thumbnail_url: Option<String>,
    pub metadata: String,
    /// The uploader's channel, when the feed's layout names it.
    #[serde(default)]
    pub channel_id: Option<String>,
    /// The uploader's avatar, on YouTube's image hosts, when the feed's layout has it. (A Twitch
    /// channel's comes from Helix instead.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_avatar: Option<String>,
    /// Where it plays from. The worker's videos and older saved queues don't say: YouTube.
    #[serde(default, skip_serializing_if = "Platform::is_youtube")]
    pub platform: Platform,
}

impl Video {
    /// Whether the duration badge says the video is live now.
    pub fn is_live(&self) -> bool {
        let d = self.duration.to_ascii_uppercase();
        d.contains("LIVE")
    }
}

/// Where a video plays from. `Video::video_id` stays the card's key (thumbnails, memos, the
/// queue); this says how to play it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Platform {
    /// `video_id` is YouTube's video id; yt-dlp resolves it.
    #[default]
    YouTube,
    /// A Twitch channel's live stream; Streamlink relays it.
    TwitchLive { login: String },
}

impl Platform {
    pub fn is_youtube(&self) -> bool {
        matches!(self, Platform::YouTube)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_without_a_platform_reads_as_youtube_and_twitch_round_trips() {
        let p: Platform = serde_json::from_value(serde_json::json!({ "kind": "twitch_live", "login": "xqc" })).unwrap();
        assert_eq!(p, Platform::TwitchLive { login: "xqc".into() });
        assert_eq!(serde_json::to_value(&p).unwrap()["login"], "xqc");
        assert!(Platform::default().is_youtube());
        let v: Video = serde_json::from_str(r#"{"video_id":"a","title":"T","author":"A","duration":"LIVE","thumbnail_url":null,"metadata":""}"#).unwrap();
        assert!(v.platform.is_youtube() && v.is_live());
        let json = serde_json::to_value(&v).unwrap();
        assert!(json.get("platform").is_none() && json.get("channel_avatar").is_none(), "saved as before: {json}");
    }
}
