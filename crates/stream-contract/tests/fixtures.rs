//! Real service responses (captured by `scripts/build/contract-fixtures.ts`) must deserialize into the generated types.

use serde::de::DeserializeOwned;
use stream_contract::{
    AntePriceCell, AntePriceView, AntePriceViewStake, BonusHuntHistoryView, BonusHuntView,
    FailureBody, GamePickerCatalog, GamePickerSpin, HostEventSnapshot, HostPreferences,
    HostRemoteStatus, HostSignInStatus, LedgerHistoryView, LedgerReportView, LedgerWorkspace,
    ServiceRegistration,
};

fn fixture<T: DeserializeOwned>(name: &str) -> T {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: {error}"))
}

#[test]
fn event_snapshot_carries_every_domain() {
    let snapshot: HostEventSnapshot = fixture("event-snapshot");
    let domains = snapshot.domains;
    assert!(domains.hunt.is_some());
    assert!(domains.widget_target.is_some());
    assert!(domains.giveaways.is_some());
    assert!(domains.calls.is_some());
}

#[test]
fn sign_in_and_hosting_statuses_parse() {
    assert!(matches!(
        fixture::<HostSignInStatus>("sign-in-waiting"),
        HostSignInStatus::Waiting { .. }
    ));
    assert!(matches!(
        fixture::<HostSignInStatus>("sign-in-signed-in"),
        HostSignInStatus::SignedIn { .. }
    ));
    let remote: HostRemoteStatus = fixture("remote-status");
    assert!(remote.consented && remote.enabled);
    let preferences: HostPreferences = fixture("host-preferences");
    assert_eq!(preferences.enabled_tools.len(), 3);
}

#[test]
fn registration_and_failures_parse() {
    let registration: ServiceRegistration = fixture("service-registration");
    assert_eq!(registration.pid.get(), 4242);
    let failure: FailureBody = fixture("failure");
    assert_eq!(
        failure.error.message,
        "Only the install's owner can sign the owner in."
    );
}

#[test]
fn ledger_views_parse() {
    let report: LedgerReportView = fixture("report-view");
    assert_eq!(report.summary.pnl, "$20.00");
    assert_eq!(report.series.len(), 3);
    let history: LedgerHistoryView = fixture("history-view");
    assert_eq!(history.total, 4);
    let workspace: LedgerWorkspace = fixture("ledger-workspace");
    assert_eq!(
        workspace.to.as_deref().map(|to| &to[..10]),
        Some("2026-11-10")
    );
}

#[test]
fn hunt_views_parse() {
    let hunt: BonusHuntView = fixture("hunt-view");
    assert_eq!(hunt.entries.len(), 4);
    assert_eq!(hunt.rates.len(), 1);
    assert!(hunt.orders.stake_ascending.is_some());
    let history: BonusHuntHistoryView = fixture("hunt-history");
    assert_eq!(history.items.len(), 2);
    assert_eq!(history.active_id, Some(hunt.id));
}

#[test]
fn catalog_tools_parse() {
    let catalog: GamePickerCatalog = fixture("game-picker-catalog");
    assert_eq!(catalog.eligible_count, 12);
    assert_eq!(catalog.providers.len(), 5);
    let spin: GamePickerSpin = fixture("game-picker-spin");
    assert!(usize::try_from(spin.winner_index).is_ok_and(|winner| winner < spin.entries.len()));
    let ante: AntePriceView = fixture("ante-price-view");
    assert!(matches!(ante.stake, AntePriceViewStake::Valid { ref text } if text == "$0.50"));
    assert!(
        ante.rows
            .iter()
            .flat_map(|row| &row.cells)
            .any(|cell| matches!(cell, AntePriceCell::Priced { .. }))
    );
}

#[test]
fn stream_manager_snapshot_parses() {
    use stream_contract::{
        TwitchStreamBroadcast, TwitchStreamSnapshot, TwitchStreamSnapshotBroadcast,
        TwitchStreamSnapshotPoll,
    };
    let snapshot: TwitchStreamSnapshot = fixture("stream-snapshot");
    assert!(snapshot.missing_scopes.is_empty());
    assert!(matches!(
        snapshot.broadcast,
        TwitchStreamSnapshotBroadcast::Ready {
            value: TwitchStreamBroadcast::Live {
                uptime_seconds: 5400,
                ..
            }
        }
    ));
    assert!(matches!(
        snapshot.poll,
        TwitchStreamSnapshotPoll::Ready { value: Some(ref poll) } if poll.choices.len() == 3
    ));
}

