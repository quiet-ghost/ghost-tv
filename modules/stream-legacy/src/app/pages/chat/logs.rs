//! The chat settings' saved logs: opt-in chat kept only on this computer (`/api/chat/logs`). Two views, picked at the
//! top: Search (by channel, user and words, read 50 at a time with the service's cursor, grouped by day) and Settings,
//! in cards: storage (on or off, how much they hold with a usage bar, how long they keep, recent chat when a channel
//! opens), the channels saved (all read here, or only chosen ones, each with a switch and its own delete), and
//! deleting everything. Policy changes go one at a time and show once the service saved them.

use crate::StreamState;
use chrono::{Datelike, NaiveDate};
use ghost_kernel::Shell;
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, SegmentedControl,
    Select, Switch, TextInput,
};
use serde_json::{Value, json};
use stream_contract::{
    ChatLogChannels, ChatLogLimit, ChatLogPage, ChatLogStatus, ChatLogging, OwnerChatChannel,
    OwnerChatChannelKind,
};

use super::settings::{self, Purpose};
use crate::app::pages::chat;
use crate::app::state::State;
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// The retention periods the service accepts: (label, the policy's `retentionDays`).
pub const RETENTION: [(&str, RetentionValue); 5] = [
    ("1 day", RetentionValue::Days(1)),
    ("7 days", RetentionValue::Days(7)),
    ("30 days", RetentionValue::Days(30)),
    ("90 days", RetentionValue::Days(90)),
    ("Forever", RetentionValue::Forever),
];
/// The size limits the service accepts, as the picker names them.
pub const LIMITS: [(&str, ChatLogLimit); 5] = [
    ("256 MB", ChatLogLimit::X256mb),
    ("1 GB", ChatLogLimit::X1gb),
    ("5 GB", ChatLogLimit::X5gb),
    ("20 GB", ChatLogLimit::X20gb),
    ("Until the disk is nearly full", ChatLogLimit::Disk),
];
/// The search covers every channel unless one is picked.
const ALL_CHANNELS: &str = "All channels";
/// The results list's key; it scrolls inside its own bounds.
const RESULTS: &str = "chat-log-results";
/// The tallest the results list grows before it scrolls.
const RESULTS_HEIGHT: f32 = 360.0;
/// Channels listed at once in the per-channel list; a search finds the rest.
const CHANNELS_SHOWN: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetentionValue {
    Days(u32),
    Forever,
}

/// The saved messages a delete removes, while it waits for confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleting {
    All,
    Channel { id: String, login: String },
}

/// The saved logs' two views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogsView {
    #[default]
    Search,
    Settings,
}

/// What the saved-log search asks for: a channel (`None` for all), a username and text.
#[derive(Default)]
pub struct LogSearch {
    pub channel: Option<String>,
    pub choosing: bool,
    pub user: TextEdit,
    pub text: TextEdit,
}

/// The saved-logs settings' own state: the view shown, the channel filter and the size picker.
#[derive(Default)]
pub struct LogSettings {
    pub view: LogsView,
    pub channel_filter: TextEdit,
    pub choosing_limit: bool,
}

/// Which channels a policy saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Channels {
    /// Every channel read here but these.
    All {
        except: Vec<String>,
    },
    Chosen(Vec<String>),
}

/// A saved-logs policy as the settings edit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub on: bool,
    /// An index into `RETENTION`.
    pub retention: usize,
    pub limit: ChatLogLimit,
    pub channels: Channels,
}

impl Policy {
    pub fn of(logging: &ChatLogging) -> Self {
        let (on, retention, limit, channels) = match logging {
            ChatLogging::On {
                retention_days,
                limit,
                channels,
            } => (true, serde_json::to_value(retention_days), *limit, channels),
            ChatLogging::Off {
                retention_days,
                limit,
                channels,
            } => (
                false,
                serde_json::to_value(retention_days),
                *limit,
                channels,
            ),
        };
        let wanted = match retention.ok() {
            Some(Value::String(_)) => Some(RetentionValue::Forever),
            Some(Value::Number(days)) => days
                .as_f64()
                .map(|days| RetentionValue::Days(days.round() as u32)),
            _ => None,
        };
        let retention = RETENTION
            .iter()
            .position(|(_, value)| Some(*value) == wanted)
            .unwrap_or(1);
        let channels = match channels {
            ChatLogChannels::All { except } => Channels::All {
                except: except.iter().map(|id| id.as_str().to_string()).collect(),
            },
            ChatLogChannels::Chosen { channel_ids } => Channels::Chosen(
                channel_ids
                    .iter()
                    .map(|id| id.as_str().to_string())
                    .collect(),
            ),
        };
        Self {
            on,
            retention,
            limit,
            channels,
        }
    }

    /// The policy as `/api/chat/logs/policy` takes it.
    pub fn body(&self) -> Value {
        let retention = match RETENTION.get(self.retention).map(|(_, value)| *value) {
            Some(RetentionValue::Days(days)) => json!(days),
            Some(RetentionValue::Forever) => json!("forever"),
            None => json!(7),
        };
        let channels = match &self.channels {
            Channels::All { except } => json!({ "kind": "all", "except": except }),
            Channels::Chosen(ids) => json!({ "kind": "chosen", "channelIds": ids }),
        };
        json!({
            "kind": if self.on { "on" } else { "off" }, "retentionDays": retention,
            "limit": self.limit.to_string(), "channels": channels,
        })
    }

    /// Whether `channel`'s messages are saved (while saving is on).
    pub fn saves(&self, channel: &str) -> bool {
        match &self.channels {
            Channels::All { except } => !except.iter().any(|id| id == channel),
            Channels::Chosen(ids) => ids.iter().any(|id| id == channel),
        }
    }

    /// The policy with `channel` saved or not, in whichever list the mode keeps.
    pub fn with_channel(&self, channel: &str, saved: bool) -> Self {
        let mut next = self.clone();
        let list = match &mut next.channels {
            Channels::All { except } => {
                except.retain(|id| id != channel);
                if !saved {
                    except.push(channel.to_string());
                }
                return next;
            }
            Channels::Chosen(ids) => ids,
        };
        list.retain(|id| id != channel);
        if saved {
            list.push(channel.to_string());
        }
        next
    }
}

