//! Moderation with this person's own Twitch sign-in and real role, on their own service
//! (`/api/moderation/:channelId`), in the same channels as chat. Viewers see why nothing is offered; moderators get chat
//! settings, Shield Mode, the pinned message, announcements, the AutoMod queue, suspicious users, recent activity,
//! and unban requests; the user card (`chat::user_card`) acts through `act`. Every control follows the actions Twitch
//! permits in the latest snapshot. Actions are never retried automatically.

use crate::StreamState;
use ghost_kernel::Shell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rune::{El, TextEdit, col, row, spacer};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch, TextInput};
use serde_json::{Value, json};
use stream_contract::{
    OwnerChatChannel, TwitchModerationSnapshot,
    TwitchModerationSnapshotModeratorActionsItem as Action,
    TwitchModerationSnapshotModeratorFeed as Feed,
    TwitchModerationSnapshotModeratorFeedStreamsItem as Stream,
    TwitchModerationSnapshotModeratorFeedStreamsItemFeature as Feature,
    TwitchModerationSnapshotModeratorPinned as Pinned,
    TwitchModerationSnapshotModeratorReadableItem as Readable,
    TwitchModerationSnapshotModeratorRole as Role,
    TwitchModerationSnapshotModeratorSettings as Settings,
    TwitchModerationSnapshotModeratorShield as Shield, TwitchUnbanPage,
};

use crate::app::pages::chat;
use crate::app::pages::chat::user_card::{self, UserCard};
pub use crate::app::pages::chat::user_card::{open_card, open_user};
use crate::app::pages::home_dashboard::{self, PanelId};
use crate::app::pages::home_quick;
use crate::app::state::{Call, Command, Connection, Purpose as AppPurpose, State};
use crate::app::ui;
use crate::service::client::{Method, ServiceError, parse};

