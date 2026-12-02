//! Home's Mods in chat panel. Twitch has no API for which moderators are connected, so this shows those who wrote in
//! the owner's chat recently: the kept chat (`s.chat.snapshots`) read by the badges each message carries.

use chrono::{DateTime, Utc};
use rune::{Color, El, icon, row, spacer, text};
use rune_kit::Kit;
use stream_contract::TwitchChatMessage;

use super::chat;
use crate::app::state::State;
use crate::app::{icons, theme, ui};

/// How far back chat counts as "in chat".
pub const WINDOW_SECONDS: i64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChatRole {
    Broadcaster,
    LeadModerator,
    Moderator,
}

impl ChatRole {
    fn label(self) -> &'static str {
        match self {
            ChatRole::Broadcaster => "Broadcaster",
            ChatRole::LeadModerator => "Lead moderator",
            ChatRole::Moderator => "Moderator",
        }
    }

    /// The highest moderating role a message's badges show.
    fn of(message: &TwitchChatMessage) -> Option<ChatRole> {
        message
            .badges
            .iter()
            .filter_map(|badge| match badge.set_id.as_str() {
                "broadcaster" => Some(ChatRole::Broadcaster),
                "lead_moderator" => Some(ChatRole::LeadModerator),
                "moderator" => Some(ChatRole::Moderator),
                _ => None,
            })
            .min()
    }
}

/// A moderator's latest message in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub user_id: String,
    pub name: String,
    pub role: ChatRole,
    pub color: Color,
    /// Seconds before `now`.
    pub ago: i64,
}

/// The moderators (and the broadcaster) who wrote in `channel` within the window before `now`, most recent first,
/// each once. Messages relayed from another channel in a shared chat carry that channel's roles and are left out.
pub fn recent(messages: &[TwitchChatMessage], channel: &str, now: DateTime<Utc>) -> Vec<Seen> {
    let mut seen: Vec<Seen> = Vec::new();
    for message in messages.iter().rev() {
        let relayed = message
            .source
            .as_ref()
            .is_some_and(|source| source.channel_id.as_str() != channel);
        if relayed
            || seen
                .iter()
                .any(|known| known.user_id == message.user_id.as_str())
        {
            continue;
        }
        let Some(role) = ChatRole::of(message) else {
            continue;
        };
        let Ok(at) = DateTime::parse_from_rfc3339(message.received_at.as_str()) else {
            continue;
        };
        let ago = (now - at.with_timezone(&Utc)).num_seconds().max(0);
        if ago > WINDOW_SECONDS {
            continue;
        }
        seen.push(Seen {
            user_id: message.user_id.to_string(),
            name: message.name.to_string(),
            role,
            color: chat::name_color(message),
            ago,
        });
    }
    seen.sort_by_key(|entry| entry.ago);
    seen
}

fn shown(s: &State) -> Option<Vec<Seen>> {
    let channel = s.channel()?;
    let snapshot = s.chat.snapshots.get(&channel)?;
    Some(recent(&snapshot.messages, &channel, Utc::now()))
}

/// How many are shown, beside the title.
pub fn count(s: &State, k: &Kit) -> Option<El> {
    let seen = shown(s)?;
    (!seen.is_empty())
        .then(|| ui::badge(k, seen.len().to_string(), theme::rose().foam).key("mods-count"))
}

fn ago(seconds: i64) -> String {
    match seconds {
        0..60 => "just now".to_string(),
        _ => format!("{}m ago", seconds / 60),
    }
}

fn seen_row(k: &Kit, seen: &Seen) -> El {
    let r = theme::rose();
    let tone = match seen.role {
        ChatRole::Broadcaster => r.love,
        ChatRole::LeadModerator | ChatRole::Moderator => r.foam,
    };
    row()
        .w_full()
        .gap(8.0)
        .py(4.0)
        .center_y()
        .child(icon(&icons::SHIELD, 13.0).color(tone))
        .child(
            text(seen.name.clone())
                .font(k.ty.ui_medium)
                .color(seen.color)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(ui::caption(k, seen.role.label()))
        .child(spacer())
        .child(ui::caption(k, ago(seen.ago)))
}

pub fn body(s: &State, k: &Kit) -> El {
    let mut list = super::panel_moderation::list("home-mods");
    match shown(s) {
        None => list = list.child(ui::caption(k, "Connecting to your chat…")),
        Some(seen) if seen.is_empty() => {
            list = list.child(ui::note(
                k,
                "No moderator has written in the last 10 minutes.",
            ));
        }
        Some(seen) => {
            for entry in &seen {
                list = list.child(seen_row(k, entry));
            }
        }
    }
    list.child(
        ui::caption(
            k,
            "From chat in the last 10 minutes: Twitch does not say which moderators are watching, only who wrote.",
        )
        .wrap()
        .w_full()
        .pt(6.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(user: &str, badge: &str, at: &str, source: Option<&str>) -> TwitchChatMessage {
        let badges = if badge.is_empty() {
            serde_json::json!([])
        } else {
            serde_json::json!([{ "setId": badge, "version": "1" }])
        };
        let source =
            source.map(|channel| serde_json::json!({ "channelId": channel, "name": "Other" }));
        serde_json::from_value(serde_json::json!({
            "id": format!("{user}-{at}"), "channelId": "1001", "userId": user, "name": format!("User{user}"),
            "login": format!("user{user}"), "text": "hi", "color": null, "badges": badges,
            "parts": [{ "kind": "text", "text": "hi" }], "reply": null, "source": source, "receivedAt": at
        }))
        .expect("message")
    }

    #[test]
    fn lists_each_moderator_who_wrote_in_the_last_ten_minutes_newest_first() {
        let now = DateTime::parse_from_rfc3339("2026-11-10T12:10:00Z")
            .expect("now")
            .with_timezone(&Utc);
        let messages = vec![
            message("5", "moderator", "2026-11-10T11:59:00Z", None),
            message("5", "moderator", "2026-11-10T12:05:00Z", None),
            message("6", "", "2026-11-10T12:09:00Z", None),
            message("7", "lead_moderator", "2026-11-10T12:08:30Z", None),
            message("1001", "broadcaster", "2026-11-10T12:01:00Z", None),
            // Too long ago.
            message("8", "moderator", "2026-11-10T11:58:00Z", None),
            // A moderator of another channel in shared chat.
            message("9", "moderator", "2026-11-10T12:09:30Z", Some("4004")),
        ];
        let seen: Vec<(String, ChatRole, i64)> = recent(&messages, "1001", now)
            .into_iter()
            .map(|entry| (entry.user_id, entry.role, entry.ago))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("7".to_string(), ChatRole::LeadModerator, 90),
                ("5".to_string(), ChatRole::Moderator, 300),
                ("1001".to_string(), ChatRole::Broadcaster, 540),
            ]
        );
    }
}