/// Whether saving is on, and the retention period's index in `RETENTION`.
pub fn policy(logging: &ChatLogging) -> (bool, usize) {
    let policy = Policy::of(logging);
    (policy.on, policy.retention)
}

/// The saved-log search path for the current fields, older than `before` when given.
pub fn search_path(search: &LogSearch, before: Option<u64>) -> String {
    let mut query = Vec::new();
    if let Some(channel) = &search.channel {
        query.push(format!("channelId={}", ui::encode(channel)));
    }
    let user = search.user.text.trim().trim_start_matches('@');
    if !user.is_empty() {
        query.push(format!("user={}", ui::encode(user)));
    }
    let text = search.text.text.trim();
    if !text.is_empty() {
        query.push(format!("query={}", ui::encode(text)));
    }
    if let Some(before) = before {
        query.push(format!("before={before}"));
    }
    if query.is_empty() {
        "/api/chat/logs".into()
    } else {
        format!("/api/chat/logs?{}", query.join("&"))
    }
}

/// Reads the saved logs' status and searches from the newest saved message.
pub(super) fn load(s: &mut State) {
    settings::call(
        s,
        Purpose::Status,
        Method::Get,
        "/api/chat/logs/status".into(),
        None,
    );
    search(s);
}

/// Searches from the newest saved message.
pub(super) fn search(s: &mut State) {
    s.chat.settings.pages = vec![None];
    read_page(s, None);
}

fn read_page(s: &mut State, before: Option<u64>) {
    let path = search_path(&s.chat.settings.search, before);
    settings::call(s, Purpose::Search(before), Method::Get, path, None);
}

pub(super) fn older(s: &mut State) {
    let next = match &s.chat.settings.results {
        Some(Ok(page)) => page.next.map(|cursor| cursor.get()),
        _ => None,
    };
    if let Some(cursor) = next {
        s.chat.settings.pages.push(Some(cursor));
        read_page(s, Some(cursor));
    }
}

pub(super) fn newer(s: &mut State) {
    if s.chat.settings.pages.len() > 1 {
        s.chat.settings.pages.pop();
        let before = s.chat.settings.pages.last().copied().flatten();
        read_page(s, before);
    }
}

/// The saved policy, once read.
fn saved_policy(s: &State) -> Option<Policy> {
    match &s.chat.settings.status {
        Some(Ok(status)) => Some(Policy::of(&status.policy)),
        _ => None,
    }
}

/// Saves `policy`; one change goes at a time.
pub(super) fn put_policy(s: &mut State, policy: &Policy) {
    if s.chat.settings.busy {
        return;
    }
    s.chat.settings.busy = true;
    s.chat.settings.error = None;
    settings::call(
        s,
        Purpose::Policy,
        Method::Put,
        "/api/chat/logs/policy".into(),
        Some(policy.body()),
    );
}

/// Changes the saved policy with `change`, when it is read.
fn edit_policy(s: &mut State, change: impl FnOnce(&mut Policy)) {
    if let Some(mut policy) = saved_policy(s) {
        change(&mut policy);
        put_policy(s, &policy);
    }
}

/// Turns saving on or off, and keeps messages for `RETENTION[index]`.
pub(super) fn set_policy(s: &mut State, on: bool, index: usize) {
    edit_policy(s, |policy| {
        policy.on = on;
        policy.retention = index.min(RETENTION.len() - 1);
    });
}

/// Saves every channel read here, or only chosen ones, starting with this person's own channel.
fn set_mode(s: &mut State, chosen: bool) {
    let own = s
        .chat
        .channels
        .iter()
        .find(|channel| matches!(channel.kind, OwnerChatChannelKind::Own))
        .map(|channel| channel.user_id.to_string());
    edit_policy(s, |policy| {
        policy.channels = if chosen {
            Channels::Chosen(own.into_iter().collect())
        } else {
            Channels::All { except: Vec::new() }
        };
    });
}

pub(super) fn clear(s: &mut State, deleting: Deleting) {
    let path = match &deleting {
        Deleting::All => "/api/chat/logs".to_string(),
        Deleting::Channel { id, .. } => format!("/api/chat/logs/{}", ui::encode(id)),
    };
    s.chat.settings.confirm = None;
    s.chat.settings.busy = true;
    s.chat.settings.error = None;
    settings::call(s, Purpose::Clear, Method::Delete, path, None);
}

/// Applies the saved logs' answers: their status, a policy change, a delete, or a page of the search.
pub(super) fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let settings = &mut s.chat.settings;
    match purpose {
        Purpose::Status => settings.status = Some(parse(result).map_err(|error| error.message())),
        Purpose::Policy => {
            settings.busy = false;
            match parse::<ChatLogStatus>(result) {
                Ok(status) => {
                    settings.status = Some(Ok(status));
                    // The policy is saved with the chat settings, which moves their revision on: read it again so
                    // the next appearance or highlight change is not refused as a conflict.
                    if !settings.saving() {
                        settings::load_preferences(s);
                    }
                }
                Err(error) => {
                    settings.error = Some(format!(
                        "{} Saved logs keep their earlier settings.",
                        error.message()
                    ))
                }
            }
        }
        Purpose::Clear => {
            settings.busy = false;
            match parse::<ChatLogStatus>(result) {
                Ok(status) => {
                    settings.status = Some(Ok(status));
                    search(s);
                }
                Err(error) => settings.error = Some(error.message()),
            }
        }
        Purpose::Search(before) => {
            // A page asked for before the search changed is dropped.
            if settings.pages.last().copied().flatten() != before {
                return;
            }
            let page = parse::<ChatLogPage>(result).map_err(|error| error.message());
            if let Ok(page) = &page {
                settings.status = Some(Ok(page.status.clone()));
                let messages: Vec<_> = page
                    .entries
                    .iter()
                    .map(|entry| entry.message.clone())
                    .collect();
                settings.results = Some(Ok(page.clone()));
                chat::request_images(s, &messages);
            } else {
                settings.results = Some(page);
            }
        }
        _ => {}
    }
}