/// How often the private feeds are re-read while the page is open.
const POLL: Duration = Duration::from_secs(3);
/// How often unban requests are re-read while the mod tools show them.
const UNBAN_POLL: Duration = Duration::from_secs(10);
/// How long a pin lasts: seconds, or until the stream ends (`None`).
const PIN_FOR: [(&str, Option<u32>); 4] = [
    ("5m", Some(300)),
    ("20m", Some(1200)),
    ("30m", Some(1800)),
    ("Stream", None),
];
/// Twitch's non-moderator chat delays, in seconds.
const DELAYS: [(&str, u32); 3] = [("2s", 2), ("4s", 4), ("6s", 6)];
/// Slow mode's wait when it is turned on without one, in seconds.
pub const SLOW_DEFAULT: u32 = 30;
/// Followers-only mode's minimum follow age when it is turned on without one, in minutes.
pub const FOLLOWERS_DEFAULT: u32 = 10;
const COLORS: [(&str, &str); 5] = [
    ("Primary", "primary"),
    ("Blue", "blue"),
    ("Green", "green"),
    ("Orange", "orange"),
    ("Purple", "purple"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The snapshot for this channel; `poll` schedules the next read.
    Snapshot { channel: String, poll: bool },
    /// An action or a private-feed reconnect in this channel.
    Act(String),
    /// The unban requests from `cursor` on; `poll` schedules the next read while they are shown.
    Unban {
        channel: String,
        cursor: Option<String>,
        poll: bool,
    },
}

/// Unban requests for one channel: the page asked for, and what came back.
#[derive(Default)]
pub struct UnbanView {
    /// `None` is the first page.
    pub cursor: Option<String>,
    pub page: Option<TwitchUnbanPage>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct ModerationPage {
    pub snapshots: HashMap<String, TwitchModerationSnapshot>,
    pub unban: HashMap<String, UnbanView>,
    pub busy: bool,
    pub error: Option<String>,
    pub slow: TextEdit,
    pub followers: TextEdit,
    pub announcement: TextEdit,
    /// Index into `COLORS`.
    pub color: usize,
    /// Index into `DELAYS`.
    pub delay: usize,
    /// Index into `PIN_FOR`, for changing the current pin.
    pub pin_update: usize,
    /// The message sent with an unban decision.
    pub resolution: TextEdit,
    /// The channels whose snapshot poll is scheduled, so opening the page twice does not double it.
    pub polling: HashSet<String>,
    /// The channels whose unban-request read is scheduled.
    pub unban_polling: HashSet<String>,
    /// The open user card (`chat::user_card`), and its reason, typed timeout and pin length.
    pub user: Option<UserCard>,
    pub reason: TextEdit,
    pub seconds: TextEdit,
    /// Index into the card's pin lengths.
    pub pin_for: usize,
}

/// Whether this person moderates `channel` (by the latest snapshot).
pub fn moderates(s: &State, channel: &str) -> bool {
    matches!(
        s.moderation.snapshots.get(channel),
        Some(TwitchModerationSnapshot::Moderator { .. })
    )
}

/// Whether Twitch lets this person take `action` in `channel` (their role and consented scopes).
pub fn permits(s: &State, channel: &str, action: Action) -> bool {
    matches!(
        s.moderation.snapshots.get(channel),
        Some(TwitchModerationSnapshot::Moderator { actions, .. }) if actions.contains(&action)
    )
}

fn call(purpose: Purpose, method: Method, path: String, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Moderation(purpose),
        method,
        path,
        body,
    }
}

fn snapshot_call(channel: String, poll: bool) -> Call {
    let path = format!("/api/moderation/{channel}");
    call(Purpose::Snapshot { channel, poll }, Method::Get, path, None)
}

/// Reads `channel`'s snapshot; `poll` keeps re-reading it while the chat's mod tools show it.
pub fn load(s: &mut State, channel: &str, poll: bool) {
    if poll && !s.moderation.polling.insert(channel.to_string()) {
        return;
    }
    s.commands
        .send(Command::Call(snapshot_call(channel.to_string(), poll)));
}

/// The Home panels that show the owner's moderation snapshot.
const HOME_PANELS: [PanelId; 3] = [
    PanelId::ModActions,
    PanelId::Automod,
    PanelId::UnbanRequests,
];

/// Whether Home shows `channel`'s moderation (only ever the owner's own channel): a moderation panel, or a moderation
/// quick action showing its state.
fn home_shows(s: &State, channel: &str) -> bool {
    s.channel().as_deref() == Some(channel)
        && (HOME_PANELS
            .iter()
            .any(|panel| home_dashboard::shows(s, *panel))
            || home_quick::watches(s))
}

/// Whether something on screen shows `channel`'s snapshot: the chat's mod tools, or a Home panel.
fn watched(s: &State, channel: &str) -> bool {
    let tools = chat::tools_channel(s) == Some(channel);
    tools || home_shows(s, channel)
}

/// Frame hook (`main.rs`): starts polling the owner's snapshot once a moderation panel or quick action shows on Home,
/// for a connected window. True when it did.
pub fn watch_home(s: &mut State) -> bool {
    if !matches!(s.connection, Some(Connection::Connected { .. })) {
        return false;
    }
    let Some(channel) = s.channel() else {
        return false;
    };
    if !home_shows(s, &channel) || s.moderation.polling.contains(&channel) {
        return false;
    }
    s.moderation.polling.insert(channel.clone());
    s.commands.send(Command::Call(snapshot_call(channel, true)));
    true
}

fn post(s: &mut State, channel: &str, path: String, body: Option<Value>) {
    if s.moderation.busy {
        return;
    }
    s.moderation.busy = true;
    s.moderation.error = None;
    s.commands.send(Command::Call(call(
        Purpose::Act(channel.into()),
        Method::Post,
        path,
        body,
    )));
}

/// Sends one moderation action in `channel`; the snapshot is re-read afterwards.
pub fn act(s: &mut State, channel: &str, command: Value) {
    post(
        s,
        channel,
        format!("/api/moderation/{channel}/actions"),
        Some(command),
    );
}

/// Approves (`allow`) or denies a message AutoMod holds in `channel`.
pub fn decide_held(s: &mut State, channel: &str, message_id: &str, allow: bool) {
    let decision = if allow { "ALLOW" } else { "DENY" };
    act(
        s,
        channel,
        json!({ "kind": "automod", "messageId": message_id, "decision": decision }),
    );
}

/// Approves or denies an unban request in `channel`, with the typed resolution message (which may be empty).
pub fn decide_unban(s: &mut State, channel: &str, request_id: &str, approve: bool) {
    let decision = if approve { "approved" } else { "denied" };
    let reason = s.moderation.resolution.text.trim().to_string();
    act(
        s,
        channel,
        json!({ "kind": "unban_request", "requestId": request_id, "decision": decision, "reason": reason }),
    );
}

/// Reconnects the private feeds (AutoMod, suspicious users, activity), which clears what they had observed.
pub fn reconnect(s: &mut State, channel: &str) {
    post(
        s,
        channel,
        format!("/api/moderation/{channel}/reconnect"),
        None,
    );
}

/// Re-reads the snapshot, and the unban requests when they were read.
pub fn refresh(s: &mut State, channel: &str) {
    s.commands
        .send(Command::Call(snapshot_call(channel.into(), false)));
    if s.moderation.unban.contains_key(channel) {
        load_unban(s, channel, false);
    }
}

fn unban_call(channel: &str, cursor: Option<String>, poll: bool) -> Call {
    let mut path = format!("/api/moderation/{channel}/requests");
    if let Some(cursor) = &cursor {
        path.push_str("?after=");
        path.push_str(&ui::encode(cursor));
    }
    call(
        Purpose::Unban {
            channel: channel.into(),
            cursor,
            poll,
        },
        Method::Get,
        path,
        None,
    )
}

/// Reads the unban-request page this channel is on; `poll` starts the refresh while they are shown.
fn load_unban(s: &mut State, channel: &str, poll: bool) {
    if poll && !s.moderation.unban_polling.insert(channel.to_string()) {
        return;
    }
    let cursor = s
        .moderation
        .unban
        .entry(channel.into())
        .or_default()
        .cursor
        .clone();
    s.commands
        .send(Command::Call(unban_call(channel, cursor, poll)));
}

/// Moves to the unban-request page starting at `cursor` (`None`: the first).
pub fn page_unban(s: &mut State, channel: &str, cursor: Option<String>) {
    let view = s.moderation.unban.entry(channel.into()).or_default();
    view.cursor = cursor;
    view.page = None;
    view.error = None;
    load_unban(s, channel, false);
}

/// Whether the mod tools or the Home panel show `channel`'s unban requests right now.
fn showing_unban(s: &State, channel: &str) -> bool {
    let tools = chat::tools_channel(s) == Some(channel);
    let home =
        s.channel().as_deref() == Some(channel) && home_dashboard::shows(s, PanelId::UnbanRequests);
    (tools || home)
        && matches!(
            s.moderation.snapshots.get(channel),
            Some(TwitchModerationSnapshot::Moderator { readable, .. })
                if readable.contains(&Readable::UnbanRequests)
        )
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Snapshot { channel, poll } => {
            match parse::<TwitchModerationSnapshot>(result) {
                Ok(snapshot) => {
                    s.moderation.snapshots.insert(channel.clone(), snapshot);
                }
                Err(error) => s.moderation.error = Some(error.message()),
            }
            if showing_unban(s, &channel) {
                load_unban(s, &channel, true);
            }
            if poll {
                s.moderation.polling.remove(&channel);
                if watched(s, &channel) {
                    s.moderation.polling.insert(channel.clone());
                    s.commands.send(Command::Later {
                        after: POLL,
                        call: snapshot_call(channel, true),
                    });
                }
            }
        }
        Purpose::Act(channel) => {
            s.moderation.busy = false;
            match result {
                Ok(_) => refresh(s, &channel),
                // Twitch may have applied it; nothing is resent, and the snapshot shows what happened.
                Err(error) => s.moderation.error = Some(error.message()),
            }
            // Either way, an open user card reads what Twitch now says about them.
            user_card::acted(s, &channel);
        }
        Purpose::Unban {
            channel,
            cursor,
            poll,
        } => {
            if poll {
                s.moderation.unban_polling.remove(&channel);
            }
            let view = s.moderation.unban.entry(channel.clone()).or_default();
            // A page the person has since moved away from is dropped.
            if view.cursor == cursor {
                match parse::<TwitchUnbanPage>(result) {
                    Ok(page) => {
                        view.page = Some(page);
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.message()),
                }
            }
            let current = view.cursor.clone();
            if poll && showing_unban(s, &channel) {
                s.moderation.unban_polling.insert(channel.clone());
                s.commands.send(Command::Later {
                    after: UNBAN_POLL,
                    call: unban_call(&channel, current, true),
                });
            }
        }
    }
}

