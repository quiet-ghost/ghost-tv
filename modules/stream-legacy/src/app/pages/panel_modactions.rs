//! Home's Mod actions panel: what moderators (and the owner) did in the owner's channel, newest first, from the
//! moderation feed's `channel.moderate` events since it connected.

use rune::{El, Icon, icon, row, text};
use rune_kit::Kit;
use stream_contract::TwitchActivity;
use stream_contract::TwitchModerationSnapshotModeratorFeedStreamsItemFeature as Feature;

use super::panel_moderation::{self as shared, Owner};
use crate::app::state::State;
use crate::app::{icons, theme, ui};

/// The most rows the panel draws.
const SHOWN: usize = 40;

/// How a kind of action is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Bans, timeouts, deletions, warnings.
    Enforce,
    /// Lifting one: unbans, untimeouts, approved requests.
    Restore,
    /// Chat modes.
    Mode,
    Raid,
    /// VIPs and moderators.
    Role,
    Other,
}

/// One action as a line: what it looks like and what it says after the moderator's name.
#[derive(Clone, Debug)]
pub struct Described {
    pub glyph: &'static Icon,
    pub tone: Tone,
    pub phrase: String,
}

/// `channel.moderate` (v2) actions in words; `{}` is the target. Unknown actions read as their own name.
pub fn describe(action: &str, target: Option<&str>) -> Described {
    let (glyph, tone, template): (&'static Icon, Tone, &str) = match action {
        "ban" => (&icons::BAN, Tone::Enforce, "banned {}"),
        "timeout" => (&icons::CLOCK, Tone::Enforce, "timed out {}"),
        "delete" => (&icons::TRASH, Tone::Enforce, "deleted a message from {}"),
        "warn" => (&icons::INFO, Tone::Enforce, "warned {}"),
        "clear" => (&icons::TRASH, Tone::Enforce, "cleared chat"),
        "unban" => (&icons::SHIELD, Tone::Restore, "unbanned {}"),
        "untimeout" => (&icons::SHIELD, Tone::Restore, "lifted {}'s timeout"),
        "approve_unban_request" => (&icons::SHIELD, Tone::Restore, "approved {}'s unban request"),
        "deny_unban_request" => (&icons::BAN, Tone::Enforce, "denied {}'s unban request"),
        "shared_chat_ban" => (&icons::BAN, Tone::Enforce, "banned {} in shared chat"),
        "shared_chat_timeout" => (&icons::CLOCK, Tone::Enforce, "timed out {} in shared chat"),
        "shared_chat_delete" => (
            &icons::TRASH,
            Tone::Enforce,
            "deleted a message from {} in shared chat",
        ),
        "shared_chat_unban" => (&icons::SHIELD, Tone::Restore, "unbanned {} in shared chat"),
        "shared_chat_untimeout" => (
            &icons::SHIELD,
            Tone::Restore,
            "lifted {}'s timeout in shared chat",
        ),
        "slow" => (&icons::SETTINGS, Tone::Mode, "turned on slow mode"),
        "slowoff" => (&icons::SETTINGS, Tone::Mode, "turned off slow mode"),
        "followers" => (
            &icons::SETTINGS,
            Tone::Mode,
            "turned on followers-only chat",
        ),
        "followersoff" => (
            &icons::SETTINGS,
            Tone::Mode,
            "turned off followers-only chat",
        ),
        "subscribers" => (
            &icons::SETTINGS,
            Tone::Mode,
            "turned on subscriber-only chat",
        ),
        "subscribersoff" => (
            &icons::SETTINGS,
            Tone::Mode,
            "turned off subscriber-only chat",
        ),
        "emoteonly" => (&icons::SETTINGS, Tone::Mode, "turned on emote-only chat"),
        "emoteonlyoff" => (&icons::SETTINGS, Tone::Mode, "turned off emote-only chat"),
        "uniquechat" => (&icons::SETTINGS, Tone::Mode, "turned on unique chat"),
        "uniquechatoff" => (&icons::SETTINGS, Tone::Mode, "turned off unique chat"),
        "raid" => (&icons::ROCKET, Tone::Raid, "started a raid to {}"),
        "unraid" => (&icons::ROCKET, Tone::Raid, "cancelled the raid"),
        "vip" => (&icons::STAR, Tone::Role, "made {} a VIP"),
        "unvip" => (&icons::STAR, Tone::Role, "removed {} as VIP"),
        "mod" => (&icons::STAR, Tone::Role, "made {} a moderator"),
        "unmod" => (&icons::STAR, Tone::Role, "removed {} as moderator"),
        "add_blocked_term" => (&icons::SHIELD, Tone::Other, "added a blocked term"),
        "remove_blocked_term" => (&icons::SHIELD, Tone::Other, "removed a blocked term"),
        "add_permitted_term" => (&icons::SHIELD, Tone::Other, "added a permitted term"),
        "remove_permitted_term" => (&icons::SHIELD, Tone::Other, "removed a permitted term"),
        other => {
            let words = other.replace('_', " ");
            return Described {
                glyph: &icons::SHIELD,
                tone: Tone::Other,
                phrase: match target {
                    Some(target) => format!("{words} · {target}"),
                    None => words,
                },
            };
        }
    };
    Described {
        glyph,
        tone,
        phrase: template.replace("{}", target.unwrap_or("someone")),
    }
}