/// `1234567` as `1,234,567`.
pub(super) fn grouped(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0 { format!("-{out}") } else { out }
}

/// A count as chat settings read it: `12,480`, then `1.2M` from a million.
pub fn count(value: i64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else {
        grouped(value)
    }
}

/// Stored size in KB, MB or GB.
pub fn size(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * MB;
    if bytes < MB {
        format!("{:.0} KB", (bytes / 1024.0).ceil())
    } else if bytes < GB {
        format!("{:.1} MB", bytes / MB)
    } else {
        let gb = bytes / GB;
        if gb >= 100.0 || (gb - gb.round()).abs() < 0.05 {
            format!("{gb:.0} GB")
        } else {
            format!("{gb:.1} GB")
        }
    }
}

/// "1.2 GB of 5 GB · 3.4M messages · since 2 Nov 2026": what the usage bar says.
pub fn usage_line(status: &ChatLogStatus) -> String {
    let mut parts = vec![format!(
        "{} of {}",
        size(status.bytes),
        size(status.limit_bytes)
    )];
    parts.push(format!(
        "{} message{}",
        count(status.messages),
        if status.messages == 1 { "" } else { "s" }
    ));
    if let Some(oldest) = &status.oldest_at {
        parts.push(format!("since {}", short_day(oldest.as_str())));
    }
    parts.join(" · ")
}

/// How full the saved logs are, from 0 to 1.
pub fn fill(status: &ChatLogStatus) -> f32 {
    if status.limit_bytes <= 0 {
        return if status.bytes > 0 { 1.0 } else { 0.0 };
    }
    (status.bytes as f64 / status.limit_bytes as f64).clamp(0.0, 1.0) as f32
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "2 Nov 2026" for a `YYYY-MM-DD…` time.
pub fn short_day(at: &str) -> String {
    let date = at.get(..10).unwrap_or(at);
    let Ok(parsed) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else {
        return date.to_string();
    };
    format!(
        "{} {} {}",
        parsed.day(),
        MONTHS
            .get(parsed.month0() as usize)
            .copied()
            .unwrap_or_default(),
        parsed.year()
    )
}

/// "Tue 10 Nov 2026" for a `YYYY-MM-DD…` time, as the service writes them (UTC).
pub fn day(at: &str) -> String {
    const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let date = at.get(..10).unwrap_or(at);
    let Ok(parsed) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else {
        return date.to_string();
    };
    format!(
        "{} {}",
        WEEKDAYS
            .get(parsed.weekday().num_days_from_monday() as usize)
            .copied()
            .unwrap_or_default(),
        short_day(at)
    )
}

/// The page's entries in runs of one day each, newest first as the service sends them: (`YYYY-MM-DD`, entries).
pub fn by_day(page: &ChatLogPage) -> Vec<(&str, Vec<&stream_contract::ChatLogPageEntriesItem>)> {
    let mut days: Vec<(&str, Vec<_>)> = Vec::new();
    for entry in &page.entries {
        let at = entry.message.received_at.as_str();
        let date = at.get(..10).unwrap_or(at);
        match days.last_mut() {
            Some((last, entries)) if *last == date => entries.push(entry),
            _ => days.push((date, vec![entry])),
        }
    }
    days
}

/// A channel's login for a channel ID: from the chat's list, else the added channels, else the ID.
pub(super) fn login_of(s: &State, id: &str) -> String {
    if let Some(channel) = s
        .chat
        .channels
        .iter()
        .find(|channel| channel.user_id.as_str() == id)
    {
        return channel.login.clone();
    }
    if let Some(Ok(monitored)) = &s.chat.settings.monitored
        && let Some(channel) = monitored
            .channels
            .iter()
            .find(|channel| channel.user_id.as_str() == id)
    {
        return channel
            .login
            .as_ref()
            .map_or_else(|| channel.name.to_string(), |login| login.to_string());
    }
    id.to_string()
}

/// A card of the settings view: a title, then its rows.
fn card(k: &Kit, key: &'static str, title: &str) -> El {
    col()
        .key(key)
        .w_full()
        .gap(12.0)
        .padding(14.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(ui::section(k, title))
}

/// The usage bar: how full the saved logs are, with the figures under it.
fn usage_bar(k: &Kit, status: &ChatLogStatus) -> El {
    let fill = fill(status);
    let tone = if fill >= 0.9 {
        theme::rose().gold
    } else {
        theme::rose().foam
    };
    let mut bar = row()
        .key("chat-log-usage-bar")
        .w_full()
        .h(8.0)
        .radius(4.0)
        .fill(k.c.layer_03)
        .role("progressbar")
        .label(format!("Saved logs {:.0}% full", fill * 100.0));
    if fill > 0.0 {
        bar = bar.child(row().h(8.0).radius(4.0).fill(tone).grow(fill.max(0.01)));
    }
    if fill < 1.0 {
        bar = bar.child(row().h(8.0).grow(1.0 - fill));
    }
    let mut column =
        col()
            .w_full()
            .gap(6.0)
            .child(bar)
            .child(ui::line(k, "chat-log-usage", usage_line(status)));
    if let Some(free) = status.free_bytes {
        let disk = matches!(Policy::of(&status.policy).limit, ChatLogLimit::Disk);
        column = column.child(ui::caption(
            k,
            if disk {
                format!(
                    "{} free on this disk; 2 GB of it always stays free.",
                    size(free)
                )
            } else {
                format!("{} free on this disk.", size(free))
            },
        ));
    }
    column
}

fn storage_card(s: &State, k: &Kit, layer: &mut Vec<El>, status: &ChatLogStatus) -> El {
    let settings = &s.chat.settings;
    let busy = settings.busy;
    let policy = Policy::of(&status.policy);
    let (on, index) = (policy.on, policy.retention);
    let labels: Vec<String> = LIMITS.iter().map(|(label, _)| label.to_string()).collect();
    let current = LIMITS
        .iter()
        .find(|(_, limit)| *limit == policy.limit)
        .map_or("1 GB", |(label, _)| label);
    let mut column = card(k, "chat-log-storage", "Storage")
        .child(ui::item(
            ui::titled(
                k,
                "Save chat on this computer",
                "Every message chat reads here, kept only on this computer.",
            ),
            Switch::new(on)
                .label("Save chat on this computer")
                .hide_label()
                .disabled(busy)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    set_policy(s, !on, index)
                })
                .build(k)
                .key("chat-logging"),
        ))
        .child(usage_bar(k, status))
        .child(ui::labelled(
            k,
            "Size limit (the oldest messages go first)",
            Select::new("chat-log-limit", &labels)
                .current(Some(current))
                .label("Size limit for saved logs")
                .open(s.chat.settings.logs.choosing_limit)
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.settings.logs.choosing_limit = !s.chat.settings.logs.choosing_limit
                })
                .on_close(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.settings.logs.choosing_limit = false
                })
                .on_choose(|s: &mut Shell, value: &str, _| {
                    let s = s.stream_mut();
                    s.chat.settings.logs.choosing_limit = false;
                    if let Some((_, limit)) = LIMITS.iter().find(|(label, _)| *label == value) {
                        let limit = *limit;
                        edit_policy(s, |policy| policy.limit = limit);
                    }
                })
                .build(k, layer),
        ))
        .child(ui::labelled(
            k,
            "Keep messages for",
            SegmentedControl::new(&RETENTION.map(|(label, _)| label), Some(index))
                .label("Keep saved messages for")
                .fit()
                .on_pick(move |s: &mut Shell, picked, _| {
                    let s = s.stream_mut();
                    if picked != index && !s.chat.settings.busy {
                        set_policy(s, on, picked);
                    }
                })
                .build(k)
                .key("chat-retention"),
        ));
    let recent = settings::preferences(s).recent_messages;
    column = column.child(ui::item(
        ui::titled(
            k,
            "Load recent messages when a channel opens",
            "From recent-messages.robotty.de when saved history runs short. It learns the names of the channels you open.",
        ),
        Switch::new(recent)
            .label("Load recent messages when a channel opens")
            .hide_label()
            .disabled(settings.busy())
            .on_toggle(move |s: &mut Shell| { let s = s.stream_mut();
                settings::change_preferences(s, |preferences| {
                    preferences.recent_messages = !recent
                })
            })
            .build(k)
            .key("chat-recent-messages"),
    ));
    if status.gaps > 0 {
        let last = status
            .last_gap_at
            .as_ref()
            .map(|at| format!(", the last at {}", ui::moment(at.as_str())))
            .unwrap_or_default();
        column = column.child(ui::note(
            k,
            format!(
                "{} gap{} recorded{last}: chat was not connected, so messages from then are missing.",
                grouped(status.gaps),
                if status.gaps == 1 { "" } else { "s" }
            ),
        ));
    }
    if status.blocked {
        column = column.child(
            ui::note(
                k,
                "Saving is paused while Twitch deletions catch up; it resumes on its own.",
            )
            .color(theme::rose().gold),
        );
    }
    column
}

