//! Named states for headless renders (`--snap out.png --scene NAME`) and view tests, built from the contract fixtures
//! the service itself produced.

use crate::StreamState;
use ghost_kernel::Shell;
use stream_contract::{
    BonusHuntView, CallsValue, HostEventChange, HostEventSnapshot, HostRemoteStatus,
    HostSignInStatus, HostTunnelState, HuntValue,
};

use rune::TextEdit;
use rune::{Cx, El, col, row};

use super::onboarding::{Onboarding, Step};
use super::pages::chat::header_scenes;
use super::pages::home;
use super::pages::obs;
use super::state::{Connection, Page, State};
use super::{icons, theme, ui};
use crate::service::client::ServiceError;
use crate::service::events::StreamEvent;

const SNAPSHOT: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/event-snapshot.json");
const REMOTE: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/remote-status.json");
const WAITING: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/sign-in-waiting.json");
const REPORT: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/report-view.json");
const HISTORY: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/history-view.json");
const TIMELINE: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/game-timeline-view.json");
const CURRENCY_TOTALS: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/currency-totals-view.json");
const LEDGER: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/ledger-workspace.json");
const WALLET: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/wallet-view.json");
const OVERLAY: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/overlay-sample.json");
const SIGNED_IN: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/sign-in-signed-in.json");
const HUNT: &str = include_str!("../../../../crates/stream-contract/tests/fixtures/hunt-view.json");
const HUNT_HISTORY: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/hunt-history.json");
const PICKER: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/game-picker-catalog.json");
const PICKER_SPIN: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/game-picker-spin.json");
const ANTE: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/ante-price-view.json");
const STREAM: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");
const REWARDS: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/stream-rewards.json");
const WHISPER_INBOX: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/whisper-inbox.json");
const WHISPER_CONVERSATION: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/whisper-conversation.json");
const USER_CARD: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/user-card.json");
const USER_CARD_MOD: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/user-card-mod.json");
const USER_CARD_VIEWER: &str =
    include_str!("../../../../crates/stream-contract/tests/fixtures/user-card-viewer.json");

fn fixture<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

fn connected(s: &mut State) {
    s.connection = Some(Connection::Connected {
        origin: "http://127.0.0.1:3090".into(),
    });
}

fn welcome(s: &mut State) {
    connected(s);
    s.set_sign_in(HostSignInStatus::SignedOut { owner: None });
}

fn sign_in(s: &mut State) {
    welcome(s);
    s.onboarding = Some(Onboarding {
        step: Step::SignIn,
        crew: false,
        returning: false,
    });
}

fn reconnect(s: &mut State) {
    connected(s);
    let status = serde_json::json!({
        "kind": "reconnect",
        "owner": { "userId": "1001", "login": "sampleviewer" },
        "message": "Your saved Twitch sign-in can no longer be used: ghost-stream now signs in with its own Twitch app, or this computer's keyring key changed. Sign in again as @sampleviewer; your history, crew and settings are kept.",
    });
    if let Ok(status) = serde_json::from_value(status) {
        s.set_sign_in(status);
    }
}

fn waiting(s: &mut State) {
    sign_in(s);
    if let Some(status) = fixture(WAITING) {
        s.set_sign_in(status);
    }
}

fn failed(s: &mut State) {
    s.connection = Some(Connection::Failed {
        message: "The ghost-stream service stopped while starting (exit status: 1). Its log is at ~/.local/share/ghost-stream/service.log.".into(),
    });
}

/// Signed in with the live fixture workspace; hosting off.
pub fn home(s: &mut State) {
    connected(s);
    s.sign_in = fixture(SIGNED_IN);
    s.remote = fixture::<HostRemoteStatus>(REMOTE).map(|remote| HostRemoteStatus {
        consented: false,
        enabled: false,
        state: HostTunnelState::Off,
        ..remote
    });
    // Live stream data comes from Twitch, so this one is written here rather than captured from the service.
    s.overview = serde_json::from_value(serde_json::json!({
        "channelId": "1001", "login": "sampleviewer", "name": "SampleViewer", "title": "Saturday bonus hunt",
        "category": "Slots", "language": "en", "fetchedAt": "2026-11-10T12:00:00.000Z",
        "broadcast": { "kind": "live", "viewers": 128, "startedAt": "2026-11-10T10:30:00Z" }
    }))
    .ok()
    .map(Ok);
    // A scene sends nothing: it connects the event stream from another page, then shows Home.
    s.page = Page::Workspaces;
    if let Some(snapshot) = fixture::<HostEventSnapshot>(SNAPSHOT) {
        s.apply_stream(StreamEvent::Snapshot(Box::new(snapshot)));
    }
    s.page = Page::Home;
    // The stream manager, as the service answered it (the fixture's Twitch side is a fixed sample).
    if let Some(snapshot) = fixture(STREAM) {
        home::show(s, snapshot);
    }
}

/// Home with a quick action's dialog open, partly filled in.
fn home_dialog(s: &mut State, modal: home::Modal) {
    home(s);
    s.home.modal = Some(modal);
    let forms = &mut s.home.forms;
    forms.poll_title = TextEdit::new("Which bonus do we open first?");
    forms.poll_choices[0] = TextEdit::new("Gates of Olympus");
    forms.poll_choices[1] = TextEdit::new("Sweet Bonanza");
    forms.prediction_title = TextEdit::new("Does the hunt profit?");
    forms.prediction_outcomes[0] = TextEdit::new("Profit");
    forms.prediction_outcomes[1] = TextEdit::new("Loss");
    forms.raid = TextEdit::new("friendlyghost");
}

/// Home while the owner arranges panels: each panel's controls, and chat waiting to be added.
fn home_customize(s: &mut State) {
    home(s);
    s.home.customizing = true;
}

/// Home mid-drag: Stream health lifted and carried up, about to land above Now.
fn home_drag(s: &mut State) {
    use super::pages::home_dashboard::{Column, PanelDrag, PanelId};
    home(s);
    s.home.drag = Some(PanelDrag {
        panel: PanelId::Health,
        from: [400.0, 900.0],
        dx: 60.0,
        dy: -260.0,
        target: Some((Column::Main, 0)),
    });
}

/// Home with Stream stats leading the main column and the preview and goals beside it, from the fixture's live
/// broadcast; chat stays hidden.
fn home_stats(s: &mut State) {
    use super::pages::home_dashboard::{Column, PanelId, Slot};
    home(s);
    let slot = |panel, column, visible| Slot {
        panel,
        column,
        visible,
    };
    s.home.layouts.current_mut().slots = vec![
        slot(PanelId::Stats, Column::Main, true),
        slot(PanelId::Workspace, Column::Main, true),
        slot(PanelId::Now, Column::Main, true),
        slot(PanelId::Health, Column::Main, true),
        slot(PanelId::Preview, Column::Side, true),
        slot(PanelId::Goals, Column::Side, true),
        slot(PanelId::Activity, Column::Side, true),
        slot(PanelId::Chat, Column::Side, false),
    ];
}

/// Home with the Rewards queue panel shown at the top of the side column.
pub fn home_rewards(s: &mut State) {
    use super::pages::home_dashboard::{Column, PanelId, default_layout, move_panel};
    home(s);
    let mut slots = default_layout();
    move_panel(&mut slots, PanelId::Rewards, Column::Side, 0);
    s.home.layouts.current_mut().slots = slots;
}

/// Manage rewards open over the panel: ghost-stream's rewards, and one made on Twitch shown read-only.
pub fn home_rewards_manage(s: &mut State) {
    home_rewards(s);
    s.rewards.manage = Some(super::pages::panel_rewards::Manage {
        rewards: fixture::<stream_contract::TwitchRewards>(REWARDS).map(|found| Ok(found.rewards)),
        ..Default::default()
    });
}

/// Manage rewards editing one of ghost-stream's rewards.
fn home_rewards_edit(s: &mut State) {
    home_rewards_manage(s);
    let first = s
        .rewards
        .manage
        .as_ref()
        .and_then(|manage| manage.rewards.as_ref())
        .and_then(|rewards| rewards.as_ref().ok())
        .and_then(|rewards| rewards.first().cloned());
    if let (Some(manage), Some(reward)) = (&mut s.rewards.manage, first) {
        manage.form = Some(super::pages::panel_rewards::RewardForm::editing(&reward));
    }
}

/// Home with the Whispers panel at the top of the side column and one conversation open, a reply being typed.
fn home_whispers(s: &mut State) {
    use super::pages::home_dashboard::{self, Column, PanelId};
    home(s);
    let mut layout = home_dashboard::default_layout();
    home_dashboard::move_panel(&mut layout, PanelId::Whispers, Column::Side, 0);
    s.home.layouts.current_mut().slots = layout;
    // Opening SlotFan's conversation read it; the other two stay unread.
    s.whispers.inbox =
        fixture::<stream_contract::TwitchWhisperInbox>(WHISPER_INBOX).map(|mut inbox| {
            for entry in &mut inbox.conversations {
                if entry.user.user_id.as_str() == "2002" {
                    inbox.unread -= entry.unread;
                    entry.unread = 0;
                }
            }
            Ok(inbox)
        });
    s.whispers.open = Some("2002".into());
    s.whispers.conversation = fixture(WHISPER_CONVERSATION);
    s.whispers.composer = TextEdit::new("Maybe next Saturday!");
}

/// Three saved layouts with the switcher's menu open on the first.
fn home_layouts(s: &mut State) {
    use super::pages::home_dashboard::HomeMenu;
    home(s);
    s.home.layouts.save_as("Just chatting").ok();
    s.home.layouts.save_as("Raid night").ok();
    s.home.layouts.switch(0);
    s.home.menu = Some(HomeMenu::Layouts);
}

/// The columns split evenly instead of the default's wide main column.
fn home_split(s: &mut State) {
    use super::pages::home_layout::Split;
    home(s);
    s.home.layouts.current_mut().split = Split::new(0.5);
}

/// Two Activity feeds beside Now and the workspace: everything, and only raids and cheers with its filter open.
fn home_activity_filter(s: &mut State) {
    use super::pages::home_dashboard::{Column, HomeMenu, PanelId, Slot};
    use super::pages::home_layout::{ActivityFilter, Feed};
    use stream_contract::TwitchStreamActivityKind as Kind;
    home(s);
    let slot = |panel, column| Slot {
        panel,
        column,
        visible: true,
    };
    let layout = s.home.layouts.current_mut();
    layout.slots = vec![
        slot(PanelId::Now, Column::Main),
        slot(PanelId::Workspace, Column::Main),
        slot(PanelId::Activity, Column::Side),
        slot(PanelId::Activity2, Column::Side),
    ];
    layout.set_filter(
        Feed::Second,
        ActivityFilter::All.toggled(Kind::Raid).toggled(Kind::Cheer),
    );
    s.home.menu = Some(HomeMenu::Filter(Feed::Second));
}

/// The owner's moderation snapshot: slow mode on at 10 seconds, Shield Mode off.
fn owner_moderation(s: &mut State) {
    super::pages::moderation::receive(
        s,
        super::pages::moderation::Purpose::Snapshot {
            channel: "1001".into(),
            poll: false,
        },
        Ok(moderator_snapshot()),
    );
}

/// The strip with moderation shortcuts beside the stream actions, showing slow mode on.
fn home_quick_strip(s: &mut State) {
    use super::pages::home_quick::QuickAction;
    home(s);
    owner_moderation(s);
    let quick = &mut s.home.quick;
    for action in [
        QuickAction::Marker,
        QuickAction::Shoutout,
        QuickAction::Raid,
        QuickAction::Ad,
    ] {
        quick.remove(action);
    }
    for action in [
        QuickAction::Shield,
        QuickAction::Slow,
        QuickAction::EmoteOnly,
        QuickAction::ClearChat,
        QuickAction::Announcement,
    ] {
        quick.add(action);
    }
}