/// Twitch's treatment codes in words.
fn treatment(status: &str) -> String {
    match status {
        "ACTIVE_MONITORING" => "Monitored".into(),
        "RESTRICTED" => "Restricted".into(),
        "NO_TREATMENT" => "No treatment".into(),
        other => other.replace('_', " ").to_lowercase(),
    }
}

/// A pin duration from `PIN_FOR`.
fn pin_duration(index: usize) -> Value {
    match PIN_FOR.get(index) {
        Some((_, None)) => json!({ "kind": "stream" }),
        Some((_, Some(seconds))) => json!({ "kind": "seconds", "seconds": seconds }),
        None => json!({ "kind": "seconds", "seconds": 300 }),
    }
}

fn labels<T>(choices: &[(&'static str, T)]) -> Vec<&'static str> {
    choices.iter().map(|(label, _)| *label).collect()
}

fn button<F: Fn(&mut Shell) + 'static>(
    k: &Kit,
    label: &str,
    variant: ButtonVariant,
    disabled: bool,
    f: F,
) -> El {
    Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Regular)
        .disabled(disabled)
        .on_press(f)
        .build(k)
}

/// What every section of a moderator's tools draws from: the channel and the actions Twitch permits there.
#[derive(Clone, Copy)]
struct View<'a> {
    s: &'a State,
    k: &'a Kit,
    channel: &'a str,
    actions: &'a [Action],
}

impl View<'_> {
    /// `action` is permitted and nothing else is being sent.
    fn can(&self, action: Action) -> bool {
        !self.s.moderation.busy && self.actions.contains(&action)
    }
}

fn toggle(v: &View, label: &str, on: bool, action: Action) -> El {
    let channel = v.channel.to_string();
    ui::item(
        ui::line(v.k, "mod-setting", label),
        Switch::new(on)
            .label(label)
            .hide_label()
            .disabled(!v.can(action))
            .on_toggle(move |s: &mut Shell| {
                let s = s.stream_mut();
                act(
                    s,
                    &channel,
                    json!({ "kind": action.to_string(), "enabled": !on }),
                )
            })
            .build(v.k),
    )
}

/// A chat mode with a number: what it is called, its unit (also its command's field), its action, and the typed value.
struct TimedMode {
    label: &'static str,
    unit: &'static str,
    action: Action,
    edit: fn(&mut State) -> &mut TextEdit,
    field: fn(&State) -> &TextEdit,
    /// Used when the field is left empty.
    default: u32,
    /// The values Twitch accepts.
    range: (u32, u32),
}

const SLOW: TimedMode = TimedMode {
    label: "Slow mode",
    unit: "seconds",
    action: Action::Slow,
    edit: |s| &mut s.moderation.slow,
    field: |s| &s.moderation.slow,
    default: SLOW_DEFAULT,
    range: (3, 120),
};
const FOLLOWERS: TimedMode = TimedMode {
    label: "Followers-only",
    unit: "minutes",
    action: Action::Followers,
    edit: |s| &mut s.moderation.followers,
    field: |s| &s.moderation.followers,
    default: FOLLOWERS_DEFAULT,
    range: (0, 129_600),
};

/// A mode with a number (slow mode seconds, follower minutes): on with the typed value, or off.
fn timed(v: &View, mode: &TimedMode, current: Option<f64>) -> El {
    let TimedMode {
        label,
        unit,
        action,
        edit,
        field,
        default,
        range: (low, high),
    } = *mode;
    let k = v.k;
    let detail = match current {
        Some(value) => format!("{label} · {value} {unit}"),
        None => label.to_string(),
    };
    let channel = v.channel.to_string();
    ui::item(
        ui::line(k, "mod-setting", detail),
        row()
            .gap(8.0)
            .center_y()
            .child(
                TextInput::new(field(v.s))
                    .placeholder(default.to_string())
                    .label(unit)
                    .on_edit(move |s: &mut Shell| edit(s.stream_mut()))
                    .build(k)
                    .w(64.0),
            )
            .child(ui::caption(k, unit))
            .child(
                Switch::new(current.is_some())
                    .label(label)
                    .hide_label()
                    .disabled(!v.can(action))
                    .on_toggle(move |s: &mut Shell| { let s = s.stream_mut();
                        let kind = action.to_string();
                        if current.is_some() {
                            return act(
                                s,
                                &channel,
                                json!({ "kind": kind, "setting": { "kind": "off" } }),
                            );
                        }
                        let typed = edit(s).text.trim().to_string();
                        let value = if typed.is_empty() {
                            Ok(default)
                        } else {
                            typed.parse::<u32>()
                        };
                        match value {
                            Ok(value) if (low..=high).contains(&value) => {
                                let mut setting = json!({ "kind": "on" });
                                setting[unit] = json!(value);
                                act(s, &channel, json!({ "kind": kind, "setting": setting }));
                            }
                            _ => {
                                s.moderation.error = Some(format!(
                                    "Enter the {label} {unit} as a whole number from {low} to {high}. No action was sent."
                                ))
                            }
                        }
                    })
                    .build(k),
            ),
    )
}

