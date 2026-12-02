//! What the Home moderation panels share: the owner's own channel and its moderation snapshot, read with the owner's
//! own Twitch sign-in from `/api/moderation/:channelId` and polled (`moderation::watch_home`) only while one of them
//! shows. Actions go through `moderation::act`, so they are sent once and never retried.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, col, row};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use stream_contract::{
    TwitchModerationSnapshot, TwitchModerationSnapshotModeratorActionsItem as Action,
    TwitchModerationSnapshotModeratorFeed as Feed,
    TwitchModerationSnapshotModeratorFeedStreamsItemFeature as Feature,
    TwitchModerationSnapshotModeratorFeedStreamsItemState as FeedState,
    TwitchModerationSnapshotModeratorReadableItem as Readable,
};

use super::moderation;
use crate::app::state::State;
use crate::app::ui;

/// The owner's channel as a moderator snapshot shows it.
pub struct Owner<'a> {
    pub channel: String,
    pub actions: &'a [Action],
    pub readable: &'a [Readable],
    pub feed: &'a Feed,
}

impl Owner<'_> {
    /// `action` is permitted and nothing else is being sent.
    pub fn can(&self, s: &State, action: Action) -> bool {
        !s.moderation.busy && self.actions.contains(&action)
    }
}

/// What a panel shows instead of the owner's moderation, while it cannot.
pub enum Unready<'a> {
    SignedOut,
    Loading,
    Failed(&'a str),
    /// Twitch did not confirm the owner as broadcaster of their own channel.
    Viewer,
}

/// The owner's moderation snapshot, or why there is none yet.
pub fn owner(s: &State) -> Result<Owner<'_>, Unready<'_>> {
    let Some(channel) = s.channel() else {
        return Err(Unready::SignedOut);
    };
    match s.moderation.snapshots.get(&channel) {
        Some(TwitchModerationSnapshot::Moderator {
            actions,
            readable,
            feed,
            ..
        }) => Ok(Owner {
            channel,
            actions,
            readable,
            feed,
        }),
        Some(TwitchModerationSnapshot::Viewer { .. }) => Err(Unready::Viewer),
        None => match &s.moderation.error {
            Some(message) => Err(Unready::Failed(message)),
            None => Err(Unready::Loading),
        },
    }
}

pub fn unready(k: &Kit, why: Unready) -> El {
    match why {
        Unready::SignedOut => ui::note(k, "Sign in with Twitch to moderate your channel."),
        Unready::Loading => ui::note(k, "Checking your channel's moderation on Twitch…"),
        Unready::Failed(message) => ui::error_text(k, "home-mod-error", message),
        Unready::Viewer => ui::paragraph(
            k,
            "Twitch did not confirm you as this channel's broadcaster, so its moderation is unavailable. Sign in again (Settings → Twitch account) with your channel's account.",
        ),
    }
}

/// The last action's failure, under a panel that sends actions. Nothing was resent.
pub fn action_error(s: &State, k: &Kit, key: &'static str) -> Option<El> {
    match (&s.moderation.error, s.moderation.snapshots.is_empty()) {
        (Some(message), false) => Some(ui::error_text(k, key, message)),
        _ => None,
    }
}

/// Why a private feed shows nothing, or that it may be incomplete; `None` while it is live and whole. `what` names
/// what it carries, as in "Twitch stopped sending {what}".
pub fn feed_notice(k: &Kit, owner: &Owner, feature: Feature, what: &str) -> Option<El> {
    let Some(stream) = owner
        .feed
        .streams
        .iter()
        .find(|stream| stream.feature == feature)
    else {
        return Some(
            ui::caption(
                k,
                format!(
                    "Showing {what} needs moderator permissions this Twitch sign-in lacks. Sign in again (Settings → Twitch account) to allow them."
                ),
            )
            .wrap()
            .w_full(),
        );
    };
    let key = match feature {
        Feature::Automod => "home-automod-reconnect",
        Feature::Suspicious => "home-suspicious-reconnect",
        Feature::Activity => "home-activity-reconnect",
    };
    let reconnect = |message: String| {
        let channel = owner.channel.clone();
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(ui::caption(k, message).wrap().grow(1.0).min_w(0.0))
            .child(
                Button::new("Reconnect")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        moderation::reconnect(s, &channel)
                    })
                    .build(k)
                    .key(key),
            )
    };
    match stream.state {
        FeedState::Live if stream.gaps == 0 => None,
        FeedState::Live | FeedState::Gap => Some(reconnect(format!(
            "Twitch missed some {what} ({} gaps); what shows may be incomplete.",
            stream.gaps
        ))),
        FeedState::Connecting => Some(ui::note(k, format!("Connecting to Twitch for {what}…"))),
        FeedState::Unavailable => Some(reconnect(format!(
            "Twitch stopped sending {what}. Reconnecting clears what was shown."
        ))),
    }
}