/// The question a delete waits on, with Cancel and Delete.
fn confirm_row(k: &Kit, deleting: &Deleting, busy: bool) -> El {
    let question = match deleting {
        Deleting::All => "Delete every saved chat message on this computer?".to_string(),
        Deleting::Channel { login, .. } => format!("Delete every saved message from {login}?"),
    };
    let deleting = deleting.clone();
    col()
        .key("chat-log-confirm-row")
        .w_full()
        .gap(8.0)
        .padding(10.0)
        .radius(8.0)
        .fill(k.alpha(k.c.danger.fg, 0.08))
        .child(ui::line(
            k,
            "chat-log-confirm-text",
            format!("{question} This cannot be undone."),
        ))
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.chat.settings.confirm = None
                        })
                        .build(k)
                        .key("chat-log-cancel"),
                )
                .child(
                    Button::new("Delete")
                        .variant(ButtonVariant::Danger)
                        .disabled(busy)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            clear(s, deleting.clone())
                        })
                        .build(k)
                        .key("chat-log-confirm"),
                ),
        )
}

/// The channels a filter leaves, own channel first as chat lists them.
fn filtered<'a>(s: &'a State, filter: &str) -> Vec<&'a OwnerChatChannel> {
    let filter = filter.trim().trim_start_matches('@').to_lowercase();
    s.chat
        .channels
        .iter()
        .filter(|channel| filter.is_empty() || channel.login.contains(&filter))
        .collect()
}

fn channels_card(s: &State, k: &Kit, status: &ChatLogStatus) -> El {
    let settings = &s.chat.settings;
    let busy = settings.busy;
    let policy = Policy::of(&status.policy);
    let chosen = matches!(policy.channels, Channels::Chosen(_));
    let mut column = card(k, "chat-log-channels", "Channels").child(
        SegmentedControl::new(
            &["All channels I read", "Only chosen channels"],
            Some(usize::from(chosen)),
        )
        .label("Which channels to save")
        .fit()
        .on_pick(move |s: &mut Shell, picked, _| {
            let s = s.stream_mut();
            if (picked == 1) != chosen && !s.chat.settings.busy {
                set_mode(s, picked == 1);
            }
        })
        .build(k)
        .key("chat-log-mode"),
    );
    column = column.child(ui::note(
        k,
        if chosen {
            "Only the channels switched on are saved; a channel you add later is not, until you switch it on."
        } else {
            "Every channel chat reads is saved, including ones you add later, except those switched off."
        },
    ));
    let channels = filtered(s, &settings.logs.channel_filter.text);
    if s.chat.channels.len() > 8 {
        column = column.child(
            TextInput::new(&settings.logs.channel_filter)
                .placeholder("Find a channel")
                .label("Find a channel to save or not")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.chat.settings.logs.channel_filter
                })
                .build(k)
                .key("chat-log-channel-filter"),
        );
    }
    // A channel's delete asks here, above the list it was pressed in.
    if let Some(deleting @ Deleting::Channel { .. }) = &settings.confirm {
        column = column.child(confirm_row(k, deleting, busy));
    }
    let mut list = col()
        .key("chat-log-channel-list")
        .w_full()
        .gap(2.0)
        .role("list")
        .label("Channels saved");
    if channels.is_empty() {
        list = list.child(ui::note(k, "No channel matches."));
    }
    for channel in channels.iter().take(CHANNELS_SHOWN) {
        let id = channel.user_id.to_string();
        let login = channel.login.clone();
        let saved = policy.saves(&id);
        let label = chat::channel_label(channel);
        let detail = if !policy.on {
            "Saving is off"
        } else if saved {
            "Saved"
        } else {
            "Not saved"
        };
        let toggled = policy.with_channel(&id, !saved);
        let deleting = Deleting::Channel {
            id: id.clone(),
            login: login.clone(),
        };
        list = list.child(
            row()
                .key(format!("chat-log-channel-{login}"))
                .w_full()
                .gap(8.0)
                .px(4.0)
                .py(4.0)
                .center_y()
                .role("listitem")
                .child(ui::titled(k, label, detail).grow(1.0).shrink())
                .child(
                    IconButton::new(&icons::TRASH)
                        .variant(IconButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .label(format!("Delete {login}'s saved logs"))
                        .help(format!("Delete {login}'s saved logs"))
                        .disabled(busy)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            s.chat.settings.confirm = Some(deleting.clone())
                        })
                        .build(k)
                        .key(format!("chat-log-delete-{login}")),
                )
                .child(
                    Switch::new(saved)
                        .label(format!("Save {login}'s chat"))
                        .hide_label()
                        .disabled(busy)
                        .on_toggle(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            put_policy(s, &toggled)
                        })
                        .build(k)
                        .key(format!("chat-log-save-{login}")),
                ),
        );
    }
    if channels.len() > CHANNELS_SHOWN {
        list = list.child(ui::note(
            k,
            format!(
                "{} more; find one by name above.",
                channels.len() - CHANNELS_SHOWN
            ),
        ));
    }
    column.child(list)
}

