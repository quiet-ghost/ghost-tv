//! Scenes of the chat header (`scenes.rs` registers them on top of its chat scenes): tabs with unread counts and a
//! live channel, the pinned message with the modes on, and the chatters drawer.

use serde_json::{Value, json};
use stream_contract::{OwnerChatChannelStatus, TwitchModerationSnapshot};

use super::tabs::Unread;
use crate::app::state::State;
use crate::service::chat::ChatEvent;

/// Rewrites a contract value through its JSON, as the service would have sent it.
fn edit<T: serde::Serialize + serde::de::DeserializeOwned>(
    value: &mut T,
    change: impl FnOnce(&mut Value),
) {
    let Ok(mut json) = serde_json::to_value(&*value) else {
        return;
    };
    change(&mut json);
    if let Ok(changed) = serde_json::from_value(json) {
        *value = changed;
    }
}

/// Six channels: the owner's, a joined workspace's and four added ones, one of them live; three have unread messages,
/// one with mentions.
pub fn tabs(s: &mut State) {
    let channels = json!([
        { "userId": "1001", "login": "sampleviewer", "kind": "own" },
        { "userId": "4004", "login": "membera", "kind": "joined" },
        { "userId": "7001", "login": "slotnight", "kind": "monitored" },
        { "userId": "7002", "login": "bonusbuys", "kind": "monitored" },
        { "userId": "7003", "login": "maxwinmike", "kind": "monitored" },
        { "userId": "7004", "login": "reelqueen", "kind": "monitored" }
    ]);
    if let Ok(channels) = serde_json::from_value(channels) {
        super::apply(s, ChatEvent::Channels(channels));
    }
    let status = |id: &str, live: Value| -> Option<(String, OwnerChatChannelStatus)> {
        serde_json::from_value(json!({ "userId": id, "avatarUrl": null, "live": live }))
            .ok()
            .map(|status| (id.to_string(), status))
    };
    let live = json!({ "viewers": 2140, "startedAt": "2026-11-10T09:00:00Z", "title": "Max bet bonus buys",
        "category": "Slots" });
    s.chat.header.status = [
        status("1001", Value::Null),
        status("4004", Value::Null),
        status("7001", live),
        status("7002", Value::Null),
        status("7003", Value::Null),
        status("7004", Value::Null),
    ]
    .into_iter()
    .flatten()
    .collect();
    let unread = |messages, mentions| Unread { messages, mentions };
    s.chat.header.unread = [
        ("4004".to_string(), unread(5, 0)),
        ("7001".to_string(), unread(48, 2)),
        ("7003".to_string(), unread(12, 0)),
    ]
    .into_iter()
    .collect();
    let modes = json!({ "channelId": "1001", "slowSeconds": null, "followerMinutes": null, "subscribers": false,
        "emotes": false, "unique": false, "fetchedAt": "2026-11-10T12:00:00.000Z" });
    if let Ok(modes) = serde_json::from_value(modes) {
        s.chat.header.modes.insert("1001".into(), modes);
    }
}

/// The same tabs, for a narrow window: the tabs scroll and the buttons fold into one menu.
pub fn narrow(s: &mut State) {
    tabs(s);
}

/// The tabs with the add-a-channel popover open.
pub fn add(s: &mut State) {
    tabs(s);
    s.chat.main.menu = Some(super::header::HeaderMenu::Add);
    s.chat.header.add.login.focused = true;
}

/// The owner's channel as its broadcaster: slow mode, followers-only, emote-only and the chat delay on, a long pinned
/// message, and a poll running.
pub fn pinned(s: &mut State) {
    s.chat.tools = None;
    if let Some(snapshot @ TwitchModerationSnapshot::Moderator { .. }) =
        s.moderation.snapshots.get_mut("1001")
    {
        edit(snapshot, |value| {
            value["settings"]["value"]["follower_mode"] = json!(true);
            value["settings"]["value"]["follower_mode_duration"] = json!(10);
            value["settings"]["value"]["emote_mode"] = json!(true);
            value["shield"] = json!({ "kind": "ready", "value": true });
            value["pinned"]["value"]["text"] = json!(
                "Calls open at 8pm: type !call and your slot. Bonus hunt starts after the first ten calls, good luck everyone!"
            );
        });
    }
    if let Some(Ok(snapshot)) = s.home.snapshot.as_mut() {
        edit(snapshot, |value| {
            value["poll"] = json!({ "kind": "ready", "value": {
                "id": "poll-1", "title": "Which bonus do we open first?", "status": "ACTIVE", "durationSeconds": 180,
                "startedAt": "2026-11-10T11:58:00Z", "endedAt": null, "choices": [
                    { "id": "c1", "title": "Gates of Olympus", "votes": 214 },
                    { "id": "c2", "title": "Sugar Rush", "votes": 187 }
                ]
            }});
        });
    }
}

