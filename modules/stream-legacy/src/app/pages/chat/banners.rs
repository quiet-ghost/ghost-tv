//! Banners under the chat header. The pinned message, which Twitch shares only with the channel's moderators (from the
//! moderation snapshot), collapses to one line and can be unpinned where permitted. On the owner's own channel a
//! running poll, prediction or hype train from the stream manager's snapshot shows in one slim line that opens Home's
//! controls; it is hidden when nothing runs.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, Icon, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};
use serde_json::json;
use stream_contract::{
    OwnerChatChannelKind, TwitchModerationSnapshot,
    TwitchModerationSnapshotModeratorActionsItem as Action,
    TwitchModerationSnapshotModeratorPinned as Pinned, TwitchStreamActivityKind,
    TwitchStreamPollStatus, TwitchStreamPredictionStatus, TwitchStreamSnapshot,
    TwitchStreamSnapshotPoll as PollPart, TwitchStreamSnapshotPrediction as PredictionPart,
};

use super::{ChatView, shown};
use crate::app::pages::{home, moderation};
use crate::app::state::{Page, State};
use crate::app::{icons, theme, ui};

/// How long after it began a hype train still shows; the stream manager hears only its start.
const HYPE_TRAIN_SECONDS: i64 = 5 * 60;

/// The pinned message of the channel `view` shows, where this person moderates and Twitch shared it.
pub fn pinned(s: &State, k: &Kit, view: ChatView) -> Option<El> {
    let channel = view.channel(s)?.user_id.to_string();
    let Some(TwitchModerationSnapshot::Moderator {
        pinned: Pinned::Ready {
            value: Some(pin), ..
        },
        ..
    }) = s.moderation.snapshots.get(&channel)
    else {
        return None;
    };
    let r = theme::rose();
    let collapsed = s.chat.header.pinned_collapsed;
    let mut by = format!("Pinned by {}", pin.name.as_str());
    if let Some(ends) = &pin.ends_at {
        by.push_str(&format!(" · until {}", ui::moment(ends.as_str())));
    }
    let message = text(pin.text.to_string())
        .key(view.key("chat-pinned-text"))
        .font(k.ty.ui)
        .color(k.c.text_base)
        .selectable(true);
    let message = if collapsed {
        message.truncate()
    } else {
        message.wrap().w_full()
    };
    let mut body = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(ui::caption(k, by).truncate())
        .child(message);
    if !collapsed && moderation::permits(s, &channel, Action::Unpin) {
        let id = pin.id.to_string();
        let unpin = channel.clone();
        body = body.child(
            row().pt(4.0).child(
                Button::new("Unpin")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .disabled(s.moderation.busy)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        moderation::act(s, &unpin, json!({ "kind": "unpin", "messageId": id }))
                    })
                    .build(k)
                    .key(view.key("chat-pinned-unpin")),
            ),
        );
    }
    Some(
        row()
            .key(view.key("chat-pinned"))
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(8.0)
            .items_start()
            .fill(k.alpha(r.gold, 0.08))
            .child(
                row()
                    .h(18.0)
                    .center_y()
                    .child(icon(&icons::PIN, 14.0).color(r.gold)),
            )
            .child(body)
            .child(
                IconButton::new(if collapsed {
                    &rune_kit::glyphs::CHEVRON_DOWN
                } else {
                    &rune_kit::glyphs::CHEVRON_UP
                })
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label(if collapsed {
                    "Show the whole pinned message"
                } else {
                    "Collapse the pinned message"
                })
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.header.pinned_collapsed = !s.chat.header.pinned_collapsed
                })
                .build(k)
                .key(view.key("chat-pinned-toggle")),
            ),
    )
}

/// What is running on the owner's channel, as one line: its icon, a label and a detail.
#[derive(Clone, Debug)]
pub struct Running {
    pub icon: &'static Icon,
    pub label: String,
    pub detail: String,
}

