//! Home's AutoMod queue: messages AutoMod holds in the owner's channel, oldest first, each with who sent it, why it
//! was held, and Approve / Deny when Twitch permits them.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use stream_contract::TwitchHeldMessage;
use stream_contract::TwitchModerationSnapshotModeratorActionsItem as Action;
use stream_contract::TwitchModerationSnapshotModeratorFeedStreamsItemFeature as Feature;

use super::moderation;
use super::panel_moderation::{self as shared};
use crate::app::state::State;
use crate::app::{theme, ui};

/// Why a message was held, in words: AutoMod and its category, or a blocked term.
pub fn reason(held: &TwitchHeldMessage) -> String {
    match (held.reason.as_str(), &held.category) {
        ("automod", Some(category)) => format!("AutoMod · {}", category.replace('_', " ")),
        ("automod", None) => "AutoMod".to_string(),
        ("blocked_term", _) => "Blocked term".to_string(),
        (other, _) => other.replace('_', " "),
    }
}

/// The number held, beside the panel's title.
pub fn count(s: &State, k: &Kit) -> Option<El> {
    let owner = shared::owner(s).ok()?;
    let held = owner.feed.held.len();
    (held > 0).then(|| ui::badge(k, held.to_string(), theme::rose().gold).key("automod-count"))
}

fn held_row(k: &Kit, held: &TwitchHeldMessage, channel: &str, permitted: bool) -> El {
    let decide = |label: &str, allow: bool, variant: ButtonVariant| {
        let (channel, id) = (channel.to_string(), held.id.to_string());
        Button::new(label)
            .variant(variant)
            .control_size(ControlSize::Small)
            .disabled(!permitted)
            .on_press(move |s: &mut Shell| {
                let s = s.stream_mut();
                moderation::decide_held(s, &channel, &id, allow)
            })
            .build(k)
            .key(format!(
                "automod-{}-{}",
                if allow { "approve" } else { "deny" },
                held.id.as_str()
            ))
    };
    col()
        .w_full()
        .gap(4.0)
        .py(6.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(held.name.as_str())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(ui::caption(k, reason(held)).truncate().shrink().min_w(0.0))
                .child(spacer())
                .child(ui::caption(k, held.held_at.get(11..16).unwrap_or_default())),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(held.text.as_str())
                        .wrap()
                        .max_lines(3)
                        .grow(1.0)
                        .min_w(0.0)
                        .font(k.ty.ui)
                        .color(k.c.text_muted),
                )
                .child(decide("Deny", false, ButtonVariant::Ghost))
                .child(decide("Approve", true, ButtonVariant::Outline)),
        )
}

pub fn body(s: &State, k: &Kit) -> El {
    let owner = match shared::owner(s) {
        Ok(owner) => owner,
        Err(why) => return shared::unready(k, why),
    };
    let mut list = shared::list("home-automod")
        .children(shared::feed_notice(
            k,
            &owner,
            Feature::Automod,
            "held messages",
        ))
        .children(shared::action_error(s, k, "home-automod-error"));
    if !owner
        .feed
        .streams
        .iter()
        .any(|stream| stream.feature == Feature::Automod)
    {
        return list;
    }
    if owner.feed.held.is_empty() {
        return list.child(
            ui::caption(
                k,
                "Nothing is held. Messages AutoMod catches wait here for you to approve or deny.",
            )
            .wrap()
            .w_full(),
        );
    }
    let permitted = owner.can(s, Action::Automod);
    for (index, held) in owner.feed.held.iter().enumerate() {
        if index > 0 {
            list = list.child(ui::divider(k));
        }
        list = list.child(held_row(k, held, &owner.channel, permitted));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(reason: &str, category: Option<&str>) -> TwitchHeldMessage {
        serde_json::from_value(serde_json::json!({
            "id": "h1", "userId": "3003", "name": "Viewer", "text": "hi", "reason": reason,
            "category": category, "heldAt": "2026-11-10T12:01:00Z"
        }))
        .expect("held message")
    }

    #[test]
    fn says_why_a_message_was_held() {
        assert_eq!(
            reason(&held("automod", Some("race_ethnicity_or_religion"))),
            "AutoMod · race ethnicity or religion"
        );
        assert_eq!(reason(&held("automod", None)), "AutoMod");
        assert_eq!(reason(&held("blocked_term", None)), "Blocked term");
    }
}