/// The chatters drawer on the owner's channel, roles from Twitch's lists, searched.
pub fn chatters(s: &mut State) {
    s.chat.tools = None;
    s.chat.header.chatters.open = Some(crate::app::pages::chat::ChatView::Main);
    let chatter = |id: &str, name: &str, role: &str| json!({ "userId": id, "login": name.to_lowercase(), "name": name, "role": role });
    let page = json!({ "roles": "listed", "channelId": "1001", "total": 1287, "cursor": "next",
        "fetchedAt": "2026-11-10T12:00:00.000Z", "chatters": [
            chatter("1001", "SampleViewer", "broadcaster"),
            chatter("5005", "CrewMod", "moderator"),
            chatter("5100", "NightOwl", "moderator"),
            chatter("4004", "MemberA", "vip"),
            chatter("3003", "Viewer", "viewer"),
            chatter("3010", "SpinDoctor", "viewer"),
            chatter("3011", "LuckyLynx", "viewer"),
            chatter("3012", "ReelDeal", "viewer"),
            chatter("3013", "MaxWinMo", "viewer"),
            chatter("3014", "BonusBuyer", "viewer"),
            chatter("3015", "ScatterSam", "viewer")
        ] });
    s.chat.header.chatters.read = Some(super::chatters::Read::Loading {
        channel: "1001".into(),
    });
    super::chatters::receive(s, "1001", None, false, Ok(page));
    s.chat.header.chatters.search = rune::TextEdit::new("o");
}

/// Seventy added channels on top of the owner's and a joined one: the first 54 added fill the EventSub budget, the rest
/// are read over IRC. A few are live or have unread messages.
fn many(s: &mut State) {
    let prefixes = [
        "slot", "bonus", "reel", "spin", "max", "hunt", "lucky", "jackpot", "casino", "wild",
    ];
    let suffixes = ["night", "queen", "king", "tv", "hq", "fan", "live"];
    let mut channels = vec![
        json!({ "userId": "1001", "login": "sampleviewer", "kind": "own", "reader": "eventsub" }),
        json!({ "userId": "4004", "login": "membera", "kind": "joined", "reader": "eventsub" }),
    ];
    let mut index = 0;
    for prefix in prefixes {
        for suffix in suffixes {
            let reader = if index < 54 { "eventsub" } else { "irc" };
            channels.push(
                json!({ "userId": format!("{}", 7000 + index), "login": format!("{prefix}{suffix}"),
                "kind": "monitored", "reader": reader }),
            );
            index += 1;
        }
    }
    if let Ok(channels) = serde_json::from_value(Value::Array(channels)) {
        super::apply(s, ChatEvent::Channels(channels));
    }
    let live = json!({ "viewers": 860, "startedAt": "2026-11-10T09:00:00Z", "title": "Sunday hunt",
        "category": "Slots" });
    s.chat.header.status = ["7006", "7041", "7069"]
        .into_iter()
        .filter_map(|id| {
            serde_json::from_value::<OwnerChatChannelStatus>(
                json!({ "userId": id, "avatarUrl": null, "live": live }),
            )
            .ok()
            .map(|status| (id.to_string(), status))
        })
        .collect();
    s.chat.header.unread = [
        (
            "7013".to_string(),
            Unread {
                messages: 31,
                mentions: 0,
            },
        ),
        (
            "7062".to_string(),
            Unread {
                messages: 9,
                mentions: 1,
            },
        ),
    ]
    .into_iter()
    .collect();
}

/// Many tabs, with the channel switcher open and searching "live": matches read over EventSub and over IRC.
pub fn many_tabs(s: &mut State) {
    many(s);
    s.chat.main.menu = Some(super::header::HeaderMenu::Switcher);
    s.chat.header.switcher.query = rune::TextEdit::new("live");
    s.chat.header.switcher.query.focused = true;
}