/// A compact list: rows stacked tightly, separated by space rather than lines.
pub fn list(key: &'static str) -> El {
    col().key(key).w_full().gap(2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::pages::home_dashboard::{Column, PanelId, Slot};
    use crate::app::pages::moderation::Purpose;
    use crate::app::scenes::SCENES;
    use crate::app::state::{Command, Page};
    use crate::app::view::view;
    use rune::{Env, Runtime};
    use serde_json::{Value, json};

    fn scene_state(name: &str) -> State {
        let mut state = State::default();
        let (_, setup) = SCENES
            .iter()
            .find(|(scene, _)| *scene == name)
            .expect("scene");
        setup(&mut state);
        state
    }

    fn scene(name: &str) -> Runtime<Shell> {
        let mut rt = Runtime::new(
            crate::testing::shell(scene_state(name)),
            crate::testing::shelled!(view),
            (1600.0, 2400.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn settle(rt: &mut Runtime<Shell>, change: impl FnOnce(&mut State)) {
        rt.update(|s, _| {
            let s = s.stream_mut();
            change(s)
        });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// The calls sent, in order, with their bodies; scheduled re-reads are marked `later`.
    fn calls(s: &State) -> Vec<(String, Option<Value>)> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some((call.path.clone(), call.body.clone())),
                Command::Later { call, .. } => Some((format!("later {}", call.path), None)),
                _ => None,
            })
            .collect()
    }

    fn show(s: &mut State, panel: PanelId) {
        s.home.layouts.current_mut().slots = vec![Slot {
            panel,
            column: Column::Side,
            visible: true,
        }];
    }

    fn owner_snapshot(readable: Value) -> Value {
        json!({
            "kind": "moderator", "actorId": "1001", "channelId": "1001", "role": "broadcaster",
            "actions": ["automod", "unban_request"], "readable": readable, "missingScopes": [],
            "settings": { "kind": "unavailable", "message": "No settings." },
            "pinned": { "kind": "ready", "value": null }, "shield": { "kind": "ready", "value": false },
            "feed": { "streams": [], "held": [], "suspicious": [], "activity": [] }
        })
    }

    #[test]
    fn home_reads_the_owners_moderation_only_while_a_moderation_panel_shows() {
        let mut s = scene_state("home");
        assert!(
            !moderation::watch_home(&mut s),
            "every moderation panel is hidden"
        );
        assert!(calls(&s).is_empty());

        show(&mut s, PanelId::UnbanRequests);
        assert!(moderation::watch_home(&mut s));
        assert!(!moderation::watch_home(&mut s), "one chain at a time");
        assert_eq!(calls(&s), vec![("/api/moderation/1001".to_string(), None)]);

        let snapshot = |s: &mut State| {
            moderation::receive(
                s,
                Purpose::Snapshot {
                    channel: "1001".into(),
                    poll: true,
                },
                Ok(owner_snapshot(json!(["unban_requests"]))),
            )
        };
        snapshot(&mut s);
        assert_eq!(
            calls(&s)[1..],
            [
                ("/api/moderation/1001/requests".to_string(), None),
                ("later /api/moderation/1001".to_string(), None),
            ]
        );

        // Another page: the chain ends with the next answer, and the requests are not read again.
        s.open(Page::Chat);
        s.commands.sent.clear();
        snapshot(&mut s);
        moderation::receive(
            &mut s,
            Purpose::Unban {
                channel: "1001".into(),
                cursor: None,
                poll: true,
            },
            Ok(json!({ "requests": [], "cursor": null })),
        );
        assert!(
            calls(&s).iter().all(|(path, _)| !path.starts_with("later")),
            "{:?}",
            calls(&s)
        );
        assert!(s.moderation.polling.is_empty());
        assert!(s.moderation.unban_polling.is_empty());
    }

    #[test]
    fn mods_in_chat_reads_nothing_from_twitch() {
        let mut s = scene_state("home");
        show(&mut s, PanelId::ActiveMods);
        assert!(!moderation::watch_home(&mut s));
        assert!(calls(&s).is_empty());
    }

    #[test]
    fn held_messages_and_unban_requests_are_decided_once_with_the_owners_sign_in() {
        let mut rt = scene("home-moderation");
        rt.state.stream_mut().commands.sent.clear();
        press(&mut rt, "automod-approve-h1");
        assert_eq!(
            calls(rt.state.stream()),
            vec![(
                "/api/moderation/1001/actions".to_string(),
                Some(json!({ "kind": "automod", "messageId": "h1", "decision": "ALLOW" }))
            )]
        );
        // Nothing else is sent while it is on its way.
        press(&mut rt, "automod-deny-h2");
        assert_eq!(calls(rt.state.stream()).len(), 1);

        // A failure is shown and not resent.
        settle(&mut rt, |s| {
            moderation::receive(
                s,
                Purpose::Act("1001".into()),
                Err(crate::service::client::ServiceError::Unreachable(
                    "reset".into(),
                )),
            )
        });
        assert_eq!(calls(rt.state.stream()).len(), 1);
        assert!(rt.find("home-automod-error").is_some());

        settle(&mut rt, |s| {
            s.moderation.resolution = rune::TextEdit::new("Welcome back")
        });
        press(&mut rt, "unban-deny-u2");
        assert_eq!(
            calls(rt.state.stream()).last().cloned(),
            Some((
                "/api/moderation/1001/actions".to_string(),
                Some(json!({
                    "kind": "unban_request", "requestId": "u2", "decision": "denied", "reason": "Welcome back"
                }))
            ))
        );

        settle(&mut rt, |s| s.moderation.busy = false);
        press(&mut rt, "unban-next");
        assert_eq!(
            calls(rt.state.stream()).last().cloned(),
            Some(("/api/moderation/1001/requests?after=c2".to_string(), None))
        );
    }

    #[test]
    fn decisions_follow_what_twitch_permits_and_missing_feeds_say_why() {
        let mut rt = scene("home-moderation");
        settle(&mut rt, |s| {
            if let Some(TwitchModerationSnapshot::Moderator { actions, feed, .. }) =
                s.moderation.snapshots.get_mut("1001")
            {
                actions.retain(|action| *action != Action::Automod);
                feed.streams
                    .retain(|stream| stream.feature != Feature::Activity);
            }
            s.commands.sent.clear();
        });
        press(&mut rt, "automod-approve-h1");
        assert!(
            calls(rt.state.stream()).is_empty(),
            "AutoMod decisions are not permitted"
        );
        // Unban requests are still permitted.
        press(&mut rt, "unban-approve-u1");
        assert_eq!(calls(rt.state.stream()).len(), 1);
        let Ok(owner) = owner(rt.state.stream()) else {
            panic!("the owner's snapshot");
        };
        assert!(
            !owner
                .feed
                .streams
                .iter()
                .any(|stream| stream.feature == Feature::Activity)
        );
        assert!(rt.find("home-mod-actions").is_some());
    }

    #[test]
    fn mod_actions_list_the_newest_first() {
        let s = scene_state("home-moderation");
        let Ok(owner) = owner(&s) else {
            panic!("the owner's snapshot");
        };
        let ids: Vec<&str> = super::super::panel_modactions::newest(&owner)
            .iter()
            .map(|event| event.id.as_str())
            .collect();
        assert_eq!(ids, ["a7", "a6", "a5", "a4", "a3", "a2", "a1"]);
    }
}