fn delete_card(s: &State, k: &Kit) -> El {
    let settings = &s.chat.settings;
    let column = card(k, "chat-log-delete", "Delete");
    if let Some(deleting @ Deleting::All) = &settings.confirm {
        return column.child(confirm_row(k, deleting, settings.busy));
    }
    column.child(ui::item(
        ui::note(
            k,
            "Delete one channel's saved messages from its row above, or everything saved here.",
        ),
        Button::new("Delete all")
            .icon(&icons::TRASH)
            .variant(ButtonVariant::Danger)
            .disabled(settings.busy)
            .on_press(|s: &mut Shell| {
                let s = s.stream_mut();
                s.chat.settings.confirm = Some(Deleting::All)
            })
            .build(k)
            .key("chat-log-delete-all"),
    ))
}

/// The Settings view: storage, channels and delete, each in its own card.
fn settings_view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.chat.settings;
    let column = col().key("chat-logging-settings").w_full().gap(12.0);
    let status = match &settings.status {
        None => return column.child(ui::caption(k, "Loading saved logs…")),
        Some(Err(message)) => return column.child(ui::error_text(k, "chat-log-error", message)),
        Some(Ok(status)) => status,
    };
    column
        .child(storage_card(s, k, layer, status))
        .child(channels_card(s, k, status))
        .child(delete_card(s, k))
}

fn filters(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.chat.settings;
    let mut labels = vec![ALL_CHANNELS.to_string()];
    labels.extend(s.chat.channels.iter().map(chat::channel_label));
    let current = settings
        .search
        .channel
        .as_ref()
        .and_then(|id| {
            s.chat
                .channels
                .iter()
                .find(|channel| channel.user_id.as_str() == id)
        })
        .map_or_else(|| ALL_CHANNELS.to_string(), chat::channel_label);
    col()
        .w_full()
        .gap(8.0)
        .child(
            Select::new("chat-log-channel", &labels)
                .current(Some(current.as_str()))
                .label("Channel to search")
                .open(settings.search.choosing)
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.settings.search.choosing = !s.chat.settings.search.choosing
                })
                .on_close(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.settings.search.choosing = false
                })
                .on_choose(|s: &mut Shell, value: &str, _| {
                    let s = s.stream_mut();
                    s.chat.settings.search.choosing = false;
                    s.chat.settings.search.channel = s
                        .chat
                        .channels
                        .iter()
                        .find(|channel| chat::channel_label(channel) == value)
                        .map(|channel| channel.user_id.to_string());
                    s.chat.settings.confirm = None;
                    search(s);
                })
                .build(k, layer),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    TextInput::new(&settings.search.user)
                        .placeholder("Username")
                        .label("Saved messages from")
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.chat.settings.search.user
                        })
                        .on_submit(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            search(s)
                        })
                        .build(k)
                        .key("chat-log-user")
                        .grow(1.0)
                        .min_w(120.0),
                )
                .child(
                    TextInput::new(&settings.search.text)
                        .placeholder("Words")
                        .label("Saved messages with these words")
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.chat.settings.search.text
                        })
                        .on_submit(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            search(s)
                        })
                        .build(k)
                        .key("chat-log-text")
                        .grow(1.0)
                        .min_w(120.0),
                )
                .child(
                    Button::new("Search")
                        .icon(&icons::SEARCH)
                        .on_press(|s: &mut Shell| search(s.stream_mut()))
                        .build(k)
                        .key("chat-log-search"),
                ),
        )
        .child(ui::note(
            k,
            "Every word must appear; each matches the start of a word, so \"bon\" finds \"bonus\".",
        ))
}

/// One saved message: its line (time, name, text) and, searching every channel, the channel it was in.
fn result_row(
    s: &State,
    k: &Kit,
    entry: &stream_contract::ChatLogPageEntriesItem,
    every: bool,
) -> El {
    let message = &entry.message;
    let mut item = row()
        .key(format!("chat-log-entry-{}", entry.cursor.get()))
        .w_full()
        .gap(8.0)
        .px(8.0)
        .py(3.0)
        .items_start()
        .child(
            chat::message_line(k, &s.images, message, &[], false)
                .grow(1.0)
                .shrink(),
        );
    if every {
        item = item.child(
            text(login_of(s, message.channel_id.as_str()))
                .font(k.ty.small)
                .color(k.c.text_faint),
        );
    }
    item
}