/// An added channel read over IRC: chat, a sub notice and a timeout (IRC names no moderator), as the owner sees them.
pub fn irc(s: &mut State) {
    let channels = json!([
        { "userId": "1001", "login": "sampleviewer", "kind": "own", "reader": "eventsub" },
        { "userId": "4004", "login": "membera", "kind": "joined", "reader": "eventsub" },
        { "userId": "7004", "login": "reelqueen", "kind": "monitored", "reader": "irc" }
    ]);
    if let Ok(channels) = serde_json::from_value(channels) {
        super::apply(s, ChatEvent::Channels(channels));
    }
    let message = |id: &str,
                   user: &str,
                   name: &str,
                   color: &str,
                   parts: Value,
                   at: &str,
                   extra: Value| {
        let text: String = parts
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let mut message = json!({
            "id": id, "channelId": "7004", "userId": user, "name": name, "login": name.to_lowercase(),
            "text": text, "color": color, "badges": [], "parts": parts, "reply": null, "source": null,
            "receivedAt": format!("2026-11-10T12:{at}.000Z")
        });
        if let (Some(message), Some(extra)) = (message.as_object_mut(), extra.as_object()) {
            message.extend(extra.clone());
        }
        message
    };
    let text = |copy: &str| json!([{ "kind": "text", "text": copy }]);
    let frame = json!({ "kind": "full", "snapshot": {
        "channelId": "7004", "epoch": "00000000-0000-4000-8000-000000000007", "revision": 6, "receivedCount": 5,
        "retainedBytes": 3000, "state": "live", "gaps": 0,
        "messages": [
            message("i1", "3003", "Viewer", "#ff7f50", text("first time catching this stream, the reel music is great"), "00:00", json!({})),
            message("i2", "3005", "SpinDoctor", "#9acd32", json!([
                { "kind": "text", "text": "that retrigger " },
                { "kind": "emote", "text": "PogChamp", "id": "305954156", "animated": false }
            ]), "00:12", json!({ "badges": [{ "setId": "subscriber", "version": "12", "months": 14 }] })),
            message("i3", "3006", "LuckyLou", "#c4a7e7", text("14 months and still chasing the max win"), "00:20",
                json!({ "notice": { "type": "resub", "system": "LuckyLou subscribed at Tier 1. They've subscribed for 14 months!" } })),
            message("i4", "3007", "CapsLock", "#eb6f92", text("WHY IS NOBODY TALKING ABOUT THE BONUS"), "00:31", json!({})),
            message("i5", "3003", "Viewer", "#ff7f50", text("gg, see you next hunt"), "00:52", json!({}))
        ],
        "moderation": [
            { "id": "l1", "at": "2026-11-10T12:00:40.000Z", "kind": "clear_user", "userId": "3007", "login": "capslock", "name": "capslock" },
            { "id": "l2", "at": "2026-11-10T12:00:40.000Z", "kind": "timeout", "userId": "3007", "login": "capslock",
              "name": "capslock", "seconds": 600, "moderator": "", "reason": null }
        ]
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        super::apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    super::tabs::select(s, "7004");
}

#[cfg(test)]
mod tests {
    use super::super::test_support::scene;

    #[test]
    fn the_header_scenes_show_what_they_name() {
        let rt = scene("chat-tabs");
        for key in [
            "chat-tab-1001",
            "chat-tab-7004",
            "chat-tab-mentions-7001",
            "chat-tab-unread-4004",
            "chat-tab-add",
        ] {
            assert!(rt.find(key).is_some(), "chat-tabs lacks {key}");
        }
        let rt = scene("chat-pinned");
        for key in [
            "chat-pinned",
            "chat-pinned-unpin",
            "chat-mode-slow",
            "chat-mode-followers",
            "chat-mode-emotes",
            "chat-mode-delay",
            "chat-mode-shield",
            "chat-running",
        ] {
            assert!(rt.find(key).is_some(), "chat-pinned lacks {key}");
        }
        let rt = scene("chat-chatters");
        for key in [
            "chat-chatters",
            "chat-chatters-search",
            "chat-chatter-5005",
            "chat-chatters-more",
        ] {
            assert!(rt.find(key).is_some(), "chat-chatters lacks {key}");
        }
        assert!(rt.find("chat-chatter-3003").is_none(), "searched out");
    }
}