/// The non-moderator chat delay: its length (2, 4 or 6 seconds) and on or off.
fn delay(v: &View, on: Option<bool>, seconds: Option<f64>) -> El {
    let k = v.k;
    let Some(on) = on else {
        return ui::caption(
            k,
            "Chat delay is unavailable without the moderator:read:chat_settings permission.",
        )
        .wrap()
        .w_full();
    };
    let detail = match (on, seconds) {
        (true, Some(seconds)) => format!("Chat delay · {seconds} seconds"),
        _ => "Chat delay".to_string(),
    };
    // While on, the segments show the current length and picking another changes it; while off, they choose one.
    let current = DELAYS
        .iter()
        .position(|(_, length)| on && seconds == Some(f64::from(*length)));
    let disabled = !v.can(Action::Delay);
    let (channel, pick_channel) = (v.channel.to_string(), v.channel.to_string());
    ui::item(
        ui::line(k, "mod-delay", detail),
        row()
            .gap(8.0)
            .center_y()
            .child(
                SegmentedControl::new(
                    &labels(&DELAYS),
                    Some(current.unwrap_or(v.s.moderation.delay)),
                )
                .label("Chat delay length")
                .fit()
                .on_pick(move |s: &mut Shell, index, _| { let s = s.stream_mut();
                    s.moderation.delay = index;
                    if let (true, false, Some((_, length))) = (on, disabled, DELAYS.get(index))
                        && current != Some(index)
                    {
                        act(
                            s,
                            &pick_channel,
                            json!({ "kind": "delay", "setting": { "kind": "on", "seconds": length } }),
                        );
                    }
                })
                .build(k)
                .key("mod-delay-length"),
            )
            .child(
                Switch::new(on)
                    .label("Chat delay")
                    .hide_label()
                    .disabled(disabled)
                    .on_toggle(move |s: &mut Shell| { let s = s.stream_mut();
                        let setting = if on {
                            json!({ "kind": "off" })
                        } else {
                            let seconds = DELAYS
                                .get(s.moderation.delay)
                                .map_or(2, |(_, seconds)| *seconds);
                            json!({ "kind": "on", "seconds": seconds })
                        };
                        act(s, &channel, json!({ "kind": "delay", "setting": setting }))
                    })
                    .build(k),
            ),
    )
}

/// Role, missing consent, refresh/reconnect and the state of the private feeds.
fn overview(v: &View, role: &Role, missing_scopes: &[String], streams: &[Stream]) -> El {
    let k = v.k;
    let (refresh_channel, reconnect_channel) = (v.channel.to_string(), v.channel.to_string());
    let mut column = col().w_full().gap(8.0).child(
        row()
            .w_full()
            .gap(4.0)
            .center_y()
            .child(
                ui::caption(
                    k,
                    match role {
                        Role::Broadcaster => "You are the broadcaster here.",
                        Role::Moderator => "You moderate this channel.",
                    },
                )
                .grow(1.0),
            )
            .child(
                button(k, "Refresh", ButtonVariant::Ghost, false, move |s| {
                    let s = s.stream_mut();
                    refresh(s, &refresh_channel)
                })
                .key("mod-refresh"),
            )
            .child(
                button(
                    k,
                    "Reconnect feeds",
                    ButtonVariant::Ghost,
                    v.s.moderation.busy,
                    move |s| {
                        let s = s.stream_mut();
                        reconnect(s, &reconnect_channel)
                    },
                )
                .key("mod-reconnect"),
            ),
    );
    if !missing_scopes.is_empty() {
        column = column.child(ui::error_text(
            k,
            "mod-scopes",
            &format!(
                "Your Twitch sign-in lacks {}. Sign in with Twitch again to allow every action, then reconnect.",
                missing_scopes.join(", ")
            ),
        ));
    }
    let states: Vec<String> = streams
        .iter()
        .map(|stream| {
            let gaps = match stream.gaps {
                0 => String::new(),
                gaps => format!(" ({gaps} gaps, history incomplete)"),
            };
            format!("{} {}{gaps}", stream.feature, stream.state)
        })
        .collect();
    column.child(
        ui::caption(
            k,
            format!(
                "Private feeds: {}. They show what arrived since connecting; reconnecting clears them.",
                if states.is_empty() {
                    "none".to_string()
                } else {
                    states.join(" · ")
                }
            ),
        )
        .key("mod-feeds")
        .wrap()
        .w_full(),
    )
}