/// Offline with chat and activity in a wide main column and the status panels in a narrow side column, as an owner
/// arranged it: nothing running, no ad scheduled, no stream counted yet.
fn home_offline_narrow(s: &mut State) {
    use super::pages::home_dashboard::{Column, PanelId, Slot};
    use super::pages::home_layout::Split;
    home(s);
    if let Ok(mut snapshot) = serde_json::from_str::<serde_json::Value>(STREAM) {
        snapshot["broadcast"] =
            serde_json::json!({ "kind": "ready", "value": { "kind": "offline" } });
        snapshot["poll"] = serde_json::json!({ "kind": "ready", "value": null });
        snapshot["prediction"] = serde_json::json!({ "kind": "ready", "value": null });
        snapshot["ads"]["value"]["nextAdAt"] = serde_json::Value::Null;
        snapshot["ads"]["value"]["durationSeconds"] = serde_json::json!(0);
        snapshot["ads"]["value"]["snoozeCount"] = serde_json::json!(0);
        snapshot["ads"]["value"]["prerollFreeSeconds"] = serde_json::json!(0);
        snapshot["activity"] = serde_json::json!([]);
        snapshot["session"] = serde_json::Value::Null;
        if let Ok(snapshot) = serde_json::from_value(snapshot) {
            home::show(s, snapshot);
        }
    }
    let slot = |panel, column| Slot {
        panel,
        column,
        visible: true,
    };
    let layout = s.home.layouts.current_mut();
    layout.split = Split::new(0.66);
    layout.slots = vec![
        slot(PanelId::Activity, Column::Main),
        slot(PanelId::Chat, Column::Main),
        slot(PanelId::Now, Column::Side),
        slot(PanelId::Automod, Column::Side),
        slot(PanelId::ActiveMods, Column::Side),
        slot(PanelId::Stats, Column::Side),
        slot(PanelId::Health, Column::Side),
        slot(PanelId::Workspace, Column::Side),
    ];
}

/// Customize mode's action editor with the Add action menu open.
fn home_quick_actions(s: &mut State) {
    use super::pages::home_dashboard::HomeMenu;
    home_quick_strip(s);
    s.home.customizing = true;
    s.home.menu = Some(HomeMenu::AddAction);
}

fn hosting(s: &mut State) {
    home(s);
    s.remote = fixture(REMOTE);
}

/// Hosting, with one joined workspace and the account menu open.
fn account_menu(s: &mut State) {
    hosting(s);
    let joined = serde_json::json!({
        "id": "5b0c6f1e-2a7d-4c3b-9e8f-1a2b3c4d5e6f",
        "host": { "userId": "2002", "login": "crewhost" },
        "member": { "userId": "1001", "login": "sampleviewer", "grants": ["giveaways"] },
        "origin": "https://crewhost.fixture.opentunnel.xyz",
        "pairedAt": "2026-11-10T12:00:00.000Z",
    });
    s.workspaces.list = serde_json::from_value(joined).into_iter().collect();
    s.account = super::account::Account::Menu;
}

/// Asking before logging out.
fn log_out(s: &mut State) {
    home(s);
    s.account = super::account::Account::ConfirmLogOut;
}

/// The owner logged out: the sign-in screen names the account that owns this install.
fn logged_out(s: &mut State) {
    connected(s);
    let status = serde_json::json!({
        "kind": "signed-out",
        "owner": { "userId": "1001", "login": "sampleviewer" },
    });
    if let Ok(status) = serde_json::from_value(status) {
        s.set_sign_in(status);
    }
}