#[test]
fn channel_point_rewards_and_queue_parse() {
    use stream_contract::{TwitchRewardQueue, TwitchRewards, TwitchStreamSnapshot};
    let rewards: TwitchRewards = fixture("stream-rewards");
    assert!(rewards.rewards.iter().any(|reward| !reward.manageable));
    assert!(rewards.rewards.iter().any(|reward| reward.paused));
    let snapshot: TwitchStreamSnapshot = fixture("stream-snapshot");
    assert!(matches!(
        snapshot.rewards,
        TwitchRewardQueue::Ready { ref redemptions, more: false } if redemptions.len() == 4
    ));
}

#[test]
fn whisper_inbox_and_conversation_deserialize() {
    use stream_contract::{
        TwitchWhisperConversation, TwitchWhisperDirection, TwitchWhisperInbox,
        TwitchWhisperReceiving,
    };
    let inbox: TwitchWhisperInbox = fixture("whisper-inbox");
    assert_eq!(inbox.unread, 3);
    assert!(inbox.can_send);
    assert!(matches!(inbox.receiving, TwitchWhisperReceiving::Live));
    assert_eq!(inbox.conversations[0].user.login.as_str(), "maxwinmia");
    let conversation: TwitchWhisperConversation = fixture("whisper-conversation");
    assert_eq!(conversation.messages.len(), 3);
    assert_eq!(
        conversation.messages[1].direction,
        TwitchWhisperDirection::Sent
    );
}

#[test]
fn user_cards_deserialize_with_every_part() {
    use stream_contract::{
        TwitchSubGifter, TwitchSubTier, TwitchUserBan, TwitchUserCard, TwitchUserCardBan,
        TwitchUserCardFollow, TwitchUserCardReason, TwitchUserCardSubscription, TwitchUserRolePart,
        TwitchUserSubscription,
    };
    let card: TwitchUserCard = fixture("user-card");
    assert!(matches!(
        card.subscription,
        TwitchUserCardSubscription::Ready {
            value: TwitchUserSubscription::Subscribed {
                tier: TwitchSubTier::Tier1,
                gifter: None,
                months: Some(months),
            }
        } if months.get() == 14
    ));
    assert!(matches!(card.vip, TwitchUserRolePart::Ready { ref value } if value.value));
    assert!(matches!(
        card.ban,
        TwitchUserCardBan::Ready {
            value: TwitchUserBan::TimedOut { .. }
        }
    ));
    let moderator: TwitchUserCard = fixture("user-card-mod");
    assert!(matches!(
        moderator.subscription,
        TwitchUserCardSubscription::Ready {
            value: TwitchUserSubscription::Subscribed {
                gifter: Some(TwitchSubGifter::User { .. }),
                ..
            }
        }
    ));
    let viewer: TwitchUserCard = fixture("user-card-viewer");
    assert!(matches!(
        viewer.follow,
        TwitchUserCardFollow::Unavailable {
            reason: TwitchUserCardReason::NotModerator,
            ..
        }
    ));
    assert!(matches!(
        viewer.subscription,
        TwitchUserCardSubscription::Ready {
            value: TwitchUserSubscription::Badge {
                tier: Some(TwitchSubTier::Tier2),
                ..
            }
        }
    ));
}

#[test]
fn emote_set_deserializes_with_a_named_failure() {
    use stream_contract::{
        ChatEmoteProviderStatusState, OwnerChatEmoteProvider, OwnerChatEmoteSet,
    };
    let set: OwnerChatEmoteSet = fixture("emote-set");
    assert!(set.emotes.iter().any(|emote| emote.zero_width));
    assert!(
        set.emotes
            .iter()
            .any(|emote| emote.provider == OwnerChatEmoteProvider::X7tv && emote.animated)
    );
    assert!(set.providers.iter().any(|status| matches!(
        status.state,
        ChatEmoteProviderStatusState::Unavailable { .. }
    )));
}

/// Patterns with Unicode classes (`\p{L}`) match as the service's Zod schemas do, with the Unicode flag.
#[test]
fn unicode_class_patterns_accept_what_the_service_sends() {
    use stream_contract::{ChatPreferencesAppearanceFontFamily, TwitchStreamCommandTagsItem};
    for name in ["Segoe UI", "Noto Sans, sans-serif", "Ünïcode Sans"] {
        assert!(
            name.parse::<ChatPreferencesAppearanceFontFamily>().is_ok(),
            "{name}"
        );
    }
    assert!(
        "Font;drop"
            .parse::<ChatPreferencesAppearanceFontFamily>()
            .is_err()
    );
    for tag in ["English", "Español", "日本語", "Slots2"] {
        assert!(tag.parse::<TwitchStreamCommandTagsItem>().is_ok(), "{tag}");
    }
    assert!("two words".parse::<TwitchStreamCommandTagsItem>().is_err());
}

#[test]
fn chat_preferences_deserialize_with_their_defaults() {
    let record: stream_contract::ChatPreferencesRecord = fixture("chat-preferences");
    let appearance = record.preferences.appearance.expect("appearance");
    assert_eq!(appearance.font_family.as_str(), "Segoe UI");
}