fn chat_settings(v: &View, settings: &Settings, shield: &Shield) -> El {
    let k = v.k;
    let mut modes = ui::panel(k)
        .key("mod-settings")
        .child(ui::section(k, "Chat settings"));
    match settings {
        Settings::Unavailable { message } => modes = modes.child(ui::paragraph(k, message)),
        Settings::Ready { value } => {
            modes = modes
                .child(timed(
                    v,
                    &SLOW,
                    value
                        .slow_mode
                        .then_some(value.slow_mode_wait_time.unwrap_or(0.0)),
                ))
                .child(timed(
                    v,
                    &FOLLOWERS,
                    value
                        .follower_mode
                        .then_some(value.follower_mode_duration.unwrap_or(0.0)),
                ))
                .child(toggle(
                    v,
                    "Subscribers-only",
                    value.subscriber_mode,
                    Action::Subscribers,
                ))
                .child(toggle(
                    v,
                    "Emote-only",
                    value.emote_mode,
                    Action::EmotesOnly,
                ))
                .child(toggle(
                    v,
                    "Unique chat",
                    value.unique_chat_mode,
                    Action::Unique,
                ))
                .child(delay(
                    v,
                    value.non_moderator_chat_delay,
                    value.non_moderator_chat_delay_duration,
                ));
        }
    }
    modes = match shield {
        Shield::Ready { value } => modes.child(toggle(v, "Shield Mode", *value, Action::Shield)),
        Shield::Unavailable { message } => modes.child(ui::caption(k, message).wrap().w_full()),
    };
    let channel = v.channel.to_string();
    modes
        .child(
            button(
                k,
                "Clear chat",
                ButtonVariant::Ghost,
                !v.can(Action::Clear),
                move |s| {
                    let s = s.stream_mut();
                    act(s, &channel, json!({ "kind": "clear" }))
                },
            )
            .key("mod-clear"),
        )
        .child(ui::caption(
            k,
            "Clearing chat does not clear game-call pools.",
        ))
}

fn messages(v: &View, pinned: &Pinned) -> El {
    let (s, k) = (v.s, v.k);
    let mut panel = ui::panel(k)
        .key("mod-messages")
        .child(ui::section(k, "Pinned message"));
    match pinned {
        Pinned::Unavailable { message } => {
            panel = panel.child(ui::caption(k, message).wrap().w_full());
        }
        Pinned::Ready { value: None } => panel = panel.child(ui::caption(k, "No pinned message.")),
        Pinned::Ready { value: Some(pin) } => {
            let (unpin, update) = (
                (v.channel.to_string(), pin.id.to_string()),
                (v.channel.to_string(), pin.id.to_string()),
            );
            panel = panel
                .child(ui::line(
                    k,
                    "mod-pinned",
                    format!("{}: {}", pin.name.as_str(), pin.text.as_str()),
                ))
                .child(ui::caption(
                    k,
                    match &pin.ends_at {
                        Some(at) => format!("Expires {}", ui::moment(at.as_str())),
                        None => "Pinned until the stream ends".to_string(),
                    },
                ))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .flex_wrap()
                        .child(
                            SegmentedControl::new(&labels(&PIN_FOR), Some(s.moderation.pin_update))
                                .label("Pin duration")
                                .fit()
                                .on_pick(|s: &mut Shell, index, _| { let s = s.stream_mut(); s.moderation.pin_update = index })
                                .build(k),
                        )
                        .child(spacer())
                        .child(
                            button(
                                k,
                                "Update",
                                ButtonVariant::Ghost,
                                !v.can(Action::UpdatePin),
                                move |s| { let s = s.stream_mut();
                                    let duration = pin_duration(s.moderation.pin_update);
                                    act(
                                        s,
                                        &update.0,
                                        json!({ "kind": "update_pin", "messageId": update.1, "duration": duration }),
                                    )
                                },
                            )
                            .key("mod-update-pin"),
                        )
                        .child(button(
                            k,
                            "Unpin",
                            ButtonVariant::Ghost,
                            !v.can(Action::Unpin),
                            move |s| { let s = s.stream_mut();
                                act(
                                    s,
                                    &unpin.0,
                                    json!({ "kind": "unpin", "messageId": unpin.1 }),
                                )
                            },
                        )),
                );
        }
    }
    let channel = v.channel.to_string();
    panel
        .child(ui::section(k, "Announcement"))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    TextInput::new(&s.moderation.announcement)
                        .placeholder("Announcement")
                        .label("Announcement")
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.moderation.announcement
                        })
                        .build(k)
                        .grow(1.0),
                )
                .child(
                    button(
                        k,
                        "Announce",
                        ButtonVariant::Outline,
                        !v.can(Action::Announcement),
                        move |s| {
                            let s = s.stream_mut();
                            announce(s, &channel)
                        },
                    )
                    .key("mod-announce"),
                ),
        )
        .child(colors(s, k))
        .child(
            ui::caption(
                k,
                "During Shared Chat, an announcement reaches every channel in the session.",
            )
            .wrap()
            .w_full(),
        )
}

/// Sends the typed announcement in the picked colour and clears the field; nothing when it is empty.
pub fn announce(s: &mut State, channel: &str) {
    let message = s.moderation.announcement.text.trim().to_string();
    if message.is_empty() {
        return;
    }
    let color = COLORS
        .get(s.moderation.color)
        .map_or("primary", |(_, color)| *color);
    s.moderation.announcement.clear();
    act(
        s,
        channel,
        json!({ "kind": "announcement", "message": message, "color": color }),
    )
}

/// The announcement's colour.
pub fn colors(s: &State, k: &Kit) -> El {
    SegmentedControl::new(&labels(&COLORS), Some(s.moderation.color))
        .label("Announcement colour")
        .width(None)
        .on_pick(|s: &mut Shell, index, _| {
            let s = s.stream_mut();
            s.moderation.color = index
        })
        .build(k)
        .key("mod-color")
}

fn automod(v: &View, feed: &Feed) -> El {
    let k = v.k;
    let mut panel = ui::panel(k).key("mod-automod").child(ui::section(
        k,
        &format!("AutoMod queue ({})", feed.held.len()),
    ));
    if feed.held.is_empty() {
        panel = panel.child(ui::paragraph(k, "Nothing is held."));
    }
    let disabled = !v.can(Action::Automod);
    for held in &feed.held {
        let mut line = row().w_full().gap(8.0).center_y().child(
            col()
                .grow(1.0)
                .gap(2.0)
                .child(ui::line(
                    k,
                    "mod-held",
                    format!("{}: {}", held.name.as_str(), held.text.as_str()),
                ))
                .child(ui::caption(
                    k,
                    format!("{} · {}", held.reason.as_str(), ui::moment(&held.held_at)),
                )),
        );
        for (label, allow, variant) in [
            ("Allow", true, ButtonVariant::Outline),
            ("Deny", false, ButtonVariant::Ghost),
        ] {
            let (channel, id) = (v.channel.to_string(), held.id.to_string());
            line = line.child(button(k, label, variant, disabled, move |s| {
                let s = s.stream_mut();
                decide_held(s, &channel, &id, allow)
            }));
        }
        panel = panel.child(line);
    }
    panel
}

