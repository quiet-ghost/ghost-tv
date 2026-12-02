//! A channel's chat as drawn: its kept messages in order, with the moderation the service kept beside them
//! (`snapshot.moderation`) placed where it happened. Deletions mark messages rather than drawing their own rows; a
//! user's cleared messages show as "timed out or banned" unless `channel.moderate` reported the timeout or ban itself
//! (with its length), which reads better and replaces it.

use std::collections::{HashMap, HashSet};

use stream_contract::{TwitchChatMessage, TwitchChatModeration as Moderation};

/// Whether a kept message was removed by Twitch, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    No,
    /// Deleted on its own, or with the rest of its sender's messages.
    Deleted,
    /// Gone with the whole chat (`/clear`).
    Cleared,
}

/// One row of the feed.
#[derive(Clone, Copy, Debug)]
pub enum Entry<'a> {
    Message(&'a TwitchChatMessage, Removed),
    Moderation(&'a Moderation),
}

/// How far apart a user's cleared messages and the timeout or ban that cleared them may be, in seconds.
const SAME_ACTION: i64 = 10;

/// A moderation entry's ID, which frames prune it by.
pub fn line_id(line: &Moderation) -> &str {
    match line {
        Moderation::Delete { id, .. }
        | Moderation::ClearUser { id, .. }
        | Moderation::Clear { id, .. }
        | Moderation::Timeout { id, .. }
        | Moderation::Ban { id, .. } => id.as_str(),
    }
}

pub(super) fn at(line: &Moderation) -> &str {
    match line {
        Moderation::Delete { at, .. }
        | Moderation::ClearUser { at, .. }
        | Moderation::Clear { at, .. }
        | Moderation::Timeout { at, .. }
        | Moderation::Ban { at, .. } => at.as_str(),
    }
}

fn seconds(time: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(time)
        .ok()
        .map(|time| time.timestamp())
}

/// Whether a `clear_user` line at `when` for `user` is the trace of a timeout or ban that has its own line.
fn explained(lines: &[Moderation], user: &str, when: &str) -> bool {
    let Some(when) = seconds(when) else {
        return false;
    };
    lines.iter().any(|line| match line {
        Moderation::Timeout { user_id, at, .. } | Moderation::Ban { user_id, at, .. } => {
            user_id.as_str() == user
                && seconds(at.as_str()).is_some_and(|other| (other - when).abs() <= SAME_ACTION)
        }
        _ => false,
    })
}

/// The feed for `messages` and `lines` (each oldest first), messages and drawn moderation rows merged by time.
/// `messages` may chain a channel's earlier rows before its kept ones.
pub fn entries<'a>(
    messages: impl IntoIterator<Item = &'a TwitchChatMessage>,
    lines: &'a [Moderation],
) -> Vec<Entry<'a>> {
    let messages = messages.into_iter();
    let mut deleted: HashSet<&str> = HashSet::new();
    let mut cleared_users: HashMap<&str, &str> = HashMap::new();
    let mut cleared: Option<&str> = None;
    for line in lines {
        match line {
            Moderation::Delete { message_id, .. } => {
                deleted.insert(message_id.as_str());
            }
            Moderation::ClearUser { user_id, at, .. } => {
                cleared_users.insert(user_id.as_str(), at.as_str());
            }
            Moderation::Clear { at, .. } => cleared = Some(at.as_str()),
            Moderation::Timeout { .. } | Moderation::Ban { .. } => {}
        }
    }
    // Service times share one format, so they order as text.
    let removed = |message: &TwitchChatMessage| {
        let when = message.received_at.as_str();
        if cleared.is_some_and(|at| at >= when) {
            Removed::Cleared
        } else if deleted.contains(message.id.as_str())
            || cleared_users
                .get(message.user_id.as_str())
                .is_some_and(|at| *at >= when)
        {
            Removed::Deleted
        } else {
            Removed::No
        }
    };
    let drawn: Vec<&Moderation> = lines
        .iter()
        .filter(|line| match line {
            Moderation::Delete { .. } => false,
            Moderation::ClearUser { user_id, at, .. } => {
                !explained(lines, user_id.as_str(), at.as_str())
            }
            _ => true,
        })
        .collect();
    let mut out = Vec::with_capacity(messages.size_hint().0 + drawn.len());
    let mut pending = drawn.into_iter().peekable();
    for message in messages {
        while let Some(line) = pending.next_if(|line| at(line) < message.received_at.as_str()) {
            out.push(Entry::Moderation(line));
        }
        out.push(Entry::Message(message, removed(message)));
    }
    out.extend(pending.map(Entry::Moderation));
    out
}

/// `600` as `10m`, `90` as `1m 30s`, `86400` as `1d`: a timeout's length as chat shows it.
pub fn duration(seconds: u64) -> String {
    let units = [(86_400, "d"), (3_600, "h"), (60, "m"), (1, "s")];
    let mut left = seconds;
    let mut parts = Vec::new();
    for (size, unit) in units {
        if left >= size {
            parts.push(format!("{}{unit}", left / size));
            left %= size;
        }
        if parts.len() == 2 {
            break;
        }
    }
    if parts.is_empty() {
        "0s".into()
    } else {
        parts.join(" ")
    }
}