/// Moves the results back to their top after a new page.
fn to_top(tx: &mut Tx) {
    tx.scroll_to_instant(RESULTS, 0.0, 0.0);
}

fn results(s: &State, k: &Kit) -> El {
    let settings = &s.chat.settings;
    let column = col().key("chat-log-search-results").w_full().gap(8.0);
    let page = match &settings.results {
        None => return column.child(ui::caption(k, "Searching…")),
        Some(Err(message)) => {
            return column.child(ui::error_text(k, "chat-log-search-error", message));
        }
        Some(Ok(page)) if page.entries.is_empty() => {
            return column.child(
                ui::note(
                    k,
                    if settings.pages.len() > 1 {
                        "No older saved messages match."
                    } else if page.status.messages == 0 {
                        "Nothing is saved on this computer yet."
                    } else {
                        "No saved messages match. Try another channel, username or words."
                    },
                )
                .key("chat-log-empty"),
            );
        }
        Some(Ok(page)) => page,
    };
    let number = settings.pages.len();
    let every = settings.search.channel.is_none();
    let mut list = col()
        .key(RESULTS)
        .w_full()
        .max_h(RESULTS_HEIGHT)
        .min_h(0.0)
        .py(4.0)
        .gap(2.0)
        .radius(8.0)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak)
        .role("list")
        .label("Saved messages");
    for (date, entries) in by_day(page) {
        list = list.child(
            row()
                .key(format!("chat-log-day-{date}"))
                .w_full()
                .px(8.0)
                .pt(6.0)
                .pb(2.0)
                .child(
                    text(day(date))
                        .font(k.ty.small_medium)
                        .color(k.c.text_muted),
                ),
        );
        for entry in entries {
            list = list.child(result_row(s, k, entry, every));
        }
    }
    let shown = page.entries.len();
    let summary = format!(
        "Showing {shown} message{} · page {number} · times in UTC",
        if shown == 1 { "" } else { "s" }
    );
    let has_older = page.next.is_some();
    let pager = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            Button::new("Newer")
                .icon(&icons::CHEVRON_LEFT)
                .variant(ButtonVariant::Ghost)
                .disabled(number <= 1)
                .on_press_tx(|s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    newer(s);
                    to_top(tx);
                })
                .build(k)
                .key("chat-log-newer"),
        )
        .child(rune::spacer())
        .child(
            Button::new("Older")
                .icon(&icons::CHEVRON_RIGHT)
                .variant(ButtonVariant::Ghost)
                .disabled(!has_older)
                .on_press_tx(|s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    older(s);
                    to_top(tx);
                })
                .build(k)
                .key("chat-log-older"),
        );
    column
        .child(ui::caption(k, summary).key("chat-log-summary"))
        .child(list.scroll(ScrollSpec {
            stick_bottom: false,
        }))
        .child(pager)
}

/// The search view: the fields, a page of results, and a shortcut to delete the picked channel's logs.
fn search_view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.chat.settings;
    let mut column = col()
        .key("chat-log-search-view")
        .w_full()
        .gap(14.0)
        .child(filters(s, k, layer))
        .child(results(s, k));
    if let Some(deleting) = &settings.confirm {
        column = column.child(confirm_row(k, deleting, settings.busy));
    } else if let Some(id) = &settings.search.channel {
        let deleting = Deleting::Channel {
            id: id.clone(),
            login: login_of(s, id),
        };
        column = column.child(
            row().child(
                Button::new(format!("Delete {}'s saved logs", login_of(s, id)))
                    .icon(&icons::TRASH)
                    .variant(ButtonVariant::Outline)
                    .disabled(settings.busy)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        s.chat.settings.confirm = Some(deleting.clone())
                    })
                    .build(k)
                    .key("chat-log-delete-channel"),
            ),
        );
    }
    column
}

fn pick_view(s: &mut State, view: LogsView) {
    s.chat.settings.logs.view = view;
    s.chat.settings.confirm = None;
    s.chat.settings.search.choosing = false;
    s.chat.settings.logs.choosing_limit = false;
}