fn suspicious(v: &View, feed: &Feed) -> El {
    let k = v.k;
    let mut panel = ui::panel(k).key("mod-suspicious").child(ui::section(
        k,
        &format!("Suspicious users ({})", feed.suspicious.len()),
    ));
    let disabled = !v.can(Action::Suspicious);
    for message in &feed.suspicious {
        let mut line = row().w_full().gap(8.0).center_y().child(
            col()
                .grow(1.0)
                .gap(2.0)
                .child(ui::line(
                    k,
                    "mod-suspicious-user",
                    format!("{}: {}", message.name.as_str(), message.text.as_str()),
                ))
                .child(ui::caption(k, treatment(message.status.as_str()))),
        );
        for (label, status) in [
            ("Monitor", "ACTIVE_MONITORING"),
            ("Restrict", "RESTRICTED"),
            ("Clear", "NO_TREATMENT"),
        ] {
            let (channel, user) = (v.channel.to_string(), message.user_id.to_string());
            line = line.child(button(k, label, ButtonVariant::Ghost, disabled, move |s| {
                let s = s.stream_mut();
                act(
                    s,
                    &channel,
                    json!({ "kind": "suspicious", "userId": user, "status": status }),
                )
            }));
        }
        panel = panel.child(line);
    }
    panel
}

fn activity(k: &Kit, feed: &Feed) -> El {
    let mut panel = ui::panel(k)
        .key("mod-activity")
        .child(ui::section(k, "Recent moderation"));
    if feed.activity.is_empty() {
        panel = panel.child(ui::paragraph(k, "Nothing since the feed connected."));
    }
    // Newest first.
    for event in feed.activity.iter().rev().take(30) {
        let target = event
            .target
            .as_ref()
            .map(|target| format!(" → {}", target.as_str()))
            .unwrap_or_default();
        panel = panel.child(ui::caption(
            k,
            format!(
                "{} · {} {}{target}",
                ui::clock(&event.at),
                event.moderator.as_str(),
                event.action.as_str()
            ),
        ));
    }
    panel
}

fn unban(v: &View) -> El {
    let (s, k) = (v.s, v.k);
    let view = s.moderation.unban.get(v.channel);
    let mut panel = ui::panel(k)
        .key("mod-unban")
        .child(ui::section(k, "Unban requests"))
        .child(
            TextInput::new(&s.moderation.resolution)
                .placeholder("Resolution message (optional)")
                .label("Unban resolution message")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.moderation.resolution
                })
                .build(k)
                .key("mod-resolution")
                .w_full(),
        );
    if let Some(error) = view.and_then(|view| view.error.as_ref()) {
        panel = panel.child(ui::error_text(k, "mod-unban-error", error));
    }
    let page = view.and_then(|view| view.page.as_ref());
    match page {
        None => panel = panel.child(ui::caption(k, "Loading requests…")),
        Some(page) if page.requests.is_empty() => {
            panel = panel.child(ui::paragraph(k, "No pending requests on this page."));
        }
        Some(page) => {
            let disabled = !v.can(Action::UnbanRequest);
            for request in &page.requests {
                let mut line = row().w_full().gap(8.0).center_y().child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(ui::line(
                            k,
                            "mod-unban-request",
                            format!("{}: {}", request.name.as_str(), request.text.as_str()),
                        ))
                        .child(ui::caption(k, ui::moment(&request.created_at))),
                );
                for (label, approve, variant) in [
                    ("Approve", true, ButtonVariant::Outline),
                    ("Deny", false, ButtonVariant::Ghost),
                ] {
                    let (channel, id) = (v.channel.to_string(), request.id.to_string());
                    line = line.child(button(k, label, variant, disabled, move |s| {
                        let s = s.stream_mut();
                        decide_unban(s, &channel, &id, approve)
                    }));
                }
                panel = panel.child(line);
            }
        }
    }
    let on_first = view.is_none_or(|view| view.cursor.is_none());
    let next = page
        .and_then(|page| page.cursor.as_ref())
        .map(|cursor| cursor.to_string());
    let (first_channel, next_channel) = (v.channel.to_string(), v.channel.to_string());
    panel.child(
        row()
            .gap(8.0)
            .child(button(
                k,
                "First page",
                ButtonVariant::Ghost,
                on_first,
                move |s| {
                    let s = s.stream_mut();
                    page_unban(s, &first_channel, None)
                },
            ))
            .child(
                button(
                    k,
                    "Next page",
                    ButtonVariant::Ghost,
                    next.is_none(),
                    move |s| {
                        let s = s.stream_mut();
                        page_unban(s, &next_channel, next.clone())
                    },
                )
                .key("mod-unban-next"),
            ),
    )
}

fn moderator(s: &State, k: &Kit, channel: &str, snapshot: &TwitchModerationSnapshot) -> El {
    let TwitchModerationSnapshot::Moderator {
        role,
        actions,
        missing_scopes,
        settings,
        pinned,
        shield,
        readable,
        feed,
        ..
    } = snapshot
    else {
        return col();
    };
    let v = View {
        s,
        k,
        channel,
        actions,
    };
    let has = |feature: Feature| feed.streams.iter().any(|stream| stream.feature == feature);
    let mut page = col()
        .w_full()
        .gap(16.0)
        .child(overview(&v, role, missing_scopes, &feed.streams))
        .child(chat_settings(&v, settings, shield))
        .child(messages(&v, pinned));
    if actions.contains(&Action::Automod) {
        page = page.child(automod(&v, feed));
    }
    if has(Feature::Suspicious) {
        page = page.child(suspicious(&v, feed));
    }
    if has(Feature::Activity) {
        page = page.child(activity(k, feed));
    }
    if readable.contains(&Readable::UnbanRequests) {
        page = page.child(unban(&v));
    }
    page
}