/// The sentence a drawn moderation row reads.
pub fn sentence(line: &Moderation) -> String {
    let by = |moderator: &str| {
        if moderator.is_empty() {
            String::new()
        } else {
            format!(" by {moderator}")
        }
    };
    let why = |reason: Option<&str>| {
        reason
            .filter(|reason| !reason.trim().is_empty())
            .map(|reason| format!(": {}", reason.trim()))
            .unwrap_or_default()
    };
    match line {
        Moderation::Delete { .. } => "A message was deleted".into(),
        Moderation::ClearUser { name, .. } => format!("{} was timed out or banned", name.as_str()),
        Moderation::Clear { .. } => "Chat was cleared by a moderator".into(),
        Moderation::Timeout {
            name,
            seconds,
            moderator,
            reason,
            ..
        } => format!(
            "{} was timed out for {}{}{}",
            name.as_str(),
            duration(seconds.get()),
            by(moderator.as_str()),
            why(reason.as_ref().map(|reason| reason.as_str()))
        ),
        Moderation::Ban {
            name,
            moderator,
            reason,
            ..
        } => format!(
            "{} was banned{}{}",
            name.as_str(),
            by(moderator.as_str()),
            why(reason.as_ref().map(|reason| reason.as_str()))
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, user: &str, at: &str) -> TwitchChatMessage {
        serde_json::from_value(json!({
            "id": id, "channelId": "1001", "userId": user, "name": "N", "login": "n", "text": id, "color": null,
            "badges": [], "parts": [], "reply": null, "source": null, "receivedAt": at
        }))
        .expect("message")
    }

    fn lines(value: serde_json::Value) -> Vec<Moderation> {
        serde_json::from_value(value).expect("lines")
    }

    fn shape(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Message(message, removed) => format!("{}:{removed:?}", message.id.as_str()),
                Entry::Moderation(line) => sentence(line),
            })
            .collect()
    }

    #[test]
    fn marks_deleted_and_cleared_messages_and_places_lines_in_time() {
        let messages = [
            message("a", "3003", "2026-11-10T12:00:00.000Z"),
            message("b", "4004", "2026-11-10T12:00:01.000Z"),
            message("c", "3003", "2026-11-10T12:00:03.000Z"),
            message("d", "4004", "2026-11-10T12:00:05.000Z"),
            message("e", "4004", "2026-11-10T12:00:07.000Z"),
        ];
        let kept = lines(json!([
            { "kind": "delete", "id": "1", "at": "2026-11-10T12:00:02.000Z", "messageId": "b" },
            { "kind": "clear_user", "id": "2", "at": "2026-11-10T12:00:04.000Z", "userId": "3003", "login": "membera", "name": "MemberA" },
            { "kind": "clear", "id": "3", "at": "2026-11-10T12:00:06.000Z" }
        ]));
        assert_eq!(
            shape(&entries(&messages, &kept)),
            vec![
                "a:Cleared",
                "b:Cleared",
                "c:Cleared",
                "MemberA was timed out or banned",
                "d:Cleared",
                "Chat was cleared by a moderator",
                "e:No",
            ]
        );
        let only_delete = &kept[..2];
        assert_eq!(
            shape(&entries(&messages, only_delete)),
            vec![
                "a:Deleted",
                "b:Deleted",
                "c:Deleted",
                "MemberA was timed out or banned",
                "d:No",
                "e:No"
            ]
        );
    }

    #[test]
    fn a_timeout_with_its_length_replaces_the_cleared_line() {
        let messages = [message("a", "3003", "2026-11-10T12:00:00.000Z")];
        let kept = lines(json!([
            { "kind": "clear_user", "id": "1", "at": "2026-11-10T12:00:04.000Z", "userId": "3003", "login": "membera", "name": "MemberA" },
            { "kind": "timeout", "id": "2", "at": "2026-11-10T12:00:05.000Z", "userId": "3003", "login": "membera", "name": "MemberA",
              "seconds": 600, "moderator": "CrewMod", "reason": "caps" },
            { "kind": "ban", "id": "3", "at": "2026-11-10T12:30:00.000Z", "userId": "5005", "login": "x", "name": "X",
              "moderator": "", "reason": null }
        ]));
        assert_eq!(
            shape(&entries(&messages, &kept)),
            vec![
                "a:Deleted",
                "MemberA was timed out for 10m by CrewMod: caps",
                "X was banned"
            ]
        );
    }

    #[test]
    fn reads_timeout_lengths() {
        assert_eq!(duration(600), "10m");
        assert_eq!(duration(90), "1m 30s");
        assert_eq!(duration(86_400), "1d");
        assert_eq!(duration(1_209_600), "14d");
        assert_eq!(duration(3_661), "1h 1m");
    }
}
