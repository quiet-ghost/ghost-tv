//! Twitch channels by name: valid logins, the channel a search entry or link names, and a live
//! channel as a card (`media_core::Video`) and a watch page.

use media_core::{Platform, Video};

/// Twitch logins: 1–25 letters, digits and underscores (any case; Twitch's are lower case).
pub fn valid_login(login: &str) -> bool {
    (1..=25).contains(&login.len()) && login.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Paths under twitch.tv that aren't channels.
const NOT_CHANNELS: &[&str] = &[
    "directory", "videos", "settings", "subscriptions", "inventory", "drops", "wallet", "search", "p", "downloads",
    "jobs", "turbo", "friends", "messages", "activate", "login", "signup", "popout", "embed", "moderator",
];

/// The channel a search box entry names: a twitch.tv link (`twitch.tv/xqc`,
/// `https://www.twitch.tv/xqc?…`), or, when `bare` (Twitch mode), a plain login (`xqc`).
pub fn channel_in(query: &str, bare: bool) -> Option<String> {
    let q = query.trim();
    let rest = q.strip_prefix("https://").or_else(|| q.strip_prefix("http://")).unwrap_or(q);
    let rest = ["www.", "m."].iter().find_map(|p| rest.strip_prefix(p)).unwrap_or(rest);
    let login = match rest.strip_prefix("twitch.tv/") {
        Some(path) => {
            let path = path.split(['?', '#']).next().unwrap_or("");
            let mut parts = path.split('/').filter(|p| !p.is_empty());
            let first = parts.next()?;
            if parts.next().is_some() || NOT_CHANNELS.contains(&first.to_ascii_lowercase().as_str()) {
                return None;
            }
            first
        }
        None if bare && !q.contains(char::is_whitespace) => q.strip_prefix('@').unwrap_or(q),
        None => return None,
    };
    valid_login(login).then(|| login.to_ascii_lowercase())
}

/// A card's key for a live channel. Thumbnails are cached on disk by this key, and a live preview
/// changes, so the key carries the 10-minute window it was listed in: a later listing fetches a
/// fresh preview. (Keys must stay `[A-Za-z0-9_-]`, which logins are.)
/// shortcut: previews of channels listed often pile up in the thumbnail cache; prune it when the
/// cache gets an eviction pass.
pub fn card_key(login: &str, unix_secs: u64) -> String {
    format!("twitch-{login}-{}", unix_secs / 600)
}

/// A live channel as a card and a watch page (`duration` "LIVE" draws the red badge).
pub fn live_video(login: &str, title: String, author: String, metadata: String, thumbnail_url: Option<String>, unix_secs: u64) -> Video {
    Video {
        video_id: card_key(login, unix_secs),
        title,
        author,
        duration: "LIVE".into(),
        thumbnail_url,
        metadata,
        channel_id: None,
        channel_avatar: None,
        platform: Platform::TwitchLive { login: login.to_owned() },
    }
}

/// A channel opened by name, before anything about it is known.
pub fn channel_video(login: &str) -> Video {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    live_video(login, format!("{login} on Twitch"), login.to_owned(), "Live on Twitch".into(), None, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_names_give_the_channel() {
        for (q, bare, want) in [
            ("twitch.tv/xqc", false, Some("xqc")),
            ("https://www.twitch.tv/HasanAbi?sr=a", false, Some("hasanabi")),
            ("http://m.twitch.tv/summit1g/", false, Some("summit1g")),
            ("twitch.tv/videos/123", false, None),
            ("twitch.tv/directory", false, None),
            ("twitch.tv/xqc/clips", false, None),
            ("xqc", false, None),
            ("xqc", true, Some("xqc")),
            ("@Kai_Cenat", true, Some("kai_cenat")),
            ("lofi hip hop", true, None),
            ("not-a-login", true, None),
            ("youtube.com/watch?v=x", true, None),
        ] {
            assert_eq!(channel_in(q, bare).as_deref(), want, "{q} bare={bare}");
        }
    }

    #[test]
    fn card_keys_are_safe_thumbnail_ids_that_change_every_ten_minutes() {
        let a = card_key("kai_cenat", 6_000);
        assert_eq!(a, "twitch-kai_cenat-10");
        assert!(a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert_eq!(card_key("x", 6_599), a.replace("kai_cenat", "x"));
        assert_ne!(card_key("x", 6_600), card_key("x", 6_599));
    }
}