/// The newest actions first.
pub fn newest<'a>(owner: &Owner<'a>) -> Vec<&'a TwitchActivity> {
    owner.feed.activity.iter().rev().take(SHOWN).collect()
}

fn action_row(k: &Kit, event: &TwitchActivity) -> El {
    let r = theme::rose();
    let described = describe(
        event.action.as_str(),
        event.target.as_ref().map(|target| target.as_str()),
    );
    let tone = match described.tone {
        Tone::Enforce => r.love,
        Tone::Restore => r.foam,
        Tone::Mode => r.iris,
        Tone::Raid => r.gold,
        Tone::Role => r.rose,
        Tone::Other => k.c.text_muted,
    };
    row()
        .w_full()
        .gap(10.0)
        .py(4.0)
        .center_y()
        .child(
            row()
                .w(24.0)
                .h(24.0)
                .radius(12.0)
                .fill(k.alpha(tone, 0.14))
                .center_y()
                .justify_center()
                .child(icon(described.glyph, 12.0).color(tone)),
        )
        .child(
            text(format!("{} {}", event.moderator.as_str(), described.phrase))
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .max_lines(2)
                .grow(1.0)
                .min_w(0.0),
        )
        // Twitch's time, in UTC like chat.
        .child(ui::caption(k, event.at.get(11..16).unwrap_or_default()))
}

pub fn body(s: &State, k: &Kit) -> El {
    let owner = match shared::owner(s) {
        Ok(owner) => owner,
        Err(why) => return shared::unready(k, why),
    };
    let mut list = shared::list("home-mod-actions");
    let notice = shared::feed_notice(k, &owner, Feature::Activity, "moderator actions");
    if !owner
        .feed
        .streams
        .iter()
        .any(|stream| stream.feature == Feature::Activity)
    {
        return list.children(notice);
    }
    list = list.children(notice);
    let shown = newest(&owner);
    if shown.is_empty() {
        return list.child(
            ui::caption(
                k,
                "Timeouts, bans, deletions, chat-mode changes and raids by you and your moderators appear here as they happen.",
            )
            .wrap()
            .w_full(),
        );
    }
    for event in shown {
        list = list.child(action_row(k, event));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_read_as_who_did_what_to_whom() {
        let timeout = describe("timeout", Some("Spammer"));
        assert_eq!(timeout.phrase, "timed out Spammer");
        assert_eq!(timeout.tone, Tone::Enforce);
        assert_eq!(describe("untimeout", Some("Viewer")).tone, Tone::Restore);
        assert_eq!(
            describe("approve_unban_request", Some("Viewer")).phrase,
            "approved Viewer's unban request"
        );
        assert_eq!(describe("slowoff", None).phrase, "turned off slow mode");
        assert_eq!(
            describe("raid", Some("membera")).phrase,
            "started a raid to membera"
        );
        assert_eq!(
            describe("delete", None).phrase,
            "deleted a message from someone"
        );
        // An action this version does not know still says what Twitch sent.
        assert_eq!(
            describe("new_thing", Some("Viewer")).phrase,
            "new thing · Viewer"
        );
    }
}