/// The poll, prediction or hype train running now, in that order of precedence.
pub fn running(snapshot: &TwitchStreamSnapshot) -> Option<Running> {
    if let PollPart::Ready { value: Some(poll) } = &snapshot.poll
        && poll.status == TwitchStreamPollStatus::Active
    {
        let votes: i64 = poll.choices.iter().map(|choice| choice.votes).sum();
        return Some(Running {
            icon: &icons::POLL,
            label: format!("Poll · {}", poll.title.as_str()),
            detail: format!(
                "{} vote{}",
                home::grouped(votes),
                if votes == 1 { "" } else { "s" }
            ),
        });
    }
    if let PredictionPart::Ready {
        value: Some(prediction),
    } = &snapshot.prediction
    {
        let state = match prediction.status {
            TwitchStreamPredictionStatus::Active => Some("Open"),
            TwitchStreamPredictionStatus::Locked => Some("Locked · pick the winner"),
            _ => None,
        };
        if let Some(state) = state {
            return Some(Running {
                icon: &icons::TROPHY,
                label: format!("Prediction · {}", prediction.title.as_str()),
                detail: state.into(),
            });
        }
    }
    snapshot
        .activity
        .iter()
        .find(|item| item.kind == TwitchStreamActivityKind::HypeTrain)
        .filter(|item| {
            home::between(item.at.as_str(), snapshot.fetched_at.as_str())
                .is_some_and(|age| (0..HYPE_TRAIN_SECONDS).contains(&age))
        })
        .map(|item| Running {
            icon: &icons::ROCKET,
            label: "Hype train".into(),
            detail: item.detail.to_string(),
        })
}

/// The slim banner for what runs on the owner's own channel, which opens Home's controls.
pub fn stream(s: &State, k: &Kit) -> Option<El> {
    if shown(s)?.kind != OwnerChatChannelKind::Own {
        return None;
    }
    let Some(Ok(snapshot)) = &s.home.snapshot else {
        return None;
    };
    let now = running(snapshot)?;
    let r = theme::rose();
    Some(
        row()
            .key("chat-running")
            .w_full()
            .h(30.0)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .fill(k.alpha(r.iris, 0.1))
            .cursor(rune::Cursor::Pointer)
            .hover(k.alpha(r.iris, 0.16))
            .help("Open Home's controls")
            .on_press(|s: &mut Shell| {
                let s = s.stream_mut();
                s.open(Page::Home)
            })
            .child(icon(now.icon, 14.0).color(r.iris))
            .child(
                text(now.label)
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .truncate(),
            )
            .child(
                text(now.detail)
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .truncate(),
            )
            .child(rune::spacer())
            .child(icon(&rune_kit::glyphs::ARROW_RIGHT, 12.0).color(k.c.icon_faint)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str = include_str!(
        "../../../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json"
    );

    fn snapshot(change: impl FnOnce(&mut serde_json::Value)) -> TwitchStreamSnapshot {
        let mut value: serde_json::Value = serde_json::from_str(SNAPSHOT).expect("fixture");
        change(&mut value);
        serde_json::from_value(value).expect("snapshot")
    }

    #[test]
    fn shows_an_active_poll_before_a_prediction_and_a_recent_hype_train_last() {
        let poll = json!({ "id": "p1", "title": "Next slot?", "status": "ACTIVE", "durationSeconds": 120,
            "startedAt": "2026-11-13T12:00:00Z", "endedAt": null, "choices": [
                { "id": "c1", "title": "Gates", "votes": 3 }, { "id": "c2", "title": "Sugar", "votes": 2 }
            ] });
        let prediction = json!({ "id": "r1", "title": "Max win?", "status": "LOCKED", "winningOutcomeId": null,
            "windowSeconds": 120, "createdAt": "2026-11-13T12:00:00Z", "lockedAt": "2026-11-13T12:02:00Z",
            "endedAt": null, "outcomes": [] });
        let both = snapshot(|value| {
            value["poll"] = json!({ "kind": "ready", "value": poll.clone() });
            value["prediction"] = json!({ "kind": "ready", "value": prediction.clone() });
        });
        let now = running(&both).expect("poll");
        assert_eq!(now.label, "Poll · Next slot?");
        assert_eq!(now.detail, "5 votes");
        let locked = snapshot(|value| {
            value["poll"] = json!({ "kind": "ready", "value": null });
            value["prediction"] = json!({ "kind": "ready", "value": prediction.clone() });
        });
        assert_eq!(
            running(&locked).map(|now| now.detail),
            Some("Locked · pick the winner".into())
        );
        let train = |at: &str| {
            snapshot(|value| {
                value["poll"] = json!({ "kind": "ready", "value": null });
                value["prediction"] = json!({ "kind": "ready", "value": null });
                value["fetchedAt"] = json!("2026-11-13T12:10:00.000Z");
                value["activity"] = json!([{ "id": "h1", "kind": "hype_train", "at": at, "actor": null,
                    "detail": "Level 2 · 1,200 / 2,000", "message": null }]);
            })
        };
        assert_eq!(
            running(&train("2026-11-13T12:07:00.000Z")).map(|now| now.label),
            Some("Hype train".into())
        );
        assert!(running(&train("2026-11-13T11:50:00.000Z")).is_none());
    }
}