/// The saved logs section: Search or Settings, picked at the top.
pub(super) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let shown = s.chat.settings.logs.view;
    let picker = SegmentedControl::new(&["Search", "Settings"], Some(shown as usize))
        .label("Saved logs view")
        .fit()
        .on_pick(|s: &mut Shell, picked, _| {
            let s = s.stream_mut();
            pick_view(
                s,
                if picked == 1 {
                    LogsView::Settings
                } else {
                    LogsView::Search
                },
            )
        })
        .build(k)
        .key("chat-log-view");
    let body = match shown {
        LogsView::Search => search_view(s, k, layer),
        LogsView::Settings => settings_view(s, k, layer),
    };
    col()
        .key("chat-log-section")
        .w_full()
        .gap(14.0)
        .child(picker)
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::pages::chat::Purpose as ChatPurpose;
    use crate::app::state::{Call, Command, Purpose as AppPurpose};

    pub(super) fn status(on: bool, days: Value, messages: i64) -> Value {
        json!({
            "policy": { "kind": if on { "on" } else { "off" }, "retentionDays": days }, "generation": 0,
            "messages": messages, "bytes": 2048, "oldestAt": "2026-11-02T08:00:00.000Z",
            "limitBytes": 1_073_741_824, "freeBytes": null, "gaps": 0, "lastGapAt": null, "blocked": false
        })
    }

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("no call: {other:?}"),
        }
    }

    fn entry(cursor: u64, at: &str) -> Value {
        json!({ "cursor": cursor, "message": {
            "id": format!("m{cursor}"), "channelId": "1001", "userId": "3003", "name": "Viewer", "login": "viewer",
            "text": "hi", "color": null, "badges": [], "parts": [], "reply": null, "source": null,
            "receivedAt": at
        }})
    }

    fn with_status(value: Value) -> State {
        let mut s = State::default();
        receive(&mut s, Purpose::Status, Ok(value));
        s
    }

    #[test]
    fn builds_the_search_from_the_fields_and_cursor() {
        let mut search = LogSearch::default();
        assert_eq!(search_path(&search, None), "/api/chat/logs");
        search.channel = Some("7001".into());
        search.user = TextEdit::new(" @Viewer ");
        search.text = TextEdit::new("max win");
        assert_eq!(
            search_path(&search, Some(40)),
            "/api/chat/logs?channelId=7001&user=Viewer&query=max%20win&before=40"
        );
    }

    #[test]
    fn reads_the_policy_and_shows_usage() {
        let on: ChatLogStatus =
            serde_json::from_value(status(true, json!(30), 1234)).expect("status");
        assert_eq!(policy(&on.policy), (true, 2));
        let off: ChatLogStatus =
            serde_json::from_value(status(false, json!(7), 1)).expect("status");
        assert_eq!(policy(&off.policy), (false, 1));
        let forever: ChatLogStatus =
            serde_json::from_value(status(true, json!("forever"), 3_400_000)).expect("status");
        assert_eq!(policy(&forever.policy), (true, 4));
        assert_eq!(
            usage_line(&on),
            "2 KB of 1 GB · 1,234 messages · since 2 Nov 2026"
        );
        assert_eq!(
            usage_line(&forever),
            "2 KB of 1 GB · 3.4M messages · since 2 Nov 2026"
        );
        assert_eq!(size(6_291_456), "6.0 MB");
        assert_eq!(size(1_288_490_189), "1.2 GB");
        assert_eq!(size(5 * 1_073_741_824), "5 GB");
        assert_eq!(grouped(100_000), "100,000");
        assert_eq!(count(12_480), "12,480");
        let mut half = forever.clone();
        half.bytes = half.limit_bytes / 2;
        assert!((fill(&half) - 0.5).abs() < 0.001);
    }

    #[test]
    fn groups_a_page_by_day_and_names_each_day_once() {
        let page: ChatLogPage = serde_json::from_value(json!({
            "status": status(true, json!(7), 4), "next": null, "entries": [
                entry(4, "2026-11-10T12:00:00.000Z"), entry(3, "2026-11-10T01:00:00.000Z"),
                entry(2, "2026-11-09T23:59:00.000Z"), entry(1, "2026-11-01T08:00:00.000Z")
            ]
        }))
        .expect("page");
        let days: Vec<(&str, usize)> = by_day(&page)
            .into_iter()
            .map(|(date, entries)| (date, entries.len()))
            .collect();
        assert_eq!(
            days,
            vec![("2026-11-10", 2), ("2026-11-09", 1), ("2026-11-01", 1)]
        );
        assert_eq!(day("2026-11-10T12:00:00.000Z"), "Tue 10 Nov 2026");
        assert_eq!(day("unparsed"), "unparsed");
    }

    #[test]
    fn pages_back_and_forth_and_drops_a_page_from_an_earlier_search() {
        let mut s = State::default();
        search(&mut s);
        let at = "2026-11-10T12:00:00.000Z";
        let first = json!({ "status": status(true, json!(7), 52), "entries": [entry(52, at), entry(51, at)], "next": 51 });
        receive(&mut s, Purpose::Search(None), Ok(first.clone()));
        older(&mut s);
        assert_eq!(last_call(&s).path, "/api/chat/logs?before=51");
        // The first page answering again (a slow earlier request) is not the shown page any more.
        receive(&mut s, Purpose::Search(None), Ok(first));
        assert_eq!(
            s.chat.settings.results.as_ref().map(Result::is_ok),
            Some(true)
        );
        let older_page = json!({ "status": status(true, json!(7), 52), "entries": [entry(2, at)], "next": null });
        receive(&mut s, Purpose::Search(Some(51)), Ok(older_page));
        assert!(
            matches!(&s.chat.settings.results, Some(Ok(page)) if page.entries.len() == 1 && page.next.is_none())
        );
        newer(&mut s);
        assert_eq!(last_call(&s).path, "/api/chat/logs");
        assert_eq!(s.chat.settings.pages, vec![None]);
    }

    #[test]
    fn sets_the_policy_rereads_the_settings_revision_and_deletes_after_confirming() {
        let mut s = with_status(status(false, json!(7), 0));
        set_policy(&mut s, true, 3);
        let call = last_call(&s);
        assert_eq!(
            (call.method, call.path.as_str(), call.body),
            (
                Method::Put,
                "/api/chat/logs/policy",
                Some(json!({
                    "kind": "on", "retentionDays": 90, "limit": "1gb",
                    "channels": { "kind": "all", "except": [] }
                }))
            )
        );
        // One change at a time.
        set_policy(&mut s, true, 4);
        assert_eq!(s.commands.sent.len(), 1);
        receive(&mut s, Purpose::Policy, Ok(status(true, json!(90), 0)));
        assert!(!s.chat.settings.busy);
        // The policy moved the chat settings' revision on; they are read again.
        assert_eq!(
            (last_call(&s).method, last_call(&s).path),
            (Method::Get, "/api/chat/preferences".to_string())
        );
        set_policy(&mut s, true, 4);
        assert_eq!(
            last_call(&s).body.map(|body| body["retentionDays"].clone()),
            Some(json!("forever"))
        );
        receive(
            &mut s,
            Purpose::Policy,
            Ok(status(true, json!("forever"), 0)),
        );
        clear(
            &mut s,
            Deleting::Channel {
                id: "7001".into(),
                login: "slotnight".into(),
            },
        );
        assert_eq!(
            (last_call(&s).method, last_call(&s).path),
            (Method::Delete, "/api/chat/logs/7001".to_string())
        );
        receive(&mut s, Purpose::Clear, Ok(status(true, json!(90), 0)));
        // The search reads again after a delete.
        assert_eq!(last_call(&s).path, "/api/chat/logs");
        assert_eq!(
            last_call(&s).purpose,
            AppPurpose::Chat(ChatPurpose::Settings(Purpose::Search(None)))
        );
    }

    #[test]
    fn per_channel_switches_edit_the_list_their_mode_keeps() {
        let all = Policy {
            on: true,
            retention: 1,
            limit: ChatLogLimit::X5gb,
            channels: Channels::All { except: Vec::new() },
        };
        let off = all.with_channel("7001", false);
        assert!(!off.saves("7001") && off.saves("1001"));
        assert_eq!(
            off.body()["channels"],
            json!({ "kind": "all", "except": ["7001"] })
        );
        assert_eq!(off.with_channel("7001", true), all);
        let chosen = Policy {
            channels: Channels::Chosen(vec!["1001".into()]),
            ..all.clone()
        };
        let more = chosen.with_channel("7001", true);
        assert!(more.saves("7001") && more.saves("1001") && !more.saves("4004"));
        assert_eq!(
            more.body()["channels"],
            json!({ "kind": "chosen", "channelIds": ["1001", "7001"] })
        );
        assert_eq!(more.body()["limit"], json!("5gb"));
    }

    mod view {
        use super::super::super::test_support::{
            calls, key, press, press_at, scene, settle, typed,
        };
        use crate::StreamState;
        use crate::app::scenes::SCENES;
        use crate::app::state::State;
        use crate::app::view::view;
        use ghost_kernel::Shell;
        use rune::{Env, Runtime};

        /// A scene tall enough to show every card of the saved logs' settings.
        fn tall(name: &str) -> Runtime<Shell> {
            let mut state = State::default();
            let (_, setup) = SCENES
                .iter()
                .find(|(scene, _)| *scene == name)
                .expect("scene");
            setup(&mut state);
            let mut rt = Runtime::new(
                crate::testing::shell(state),
                crate::testing::shelled!(view),
                (1280.0, 2400.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            rt.state.stream_mut().commands.sent.clear();
            settle(&mut rt);
            rt
        }
        use super::RESULTS_HEIGHT;
        use crate::service::client::Method;
        use rune::Key;
        use serde_json::json;

        #[test]
        fn results_are_paged_bounded_and_grouped_by_day() {
            let mut rt = scene("chat-logs-search");
            settle(&mut rt);
            let summary = rt
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some("chat-log-summary"))
                .and_then(|element| element.text);
            assert_eq!(
                summary.as_deref(),
                Some("Showing 50 messages · page 2 · times in UTC")
            );
            // Each day is named once, above its messages (older days may sit below the bounded list's fold).
            for day in ["2026-11-10", "2026-11-09", "2026-11-08"] {
                let key = format!("chat-log-day-{day}");
                let count = rt
                    .elements()
                    .iter()
                    .filter(|element| element.key.as_deref() == Some(key.as_str()))
                    .count();
                assert_eq!(count, 1, "{day}");
            }
            let ([_, _, _, h], _) = rt.presented(super::RESULTS).expect("results");
            assert!(h <= RESULTS_HEIGHT + 0.5, "the list stays bounded: {h}");
            press(&mut rt, "chat-log-older");
            press(&mut rt, "chat-log-newer");
            assert_eq!(
                calls(&rt)
                    .into_iter()
                    .map(|(method, path, _)| (method, path))
                    .collect::<Vec<_>>(),
                vec![
                    (Method::Get, "/api/chat/logs?before=90".to_string()),
                    (Method::Get, "/api/chat/logs?before=141".to_string()),
                ]
            );
        }

        #[test]
        fn filters_search_from_the_newest_and_keep_focus() {
            let mut rt = scene("chat-logs-search");
            settle(&mut rt);
            press(&mut rt, "chat-log-user");
            typed(&mut rt, "@MemberA");
            key(&mut rt, Key::Enter);
            assert_eq!(
                calls(&rt).last().map(|(_, path, _)| path.clone()),
                Some("/api/chat/logs?user=MemberA".to_string())
            );
            assert_eq!(rt.state.stream().chat.settings.pages, vec![None]);
            assert!(
                rt.state.stream().chat.settings.search.user.focused,
                "the field keeps focus"
            );
        }

        #[test]
        fn the_settings_view_shows_usage_and_saves_each_control() {
            let mut rt = tall("chat-logs-settings");
            let usage = rt
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some("chat-log-usage"))
                .and_then(|element| element.text);
            assert_eq!(
                usage.as_deref(),
                Some("1.2 GB of 5 GB · 3.4M messages · since 2 Nov 2026")
            );
            assert!(rt.find("chat-log-usage-bar").is_some());
            // Turning a channel off in "all channels" keeps it in the except list.
            press(&mut rt, "chat-log-save-slotnight");
            let (method, path, body) = calls(&rt).last().cloned().expect("policy call");
            assert_eq!(
                (method, path.as_str()),
                (Method::Put, "/api/chat/logs/policy")
            );
            assert_eq!(
                body.map(|body| body["channels"].clone()),
                Some(json!({ "kind": "all", "except": ["7002", "7001"] }))
            );
            // Nothing else goes until the service answers.
            press(&mut rt, "chat-log-save-membera");
            assert_eq!(calls(&rt).len(), 1);
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.settings.busy = false
            });
            settle(&mut rt);
            // A channel's own delete asks first.
            press(&mut rt, "chat-log-delete-membera");
            assert!(rt.find("chat-log-confirm").is_some());
            press(&mut rt, "chat-log-confirm");
            assert_eq!(
                calls(&rt)
                    .last()
                    .map(|(method, path, _)| (*method, path.clone())),
                Some((Method::Delete, "/api/chat/logs/4004".to_string()))
            );
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.settings.busy = false
            });
            settle(&mut rt);
            // The recent-messages switch is a chat setting, saved with the others.
            press(&mut rt, "chat-recent-messages");
            let (method, path, body) = calls(&rt).last().cloned().expect("preferences call");
            assert_eq!(
                (method, path.as_str()),
                (Method::Put, "/api/chat/preferences")
            );
            assert_eq!(
                body.map(|body| body["preferences"]["recentMessages"].clone()),
                Some(json!(false))
            );
        }

        #[test]
        fn choosing_channels_starts_with_the_own_channel() {
            let mut rt = tall("chat-logs-settings");
            let ([x, y, w, h], _) = rt.presented("chat-log-mode").expect("mode");
            // The second half of the control is "Only chosen channels".
            press_at(&mut rt, x + w * 0.75, y + h / 2.0);
            let body = calls(&rt).last().and_then(|(_, _, body)| body.clone());
            assert_eq!(
                body.map(|body| body["channels"].clone()),
                Some(json!({ "kind": "chosen", "channelIds": ["1001"] }))
            );
        }
    }
}