/// AutoMod messages held in `channel`, when this person moderates it.
pub fn held_count(s: &State, channel: &str) -> Option<usize> {
    match s.moderation.snapshots.get(channel)? {
        TwitchModerationSnapshot::Moderator { feed, .. } => Some(feed.held.len()),
        TwitchModerationSnapshot::Viewer { .. } => None,
    }
}

/// The chat's tools view for `channel`: everything a moderator controls, or why nothing is offered.
pub fn tools(s: &State, k: &Kit, id: &str, channel: &OwnerChatChannel) -> El {
    let mut column = col().w_full().gap(12.0);
    if let Some(error) = &s.moderation.error {
        column = column.child(ui::error_text(k, "mod-error", error));
    }
    match s.moderation.snapshots.get(id) {
        None => column.child(ui::paragraph(k, "Checking your Twitch role in this channel…")),
        Some(TwitchModerationSnapshot::Viewer { .. }) => column.child(ui::paragraph(
            k,
            &format!(
                "You are not a moderator in {}. Moderation follows your own Twitch role; tools you were granted in a workspace do not change it.",
                channel.login
            ),
        )),
        Some(snapshot) => column.child(moderator(s, k, id, snapshot)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::chat::ChatEvent;

    fn with_channels() -> State {
        let mut s = State::default();
        let channels = serde_json::from_value(
            json!([{ "userId": "1001", "login": "sampleviewer", "kind": "own" }]),
        )
        .expect("channels");
        chat::apply(&mut s, ChatEvent::Channels(channels));
        s
    }

    /// A broadcaster's snapshot permitting only `actions`.
    fn moderator(actions: Value) -> Value {
        json!({
            "kind": "moderator", "actorId": "1001", "channelId": "1001", "role": "broadcaster",
            "actions": actions, "readable": ["unban_requests"], "missingScopes": [],
            "settings": { "kind": "unavailable", "message": "No settings." },
            "pinned": { "kind": "ready", "value": null },
            "shield": { "kind": "ready", "value": false },
            "feed": { "streams": [], "held": [], "suspicious": [], "activity": [] }
        })
    }

    fn snapshot(s: &mut State, value: Value) {
        receive(
            s,
            Purpose::Snapshot {
                channel: "1001".into(),
                poll: false,
            },
            Ok(value),
        );
    }

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) | Some(Command::Later { call, .. }) => call.clone(),
            other => panic!("no call: {other:?}"),
        }
    }

    #[test]
    fn polls_only_while_the_page_is_open() {
        let mut s = with_channels();
        s.chat.tools = Some(crate::app::pages::chat::ChatView::Main);
        load(&mut s, "1001", true);
        load(&mut s, "1001", true);
        assert_eq!(
            s.commands.sent.len(),
            1,
            "a second open does not double the poll"
        );
        let viewer = json!({ "kind": "viewer", "actorId": "1001", "channelId": "1001" });
        receive(
            &mut s,
            Purpose::Snapshot {
                channel: "1001".into(),
                poll: true,
            },
            Ok(viewer.clone()),
        );
        assert!(
            matches!(s.commands.sent.last(), Some(Command::Later { after, .. }) if *after == POLL)
        );
        s.chat.tools = None;
        receive(
            &mut s,
            Purpose::Snapshot {
                channel: "1001".into(),
                poll: true,
            },
            Ok(viewer),
        );
        assert!(s.moderation.polling.is_empty());
        assert_eq!(s.commands.sent.len(), 2);
    }

    #[test]
    fn actions_go_to_this_device_and_failures_are_not_resent() {
        let mut s = with_channels();
        act(
            &mut s,
            "1001",
            json!({ "kind": "ban", "userId": "3003", "reason": "" }),
        );
        let sent = last_call(&s);
        assert_eq!(sent.path, "/api/moderation/1001/actions");
        assert!(sent.purpose.local());
        let count = s.commands.sent.len();
        receive(
            &mut s,
            Purpose::Act("1001".into()),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert_eq!(s.commands.sent.len(), count);
        assert!(s.moderation.error.is_some());
    }

    #[test]
    fn only_the_actions_twitch_permits_are_offered() {
        let mut s = with_channels();
        snapshot(&mut s, moderator(json!(["delete", "timeout"])));
        assert!(permits(&s, "1001", Action::Timeout));
        assert!(!permits(&s, "1001", Action::Ban));
        assert!(!permits(&s, "4004", Action::Timeout), "another channel");
        snapshot(
            &mut s,
            json!({ "kind": "viewer", "actorId": "1001", "channelId": "1001" }),
        );
        assert!(!permits(&s, "1001", Action::Delete));
    }

    #[test]
    fn unban_requests_refresh_every_ten_seconds_while_shown_and_page_by_cursor() {
        let mut s = with_channels();
        s.chat.tools = Some(crate::app::pages::chat::ChatView::Main);
        snapshot(&mut s, moderator(json!(["unban_request"])));
        let first = last_call(&s);
        assert_eq!(first.path, "/api/moderation/1001/requests");
        // Another snapshot does not start a second refresh.
        let count = s.commands.sent.len();
        snapshot(&mut s, moderator(json!(["unban_request"])));
        assert_eq!(s.commands.sent.len(), count);

        let page = json!({ "requests": [{
            "id": "r1", "userId": "3003", "name": "Viewer", "text": "sorry", "createdAt": "2026-11-10T11:00:00Z"
        }], "cursor": "next/page" });
        receive(
            &mut s,
            Purpose::Unban {
                channel: "1001".into(),
                cursor: None,
                poll: true,
            },
            Ok(page),
        );
        assert!(
            matches!(s.commands.sent.last(), Some(Command::Later { after, .. }) if *after == UNBAN_POLL)
        );
        assert_eq!(
            s.moderation.unban["1001"]
                .page
                .as_ref()
                .map(|page| page.requests.len()),
            Some(1)
        );

        page_unban(&mut s, "1001", Some("next/page".into()));
        assert_eq!(
            last_call(&s).path,
            "/api/moderation/1001/requests?after=next%2Fpage"
        );
        // A late answer for the first page is dropped once the person moved on.
        receive(
            &mut s,
            Purpose::Unban {
                channel: "1001".into(),
                cursor: None,
                poll: false,
            },
            Ok(json!({ "requests": [], "cursor": null })),
        );
        assert!(s.moderation.unban["1001"].page.is_none());

        // Closing the tools ends the refresh.
        s.chat.tools = None;
        let count = s.commands.sent.len();
        receive(
            &mut s,
            Purpose::Unban {
                channel: "1001".into(),
                cursor: Some("next/page".into()),
                poll: true,
            },
            Ok(json!({ "requests": [], "cursor": null })),
        );
        assert_eq!(s.commands.sent.len(), count);
        assert!(s.moderation.unban_polling.is_empty());
    }

    #[test]
    fn reconnecting_the_private_feeds_posts_once_then_rereads() {
        let mut s = with_channels();
        reconnect(&mut s, "1001");
        reconnect(&mut s, "1001");
        assert_eq!(s.commands.sent.len(), 1, "nothing doubles while it is sent");
        let sent = last_call(&s);
        assert_eq!(
            (sent.method, sent.path.as_str()),
            (Method::Post, "/api/moderation/1001/reconnect")
        );
        receive(
            &mut s,
            Purpose::Act("1001".into()),
            Ok(json!({ "ok": true })),
        );
        assert_eq!(last_call(&s).path, "/api/moderation/1001");
    }

    mod view {
        use super::super::Action;
        use crate::StreamState;
        use crate::app::scenes::SCENES;
        use crate::app::state::{Command, State};
        use crate::app::view::view;
        use ghost_kernel::Shell;
        use rune::{Env, Runtime};
        use serde_json::{Value, json};

        fn scene(name: &str) -> Runtime<Shell> {
            let mut state = State::default();
            let (_, setup) = SCENES
                .iter()
                .find(|(scene, _)| *scene == name)
                .expect("scene");
            setup(&mut state);
            // Tall enough that every section of the tools is on screen.
            let mut rt = Runtime::new(
                crate::testing::shell(state),
                crate::testing::shelled!(view),
                (1280.0, 3200.0),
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

        /// Changes the state as data from elsewhere would, then lets the view catch up.
        fn settle(rt: &mut Runtime<Shell>, change: impl FnOnce(&mut State)) {
            rt.update(|s, _| {
                let s = s.stream_mut();
                change(s)
            });
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        }

        /// What the window asked its service for, in order.
        fn calls(rt: &Runtime<Shell>) -> Vec<(String, Option<Value>)> {
            rt.state
                .stream()
                .commands
                .sent
                .iter()
                .filter_map(|command| match command {
                    Command::Call(call) => Some((call.path.clone(), call.body.clone())),
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn a_picked_message_offers_only_permitted_quick_actions_and_the_user_card() {
            let mut rt = scene("moderation-user");
            settle(&mut rt, |s| {
                s.moderation.user = None;
                if let Some(super::super::TwitchModerationSnapshot::Moderator { actions, .. }) =
                    s.moderation.snapshots.get_mut("1001")
                {
                    actions.retain(|action| *action != Action::Ban);
                }
                s.chat.main.picked = Some("a".into());
            });
            assert!(rt.find("chat-action-timeout").is_some());
            assert!(rt.find("chat-action-ban").is_none(), "ban is not permitted");
            press(&mut rt, "chat-user");
            assert_eq!(
                rt.state
                    .stream()
                    .moderation
                    .user
                    .as_ref()
                    .map(|card| card.user_id.as_str()),
                Some("3003")
            );
            assert!(rt.find("mod-user").is_some());
        }

        #[test]
        fn mod_tools_reconnect_feeds_page_unban_requests_and_announce_in_colour() {
            let mut rt = scene("moderation");
            rt.state.stream_mut().commands.sent.clear();
            press(&mut rt, "mod-unban-next");
            assert_eq!(
                calls(&rt),
                vec![("/api/moderation/1001/requests?after=c2".to_string(), None)]
            );
            press(&mut rt, "mod-reconnect");
            assert_eq!(
                calls(&rt).last(),
                Some(&("/api/moderation/1001/reconnect".to_string(), None))
            );
            // Busy until the reconnect answers.
            settle(&mut rt, |s| {
                s.moderation.busy = false;
                s.moderation.color = 2;
                s.moderation.announcement = rune::TextEdit::new("Hunt starts now");
            });
            press(&mut rt, "mod-announce");
            assert_eq!(
                calls(&rt).last().and_then(|(_, body)| body.clone()),
                Some(
                    json!({ "kind": "announcement", "message": "Hunt starts now", "color": "green" })
                )
            );
        }
    }

    #[test]
    fn pins_last_a_chosen_time_or_the_stream() {
        assert_eq!(pin_duration(3), json!({ "kind": "stream" }));
        assert_eq!(
            pin_duration(1),
            json!({ "kind": "seconds", "seconds": 1200 })
        );
    }
}