/// This install's saved tool preferences, as the service answers them.
fn preferences(s: &mut State, revision: i64, tools: serde_json::Value) {
    use super::settings;
    let answer = serde_json::json!({ "revision": revision, "enabledTools": tools, "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] }, "quickActions": ["poll", "prediction", "ad", "raid", "shoutout", "marker", "clip"] });
    settings::receive(s, settings::Purpose::Load, Ok(answer));
}

/// The first run's gambling question, on a new install (nothing saved yet).
fn onboarding_gambling(s: &mut State) {
    welcome(s);
    s.sign_in = fixture(SIGNED_IN);
    s.remote = fixture(REMOTE);
    preferences(
        s,
        0,
        serde_json::json!([
            "hunts",
            "game-picker",
            "ante-prices",
            "reports",
            "imports",
            "account"
        ]),
    );
    s.onboarding = Some(Onboarding {
        step: Step::Gambling,
        crew: false,
        returning: false,
    });
}

/// Settings over Home: an owner who keeps history but turned off the stream's gambling tools.
fn settings(s: &mut State) {
    home(s);
    preferences(s, 3, serde_json::json!(["reports", "imports", "account"]));
    s.settings.open = true;
}

fn settings_hosting(s: &mut State) {
    settings(s);
    s.remote = fixture(REMOTE);
    s.settings.section = super::settings::Section::Hosting;
}

/// Signing in again from Settings, waiting for the code on Twitch.
fn settings_account(s: &mut State) {
    use super::settings::{Renewal, Section};
    settings(s);
    s.settings.section = Section::Account;
    s.settings.renewal = fixture(WAITING).map(Renewal::Status);
}

fn settings_about(s: &mut State) {
    settings(s);
    s.settings.section = super::settings::Section::About;
}

fn reports(s: &mut State) {
    home(s);
    s.page = Page::Reports;
    s.reports.report = fixture(REPORT);
    s.reports.history = fixture(HISTORY);
    s.reports.workspace = fixture(LEDGER);
    s.reports.currencies = fixture(CURRENCY_TOTALS).map(Ok);
    s.reports.game = Some(("Gates of Olympus".into(), "Pragmatic Play".into()));
    s.reports.timeline = fixture(TIMELINE).map(Ok);
    // The pointer over the chart's second day, so the readout shows it.
    s.reports.chart_hover = Some(1);
}

fn imports(s: &mut State) {
    home(s);
    s.page = Page::Imports;
    s.imports.bets = fixture(LEDGER);
}

fn show_wallet(s: &mut State, view: Result<serde_json::Value, ServiceError>) {
    use super::pages::wallet;
    home(s);
    s.page = Page::Wallet;
    let asked = wallet::path(&s.wallet);
    wallet::receive(s, wallet::Purpose::Load(asked), view);
}

fn wallet(s: &mut State) {
    show_wallet(
        s,
        serde_json::from_str(WALLET).map_err(|error| ServiceError::Protocol(error.to_string())),
    );
}

fn wallet_settings(s: &mut State) {
    wallet(s);
    s.wallet.tab = 2;
}

/// A deposit's details opened: its ID and the linked external transfer.
fn wallet_detail(s: &mut State) {
    wallet(s);
    s.wallet.open = Some("d1".into());
}

/// The combined USD estimate waiting for reference rates.
fn wallet_rates(s: &mut State) {
    let Some(mut view) = fixture::<serde_json::Value>(WALLET) else {
        return;
    };
    view["combined"] = serde_json::json!({
        "kind": "unavailable",
        "message": "Historical rates are missing for 2 currency/date combinations (2026-11-06:USD, 2026-11-08:USD). Update reference rates to use the combined estimate. The Currencies view and bet history remain available.",
    });
    show_wallet(s, Ok(view));
}

pub(crate) fn chat(s: &mut State) {
    use crate::service::chat::ChatEvent;
    home(s);
    s.page = Page::Chat;
    let channels = serde_json::json!([
        { "userId": "1001", "login": "sampleviewer", "kind": "own" },
        { "userId": "4004", "login": "membera", "kind": "joined" }
    ]);
    if let Ok(channels) = serde_json::from_value(channels) {
        super::pages::chat::apply(s, ChatEvent::Channels(channels));
    }
    let badges = |id: &str| match id {
        "b" => {
            serde_json::json!([{ "setId": "vip", "version": "1" }, { "setId": "subscriber", "version": "12" }])
        }
        "c" => serde_json::json!([{ "setId": "moderator", "version": "1" }]),
        _ => serde_json::json!([]),
    };
    // Each sender has their own Twitch ID; the text is what the parts spell.
    let message = |id: &str,
                   name: &str,
                   color: &str,
                   parts: serde_json::Value,
                   reply: serde_json::Value| {
        let user = match id {
            "b" => "4004",
            "c" => "5005",
            _ => "3003",
        };
        let text: String = parts
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        serde_json::json!({
            "id": id, "channelId": "1001", "userId": user, "name": name, "login": name.to_lowercase(),
            "text": text, "color": color, "badges": badges(id), "parts": parts, "reply": reply, "source": null,
            "receivedAt": "2026-11-10T12:00:00.000Z"
        })
    };
    let frame = serde_json::json!({ "kind": "full", "snapshot": {
        "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000001", "revision": 3, "receivedCount": 3,
        "retainedBytes": 600, "state": "live", "gaps": 0, "messages": [
            message("a", "Viewer", "#ff7f50", serde_json::json!([{ "kind": "text", "text": "!join" }]), serde_json::Value::Null),
            message("b", "MemberA", "#9acd32", serde_json::json!([
                { "kind": "text", "text": "gl on the hunt " },
                { "kind": "emote", "text": "PogChamp", "id": "305954156", "animated": false }
            ]), serde_json::Value::Null),
            message("c", "CrewMod", "#1e90ff", serde_json::json!([
                { "kind": "mention", "userId": "1001", "text": "@sampleviewer" },
                { "kind": "text", "text": " calls are open, type your game in chat" }
            ]), serde_json::json!({ "messageId": "b", "userId": "4004", "name": "MemberA" }))
        ]
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        super::pages::chat::apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    history_read(s, "1001");
    // Badge art comes from Twitch, so this catalogue is written here; images do not load headless.
    let art = |name: &str| format!("https://static-cdn.jtvnw.net/badges/v1/{name}/2");
    let catalogue = serde_json::json!({ "badges": [
        { "setId": "moderator", "version": "1", "title": "Moderator", "imageUrl": art("moderator") },
        { "setId": "subscriber", "version": "12", "title": "1-Year Subscriber", "imageUrl": art("sub-12") },
        { "setId": "vip", "version": "1", "title": "VIP", "imageUrl": art("vip") }
    ], "unavailable": [] });
    super::pages::chat::receive(
        s,
        super::pages::chat::Purpose::Badges("1001".into()),
        Ok(catalogue),
    );
}

/// Chat settings with logging off and nothing added: what a first open shows.
fn chat_settings_off(s: &mut State) {
    use super::pages::chat::Purpose as ChatPurpose;
    use super::pages::chat::settings::Purpose;
    chat(s);
    s.chat.settings.open = Some(crate::app::pages::chat::ChatView::Main);
    let answer = |s: &mut State, purpose: Purpose, value: serde_json::Value| {
        super::pages::chat::receive(s, ChatPurpose::Settings(purpose), Ok(value));
    };
    let status = serde_json::json!({
        "policy": { "kind": "off", "retentionDays": 7 }, "generation": 0, "messages": 0, "bytes": 0,
        "oldestAt": null, "limitBytes": 1_073_741_824, "freeBytes": 214_748_364_800_i64,
        "gaps": 0, "lastGapAt": null, "blocked": false
    });
    answer(
        s,
        Purpose::Monitored,
        serde_json::json!({ "channels": [], "limit": 500 }),
    );
    answer(s, Purpose::Status, status.clone());
    s.chat.settings.pages = vec![None];
    answer(
        s,
        Purpose::Search(None),
        serde_json::json!({ "status": status, "entries": [], "next": null }),
    );
    s.chat.settings.section = super::pages::chat::settings::Section::Logs;
    s.chat.settings.logs.view = super::pages::chat::settings::LogsView::Settings;
}

/// Chat settings with two added channels, logging on for 30 days, and a page of saved messages.
fn chat_settings(s: &mut State) {
    use super::pages::chat::Purpose as ChatPurpose;
    use super::pages::chat::settings::Purpose;
    use crate::service::chat::ChatEvent;
    chat(s);
    let channels = serde_json::json!([
        { "userId": "1001", "login": "sampleviewer", "kind": "own" },
        { "userId": "4004", "login": "membera", "kind": "joined" },
        { "userId": "7001", "login": "slotnight", "kind": "monitored" },
        { "userId": "7002", "login": "bonusbuys", "kind": "monitored" }
    ]);
    if let Ok(channels) = serde_json::from_value(channels) {
        super::pages::chat::apply(s, ChatEvent::Channels(channels));
    }
    s.chat.settings.open = Some(crate::app::pages::chat::ChatView::Main);
    let answer = |s: &mut State, purpose: Purpose, value: serde_json::Value| {
        super::pages::chat::receive(s, ChatPurpose::Settings(purpose), Ok(value));
    };
    answer(
        s,
        Purpose::Monitored,
        serde_json::json!({ "channels": [
            { "userId": "7001", "login": "slotnight", "name": "SlotNight" },
            { "userId": "7002", "login": "bonusbuys", "name": "BonusBuys" }
        ], "limit": 500 }),
    );
    let status = serde_json::json!({
        "policy": { "kind": "on", "retentionDays": 30 }, "generation": 1, "messages": 12480,
        "bytes": 6_291_456, "oldestAt": "2026-10-12T18:04:00.000Z", "limitBytes": 1_073_741_824,
        "freeBytes": 214_748_364_800_i64, "gaps": 1, "lastGapAt": "2026-11-09T22:10:00.000Z", "blocked": false
    });
    answer(s, Purpose::Status, status.clone());
    let entry = |cursor: u64, channel: &str, name: &str, text: &str, at: &str| {
        serde_json::json!({ "cursor": cursor, "message": {
            "id": format!("log-{cursor}"), "channelId": channel, "userId": "3003", "name": name,
            "login": name.to_lowercase(), "text": text, "color": "#9acd32", "badges": [],
            "parts": [{ "kind": "text", "text": text }], "reply": null, "source": null, "receivedAt": at
        }})
    };
    s.chat.settings.pages = vec![None];
    answer(
        s,
        Purpose::Search(None),
        serde_json::json!({ "status": status, "next": 40, "entries": [
            entry(43, "7001", "Viewer", "that max win on the last spin", "2026-11-10T11:58:00.000Z"),
            entry(42, "1001", "CrewMod", "calls close in five minutes", "2026-11-10T11:41:00.000Z"),
            entry(41, "7002", "MemberA", "gl on the hunt", "2026-11-09T21:03:00.000Z")
        ]}),
    );
    s.chat.settings.section = super::pages::chat::settings::Section::Logs;
}

/// The same settings in the chat docked beside another page.
fn chat_settings_docked(s: &mut State) {
    chat_settings(s);
    s.page = Page::Home;
    s.chat.docked = true;
}

fn docked(s: &mut State) {
    chat(s);
    s.page = Page::Home;
    s.chat.docked = true;
}

/// Home's Chat panel on the owner's own channel, while the Chat page has another channel (MemberA) selected.
pub(crate) fn home_chat(s: &mut State) {
    use super::pages::home_dashboard::{Column, PanelId, Slot};
    use crate::service::chat::ChatEvent;
    chat(s);
    let message = |id: &str, name: &str, color: &str, text: &str| {
        serde_json::json!({
            "id": id, "channelId": "4004", "userId": "6006", "name": name, "login": name.to_lowercase(),
            "text": text, "color": color, "badges": [], "parts": [{ "kind": "text", "text": text }],
            "reply": null, "source": null, "receivedAt": "2026-11-10T12:01:00.000Z"
        })
    };
    let frame = serde_json::json!({ "kind": "full", "snapshot": {
        "channelId": "4004", "epoch": "00000000-0000-4000-8000-000000000002", "revision": 2, "receivedCount": 2,
        "retainedBytes": 300, "state": "live", "gaps": 0, "messages": [
            message("h1", "SlotFan", "#c4a7e7", "membera's stream is live too"),
            message("h2", "SlotFan", "#c4a7e7", "watching both")
        ]
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        super::pages::chat::apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    s.chat.selected = Some("4004".into());
    s.page = Page::Home;
    let slot = |panel, column| Slot {
        panel,
        column,
        visible: true,
    };
    s.home.layouts.current_mut().slots = vec![
        slot(PanelId::Now, Column::Main),
        slot(PanelId::Activity, Column::Main),
        slot(PanelId::Workspace, Column::Main),
        slot(PanelId::Chat, Column::Side),
        slot(PanelId::Health, Column::Side),
    ];
}

/// The broadcaster's own moderation snapshot, as the service answers it.
fn moderator_snapshot() -> serde_json::Value {
    serde_json::json!({
        "kind": "moderator", "actorId": "1001", "channelId": "1001", "role": "broadcaster",
        // Everything but warnings, whose consent this sign-in lacks.
        "actions": ["delete", "clear", "ban", "timeout", "unban", "announcement", "pin", "update_pin", "unpin", "slow", "followers", "delay", "subscribers", "emotes_only", "unique", "automod", "shield", "unban_request", "suspicious", "add_moderator", "remove_moderator", "add_vip", "remove_vip", "raid", "cancel_raid", "shoutout", "marker"],
        "readable": ["pins", "shield", "unban_requests"], "missingScopes": ["moderator:manage:warnings"],
        "settings": { "kind": "ready", "value": {
            "slow_mode": true, "slow_mode_wait_time": 10, "follower_mode": false, "follower_mode_duration": null,
            "subscriber_mode": false, "emote_mode": false, "unique_chat_mode": false,
            "non_moderator_chat_delay": true, "non_moderator_chat_delay_duration": 4
        }},
        "pinned": { "kind": "ready", "value": { "id": "p1", "name": "SampleViewer", "text": "Calls open at 8pm", "endsAt": "2026-11-10T12:20:00Z" } },
        "shield": { "kind": "ready", "value": false },
        "feed": {
            "streams": [
                { "feature": "automod", "state": "live", "gaps": 0 },
                { "feature": "suspicious", "state": "live", "gaps": 0 },
                { "feature": "activity", "state": "live", "gaps": 0 }
            ],
            "held": [{ "id": "h1", "userId": "3003", "name": "Viewer", "text": "buy followers at …", "reason": "automod", "category": "aggressive", "heldAt": "2026-11-10T12:01:00Z" }],
            "suspicious": [{ "id": "s1", "userId": "5005", "name": "NewAccount", "text": "hi", "status": "ACTIVE_MONITORING" }],
            "activity": [{ "id": "a1", "action": "timeout", "moderator": "CrewMod", "target": "Spammer", "at": "2026-11-10T11:58:00Z" }]
        }
    })
}

fn moderation(s: &mut State) {
    chat(s);
    s.page = Page::Chat;
    s.chat.tools = Some(crate::app::pages::chat::ChatView::Main);
    let snapshot = moderator_snapshot();
    super::pages::moderation::receive(
        s,
        super::pages::moderation::Purpose::Snapshot {
            channel: "1001".into(),
            poll: false,
        },
        Ok(snapshot),
    );
    let requests = serde_json::json!({ "requests": [{
        "id": "u1", "userId": "6006", "name": "Banned", "text": "I was joking, sorry", "createdAt": "2026-11-09T21:14:00Z"
    }], "cursor": "c2" });
    super::pages::moderation::receive(
        s,
        super::pages::moderation::Purpose::Unban {
            channel: "1001".into(),
            cursor: None,
            poll: true,
        },
        Ok(requests),
    );
}

/// Home with the moderation panels shown: mod actions, the AutoMod queue and unban requests on the owner's channel,
/// and the moderators who wrote in chat in the last minutes (timed from now, since that panel reads the clock).
fn home_moderation(s: &mut State) {
    use super::pages::home_dashboard::{Column, PanelId, Slot};
    use crate::service::chat::ChatEvent;
    moderation(s);
    s.chat.tools = None;
    s.page = Page::Home;
    let slot = |panel, column| Slot {
        panel,
        column,
        visible: true,
    };
    s.home.layouts.current_mut().slots = vec![
        slot(PanelId::Automod, Column::Main),
        slot(PanelId::UnbanRequests, Column::Main),
        slot(PanelId::ModActions, Column::Side),
        slot(PanelId::ActiveMods, Column::Side),
    ];
    if let Some(stream_contract::TwitchModerationSnapshot::Moderator { feed, .. }) =
        s.moderation.snapshots.get_mut("1001")
    {
        let more = serde_json::json!([
            { "id": "h2", "userId": "5006", "name": "LoudFan", "text": "this streamer is ****ing trash lol", "reason": "automod", "category": "swearing", "heldAt": "2026-11-10T12:02:10Z" },
            { "id": "h3", "userId": "5007", "name": "PromoBot", "text": "free spins at cheapslots dot com", "reason": "blocked_term", "category": null, "heldAt": "2026-11-10T12:03:40Z" }
        ]);
        if let Ok(more) = serde_json::from_value::<Vec<_>>(more) {
            feed.held.extend(more);
        }
        let activity = serde_json::json!([
            { "id": "a2", "action": "slow", "moderator": "SampleViewer", "target": null, "at": "2026-11-10T11:59:10Z" },
            { "id": "a3", "action": "delete", "moderator": "CrewMod", "target": "PromoBot", "at": "2026-11-10T12:00:02Z" },
            { "id": "a4", "action": "ban", "moderator": "CrewMod", "target": "PromoBot", "at": "2026-11-10T12:00:05Z" },
            { "id": "a5", "action": "untimeout", "moderator": "NightOwl", "target": "Spammer", "at": "2026-11-10T12:02:30Z" },
            { "id": "a6", "action": "vip", "moderator": "SampleViewer", "target": "MemberA", "at": "2026-11-10T12:03:00Z" },
            { "id": "a7", "action": "raid", "moderator": "SampleViewer", "target": "friendlyghost", "at": "2026-11-10T12:04:45Z" }
        ]);
        if let Ok(activity) = serde_json::from_value::<Vec<_>>(activity) {
            feed.activity.extend(activity);
        }
    }
    let requests = serde_json::json!({ "requests": [
        { "id": "u1", "userId": "6006", "name": "Banned", "text": "I was joking, sorry", "createdAt": "2026-11-09T21:14:00Z" },
        { "id": "u2", "userId": "6007", "name": "OldTroll", "text": "It's been a year, I'd like another chance. Won't spam again.", "createdAt": "2026-11-10T08:02:00Z" }
    ], "cursor": "c2" });
    super::pages::moderation::receive(
        s,
        super::pages::moderation::Purpose::Unban {
            channel: "1001".into(),
            cursor: None,
            poll: false,
        },
        Ok(requests),
    );
    // Recent chat, so the mods panel has someone to show.
    let now = chrono::Utc::now();
    let at = |seconds: i64| {
        (now - chrono::Duration::seconds(seconds))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let line = |id: &str, user: &str, name: &str, color: &str, badge: &str, seconds: i64| {
        serde_json::json!({
            "id": id, "channelId": "1001", "userId": user, "name": name, "login": name.to_lowercase(),
            "text": "on it", "color": color, "badges": [{ "setId": badge, "version": "1" }],
            "parts": [{ "kind": "text", "text": "on it" }], "reply": null, "source": null, "receivedAt": at(seconds)
        })
    };
    let frame = serde_json::json!({ "kind": "full", "snapshot": {
        "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000002", "revision": 1, "receivedCount": 3,
        "retainedBytes": 600, "state": "live", "gaps": 0, "messages": [
            line("m1", "1001", "SampleViewer", "#c4a7e7", "broadcaster", 420),
            line("m2", "5100", "NightOwl", "#9ccfd8", "moderator", 200),
            line("m3", "5005", "CrewMod", "#1e90ff", "moderator", 25)
        ]
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        super::pages::chat::apply(s, ChatEvent::Frame(Box::new(frame)));
    }
}

/// The user card for a viewer picked in chat, with the mod tools closed.
fn moderation_user(s: &mut State) {
    moderation(s);
    s.chat.tools = None;
    let picked = s
        .chat
        .snapshots
        .get("1001")
        .and_then(|snapshot| snapshot.messages.first())
        .cloned();
    if let Some(message) = picked {
        super::pages::moderation::open_user(s, "1001", &message);
    }
}

/// Typing `/` in the composer as the broadcaster: the commands Twitch permits, with their usage.
fn chat_commands(s: &mut State) {
    moderation(s);
    s.chat.tools = None;
    s.chat.main.composer = rune::TextEdit::new("/");
    s.chat.main.composer.focused = true;
}

/// The command list filtered by what was typed, in the chat docked at its narrowest.
fn chat_commands_docked(s: &mut State) {
    chat_commands(s);
    s.page = Page::Home;
    s.chat.docked = true;
    s.chat.dock_width = super::pages::chat::DockWidth::new(super::pages::chat::DockWidth::MIN);
    s.chat.main.composer = rune::TextEdit::new("/un");
    s.chat.main.composer.focused = true;
}

/// Replying in the chat docked at its narrowest, with a command's usage under way.
fn chat_reply_docked(s: &mut State) {
    moderation(s);
    s.chat.tools = None;
    s.page = Page::Home;
    s.chat.docked = true;
    s.chat.dock_width = super::pages::chat::DockWidth::new(super::pages::chat::DockWidth::MIN);
    s.chat.main.reply = Some(("b".into(), "MemberA".into()));
    s.chat.main.composer = rune::TextEdit::new("/timeout viewer 10m");
}

/// The user card opened with `/user`, on its saved logs.
fn chat_user_logs(s: &mut State) {
    use super::pages::chat::user_card::{self, Purpose, UserTab};
    moderation(s);
    s.chat.tools = None;
    user_card::open_card(s, "1001", "4004", "membera", Some("MemberA"));
    user_card::pick_tab(s, UserTab::Logs);
    let entry = |cursor: u64, text: &str, at: &str| {
        serde_json::json!({ "cursor": cursor, "message": {
            "id": format!("log-{cursor}"), "channelId": "1001", "userId": "4004", "name": "MemberA",
            "login": "membera", "text": text, "color": "#9acd32", "badges": [],
            "parts": [{ "kind": "text", "text": text }], "reply": null, "source": null, "receivedAt": at
        }})
    };
    let status = serde_json::json!({
        "policy": { "kind": "on", "retentionDays": 30 }, "generation": 1, "messages": 12480,
        "bytes": 6_291_456, "oldestAt": "2026-10-12T18:04:00.000Z", "limitBytes": 1_073_741_824,
        "freeBytes": 214_748_364_800_i64, "gaps": 0, "lastGapAt": null, "blocked": false
    });
    user_card::receive(
        s,
        Purpose::Logs {
            user_id: "4004".into(),
            before: None,
        },
        Ok(
            serde_json::json!({ "status": status, "next": 40, "entries": [
                entry(43, "gl on the hunt", "2026-11-10T11:58:00.000Z"),
                entry(42, "that bonus paid 400x", "2026-11-09T21:41:00.000Z"),
                entry(41, "first", "2026-11-08T20:03:00.000Z")
            ]}),
        ),
    );
}

/// Gives the open user card the service's answer from `fixture`; a timeout in it ends eight minutes from now.
fn card_facts(s: &mut State, fixture: &str) {
    use super::pages::chat::user_card::{self, Purpose};
    let Ok(mut card) = serde_json::from_str::<serde_json::Value>(fixture) else {
        return;
    };
    if card["ban"]["value"]["kind"] == "timed_out" {
        let until = chrono::Utc::now() + chrono::Duration::seconds(8 * 60 - 1);
        card["ban"]["value"]["until"] = until
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            .into();
    }
    let (channel, user_id) = (
        card["channelId"].as_str().unwrap_or_default().to_string(),
        card["userId"].as_str().unwrap_or_default().to_string(),
    );
    user_card::receive(s, Purpose::Card { channel, user_id }, Ok(card));
}

/// The card for a VIP subscriber in your own channel, picked from their message: every fact, and every action.
fn chat_card(s: &mut State) {
    moderation(s);
    s.chat.tools = None;
    let picked = s
        .chat
        .snapshots
        .get("1001")
        .and_then(|snapshot| snapshot.messages.first())
        .cloned();
    if let Some(message) = picked {
        super::pages::chat::user_card::open_user(s, "1001", &message);
    }
    card_facts(s, USER_CARD);
}

/// The card for one of your moderators: a gifted sub, and Remove moderator rather than Make moderator.
fn chat_card_mod(s: &mut State) {
    moderation(s);
    s.chat.tools = None;
    super::pages::chat::user_card::open_card(s, "1001", "5005", "crewmod", Some("CrewMod"));
    card_facts(s, USER_CARD_MOD);
}

/// A viewer's card in a channel you watch but do not moderate: what Twitch shares, and no moderation.
fn chat_card_viewer(s: &mut State) {
    use crate::service::chat::ChatEvent;
    chat(s);
    s.chat.selected = Some("4004".into());
    super::pages::moderation::receive(
        s,
        super::pages::moderation::Purpose::Snapshot {
            channel: "4004".into(),
            poll: false,
        },
        Ok(serde_json::json!({ "kind": "viewer", "actorId": "1001", "channelId": "4004" })),
    );
    let frame = serde_json::json!({ "kind": "full", "snapshot": {
        "channelId": "4004", "epoch": "00000000-0000-4000-8000-000000000003", "revision": 1, "receivedCount": 1,
        "retainedBytes": 200, "state": "live", "gaps": 0, "messages": [{
            "id": "v1", "channelId": "4004", "userId": "3003", "name": "Viewer", "login": "viewer",
            "text": "that bonus paid 400x", "color": "#ff7f50",
            "badges": [{ "setId": "subscriber", "version": "2024", "months": 26 }],
            "parts": [{ "kind": "text", "text": "that bonus paid 400x" }], "reply": null, "source": null,
            "receivedAt": "2026-11-10T12:00:00.000Z"
        }]
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        super::pages::chat::apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    super::pages::chat::user_card::open_card(s, "4004", "3003", "viewer", Some("Viewer"));
    card_facts(s, USER_CARD_VIEWER);
}

fn widgets(s: &mut State) {
    home(s);
    s.page = Page::Widgets;
    let management = serde_json::json!({
        "runtime": "ready",
        "configuration": {
            "kind": "configured", "revision": 3, "link": "active", "targetHuntId": null,
            "settings": {
                "colors": { "background": "#191724", "panel": "#1f1d2e", "text": "#e0def4", "muted": "#908caa", "accent": "#c4a7e7" },
                "opacity": 0.96, "textScale": 1, "rowCount": 4,
                "metrics": ["start-cost", "winnings", "total", "remaining", "run-average-x", "required-x"],
                "sections": ["opening", "previous-result", "highlights", "games"]
            }
        }
    });
    super::pages::widgets::receive(s, super::pages::widgets::Purpose::Load, Ok(management));
    let sample =
        serde_json::from_str(OVERLAY).map_err(|error| ServiceError::Protocol(error.to_string()));
    super::pages::widgets::receive(s, super::pages::widgets::Purpose::Preview, sample);
}

/// A hunt part-way through opening, its history, and the widget showing it.
pub fn hunts(s: &mut State) {
    use super::pages::{hunts, widgets};
    home(s);
    s.page = Page::Hunts;
    let active = fixture::<BonusHuntView>(HUNT);
    if let (Some(live), Some(view)) = (&mut s.live, &active) {
        live.hunt = Some(HuntValue {
            active: Some(view.clone()),
        });
    }
    let history = serde_json::from_str(HUNT_HISTORY)
        .map_err(|error| ServiceError::Protocol(error.to_string()));
    hunts::receive(s, hunts::Purpose::History, history);
    let management = serde_json::json!({
        "runtime": "ready",
        "configuration": {
            "kind": "configured", "revision": 3, "link": "active",
            "targetHuntId": active.as_ref().map(|view| view.id),
            "settings": {
                "colors": { "background": "#191724", "panel": "#1f1d2e", "text": "#e0def4", "muted": "#908caa", "accent": "#c4a7e7" },
                "opacity": 0.96, "textScale": 1, "rowCount": 4,
                "metrics": ["start-cost", "winnings", "total", "remaining", "run-average-x", "required-x"],
                "sections": ["opening", "previous-result", "highlights", "games"]
            }
        }
    });
    widgets::receive(s, widgets::Purpose::Load, Ok(management));
    let sample =
        serde_json::from_str(OVERLAY).map_err(|error| ServiceError::Protocol(error.to_string()));
    widgets::receive(s, widgets::Purpose::Preview, sample);
    s.hunts.payout = rune::TextEdit::new("4");
    let preview = serde_json::json!({ "multiplier": "2.00×", "conversion": "AR$4,000.00 at the saved hunt rate" });
    if let Some(path) = hunts::payout_preview_path(s) {
        hunts::receive(s, hunts::Purpose::PayoutPreview(path), Ok(preview));
    }
}

/// The same hunt back in collection, its third bonus about to be opened again.
fn hunts_collecting(s: &mut State) {
    use stream_contract::BonusHuntViewPhase;
    hunts(s);
    s.hunts.payout = rune::TextEdit::default();
    s.hunts.payout_preview = None;
    if let Some(view) = s
        .live
        .as_mut()
        .and_then(|live| live.hunt.as_mut()?.active.as_mut())
    {
        view.phase = BonusHuntViewPhase::Collecting {
            resume_entry_id: view.entries.get(2).map(|entry| entry.id),
        };
    }
}

/// Collecting, editing its dollar bonus in the dialog (converted at the hunt's saved rate).
fn hunts_edit(s: &mut State) {
    use super::pages::hunts;
    hunts_collecting(s);
    let Some(entry) = hunts::shown(s).and_then(|view| view.entries.get(2).cloned()) else {
        return;
    };
    hunts::open_edit(s, &entry);
    let preview =
        serde_json::json!({ "multiplier": null, "conversion": "AR$2,000.00 · saved hunt rate" });
    if let Some(path) = hunts::stake_preview_path(s) {
        hunts::receive(s, hunts::Purpose::StakePreview(path), Ok(preview));
    }
}

/// Collecting, with Add game open on a searched catalogue page: verified games, and slugs still to load.
fn hunts_add(s: &mut State) {
    use super::pages::hunts;
    hunts_collecting(s);
    hunts::open_add(s);
    s.hunts.search = rune::TextEdit::new("bonanza");
    let game = |slug: &str, title: &str, provider: &str| {
        serde_json::json!({ "slug": slug, "game": {
            "key": format!("rainbet:{slug}"), "source": "catalog", "title": title, "provider": provider,
            "imageUrl": format!("https://assets.rbgcdn.com/{slug}.webp")
        }})
    };
    let page = serde_json::json!({
        "items": [
            game("sweet-bonanza", "Sweet Bonanza", "Pragmatic Play"),
            game("sweet-bonanza-1000", "Sweet Bonanza 1000", "Pragmatic Play"),
            game("bonanza-gold", "Bonanza Gold", "Pragmatic Play"),
            { "slug": "big-bass-bonanza", "game": null },
            { "slug": "fruit-party-bonanza", "game": null }
        ],
        "total": 5, "page": 1, "pageSize": 60, "catalogSize": 4812, "refreshedAt": "2026-11-10T09:00:00.000Z"
    });
    s.hunts.searched = "bonanza".into();
    hunts::receive(
        s,
        hunts::Purpose::Search {
            query: "bonanza".into(),
            page: 1,
        },
        Ok(page),
    );
}

/// The opening hunt beside the docked chat.
fn hunts_docked(s: &mut State) {
    chat(s);
    hunts(s);
    s.chat.docked = true;
}

fn calls(s: &mut State) {
    home(s);
    s.page = Page::Calls;
}

fn call_game(slug: &str, title: &str) -> serde_json::Value {
    serde_json::json!({ "kind": "catalog", "key": format!("catalog:{slug}"), "slug": slug, "title": title, "provider": "Pragmatic Play" })
}

fn call_entry(game: serde_json::Value, callers: &[&str]) -> serde_json::Value {
    let callers: Vec<_> = callers
        .iter()
        .enumerate()
        .map(|(index, name)| serde_json::json!({ "id": format!("{}", 3000 + index), "name": name, "origin": { "kind": "chat" } }))
        .collect();
    serde_json::json!({ "game": game, "supporters": callers.len(), "callers": callers })
}

/// The saved draw the spin scenes animate. Calls come from Twitch chat, so this round is written here.
pub fn call_receipt() -> serde_json::Value {
    let gates = call_entry(
        call_game("pragmatic-gates-of-olympus", "Gates of Olympus"),
        &["Viewer", "MemberA", "CrewMod"],
    );
    let candidates = [
        gates.clone(),
        call_entry(
            call_game("pragmatic-sweet-bonanza", "Sweet Bonanza"),
            &["Lurker"],
        ),
        call_entry(
            call_game("pragmatic-sugar-rush", "Sugar Rush"),
            &["NewAccount", "Viewer2"],
        ),
        call_entry(
            serde_json::json!({ "kind": "custom", "key": "custom:le bandit", "title": "Le Bandit" }),
            &["Spammer"],
        ),
    ];
    serde_json::json!({
        "operationId": "00000000-0000-4000-8000-0000000000d1", "channelId": "1001",
        "roundId": "00000000-0000-4000-8000-0000000000a1", "actorId": "1001",
        "expectedRevision": 7, "revision": 8, "drawnAt": "2026-11-10T12:05:00.000Z",
        "coverage": { "kind": "complete" }, "candidates": candidates, "winner": gates,
    })
}

/// A round with games, a call awaiting review, aliases and two saved draws.
fn call_round(s: &mut State, listening: bool) {
    home(s);
    s.page = Page::Calls;
    let receipt = call_receipt();
    let summary = |operation: &str, game: serde_json::Value, coverage: serde_json::Value| {
        serde_json::json!({
            "operationId": operation, "channelId": "1001", "roundId": receipt["roundId"], "actorId": "1001",
            "expectedRevision": 7, "revision": 8, "drawnAt": "2026-11-10T12:05:00.000Z", "coverage": coverage,
            "candidateCount": 4, "winner": game,
        })
    };
    let (collection, collector, health) = if listening {
        (
            serde_json::json!({ "kind": "listening", "openedAt": "2026-11-10T11:50:00.000Z" }),
            serde_json::json!({ "kind": "unavailable", "message": "Saved collection is enabled but its owner connection is unavailable. Connect the owner and resume collection." }),
            serde_json::json!({ "kind": "incomplete", "reason": "connection", "since": "2026-11-10T11:58:00.000Z", "gaps": 1 }),
        )
    } else {
        (
            serde_json::json!({ "kind": "paused" }),
            serde_json::json!({ "kind": "idle" }),
            serde_json::json!({ "kind": "complete" }),
        )
    };
    let games: Vec<_> = receipt["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let mut entry = entry.clone();
            entry["excluded"] = serde_json::json!(false);
            entry
        })
        .collect();
    let pool = serde_json::json!({
        "channelId": "1001", "roundId": receipt["roundId"], "revision": 9, "collection": collection,
        "health": health, "collector": collector, "viewerCount": 8, "eligibleCount": 4, "catalogSize": 2400,
        "calls": [
            { "viewerId": "3000", "name": "Viewer", "game": receipt["winner"]["game"], "excluded": false },
            { "viewerId": "3010", "name": "Lurker", "game": call_game("pragmatic-sweet-bonanza", "Sweet Bonanza"), "excluded": false }
        ],
        "callPage": 1, "callTotal": 2, "games": games, "gamePage": 1, "gameTotal": 4,
        "pending": [{ "viewerId": "3020", "name": "Speedy", "proposal": { "id": "p1", "submitted": "gates 1000", "candidates": [] } }],
        "pendingPage": 1, "pendingTotal": 1,
        "aliases": [{ "name": "gates", "game": receipt["winner"]["game"] }],
        "draws": [
            summary("00000000-0000-4000-8000-0000000000d1", receipt["winner"].clone(), serde_json::json!({ "kind": "complete" })),
            summary("00000000-0000-4000-8000-0000000000d0", call_entry(call_game("pragmatic-sugar-rush", "Sugar Rush"), &["NewAccount"]),
                serde_json::json!({ "kind": "incomplete", "reason": "restart", "since": "2026-11-10T11:00:00.000Z", "gaps": 2 })),
        ],
    });
    if let Some(live) = s.live.as_mut()
        && let Ok(snapshot) = serde_json::from_value(pool)
    {
        live.calls = Some(CallsValue::Available { snapshot });
    }
}

fn calls_spin(s: &mut State) {
    use super::pages::calls::{Draw, DrawPhase};
    call_round(s, false);
    if let Ok(receipt) = serde_json::from_value(call_receipt()) {
        s.calls.draw = Some(Draw {
            receipt,
            phase: DrawPhase::Spinning { until: None },
        });
    }
}

fn calls_drawn(s: &mut State) {
    calls_spin(s);
    if let Some(draw) = s.calls.draw.as_mut() {
        draw.phase = super::pages::calls::DrawPhase::Revealed;
    }
}

/// Calls left open while the owner's chat connection is down, a review open, and the saved rolls expanded.
fn calls_review(s: &mut State) {
    use super::pages::calls;
    call_round(s, true);
    s.calls.show_callers = true;
    s.calls.show_rolls = true;
    let pending = calls::snapshot(s)
        .ok()
        .and_then(|pool| pool.pending.first().cloned());
    if let Some(item) = pending {
        calls::open_review(s, &item);
        let query = s.calls.review_query.text.clone();
        let found = serde_json::json!({ "games": [call_game("pragmatic-gates-of-olympus-1000", "Gates of Olympus 1000")] });
        calls::receive(
            s,
            calls::Purpose::ReviewSearch {
                proposal: item.proposal.id.to_string(),
                query,
            },
            Ok(found),
        );
    }
}

fn giveaways(s: &mut State) {
    home(s);
    s.page = Page::Giveaways;
}

/// An active `!join` pool with a winner awaiting a claim. The service's fixtures start from an empty giveaway, and
/// entries come from Twitch chat, so this one is written here.
fn giveaway_sample() -> serde_json::Value {
    let pool = "7d1c6a52-3f0e-4b8e-9a51-2f4c1e0b9a11";
    let draw = "0b7e4f7a-9d6c-4c1e-8f3a-5a2b1c0d9e21";
    let earlier = "c3a9e1f2-6b4d-4a8e-b1c7-9d2e5f0a8b31";
    serde_json::json!({
        "pool": {
            "channelId": "1001", "revision": 4, "moderation": "tracking",
            "collection": { "kind": "active", "poolId": pool, "keyword": "!join",
                "openedAt": "2026-11-10T11:58:00.000Z", "acceptAfter": "2026-11-10T11:58:00.000Z" },
            "bots": [{ "userId": "9001", "login": "nightbot" }, { "userId": "9002", "login": "streamelements" }],
            "focus": { "drawId": draw, "userId": "3003" },
            "coverage": { "kind": "complete" }
        },
        "entries": [
            { "userId": "2002", "name": "SlotFan", "enteredAt": "2026-11-10T11:58:12.000Z", "status": "winner" },
            { "userId": "3003", "name": "LuckyLuna", "enteredAt": "2026-11-10T11:59:40.000Z", "status": "winner" },
            { "userId": "4004", "name": "ReelRider", "enteredAt": "2026-11-10T12:00:05.000Z", "status": "eligible" },
            { "userId": "5005", "name": "BonusBuyer", "enteredAt": "2026-11-10T12:02:31.000Z", "status": "eligible" },
            { "userId": "9001", "name": "Nightbot", "enteredAt": "2026-11-10T12:02:44.000Z", "status": "bot" }
        ],
        "page": 1, "entryTotal": 5, "eligibleCount": 2,
        "latest": {
            "id": draw, "poolId": pool, "channelId": "1001", "actorId": "1001", "keyword": "!join",
            "drawnAt": "2026-11-10T12:03:10.500Z",
            "winner": { "userId": "3003", "name": "LuckyLuna", "enteredAt": "2026-11-10T11:59:40.000Z" },
            "candidateCount": 3, "coverage": { "kind": "complete" }, "outcome": { "kind": "pending" }, "messages": []
        },
        "history": [
            { "id": draw, "poolId": pool, "channelId": "1001", "actorId": "1001", "keyword": "!join",
              "drawnAt": "2026-11-10T12:03:10.500Z",
              "winner": { "userId": "3003", "name": "LuckyLuna", "enteredAt": "2026-11-10T11:59:40.000Z" },
              "candidateCount": 3, "coverage": { "kind": "complete" }, "outcome": { "kind": "pending" } },
            { "id": earlier, "poolId": pool, "channelId": "1001", "actorId": "1001", "keyword": "!join",
              "drawnAt": "2026-11-10T12:01:00.000Z",
              "winner": { "userId": "2002", "name": "SlotFan", "enteredAt": "2026-11-10T11:58:12.000Z" },
              "candidateCount": 2, "coverage": { "kind": "complete" },
              "outcome": { "kind": "rerolled", "at": "2026-11-10T12:03:10.500Z", "replacementId": draw } }
        ],
        "historyPage": 1, "drawTotal": 2,
        "announcements": [
            { "operationId": draw, "actorId": "1001", "at": "2026-11-10T12:03:10.500Z",
              "effect": { "kind": "drawn", "poolId": pool, "drawId": draw },
              "announcement": { "kind": "unknown", "message": "Twitch did not confirm the announcement." } },
            { "operationId": earlier, "actorId": "1001", "at": "2026-11-10T12:01:00.000Z",
              "effect": { "kind": "drawn", "poolId": pool, "drawId": earlier },
              "announcement": { "kind": "sent", "messageId": "m2" } },
            { "operationId": "e5f6a7b8-1c2d-4e3f-9a0b-1c2d3e4f5a61", "actorId": "1001", "at": "2026-11-10T11:58:00.000Z",
              "effect": { "kind": "started", "poolId": pool },
              "announcement": { "kind": "sent", "messageId": "m1" } }
        ],
        "collector": { "kind": "live" },
        "observedAt": "2026-11-10T12:04:15.000000000Z"
    })
}

fn show_giveaway(s: &mut State, snapshot: serde_json::Value) {
    home(s);
    s.page = Page::Giveaways;
    let change = serde_json::json!({
        "domain": "giveaways", "revision": 1, "value": { "kind": "available", "snapshot": snapshot }
    });
    if let Ok(change) = serde_json::from_value::<HostEventChange>(change) {
        s.apply_stream(StreamEvent::Change(Box::new(change)));
    }
}

fn giveaway_pending(s: &mut State) {
    show_giveaway(s, giveaway_sample());
}

fn giveaway_claimed(s: &mut State) {
    let mut snapshot = giveaway_sample();
    snapshot["latest"]["outcome"] = serde_json::json!({
        "kind": "claimed", "at": "2026-11-10T12:03:52.900Z", "messageId": "c1"
    });
    snapshot["latest"]["messages"] = serde_json::json!([
        { "id": "c1", "at": "2026-11-10T12:03:52.900Z", "text": "omg thank you!! dm'ing my Rainbet name now" }
    ]);
    snapshot["history"][0]["outcome"] = snapshot["latest"]["outcome"].clone();
    show_giveaway(s, snapshot);
}

fn giveaway_interrupted(s: &mut State) {
    let mut snapshot = giveaway_sample();
    snapshot["collector"] = serde_json::json!({
        "kind": "unavailable",
        "message": "Twitch closed the owner's chat connection. Resume collection to reconnect; missed messages cannot be replayed."
    });
    snapshot["pool"]["moderation"] = serde_json::json!("capacity_exceeded");
    snapshot["pool"]["coverage"] = serde_json::json!({ "kind": "gap", "at": "2026-11-10T12:04:02.000Z", "reason": "connection" });
    snapshot["latest"] = serde_json::Value::Null;
    snapshot["pool"]["focus"] = serde_json::Value::Null;
    show_giveaway(s, snapshot);
}

/// After a reset: collection stopped, the last pool's bots kept as defaults.
fn giveaway_reset(s: &mut State) {
    let mut snapshot = giveaway_sample();
    snapshot["pool"]["revision"] = serde_json::json!(5);
    snapshot["pool"]["collection"] = serde_json::json!({ "kind": "stopped" });
    snapshot["pool"]["focus"] = serde_json::Value::Null;
    snapshot["entries"] = serde_json::json!([]);
    snapshot["entryTotal"] = serde_json::json!(0);
    snapshot["eligibleCount"] = serde_json::json!(0);
    snapshot["latest"] = serde_json::Value::Null;
    snapshot["collector"] = serde_json::json!({ "kind": "idle" });
    show_giveaway(s, snapshot);
}

fn picker(s: &mut State) {
    home(s);
    s.page = Page::Picker;
    s.picker.catalog = fixture(PICKER).map(Ok);
}

/// Two providers chosen: their pool, previewed on the resting drum.
fn picker_providers(s: &mut State) {
    use super::pages::picker::Filter;
    picker(s);
    let keys = ["provider:Hacksaw", "provider:Relax"];
    s.picker.filter = Filter::Providers(keys.iter().map(|key| key.to_string()).collect());
    let Ok(mut pool) = serde_json::from_str::<serde_json::Value>(PICKER) else {
        return;
    };
    let preview: Vec<serde_json::Value> = pool["preview"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| keys.iter().any(|key| entry["providerKey"] == *key))
        .cloned()
        .collect();
    pool["eligibleCount"] = serde_json::json!(preview.len());
    pool["preview"] = serde_json::json!(preview);
    s.picker.pool = serde_json::from_value(pool).ok().map(Ok);
}

/// A saved spin turning onto its winner.
fn picker_spin(s: &mut State) {
    use super::pages::picker::{Details, Phase, Round, Session};
    picker(s);
    if let Some(spin) = fixture(PICKER_SPIN) {
        s.picker.session = Session::Shown(Box::new(Round {
            spin,
            details: Details::Loading,
            phase: Phase::Spinning { until: None },
        }));
    }
}

/// The spin revealed; the catalogue could not verify the winner's details.
fn picker_picked(s: &mut State) {
    use super::pages::picker::{Details, Phase, Round, Session};
    picker(s);
    if let Some(spin) = fixture(PICKER_SPIN) {
        s.picker.session = Session::Shown(Box::new(Round {
            spin,
            details: Details::Unavailable,
            phase: Phase::Revealed,
        }));
    }
}

fn ante(s: &mut State) {
    home(s);
    s.page = Page::Ante;
    s.ante.stake = rune::TextEdit::new("0.5");
    s.ante.view = fixture(ANTE).map(Ok);
}

/// A live stream as the service reports it (OBS is not available headless, so this one is written here).
pub fn obs_status() -> serde_json::Value {
    let history: Vec<f64> = (0..60)
        .map(|index| {
            6_000.0 + 180.0 * ((index as f64) * 0.45).sin()
                - if index == 41 { 2_400.0 } else { 0.0 }
        })
        .collect();
    serde_json::json!({
        "connection": { "kind": "connected", "address": "127.0.0.1:4455", "obsVersion": "31.0.2" },
        "stream": {
            "live": true, "reconnecting": false, "uptime": "1:24:07",
            "bitrateKbps": 6012.4, "bitrate": "6,012 kbps",
            "dropped": { "frames": 14, "total": 302_820, "percent": 0.0046, "label": "14 (0.04%)" },
            "skipped": { "frames": 0, "total": 302_820, "percent": 0.0, "label": "0 (0.00%)" },
            "lagged": { "frames": 3, "total": 302_840, "percent": 0.001, "label": "3 (0.00%)" },
            "congestion": "1%", "cpu": "7.4%", "fps": "60.00", "renderTime": "1.8 ms", "memory": "684 MB",
            "health": "good", "healthLabel": "Healthy"
        },
        "currentScene": "Gameplay",
        "scenes": ["Starting soon", "Gameplay", "Bonus hunt", "Just chatting", "BRB"],
        "bitrateHistory": history,
    })
}

fn show_obs(s: &mut State, status: serde_json::Value) {
    home(s);
    s.obs.preview = true;
    s.obs.status = serde_json::from_value(status).ok().map(Ok);
    s.obs.settings = serde_json::from_value(serde_json::json!({
        "enabled": true, "host": "127.0.0.1", "port": 4455, "hasPassword": true
    }))
    .ok();
}

pub fn obs(s: &mut State) {
    show_obs(s, obs_status());
}

pub fn obs_off(s: &mut State) {
    show_obs(
        s,
        serde_json::json!({
            "connection": { "kind": "off" }, "stream": null, "currentScene": null, "scenes": [], "bitrateHistory": []
        }),
    );
}

fn obs_failed(s: &mut State) {
    show_obs(
        s,
        serde_json::json!({
            "connection": {
                "kind": "unreachable", "address": "192.168.1.20:4455", "retryAt": "2026-11-10T12:00:30.000Z",
                "message": "Could not reach OBS at 192.168.1.20:4455. Check that OBS is running and that Tools → WebSocket Server Settings → Enable WebSocket server is on with this port; retrying automatically."
            },
            "stream": null, "currentScene": null, "scenes": [], "bitrateHistory": []
        }),
    );
}

fn obs_offline(s: &mut State) {
    let mut status = obs_status();
    status["stream"]["live"] = serde_json::json!(false);
    status["stream"]["uptime"] = serde_json::json!("Offline");
    status["stream"]["bitrate"] = serde_json::json!("—");
    status["stream"]["bitrateKbps"] = serde_json::Value::Null;
    status["stream"]["health"] = serde_json::json!("offline");
    status["stream"]["healthLabel"] = serde_json::json!("Offline");
    status["bitrateHistory"] = serde_json::json!([]);
    show_obs(s, status);
}

fn obs_connect(s: &mut State) {
    obs_failed(s);
    obs::open_dialog(s);
    if let Some(form) = &mut s.obs.form {
        form.host = rune::TextEdit::new("192.168.1.20");
        form.has_password = true;
        form.loaded = true;
        form.test = serde_json::from_value(serde_json::json!({
            "kind": "connected", "message": "Connected to OBS 31.0.2 at 192.168.1.20:4455."
        }))
        .ok();
    }
}

fn obs_stop(s: &mut State) {
    obs(s);
    s.obs.confirm_stop = true;
}

/// The app's view, except in OBS scenes: those show the OBS card alone in a Home-width column, so it can be
/// snapshotted before it is placed on Home.
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    if !s.obs.preview {
        return super::view::view(s, cx);
    }
    let k = theme::kit().clone();
    let mut layer = Vec::new();
    let page = col()
        .w_full()
        .h_full()
        .fill(k.c.page)
        .padding(28.0)
        .gap(20.0)
        .child(ui::page_header(
            &k,
            &icons::VIDEO,
            "OBS",
            "Stream health from OBS's WebSocket server, on this computer.",
        ))
        .child(
            row()
                .w_full()
                .child(col().w(460.0).child(obs::panel(s, &k, &mut layer))),
        );
    rune_kit::root(page, layer)
}

/// A scene's name and how it changes the initial state.
/// The owner moderating their own chat (the scene's snapshot), with the mod tools closed.
fn chat_moderating(s: &mut State) {
    moderation(s);
    s.chat.tools = None;
}

/// A channel whose earlier messages were read, with none before the kept ones: scenes show what they set up, and
/// nothing is asked for.
fn history_read(s: &mut State, channel: &str) {
    s.chat.history.insert(
        channel.to_string(),
        super::pages::chat::history::History {
            paging: super::pages::chat::history::Paging::Start,
            ..Default::default()
        },
    );
}

/// Replaces the owner channel's chat with `messages` and `lines`, as one full frame.
fn chat_frame(s: &mut State, messages: serde_json::Value, lines: serde_json::Value) {
    use crate::service::chat::ChatEvent;
    s.chat.history.remove("1001");
    let count = messages.as_array().map_or(0, Vec::len);
    let frame = serde_json::json!({ "kind": "full", "snapshot": {
        "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000002", "revision": 9,
        "receivedCount": count, "retainedBytes": 4000, "state": "live", "gaps": 0,
        "messages": messages, "moderation": lines
    }});
    if let Ok(frame) = serde_json::from_value(frame) {
        super::pages::chat::apply(s, ChatEvent::Frame(Box::new(frame)));
    }
    history_read(s, "1001");
}

/// A chat message from `name` (Twitch ID `user`) at `12:mm:ss`, with `extra` fields (style, bits, notice) merged in.
fn chat_message(
    id: &str,
    user: &str,
    name: &str,
    color: &str,
    text: &str,
    at: &str,
    extra: serde_json::Value,
) -> serde_json::Value {
    let mut message = serde_json::json!({
        "id": id, "channelId": "1001", "userId": user, "name": name, "login": name.to_lowercase(),
        "text": text, "color": color, "badges": [],
        "parts": if text.is_empty() { serde_json::json!([]) } else { serde_json::json!([{ "kind": "text", "text": text }]) },
        "reply": null, "source": null, "receivedAt": format!("2026-11-10T12:{at}.000Z")
    });
    if let (Some(message), Some(extra)) = (message.as_object_mut(), extra.as_object()) {
        message.extend(extra.clone());
    }
    message
}

/// Twitch's own kinds in one chat: an announcement, sub, resub, gifts and a raid, a highlighted message, a first-time
/// chatter, a cheer, a deleted message and a timeout, as the broadcaster sees them.
fn chat_kinds(s: &mut State) {
    use serde_json::json;
    chat_moderating(s);
    let m = chat_message;
    chat_frame(
        s,
        json!([
            m(
                "k1",
                "5005",
                "CrewMod",
                "#1e90ff",
                "Giveaway at 9pm, type !join to enter",
                "00:00",
                json!({ "notice": { "type": "announcement", "color": "purple", "system": "" } })
            ),
            m(
                "k2",
                "3003",
                "Viewer",
                "#ff7f50",
                "",
                "00:10",
                json!({ "notice": { "type": "sub", "system": "Viewer subscribed at Tier 1." } })
            ),
            m(
                "k3",
                "4004",
                "MemberA",
                "#9acd32",
                "14 months of hunts, let's go",
                "00:20",
                json!({ "notice": { "type": "resub", "system": "MemberA subscribed at Tier 1. They've subscribed for 14 months!" } })
            ),
            m(
                "k4",
                "7001",
                "SlotNight",
                "#daa520",
                "",
                "00:30",
                json!({ "notice": { "type": "community_sub_gift", "system": "SlotNight is gifting 5 Tier 1 Subs to SampleViewer's community! They've gifted a total of 25 in the channel!" } })
            ),
            m(
                "k5",
                "7002",
                "BonusBuys",
                "#c4a7e7",
                "",
                "00:40",
                json!({ "notice": { "type": "raid", "system": "120 raiders from BonusBuys have joined!" } })
            ),
            m(
                "k6",
                "3003",
                "Viewer",
                "#ff7f50",
                "that bonus buy was insane",
                "00:50",
                json!({ "style": "highlighted", "rewardId": "r1" })
            ),
            m(
                "k7",
                "8008",
                "NewFace",
                "#e5a07a",
                "hi everyone, first time here!",
                "01:00",
                json!({ "style": "intro" })
            ),
            m(
                "k8",
                "4004",
                "MemberA",
                "#9acd32",
                "Cheer100 good luck on the hunt",
                "01:10",
                json!({ "bits": 100 })
            ),
            m(
                "k9",
                "9009",
                "Spammer",
                "#ff0000",
                "buy followers cheap at example dot com",
                "01:20",
                json!({})
            ),
            m(
                "k10",
                "5005",
                "CrewMod",
                "#1e90ff",
                "calls close in five minutes",
                "01:40",
                json!({})
            )
        ]),
        json!([
            { "kind": "delete", "id": "l1", "at": "2026-11-10T12:01:25.000Z", "messageId": "k9" },
            { "kind": "clear_user", "id": "l2", "at": "2026-11-10T12:01:30.000Z", "userId": "9009", "login": "spammer", "name": "Spammer" },
            { "kind": "timeout", "id": "l3", "at": "2026-11-10T12:01:30.500Z", "userId": "9009", "login": "spammer", "name": "Spammer",
              "seconds": 600, "moderator": "CrewMod", "reason": "spam" }
        ]),
    );
}

/// Scrolled up in a busy chat: following paused, with what arrived since counted on the pill.
fn chat_paused(s: &mut State) {
    use serde_json::json;
    chat(s);
    let names = [
        ("Viewer", "3003", "#ff7f50"),
        ("MemberA", "4004", "#9acd32"),
        ("CrewMod", "5005", "#1e90ff"),
    ];
    let lines = [
        "gl on the hunt",
        "what's the next bonus?",
        "that was a max win",
        "calls are open",
        "Gates of Olympus please",
        "how many bonuses left?",
        "lets gooo",
    ];
    let messages: Vec<serde_json::Value> = (0..40)
        .map(|index| {
            let (name, user, color) = names[index % names.len()];
            chat_message(
                &format!("p{index}"),
                user,
                name,
                color,
                lines[index % lines.len()],
                &format!("{:02}:{:02}", index / 60, index % 60),
                json!({}),
            )
        })
        .collect();
    chat_frame(s, json!(messages), json!([]));
    s.chat.main.follow = super::pages::chat::Follow::Paused {
        channel: "1001".into(),
        at: 33,
    };
}

/// The pointer over a message the broadcaster may act on: its actions float at its right.
fn chat_hover(s: &mut State) {
    chat_moderating(s);
    s.chat.main.hover = Some("b".into());
}

/// Saved highlights: a keyword rule in gold, a user rule in foam, mentions on, and one ignored user.
fn chat_preferences(s: &mut State) {
    use super::pages::chat::Purpose as ChatPurpose;
    use super::pages::chat::settings::Purpose;
    let record = serde_json::json!({ "revision": 4, "preferences": {
        "appearance": { "clock": "12h", "compact": false },
        "highlights": [
            { "id": "h1", "matcher": { "kind": "word", "value": "bonus", "caseSensitive": false }, "color": "#f6c177" },
            { "id": "h2", "matcher": { "kind": "user", "value": "slotnight" }, "color": "#9ccfd8" }
        ],
        "ignores": [{ "id": "i1", "matcher": { "kind": "user", "value": "nightbot" }, "action": "hide" }]
    }});
    super::pages::chat::receive(s, ChatPurpose::Settings(Purpose::Preferences), Ok(record));
}

/// A mention of the owner and a keyword rule's match, tinted, with an ignored bot hidden.
fn chat_highlights(s: &mut State) {
    use serde_json::json;
    chat(s);
    chat_preferences(s);
    let m = chat_message;
    chat_frame(
        s,
        json!([
            m(
                "h1",
                "3003",
                "Viewer",
                "#ff7f50",
                "gl on the hunt",
                "00:00",
                json!({})
            ),
            m(
                "h2",
                "4004",
                "MemberA",
                "#9acd32",
                "@sampleviewer can you open Sweet Bonanza next?",
                "00:10",
                json!({ "parts": [
                    { "kind": "mention", "userId": "1001", "text": "@sampleviewer" },
                    { "kind": "text", "text": " can you open Sweet Bonanza next?" }
                ]})
            ),
            m(
                "h3",
                "7009",
                "Nightbot",
                "#7fb4ca",
                "Follow the channel for more hunts!",
                "00:20",
                json!({})
            ),
            m(
                "h4",
                "3003",
                "Viewer",
                "#ff7f50",
                "that bonus was huge",
                "00:30",
                json!({})
            ),
            m(
                "h5",
                "7001",
                "SlotNight",
                "#daa520",
                "big win incoming",
                "00:40",
                json!({})
            ),
            m(
                "h6",
                "5005",
                "CrewMod",
                "#1e90ff",
                "calls are open",
                "00:50",
                json!({})
            )
        ]),
        json!([]),
    );
}

/// The highlight settings open, with the saved rules listed and a new rule drafted.
fn chat_highlight_settings(s: &mut State) {
    chat_settings(s);
    chat_preferences(s);
    s.chat.settings.section = super::pages::chat::settings::Section::Highlights;
    s.chat.settings.rule.text = rune::TextEdit::new("max win");
    s.chat.settings.rule.color = 4;
    s.chat.settings.rule.whole_word = true;
}

/// Saved chat settings with `appearance` (the rest as the service fills it in).
/// The 12-hour clock with one- and two-digit hours: names line up whatever the hour.
fn chat_twelve_hour(s: &mut State) {
    use serde_json::json;
    chat(s);
    chat_appearance_saved(s, json!({ "clock": "12h" }));
    let at = |time: &str| json!({ "receivedAt": format!("2026-11-10T{time}.000Z") });
    let m = chat_message;
    chat_frame(
        s,
        json!([
            m(
                "t1",
                "3003",
                "Viewer",
                "#ff7f50",
                "have some things to work out",
                "",
                at("13:49:00")
            ),
            m(
                "t2",
                "4004",
                "MemberA",
                "#9acd32",
                "so is this better",
                "",
                at("22:39:00")
            ),
            m(
                "t3",
                "3003",
                "Viewer",
                "#ff7f50",
                "okay so how does this look",
                "",
                at("00:31:00")
            ),
            m(
                "t4",
                "5005",
                "CrewMod",
                "#1e90ff",
                "testing",
                "",
                at("01:08:00")
            ),
            m(
                "t5",
                "4004",
                "MemberA",
                "#9acd32",
                "11 o'clock check",
                "",
                at("11:11:00")
            ),
        ]),
        json!([]),
    );
}

fn chat_appearance_saved(s: &mut State, appearance: serde_json::Value) {
    use super::pages::chat::Purpose as ChatPurpose;
    use super::pages::chat::settings::Purpose;
    let record = serde_json::json!({ "revision": 7, "preferences": { "appearance": appearance } });
    super::pages::chat::receive(s, ChatPurpose::Settings(Purpose::Preferences), Ok(record));
    // Installed fonts, as the worker lists them; headless renders draw the app's own.
    s.chat.settings.fonts = super::pages::chat::appearance::Fonts::Ready(
        [
            "DejaVu Sans",
            "Fira Sans",
            "Inter",
            "Noto Sans",
            "Noto Serif",
            "Ubuntu",
        ]
        .map(String::from)
        .to_vec(),
    );
}

/// The Appearance section with larger text, comfortable spacing, alternating rows, seconds and a 12-hour clock.
fn chat_appearance(s: &mut State) {
    chat_settings(s);
    chat_appearance_saved(
        s,
        serde_json::json!({
            "fontFamily": "Inter", "fontSize": 15, "lineHeight": 1.5, "compact": false, "alternatingRows": true,
            "timestampSeconds": true, "clock": "12h", "emoteScale": 1.25
        }),
    );
    s.chat.settings.section = super::pages::chat::settings::Section::Appearance;
}

/// Chat read at 18 pt with comfortable spacing, alternating rows, separators and seconds.
/// Tabs hidden in chat appearance: the header shows the shown channel as a dropdown, beside "+".
fn chat_tabs_hidden(s: &mut State) {
    chat(s);
    header_scenes::tabs(s);
    chat_appearance_saved(s, serde_json::json!({ "channelTabs": false }));
}

/// The same, with the dropdown open.
fn chat_tabs_hidden_open(s: &mut State) {
    chat_tabs_hidden(s);
    s.chat.main.menu = Some(super::pages::chat::header::HeaderMenu::Switcher);
}

fn chat_appearance_applied(s: &mut State) {
    use serde_json::json;
    chat(s);
    chat_appearance_saved(
        s,
        json!({
            "fontSize": 18, "lineHeight": 1.5, "compact": false, "alternatingRows": true, "separators": true,
            "timestampSeconds": true, "boldNames": true
        }),
    );
    let m = chat_message;
    chat_frame(
        s,
        json!([
            m(
                "x1",
                "3003",
                "Viewer",
                "#ff7f50",
                "gl on the hunt",
                "00:04",
                json!({})
            ),
            m(
                "x2",
                "4004",
                "MemberA",
                "#9acd32",
                "@sampleviewer open Sweet Bonanza next?",
                "00:12",
                json!({ "parts": [
                { "kind": "mention", "userId": "1001", "text": "@sampleviewer" },
                { "kind": "text", "text": " open Sweet Bonanza next?" }
            ], "badges": [{ "setId": "vip", "version": "1" }] })
            ),
            m(
                "x3",
                "5005",
                "CrewMod",
                "#1e90ff",
                "calls close in five minutes",
                "00:30",
                json!({ "badges": [{ "setId": "moderator", "version": "1" }] })
            ),
            m(
                "x4",
                "3010",
                "SlotFan",
                "#c4a7e7",
                "that max win was unreal",
                "00:41",
                json!({})
            ),
            m(
                "x5",
                "3011",
                "LateViewer",
                "#e5a07a",
                "just got here, what are we hunting?",
                "00:58",
                json!({})
            ),
            m(
                "x6",
                "3003",
                "Viewer",
                "#ff7f50",
                "the gates bonus is next",
                "01:09",
                json!({})
            )
        ]),
        json!([]),
    );
}

/// Back on the channel after time away: a "New messages" line above the first message that arrived meanwhile.
fn chat_new_divider(s: &mut State) {
    use super::pages::chat::divider::Mark;
    use serde_json::json;
    chat(s);
    let m = chat_message;
    chat_frame(
        s,
        json!([
            m(
                "d1",
                "3003",
                "Viewer",
                "#ff7f50",
                "gl on the hunt",
                "00:04",
                json!({})
            ),
            m(
                "d2",
                "4004",
                "MemberA",
                "#9acd32",
                "that max win was unreal",
                "00:12",
                json!({})
            ),
            m(
                "d3",
                "5005",
                "CrewMod",
                "#1e90ff",
                "calls close in five minutes",
                "00:30",
                json!({})
            ),
            m(
                "d4",
                "3010",
                "SlotFan",
                "#c4a7e7",
                "back, did I miss the bonus?",
                "04:41",
                json!({})
            ),
            m(
                "d5",
                "3011",
                "LateViewer",
                "#e5a07a",
                "just got here, what are we hunting?",
                "04:58",
                json!({})
            ),
            m(
                "d6",
                "3003",
                "Viewer",
                "#ff7f50",
                "the gates bonus is next",
                "05:09",
                json!({})
            )
        ]),
        json!([]),
    );
    s.chat.new_line.seen = vec!["1001".into()];
    s.chat.new_line.marks.insert(
        "1001".into(),
        Mark::Since {
            after: Some("d3".into()),
        },
    );
}

/// The saved-log search on its second page of 50, grouped by day.
fn chat_logs_search(s: &mut State) {
    use super::pages::chat::Purpose as ChatPurpose;
    use super::pages::chat::settings::Purpose;
    chat_settings(s);
    let status = serde_json::json!({
        "policy": { "kind": "on", "retentionDays": 30 }, "generation": 1, "messages": 12480,
        "bytes": 6_291_456, "oldestAt": "2026-10-12T18:04:00.000Z", "limitBytes": 1_073_741_824,
        "freeBytes": 214_748_364_800_i64, "gaps": 0, "lastGapAt": null, "blocked": false
    });
    let names = ["Viewer", "MemberA", "CrewMod", "SlotFan", "LateViewer"];
    let texts = [
        "that max win on the last spin",
        "gl on the hunt",
        "calls close in five minutes",
        "open Sweet Bonanza next",
        "what are we hunting today?",
        "the gates bonus is next",
    ];
    let channels = ["1001", "7001", "7002"];
    let colors = ["#9acd32", "#ff7f50", "#1e90ff", "#c4a7e7", "#e5a07a"];
    let entries: Vec<serde_json::Value> = (0..50u64)
        .map(|index| {
            let cursor = 140 - index;
            // Newest first, across three days.
            let (day, minute) = match index {
                0..=17 => (10, 59 - index),
                18..=39 => (9, 59 - (index - 18)),
                _ => (8, 59 - (index - 40)),
            };
            let name = names[(index as usize) % names.len()];
            let text = texts[(index as usize) % texts.len()];
            serde_json::json!({ "cursor": cursor, "message": {
                "id": format!("log-{cursor}"), "channelId": channels[(index as usize) % channels.len()],
                "userId": format!("30{}", index % 5), "name": name, "login": name.to_lowercase(), "text": text,
                "color": colors[(index as usize) % colors.len()],
                "badges": [], "parts": [{ "kind": "text", "text": text }], "reply": null, "source": null,
                "receivedAt": format!("2026-11-{day:02}T21:{minute:02}:00.000Z")
            }})
        })
        .collect();
    s.chat.settings.pages = vec![None, Some(141)];
    super::pages::chat::receive(
        s,
        ChatPurpose::Settings(Purpose::Search(Some(141))),
        Ok(serde_json::json!({ "status": status, "next": 90, "entries": entries })),
    );
    s.chat.settings.section = super::pages::chat::settings::Section::Logs;
}

/// Earlier chat as the service answers it for the owner's channel: `count` messages a minute apart, ending at 11:`end`.
fn earlier_page(count: usize, end: u32, more: bool) -> serde_json::Value {
    let names = [
        ("Viewer", "3003", "#ff7f50"),
        ("MemberA", "4004", "#9acd32"),
        ("CrewMod", "5005", "#1e90ff"),
        ("SlotFan", "6006", "#c4a7e7"),
    ];
    let lines = [
        "last night's hunt was wild",
        "is the 500x still the record?",
        "calls open soon?",
        "gm chat",
        "that Gates bonus though",
        "who's here from yesterday",
        "lurking with tea",
    ];
    let messages: Vec<serde_json::Value> = (0..count)
        .map(|index| {
            let (name, user, color) = names[index % names.len()];
            let minute = end as usize + 1 - (count - index);
            let mut message = chat_message(
                &format!("e{index}"),
                user,
                name,
                color,
                lines[index % lines.len()],
                "00:00",
                serde_json::json!({}),
            );
            message["receivedAt"] =
                serde_json::json!(format!("2026-11-10T11:{:02}:00.000Z", minute % 60));
            message
        })
        .collect();
    serde_json::json!({ "channelId": "1001", "messages": messages, "more": more, "recent": "not_needed" })
}

/// Loads `page` as the answer to the owner channel's first request for earlier chat.
fn answer_history(s: &mut State, page: serde_json::Value) {
    use super::pages::chat::history::{self, Paging};
    let before = s
        .chat
        .snapshots
        .get("1001")
        .and_then(|snapshot| snapshot.messages.first())
        .map(|message| message.id.to_string());
    s.chat.history.insert(
        "1001".into(),
        history::History {
            paging: Paging::Loading {
                before,
                anchor: None,
            },
            ..Default::default()
        },
    );
    history::receive(s, "1001".into(), Ok(page));
}

/// The owner's channel opened after a restart: earlier messages from saved logs, the "Earlier messages" line, and the
/// live ones since.
fn chat_history(s: &mut State) {
    chat(s);
    answer_history(s, earlier_page(9, 58, false));
}

/// Scrolled back to the top of a channel while the page before it is on its way.
fn chat_scrollback(s: &mut State) {
    use super::pages::chat::history::Paging;
    chat(s);
    answer_history(s, earlier_page(8, 50, true));
    let before = s
        .chat
        .history
        .get("1001")
        .and_then(|history| history.loaded.first())
        .map(|message| message.id.to_string());
    if let Some(history) = s.chat.history.get_mut("1001") {
        history.paging = Paging::Loading {
            before,
            anchor: None,
        };
    }
    s.chat.main.follow = super::pages::chat::Follow::Paused {
        channel: "1001".into(),
        at: 3,
    };
}

/// Saved logs' settings: 1.2 GB of 5 GB kept for 90 days, every channel but one saved, recent chat on.
fn chat_logs_settings(s: &mut State) {
    use super::pages::chat::Purpose as ChatPurpose;
    use super::pages::chat::settings::Purpose;
    chat_settings(s);
    let status = serde_json::json!({
        "policy": {
            "kind": "on", "retentionDays": 90, "limit": "5gb",
            "channels": { "kind": "all", "except": ["7002"] }
        },
        "generation": 4, "messages": 3_400_000_i64, "bytes": 1_288_490_189_i64,
        "oldestAt": "2026-11-02T08:15:00.000Z", "limitBytes": 5_368_709_120_i64,
        "freeBytes": 214_748_364_800_i64, "gaps": 0, "lastGapAt": null, "blocked": false
    });
    super::pages::chat::receive(s, ChatPurpose::Settings(Purpose::Status), Ok(status));
    super::pages::chat::receive(
        s,
        ChatPurpose::Settings(Purpose::Preferences),
        Ok(serde_json::json!({ "revision": 2, "preferences": {} })),
    );
    s.chat.settings.logs.view = super::pages::chat::settings::LogsView::Settings;
}

pub type Scene = (&'static str, fn(&mut State));
/// A scene as the shell's: the Stream mode drawn alone.
pub type ShellScene = (&'static str, fn(&mut Shell));

/// Each scene once, as the standalone window's (`SCENES`, which its tests open by name) and as the shell's
/// (`SHELL_SCENES`: `stream-<name>`, the Stream mode drawn alone).
macro_rules! scenes {
    ($( ($name:literal, $scene:expr $(,)?) ),* $(,)?) => {
        pub const SCENES: &[Scene] = &[$( ($name, $scene) ),*];

        pub const SHELL_SCENES: &[ShellScene] = &[$(
            (concat!("stream-", $name), |s: &mut Shell| {
                let scene: fn(&mut State) = $scene;
                crate::alone(s);
                scene(s.stream_mut());
            })
        ),*];
    };
}

scenes! {
    ("starting", |s| s.connection = Some(Connection::Connecting)),
    ("failed", failed),
    ("welcome", welcome),
    ("sign-in", sign_in),
    ("reconnect", reconnect),
    ("waiting", waiting),
    ("home", home),
    ("home-customize", home_customize),
    ("home-drag", home_drag),
    ("home-moderation", home_moderation),
    ("home-stats", home_stats),
    ("home-offline-narrow", home_offline_narrow),
    ("home-whispers", home_whispers),
    ("home-layouts", home_layouts),
    ("home-split", home_split),
    ("home-activity-filter", home_activity_filter),
    ("home-quick-strip", home_quick_strip),
    ("home-quick-actions", home_quick_actions),
    ("home-poll", |s| home_dialog(s, home::Modal::Poll)),
    ("home-prediction", |s| {
        home_dialog(s, home::Modal::Prediction)
    }),
    ("home-raid", |s| home_dialog(s, home::Modal::Raid)),
    ("home-rewards", home_rewards),
    ("home-rewards-manage", home_rewards_manage),
    ("home-rewards-edit", home_rewards_edit),
    ("hosting", hosting),
    ("account-menu", account_menu),
    ("log-out", log_out),
    ("logged-out", logged_out),
    ("onboarding-gambling", onboarding_gambling),
    ("settings", settings),
    ("settings-hosting", settings_hosting),
    ("settings-account", settings_account),
    ("settings-about", settings_about),
    ("giveaways-setup", giveaways),
    ("giveaways", giveaway_pending),
    ("giveaways-claimed", giveaway_claimed),
    ("giveaways-interrupted", giveaway_interrupted),
    ("giveaways-reset", giveaway_reset),
    ("calls", calls),
    ("calls-spin", calls_spin),
    ("calls-drawn", calls_drawn),
    ("calls-review", calls_review),
    ("hunts", hunts),
    ("hunts-collecting", hunts_collecting),
    ("hunts-add", hunts_add),
    ("hunts-edit", hunts_edit),
    ("hunts-docked", hunts_docked),
    ("picker", picker),
    ("picker-providers", picker_providers),
    ("picker-spin", picker_spin),
    ("picker-picked", picker_picked),
    ("ante", ante),
    ("reports", reports),
    ("imports", imports),
    ("wallet", wallet),
    ("wallet-settings", wallet_settings),
    ("wallet-detail", wallet_detail),
    ("wallet-rates", wallet_rates),
    ("chat", chat),
    ("chat-settings", chat_settings),
    ("chat-settings-off", chat_settings_off),
    ("chat-settings-docked", chat_settings_docked),
    ("moderation", moderation),
    ("moderation-user", moderation_user),
    ("chat-commands", chat_commands),
    ("chat-commands-docked", chat_commands_docked),
    ("chat-reply-docked", chat_reply_docked),
    ("chat-user-logs", chat_user_logs),
    ("chat-tabs", |s| {
        chat(s);
        header_scenes::tabs(s)
    }),
    ("chat-twelve-hour", chat_twelve_hour),
    ("chat-tabs-hidden", chat_tabs_hidden),
    ("chat-tabs-hidden-open", chat_tabs_hidden_open),
    ("chat-tab-add", |s| {
        chat(s);
        header_scenes::add(s)
    }),
    ("chat-many-tabs", |s| {
        chat(s);
        header_scenes::many_tabs(s)
    }),
    ("chat-irc", |s| {
        chat(s);
        header_scenes::irc(s)
    }),
    ("chat-tabs-narrow", |s| {
        chat(s);
        header_scenes::narrow(s)
    }),
    ("chat-pinned", |s| {
        moderation(s);
        header_scenes::pinned(s)
    }),
    ("chat-chatters", |s| {
        moderation(s);
        header_scenes::chatters(s)
    }),
    ("chat-card", chat_card),
    ("chat-card-mod", chat_card_mod),
    ("chat-card-viewer", chat_card_viewer),
    ("chat-kinds", chat_kinds),
    ("chat-paused", chat_paused),
    ("chat-hover", chat_hover),
    ("chat-highlights", chat_highlights),
    ("chat-highlight-settings", chat_highlight_settings),
    ("chat-appearance", chat_appearance),
    ("chat-appearance-applied", chat_appearance_applied),
    ("chat-new-divider", chat_new_divider),
    ("chat-logs-search", chat_logs_search),
    ("chat-history", chat_history),
    ("chat-scrollback", chat_scrollback),
    ("chat-logs-settings", chat_logs_settings),
    ("chat-emotes", super::pages::chat::emote_scenes::emotes),
    (
        "chat-emotes-animated",
        super::pages::chat::emote_scenes::animated,
    ),
    (
        "chat-emote-picker",
        super::pages::chat::emote_scenes::picker,
    ),
    (
        "chat-emote-complete",
        super::pages::chat::emote_scenes::complete,
    ),
    (
        "chat-mention-complete",
        super::pages::chat::emote_scenes::mention,
    ),
    ("docked", docked),
    ("home-chat", home_chat),
    ("widgets", widgets),
    ("obs", obs),
    ("obs-offline", obs_offline),
    ("obs-off", obs_off),
    ("obs-failed", obs_failed),
    ("obs-connect", obs_connect),
    ("obs-stop", obs_stop),
}
