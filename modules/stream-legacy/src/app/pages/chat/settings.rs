//! Chat settings, opened from the chat header in place of the messages, in sections: Appearance (how messages draw,
//! with a live preview), Highlights, Ignored, Channels (added by Twitch login, read with this person's own sign-in)
//! and Saved logs (opt-in, kept only on this computer, `logs`). Wide panels list the sections on the left; narrow ones
//! (docked, the Home panel) put them in a row of chips above. Appearance, highlights and ignores are the owner's saved
//! chat customization (`/api/chat/preferences`): each change shows at once, is saved against the revision it was read
//! at, and goes back to what is saved if the service refuses it.

use crate::StreamState;
use ghost_kernel::Shell;
use std::sync::OnceLock;

use rune::{Color, El, ScrollSpec, TextEdit, col, el, row, text};
use rune_kit::shell::SidebarRow;
use rune_kit::{
    Button, ButtonVariant, ComboboxState, ControlSize, Kit, SegmentedControl, Switch, TextInput,
};
use serde_json::{Value, json};
use stream_contract::{
    ChatLogPage, ChatLogStatus, ChatPreferences, ChatPreferencesAppearance,
    ChatPreferencesHighlightsItem as HighlightRule,
    ChatPreferencesHighlightsItemMatcher as HighlightMatcher,
    ChatPreferencesIgnoresItem as IgnoreRule, ChatPreferencesIgnoresItemMatcher as IgnoreMatcher,
    ChatPreferencesRecord, OwnerChatMonitored,
};

use super::appearance::{self, Fonts};
use super::{appearance_settings, logs};
use crate::app::pages::chat;
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

pub use super::logs::{Deleting, LogSearch, LogSettings, LogsView, policy, search_path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Monitored,
    Monitor,
    /// Removing an added channel, by channel ID.
    Unmonitor(String),
    Status,
    Policy,
    /// A page of saved messages, older than the cursor when there is one.
    Search(Option<u64>),
    Clear,
    /// The saved appearance, highlight and ignore settings.
    Preferences,
    SavePreferences,
}

/// The owner's saved chat customization as last read or saved.
#[derive(Clone, Debug)]
pub enum Saved {
    Loading,
    Ready(Box<ChatPreferencesRecord>),
    Failed(String),
}

/// The panel's sections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    Highlights,
    Ignores,
    Channels,
    Logs,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Appearance,
        Section::Highlights,
        Section::Ignores,
        Section::Channels,
        Section::Logs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::Highlights => "Highlights",
            Section::Ignores => "Ignored",
            Section::Channels => "Channels",
            Section::Logs => "Saved logs",
        }
    }

    fn icon(self) -> &'static rune::Icon {
        match self {
            Section::Appearance => &icons::TYPE,
            Section::Highlights => &icons::SPARKLES,
            Section::Ignores => &icons::EYE_OFF,
            Section::Channels => &icons::USERS,
            Section::Logs => &icons::ARCHIVE,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Section::Appearance => "chat-settings-section-appearance",
            Section::Highlights => "chat-settings-section-highlights",
            Section::Ignores => "chat-settings-section-ignores",
            Section::Channels => "chat-settings-section-channels",
            Section::Logs => "chat-settings-section-logs",
        }
    }
}

/// A highlight rule being written: a phrase (optionally case sensitive or a whole word) or a user, in a palette colour.
#[derive(Default)]
pub struct RuleDraft {
    pub text: TextEdit,
    pub user: bool,
    pub color: usize,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

/// An ignore being written: a user, or a phrase.
#[derive(Default)]
pub struct IgnoreDraft {
    pub text: TextEdit,
    pub phrase: bool,
}

/// The colours a highlight rule can take, from the theme: (name, `#rrggbb`).
pub const PALETTE: [(&str, &str); 6] = [
    ("Gold", "#f6c177"),
    ("Love", "#eb6f92"),
    ("Rose", "#ebbcba"),
    ("Foam", "#9ccfd8"),
    ("Iris", "#c4a7e7"),
    ("Pine", "#31748f"),
];

#[derive(Default)]
pub struct ChatSettings {
    /// The view whose messages the settings replace while open.
    pub open: Option<chat::ChatView>,
    pub section: Section,
    pub monitored: Option<Result<OwnerChatMonitored, String>>,
    /// The Twitch login being added.
    pub login: TextEdit,
    pub adding: bool,
    pub status: Option<Result<ChatLogStatus, String>>,
    pub search: LogSearch,
    /// The saved logs' view and its own fields.
    pub logs: LogSettings,
    pub results: Option<Result<ChatLogPage, String>>,
    /// The cursor each page up to the shown one was read with; the first page has none.
    pub pages: Vec<Option<u64>>,
    /// A policy change or delete is waiting for the service.
    pub busy: bool,
    pub confirm: Option<Deleting>,
    pub error: Option<String>,
    /// Appearance, highlights and ignores; `None` until first asked for.
    pub preferences: Option<Saved>,
    /// A change on its way, shown meanwhile; one goes at a time.
    pub pending: Option<Box<ChatPreferences>>,
    pub rule: RuleDraft,
    pub ignore: IgnoreDraft,
    /// The installed font families, for the font picker and drawing a saved family.
    pub fonts: Fonts,
    pub font_picker: ComboboxState,
}

impl ChatSettings {
    /// Whether a change to the saved customization is on its way.
    pub fn saving(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether a change can go now: the saved settings are read and nothing is on its way.
    pub(super) fn busy(&self) -> bool {
        !matches!(self.preferences, Some(Saved::Ready(_))) || self.saving()
    }
}

/// The customization chat draws with: a change on its way, else the saved one, else the service's defaults until read.
pub fn preferences(s: &State) -> &ChatPreferences {
    static DEFAULT: OnceLock<ChatPreferences> = OnceLock::new();
    if let Some(pending) = &s.chat.settings.pending {
        return pending;
    }
    match &s.chat.settings.preferences {
        Some(Saved::Ready(record)) => &record.preferences,
        _ => DEFAULT.get_or_init(ChatPreferences::default),
    }
}

/// The display settings chat draws with, defaults filled in.
pub fn appearance(s: &State) -> &ChatPreferencesAppearance {
    preferences(s)
        .appearance
        .as_ref()
        .unwrap_or_else(|| appearance::defaults())
}

/// Reads the saved customization.
pub fn load_preferences(s: &mut State) {
    s.chat.settings.preferences = Some(Saved::Loading);
    call(
        s,
        Purpose::Preferences,
        Method::Get,
        "/api/chat/preferences".into(),
        None,
    );
}

/// Applies `change` to the saved customization, shows it, and saves it against the revision it was read at; true when
/// it went. One change goes at a time.
fn save(s: &mut State, change: impl FnOnce(&mut ChatPreferences)) -> bool {
    let Some(Saved::Ready(record)) = &s.chat.settings.preferences else {
        return false;
    };
    if s.chat.settings.saving() {
        return false;
    }
    let revision = record.revision;
    let mut next = record.preferences.clone();
    if next.appearance.is_none() {
        next.appearance = Some(appearance::defaults().clone());
    }
    change(&mut next);
    let body = json!({ "expectedRevision": revision, "preferences": next });
    s.chat.settings.pending = Some(Box::new(next));
    s.chat.settings.error = None;
    call(
        s,
        Purpose::SavePreferences,
        Method::Put,
        "/api/chat/preferences".into(),
        Some(body),
    );
    true
}

/// Changes one display setting.
pub(super) fn display(s: &mut State, change: impl FnOnce(&mut ChatPreferencesAppearance)) {
    save(s, |preferences| {
        if let Some(appearance) = preferences.appearance.as_mut() {
            change(appearance);
        }
    });
}

/// [`save`] where only whether it went is beside the point: a refused toggle goes back to what is saved.
fn change(s: &mut State, change: impl FnOnce(&mut ChatPreferences)) {
    save(s, change);
}

/// [`change`] for the other chat settings' modules (the saved logs' recent-messages switch).
pub(super) fn change_preferences(s: &mut State, edit: impl FnOnce(&mut ChatPreferences)) {
    change(s, edit);
}

/// Saves the drafted highlight rule; an empty draft or a full list sends nothing.
fn add_rule(s: &mut State) {
    let draft = &s.chat.settings.rule;
    let value = draft.text.text.trim().trim_start_matches('@').to_string();
    if value.is_empty() {
        return;
    }
    let matcher = if draft.user {
        json!({ "kind": "user", "value": value.to_lowercase() })
    } else {
        json!({
            "kind": if draft.whole_word { "word" } else { "contains" },
            "value": value,
            "caseSensitive": draft.case_sensitive,
        })
    };
    let color = PALETTE
        .get(draft.color)
        .map_or(PALETTE[0].1, |(_, hex)| hex);
    let rule = serde_json::from_value::<HighlightRule>(json!({
        "id": uuid::Uuid::new_v4().to_string(), "matcher": matcher, "color": color,
    }));
    match rule {
        Ok(rule) if preferences(s).highlights.len() < RULES_MAX => {
            // The draft stays while another change is still on its way.
            if save(s, |preferences| preferences.highlights.push(rule)) {
                s.chat.settings.rule.text.clear();
            }
        }
        Ok(_) => {
            s.chat.settings.error =
                Some(format!("Up to {RULES_MAX} highlight rules are kept. Remove one to add another."))
        }
        Err(_) => {
            s.chat.settings.error = Some(
                "Use a Twitch username, or a word or phrase of up to 250 characters. Nothing was added.".into(),
            )
        }
    }
}

/// Saves the drafted ignore: a user, or a phrase; either hides the messages.
fn add_ignore(s: &mut State) {
    let draft = &s.chat.settings.ignore;
    let value = draft.text.text.trim().trim_start_matches('@').to_string();
    if value.is_empty() {
        return;
    }
    let matcher = if draft.phrase {
        json!({ "kind": "contains", "value": value, "caseSensitive": false })
    } else {
        json!({ "kind": "user", "value": value.to_lowercase() })
    };
    let rule = serde_json::from_value::<IgnoreRule>(json!({
        "id": uuid::Uuid::new_v4().to_string(), "matcher": matcher, "action": "hide",
    }));
    match rule {
        Ok(rule) if preferences(s).ignores.len() < RULES_MAX => {
            if save(s, |preferences| preferences.ignores.push(rule)) {
                s.chat.settings.ignore.text.clear();
            }
        }
        Ok(_) => {
            s.chat.settings.error =
                Some(format!("Up to {RULES_MAX} ignores are kept. Remove one to add another."))
        }
        Err(_) => {
            s.chat.settings.error = Some(
                "Use a Twitch username, or a word or phrase of up to 250 characters. Nothing was added.".into(),
            )
        }
    }
}

/// Highlight rules and ignores each keep up to this many (`ChatPreferences` on the service).
const RULES_MAX: usize = 40;

pub(super) fn call(
    s: &mut State,
    purpose: Purpose,
    method: Method,
    path: String,
    body: Option<Value>,
) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Chat(chat::Purpose::Settings(purpose)),
        method,
        path,
        body,
    }));
}

/// Opens the settings in `view` (moving them from another view) or closes them there; opening closes that view's
/// mod tools and reads everything the panel shows.
pub fn toggle(s: &mut State, view: chat::ChatView) {
    if s.chat.settings.open == Some(view) {
        s.chat.settings.open = None;
    } else {
        open_here(s, view);
    }
}

/// Opens the settings in `view` on `section` (from the app's Settings or saved history), reading what they show.
pub fn open_on(s: &mut State, view: chat::ChatView, section: Section) {
    s.chat.settings.section = section;
    if s.chat.settings.open != Some(view) {
        open_here(s, view);
    }
}

fn open_here(s: &mut State, view: chat::ChatView) {
    s.chat.settings.open = Some(view);
    if s.chat.tools == Some(view) {
        s.chat.tools = None;
    }
    load(s);
    if !matches!(
        s.chat.settings.preferences,
        Some(Saved::Ready(_) | Saved::Loading)
    ) {
        load_preferences(s);
    }
    appearance::request_fonts(s);
    let sample = appearance_settings::sample(s);
    chat::request_images(s, &sample);
}

pub fn load(s: &mut State) {
    s.chat.settings.error = None;
    call(
        s,
        Purpose::Monitored,
        Method::Get,
        "/api/chat/monitored".into(),
        None,
    );
    logs::load(s);
}

fn add(s: &mut State) {
    let login = s
        .chat
        .settings
        .login
        .text
        .trim()
        .trim_start_matches('@')
        .to_lowercase();
    if login.is_empty() || s.chat.settings.adding {
        return;
    }
    s.chat.settings.adding = true;
    s.chat.settings.error = None;
    call(
        s,
        Purpose::Monitor,
        Method::Post,
        "/api/chat/monitored".into(),
        Some(json!({ "login": login })),
    );
}

fn remove(s: &mut State, id: &str) {
    s.chat.settings.error = None;
    call(
        s,
        Purpose::Unmonitor(id.to_string()),
        Method::Delete,
        format!("/api/chat/monitored/{}", ui::encode(id)),
        None,
    );
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let settings = &mut s.chat.settings;
    match purpose {
        Purpose::Preferences => {
            settings.preferences = Some(match parse::<ChatPreferencesRecord>(result) {
                Ok(record) => Saved::Ready(Box::new(record)),
                Err(error) => Saved::Failed(error.message()),
            });
            // A saved family other than the app's own draws once it is known installed.
            if appearance(s).font_family.as_str() != appearance::APP_FONT {
                appearance::request_fonts(s);
            }
        }
        Purpose::SavePreferences => {
            settings.pending = None;
            match parse::<ChatPreferencesRecord>(result) {
                Ok(record) => settings.preferences = Some(Saved::Ready(Box::new(record))),
                Err(error) => {
                    settings.error = Some(match &error {
                        ServiceError::Refused(failure)
                            if failure.code
                                == stream_contract::LedgerFailureCode::ChatConflict =>
                        {
                            "Chat settings changed on another device, so this change was not saved. The saved settings were read again; make the change again.".to_string()
                        }
                        _ => format!(
                            "{} The change was not saved; chat shows the saved settings.",
                            error.message()
                        ),
                    });
                    // Changed elsewhere (or refused): read what is saved now, so the next change starts from it.
                    if matches!(error, ServiceError::Refused(_)) {
                        load_preferences(s);
                    }
                }
            }
        }
        Purpose::Monitored => {
            settings.monitored = Some(parse(result).map_err(|error| error.message()));
        }
        Purpose::Monitor => {
            settings.adding = false;
            match parse::<OwnerChatMonitored>(result) {
                Ok(monitored) => {
                    settings.monitored = Some(Ok(monitored));
                    settings.login.clear();
                }
                Err(error) => settings.error = Some(error.message()),
            }
        }
        Purpose::Unmonitor(id) => match parse::<OwnerChatMonitored>(result) {
            Ok(monitored) => {
                settings.monitored = Some(Ok(monitored));
                // The picker falls back to the first channel; saved logs of the channel stay until deleted.
                if s.chat.selected.as_deref() == Some(id.as_str()) {
                    s.chat.selected = None;
                }
            }
            Err(error) => settings.error = Some(error.message()),
        },
        Purpose::Status | Purpose::Policy | Purpose::Clear | Purpose::Search(_) => {
            logs::receive(s, purpose, result)
        }
    }
}

/// How a highlight rule reads in its list.
fn describe_highlight(matcher: &HighlightMatcher) -> String {
    let case = |sensitive: bool| if sensitive { ", case sensitive" } else { "" };
    match matcher {
        HighlightMatcher::User { value } => format!("Messages from {}", value.as_str()),
        HighlightMatcher::Contains {
            value,
            case_sensitive,
        } => format!("“{}”{}", value.as_str(), case(*case_sensitive)),
        HighlightMatcher::Word {
            value,
            case_sensitive,
        } => format!(
            "“{}” as a whole word{}",
            value.as_str(),
            case(*case_sensitive)
        ),
        HighlightMatcher::Regex { value, .. } => {
            format!("Expression {} (kept; not matched here)", value.as_str())
        }
    }
}

/// How an ignore reads in its list.
fn describe_ignore(matcher: &IgnoreMatcher) -> String {
    match matcher {
        IgnoreMatcher::User { value } => format!("Messages from {}", value.as_str()),
        IgnoreMatcher::Contains { value, .. } => format!("Messages with “{}”", value.as_str()),
        IgnoreMatcher::Word { value, .. } => format!("Messages with “{}”", value.as_str()),
        IgnoreMatcher::Regex { value, .. } => {
            format!("Expression {} (kept; not matched here)", value.as_str())
        }
    }
}

/// A labelled switch saved as soon as it flips.
pub(super) fn toggle_row(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    on: bool,
    busy: bool,
    flip: impl Fn(&mut Shell, bool) + 'static,
) -> El {
    ui::item(
        ui::line(k, label, label),
        Switch::new(on)
            .label(label)
            .hide_label()
            .disabled(busy)
            .on_toggle(move |s: &mut Shell| flip(s, !on))
            .build(k)
            .key(key),
    )
}

/// A dot of a highlight's colour.
fn swatch(color: Color, size: f32) -> El {
    el().w(size).h(size).radius(size / 2.0).fill(color)
}

fn highlights_section(s: &State, k: &Kit) -> El {
    let settings = &s.chat.settings;
    let saved = preferences(s);
    let busy = settings.busy();
    let mut column = col().key("chat-highlight-settings").w_full().gap(10.0);
    column = column
        .child(toggle_row(
            k,
            "chat-highlight-mentions",
            "Highlight messages that mention you",
            saved.highlight_mentions,
            busy,
            |s, on| {
                let s = s.stream_mut();
                change(s, |saved| saved.highlight_mentions = on)
            },
        ))
        .child(toggle_row(
            k,
            "chat-highlight-first",
            "Mark first-time chatters",
            saved.highlight_first_messages,
            busy,
            |s, on| {
                let s = s.stream_mut();
                change(s, |saved| saved.highlight_first_messages = on)
            },
        ));
    let mut rules = col().key("chat-highlight-rules").w_full().gap(6.0);
    for rule in &saved.highlights {
        let id = rule.id.to_string();
        let color = rune::color::hex(rule.color.as_str()).unwrap_or(theme::rose().gold);
        rules = rules.child(ui::item(
            row()
                .gap(8.0)
                .center_y()
                .child(swatch(color, 10.0))
                .child(ui::line(
                    k,
                    "chat-highlight-rule",
                    describe_highlight(&rule.matcher),
                )),
            Button::new("Remove")
                .icon(&icons::TRASH)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    change(s, |saved| {
                        saved.highlights.retain(|rule| rule.id.as_str() != id)
                    })
                })
                .build(k)
                .key(format!("chat-highlight-remove-{}", rule.id.as_str())),
        ));
    }
    if saved.highlights.is_empty() {
        rules = rules.child(ui::note(
            k,
            "Add a word, a phrase or a username to tint the messages it matches.",
        ));
    }
    column = column.child(rules);
    let draft = &settings.rule;
    let mut swatches = row().gap(6.0).center_y();
    for (index, (name, hex)) in PALETTE.iter().enumerate() {
        let color = rune::color::hex(hex).unwrap_or(theme::rose().gold);
        let picked = draft.color == index;
        swatches = swatches.child(
            k.interactive(
                swatch(color, 18.0)
                    .border(
                        2.0,
                        if picked {
                            k.c.text_base
                        } else {
                            k.alpha(color, 0.0)
                        },
                    )
                    .role("radio")
                    .label(*name)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        s.chat.settings.rule.color = index
                    }),
            )
            .key(format!("chat-rule-color-{index}")),
        );
    }
    let user = draft.user;
    column = column
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    SegmentedControl::new(&["Word or phrase", "User"], Some(usize::from(user)))
                        .label("Highlight what")
                        .fit()
                        .on_pick(|s: &mut Shell, picked, _| {
                            let s = s.stream_mut();
                            s.chat.settings.rule.user = picked == 1
                        })
                        .build(k)
                        .key("chat-rule-kind"),
                )
                .child(swatches),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    TextInput::new(&draft.text)
                        .placeholder(if user {
                            "Twitch username"
                        } else {
                            "Word or phrase"
                        })
                        .label("Highlight")
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.chat.settings.rule.text
                        })
                        .on_submit(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            add_rule(s)
                        })
                        .build(k)
                        .key("chat-rule-text")
                        .grow(1.0),
                )
                .child(
                    Button::new("Add")
                        .icon(&icons::PLUS)
                        .disabled(busy)
                        .on_press(|s: &mut Shell| add_rule(s.stream_mut()))
                        .build(k)
                        .key("chat-rule-add"),
                ),
        );
    if !user {
        column = column.child(
            row()
                .w_full()
                .gap(16.0)
                .flex_wrap()
                .child(
                    Switch::new(draft.case_sensitive)
                        .label("Case sensitive")
                        .on_toggle(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.chat.settings.rule.case_sensitive =
                                !s.chat.settings.rule.case_sensitive
                        })
                        .build(k)
                        .key("chat-rule-case"),
                )
                .child(
                    Switch::new(draft.whole_word)
                        .label("Whole word")
                        .on_toggle(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.chat.settings.rule.whole_word = !s.chat.settings.rule.whole_word
                        })
                        .build(k)
                        .key("chat-rule-word"),
                ),
        );
    }
    column
}

fn ignores_section(s: &State, k: &Kit) -> El {
    let settings = &s.chat.settings;
    let saved = preferences(s);
    let busy = settings.busy();
    let mut column = col()
        .key("chat-ignore-settings")
        .w_full()
        .gap(10.0)
        .child(ui::note(
            k,
            "Messages from these users, or with these phrases, are hidden from chat here. Your own messages always show.",
        ));
    for rule in &saved.ignores {
        let id = rule.id.to_string();
        column = column.child(ui::item(
            ui::line(k, "chat-ignore-rule", describe_ignore(&rule.matcher)),
            Button::new("Remove")
                .icon(&icons::TRASH)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    change(s, |saved| {
                        saved.ignores.retain(|rule| rule.id.as_str() != id)
                    })
                })
                .build(k)
                .key(format!("chat-ignore-remove-{}", rule.id.as_str())),
        ));
    }
    let phrase = settings.ignore.phrase;
    column.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(
                SegmentedControl::new(&["User", "Phrase"], Some(usize::from(phrase)))
                    .label("Ignore what")
                    .fit()
                    .on_pick(|s: &mut Shell, picked, _| {
                        let s = s.stream_mut();
                        s.chat.settings.ignore.phrase = picked == 1
                    })
                    .build(k)
                    .key("chat-ignore-kind"),
            )
            .child(
                TextInput::new(&settings.ignore.text)
                    .placeholder(if phrase { "Phrase" } else { "Twitch username" })
                    .label("Ignore")
                    .on_edit(|s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut s.chat.settings.ignore.text
                    })
                    .on_submit(|s: &mut Shell, _| {
                        let s = s.stream_mut();
                        add_ignore(s)
                    })
                    .build(k)
                    .key("chat-ignore-text")
                    .grow(1.0),
            )
            .child(
                Button::new("Ignore")
                    .icon(&icons::EYE_OFF)
                    .disabled(busy)
                    .on_press(|s: &mut Shell| add_ignore(s.stream_mut()))
                    .build(k)
                    .key("chat-ignore-add"),
            ),
    )
}

fn channels_section(s: &State, k: &Kit) -> El {
    let settings = &s.chat.settings;
    let mut column = col()
        .key("chat-monitored")
        .w_full()
        .gap(10.0)
        .child(ui::note(
            k,
            "Add any Twitch channel to read its chat here, as many as you like. Moderation follows your own Twitch role in each channel.",
        ));
    let (count, limit) = match &settings.monitored {
        Some(Ok(monitored)) => (monitored.channels.len(), monitored.limit.get() as usize),
        _ => (0, usize::MAX),
    };
    match &settings.monitored {
        None => column = column.child(ui::caption(k, "Loading added channels…")),
        Some(Err(message)) => {
            column = column.child(ui::error_text(k, "chat-monitored-error", message))
        }
        Some(Ok(monitored)) => {
            column = column.child(ui::caption(
                k,
                match count {
                    0 => "No channels added yet".to_string(),
                    1 => "1 channel added".to_string(),
                    count => format!("{count} channels added"),
                },
            ));
            for channel in &monitored.channels {
                let id = channel.user_id.to_string();
                let login = channel
                    .login
                    .as_ref()
                    .map_or_else(|| channel.name.to_string(), |login| login.to_string());
                column = column.child(ui::item(
                    ui::titled(k, channel.name.to_string(), login.clone()),
                    Button::new("Remove")
                        .icon(&icons::TRASH)
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            remove(s, &id)
                        })
                        .build(k)
                        .key(format!("chat-unmonitor-{login}")),
                ));
            }
        }
    }
    let full = count >= limit;
    column.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                TextInput::new(&settings.login)
                    .placeholder(if full {
                        "Remove a channel to add another"
                    } else {
                        "Twitch username"
                    })
                    .label("Channel to add")
                    .on_edit(|s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut s.chat.settings.login
                    })
                    .on_submit(|s: &mut Shell, _| {
                        let s = s.stream_mut();
                        add(s)
                    })
                    .build(k)
                    .key("chat-monitor-login")
                    .grow(1.0),
            )
            .child(
                Button::new("Add")
                    .icon(&icons::PLUS)
                    .disabled(settings.adding || full)
                    .on_press(|s: &mut Shell| add(s.stream_mut()))
                    .build(k)
                    .key("chat-monitor-add"),
            ),
    )
}

impl Section {
    fn description(self) -> &'static str {
        match self {
            Section::Appearance => {
                "How messages look in the Chat page, the docked chat and the Home panel."
            }
            Section::Highlights => "Tint the messages that matter to you.",
            Section::Ignores => "Hide users or phrases from chat here.",
            Section::Channels => "Read other channels' chat with your own sign-in.",
            Section::Logs => "Chat saved only on this computer, to search later.",
        }
    }

    /// Whether it shows the saved customization.
    fn customizes(self) -> bool {
        matches!(
            self,
            Section::Appearance | Section::Highlights | Section::Ignores
        )
    }
}

/// The settings pane's scroll viewport.
const PANE: &str = "chat-settings-pane";

fn pick(s: &mut State, tx: &mut rune::Tx, section: Section) {
    s.chat.settings.section = section;
    s.chat.settings.search.choosing = false;
    s.chat.settings.logs.choosing_limit = false;
    s.chat.settings.font_picker.close();
    tx.scroll_to_instant(PANE, 0.0, 0.0);
}

/// The sections as a list down the left, for wide panels.
fn nav(s: &State, k: &Kit) -> El {
    Section::ALL.iter().fold(
        col()
            .key("chat-settings-nav")
            .w(172.0)
            .h_full()
            .gap(2.0)
            .px(8.0)
            .py(10.0),
        |list, section| {
            let section = *section;
            list.child(
                SidebarRow::new(section.label())
                    .icon(section.icon())
                    .selected(s.chat.settings.section == section)
                    .on_select(move |s: &mut Shell, tx| {
                        let s = s.stream_mut();
                        pick(s, tx, section)
                    })
                    .build(k)
                    .key(section.key()),
            )
        },
    )
}

/// The sections as chips that wrap, for narrow panels (docked, the Home panel).
fn chips(s: &State, k: &Kit) -> El {
    Section::ALL.iter().fold(
        row()
            .key("chat-settings-nav")
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(4.0)
            .flex_wrap(),
        |list, section| {
            let section = *section;
            let on = s.chat.settings.section == section;
            list.child(
                Button::new(section.label())
                    .icon(section.icon())
                    .variant(if on {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Ghost
                    })
                    .control_size(ControlSize::Small)
                    .on_press_tx(move |s: &mut Shell, tx| {
                        let s = s.stream_mut();
                        pick(s, tx, section)
                    })
                    .build(k)
                    .key(section.key()),
            )
        },
    )
}

fn body(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    match s.chat.settings.section {
        Section::Appearance => appearance_settings::view(s, k, layer),
        Section::Highlights => highlights_section(s, k),
        Section::Ignores => ignores_section(s, k),
        Section::Channels => channels_section(s, k),
        Section::Logs => logs::view(s, k, layer),
    }
}

/// The settings, in place of the messages: the sections beside (or above) the shown one, which scrolls on its own.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.chat.settings;
    let section = settings.section;
    let narrow = settings.open.is_some_and(|view| s.chat.view(view).narrow());
    let top = row()
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Chat settings")
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .grow(1.0),
        )
        .child(
            Button::new("Done")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.settings.open = None
                })
                .build(k)
                .key("chat-settings-close"),
        );
    let mut content = col().w_full().gap(14.0).child(
        col()
            .w_full()
            .gap(2.0)
            .child(
                text(section.label())
                    .key("chat-settings-title")
                    .font(k.ty.body_medium)
                    .color(k.c.text_base),
            )
            .child(ui::note(k, section.description())),
    );
    if let Some(error) = &settings.error {
        content = content.child(ui::error_text(k, "chat-settings-error", error));
    }
    if section.customizes()
        && let Some(Saved::Failed(message)) = &settings.preferences
    {
        content = content.child(
            col()
                .w_full()
                .gap(8.0)
                .child(ui::error_text(
                    k,
                    "chat-preferences-error",
                    &format!("Chat settings could not be read: {message} Chat shows the defaults meanwhile."),
                ))
                .child(
                    Button::new("Try again")
                        .icon(&icons::REFRESH)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut Shell| load_preferences(s.stream_mut()))
                        .build(k)
                        .key("chat-preferences-retry"),
                ),
        );
    }
    let pane = col()
        .key(PANE)
        .grow(1.0)
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .padding(if narrow { 12.0 } else { 16.0 })
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // A readable width on wide panels; narrow ones use all of it.
        .child(content.max_w(760.0).child(body(s, k, layer)));
    let column = col()
        .key("chat-settings")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(top)
        .child(ui::divider(k));
    if narrow {
        column.child(chips(s, k)).child(ui::divider(k)).child(pane)
    } else {
        column.child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(nav(s, k))
                .child(row().w(1.0).h_full().fill(k.c.border_weak))
                .child(pane),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("no call: {other:?}"),
        }
    }

    #[test]
    fn opening_reads_channels_status_and_the_newest_saved_messages_from_this_device() {
        let mut s = State::default();
        s.chat.tools = Some(chat::ChatView::Main);
        toggle(&mut s, chat::ChatView::Main);
        assert!(s.chat.settings.open == Some(chat::ChatView::Main) && s.chat.tools.is_none());
        let paths: Vec<(Method, String)> = s
            .commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => {
                    assert!(call.purpose.local());
                    Some((call.method, call.path.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            paths,
            vec![
                (Method::Get, "/api/chat/monitored".to_string()),
                (Method::Get, "/api/chat/logs/status".to_string()),
                (Method::Get, "/api/chat/logs".to_string()),
                (Method::Get, "/api/chat/preferences".to_string()),
            ]
        );
    }

    #[test]
    fn adds_and_removes_channels_keeping_the_login_when_adding_fails() {
        let mut s = State::default();
        s.chat.settings.login = TextEdit::new(" @SlotNight ");
        add(&mut s);
        let call = last_call(&s);
        assert_eq!(
            (call.method, call.path.as_str(), call.body),
            (
                Method::Post,
                "/api/chat/monitored",
                Some(json!({ "login": "slotnight" }))
            )
        );
        // A second press while it is on its way sends nothing.
        let sent = s.commands.sent.len();
        add(&mut s);
        assert_eq!(s.commands.sent.len(), sent);
        receive(
            &mut s,
            Purpose::Monitor,
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(s.chat.settings.error.is_some());
        assert_eq!(s.chat.settings.login.text, " @SlotNight ");
        add(&mut s);
        let added = json!({ "channels": [{ "userId": "7001", "login": "slotnight", "name": "SlotNight" }], "limit": 500 });
        receive(&mut s, Purpose::Monitor, Ok(added));
        assert!(s.chat.settings.login.text.is_empty());
        assert!(matches!(&s.chat.settings.monitored, Some(Ok(list)) if list.channels.len() == 1));

        s.chat.selected = Some("7001".into());
        remove(&mut s, "7001");
        let call = last_call(&s);
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Delete, "/api/chat/monitored/7001")
        );
        receive(
            &mut s,
            Purpose::Unmonitor("7001".into()),
            Ok(json!({ "channels": [], "limit": 500 })),
        );
        assert_eq!(s.chat.selected, None, "the picker falls back");
    }

    fn saved(s: &mut State, value: Value) {
        receive(s, Purpose::Preferences, Ok(value));
    }

    #[test]
    fn saves_rules_and_display_changes_against_the_read_revision_and_rereads_on_refusal() {
        let mut s = State::default();
        // Nothing is saved before the saved settings are read.
        display(&mut s, |look| look.compact = false);
        assert!(s.commands.sent.is_empty());
        saved(&mut s, json!({ "revision": 3, "preferences": {} }));
        s.chat.settings.rule.text = TextEdit::new(" Max Win ");
        s.chat.settings.rule.whole_word = true;
        s.chat.settings.rule.color = 3;
        add_rule(&mut s);
        let call = last_call(&s);
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Put, "/api/chat/preferences")
        );
        let body = call.body.expect("body");
        assert_eq!(body["expectedRevision"], json!(3));
        let rule = &body["preferences"]["highlights"][0];
        assert_eq!(
            (&rule["matcher"], &rule["color"]),
            (
                &json!({ "kind": "word", "value": "Max Win", "caseSensitive": false }),
                &json!("#9ccfd8")
            )
        );
        assert!(s.chat.settings.rule.text.text.is_empty());
        // One change at a time: a second while the first is on its way sends nothing.
        let sent = s.commands.sent.len();
        s.chat.settings.ignore.text = TextEdit::new("@NightBot");
        add_ignore(&mut s);
        assert_eq!(s.commands.sent.len(), sent);
        receive(
            &mut s,
            Purpose::SavePreferences,
            Ok(json!({ "revision": 4, "preferences": { "highlights": [rule] } })),
        );
        add_ignore(&mut s);
        let body = last_call(&s).body.expect("body");
        assert_eq!(body["expectedRevision"], json!(4));
        assert_eq!(
            body["preferences"]["ignores"][0]["matcher"],
            json!({ "kind": "user", "value": "nightbot" })
        );
        assert_eq!(
            body["preferences"]["highlights"].as_array().map(Vec::len),
            Some(1)
        );
        // Changed on another device: the error shows and the saved settings are read again.
        receive(
            &mut s,
            Purpose::SavePreferences,
            Err(ServiceError::Refused(
                serde_json::from_value(json!({ "code": "chat_conflict", "message": "Chat settings changed in another device." }))
                    .expect("failure"),
            )),
        );
        assert!(s.chat.settings.error.is_some());
        assert_eq!(last_call(&s).path, "/api/chat/preferences");
        assert_eq!(last_call(&s).method, Method::Get);
        // A display change keeps every other saved field.
        saved(
            &mut s,
            json!({ "revision": 5, "preferences": { "appearance": { "clock": "12h" } } }),
        );
        display(&mut s, |look| look.compact = false);
        let body = last_call(&s).body.expect("body");
        assert_eq!(body["preferences"]["appearance"]["clock"], json!("12h"));
        assert_eq!(body["preferences"]["appearance"]["compact"], json!(false));
    }

    mod view {
        use crate::StreamState;
        use crate::app::scenes::SCENES;
        use crate::app::state::{Command, State};
        use crate::app::view::view;
        use crate::service::client::{Method, ServiceError};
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
            // Only what the test presses is recorded, not the scene's own setup.
            state.commands.sent.clear();
            let mut rt = Runtime::new(
                crate::testing::shell(state),
                crate::testing::shelled!(view),
                (1280.0, 2400.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            rt
        }

        fn settle(rt: &mut Runtime<Shell>) {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        }

        fn press(rt: &mut Runtime<Shell>, key: &str) {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        }

        fn calls(rt: &Runtime<Shell>) -> Vec<(Method, String, Option<Value>)> {
            rt.state
                .stream()
                .commands
                .sent
                .iter()
                .filter_map(|command| match command {
                    Command::Call(call) => {
                        Some((call.method, call.path.clone(), call.body.clone()))
                    }
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn the_header_gear_opens_settings_in_place_of_the_messages() {
            let mut rt = scene("chat");
            assert!(rt.find("chat-messages").is_some());
            press(&mut rt, "chat-settings-open");
            assert!(rt.find("chat-settings").is_some());
            assert!(rt.find("chat-messages").is_none());
            assert_eq!(calls(&rt).len(), 3);
            press(&mut rt, "chat-settings-close");
            assert!(rt.find("chat-messages").is_some());
        }

        #[test]
        fn turning_logging_on_and_removing_a_channel_send_their_calls() {
            let mut rt = scene("chat-settings-off");
            press(&mut rt, "chat-logging");
            assert_eq!(
                calls(&rt),
                vec![(
                    Method::Put,
                    "/api/chat/logs/policy".to_string(),
                    Some(json!({
                        "kind": "on", "retentionDays": 7, "limit": "1gb",
                        "channels": { "kind": "all", "except": [] }
                    }))
                )]
            );
            press(&mut rt, "chat-settings-section-channels");
            assert!(rt.find("chat-unmonitor-slotnight").is_none());

            let mut rt = scene("chat-settings");
            press(&mut rt, "chat-settings-section-channels");
            press(&mut rt, "chat-unmonitor-slotnight");
            assert_eq!(
                calls(&rt),
                vec![(Method::Delete, "/api/chat/monitored/7001".to_string(), None)]
            );
        }

        #[test]
        fn deleting_saved_logs_asks_first() {
            let mut rt = scene("chat-settings");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.settings.logs.view = super::LogsView::Settings
            });
            settle(&mut rt);
            press(&mut rt, "chat-log-delete-all");
            assert!(
                calls(&rt).is_empty(),
                "nothing is deleted before confirming"
            );
            press(&mut rt, "chat-log-cancel");
            assert!(rt.find("chat-log-confirm").is_none());
            press(&mut rt, "chat-log-delete-all");
            press(&mut rt, "chat-log-confirm");
            assert_eq!(
                calls(&rt),
                vec![(Method::Delete, "/api/chat/logs".to_string(), None)]
            );
        }

        #[test]
        fn the_saved_page_offers_older_messages() {
            let mut rt = scene("chat-settings");
            assert!(rt.find("chat-log-results").is_some());
            press(&mut rt, "chat-log-older");
            assert_eq!(
                calls(&rt),
                vec![(Method::Get, "/api/chat/logs?before=40".to_string(), None)]
            );
        }

        const FIXTURE: &str = include_str!(
            "../../../../../../crates/stream-contract/tests/fixtures/chat-preferences.json"
        );

        fn fixture() -> Value {
            serde_json::from_str(FIXTURE).expect("chat-preferences fixture")
        }

        /// Chat with its settings open on Appearance and the service's real answer (the contract fixture) read.
        fn appearance_open() -> Runtime<Shell> {
            let mut rt = scene("chat");
            press(&mut rt, "chat-settings-open");
            rt.update(|s, _| {
                let s = s.stream_mut();
                crate::app::pages::chat::receive(
                    s,
                    crate::app::pages::chat::Purpose::Settings(super::Purpose::Preferences),
                    Ok(fixture()),
                )
            });
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            rt.state.stream_mut().commands.sent.clear();
            rt
        }

        fn put_body(rt: &Runtime<Shell>) -> Value {
            let (method, path, body) = calls(rt).pop().expect("a call");
            assert_eq!(
                (method, path.as_str()),
                (Method::Put, "/api/chat/preferences")
            );
            body.expect("body")
        }

        #[test]
        fn the_contract_fixture_loads_every_appearance_control() {
            let rt = appearance_open();
            assert!(
                matches!(
                    rt.state.stream().chat.settings.preferences,
                    Some(super::Saved::Ready(_))
                ),
                "the fixture parses: {:?}",
                rt.state.stream().chat.settings.preferences
            );
            assert!(rt.find("chat-preferences-error").is_none());
            for key in [
                "chat-appearance-preview",
                "chat-font-value-trigger",
                "chat-font-size-up",
                "chat-line-height-up",
                "chat-bold-names",
                "chat-spacing",
                "chat-alternating",
                "chat-separators",
                "chat-timestamps",
                "chat-timestamp-seconds",
                "chat-clock",
                "chat-badges",
                "chat-emote-scale-up",
                "chat-animated-emotes",
                "chat-fade-in",
                "chat-channel-tabs",
                "chat-theme",
                "chat-show-deleted",
            ] {
                assert!(rt.find(key).is_some(), "{key}");
            }
        }

        #[test]
        fn hiding_channel_tabs_leaves_the_channel_dropdown() {
            let mut rt = appearance_open();
            assert!(rt.find("chat-tabs-row").is_some(), "tabs show by default");
            press(&mut rt, "chat-channel-tabs");
            assert_eq!(
                put_body(&rt)["preferences"]["appearance"]["channelTabs"],
                json!(false)
            );
            assert!(rt.find("chat-tabs-row").is_none(), "tabs hidden at once");
            assert!(rt.find("chat-channels").is_some(), "the dropdown stays");
            assert!(
                rt.find("chat-tab-add").is_some(),
                "channels can still be added"
            );
            press(&mut rt, "chat-channels");
            assert!(
                rt.find("chat-channels-search").is_some(),
                "it opens the switcher"
            );
        }

        #[test]
        fn fading_in_new_messages_is_on_by_default_and_turns_off() {
            let mut rt = appearance_open();
            assert!(
                super::appearance(rt.state.stream()).fade_in,
                "on by default"
            );
            press(&mut rt, "chat-fade-in");
            assert_eq!(
                put_body(&rt)["preferences"]["appearance"]["fadeIn"],
                json!(false)
            );
            assert!(!super::appearance(rt.state.stream()).fade_in, "off at once");
        }

        #[test]
        fn a_change_shows_at_once_saves_the_whole_appearance_and_its_revision() {
            let mut rt = appearance_open();
            press(&mut rt, "chat-alternating");
            let body = put_body(&rt);
            assert_eq!(body["expectedRevision"], json!(0));
            let mut expected = fixture()["preferences"]["appearance"].clone();
            expected["alternatingRows"] = json!(true);
            // As the contract writes numbers (1 as 1.0).
            let expected = serde_json::to_value(
                serde_json::from_value::<stream_contract::ChatPreferencesAppearance>(expected)
                    .expect("appearance"),
            )
            .expect("value");
            assert_eq!(body["preferences"]["appearance"], expected);
            // What is sent is what the contract (and so the service) reads back.
            serde_json::from_value::<stream_contract::ChatPreferences>(body["preferences"].clone())
                .expect("the body parses as chat preferences");
            assert!(
                super::appearance(rt.state.stream()).alternating_rows,
                "shown at once"
            );
            // While it saves, nothing else goes.
            press(&mut rt, "chat-font-size-up");
            assert_eq!(calls(&rt).len(), 1);
            let mut saved = fixture();
            saved["revision"] = json!(1);
            saved["preferences"]["appearance"] = expected;
            rt.update(|s, _| {
                let s = s.stream_mut();
                super::receive(s, super::Purpose::SavePreferences, Ok(saved))
            });
            settle(&mut rt);
            press(&mut rt, "chat-font-size-up");
            let body = put_body(&rt);
            assert_eq!(
                (
                    &body["expectedRevision"],
                    &body["preferences"]["appearance"]["fontSize"]
                ),
                (&json!(1), &json!(14))
            );
            assert_eq!(
                rt.elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some("chat-font-size-value"))
                    .and_then(|element| element.text),
                Some("14 pt".to_string())
            );
        }

        #[test]
        fn a_conflict_is_explained_puts_the_saved_settings_back_and_reads_them_again() {
            let mut rt = appearance_open();
            press(&mut rt, "chat-separators");
            assert!(super::appearance(rt.state.stream()).separators);
            rt.update(|s, _| {
                let s = s.stream_mut();
                super::receive(
                    s,
                    super::Purpose::SavePreferences,
                    Err(ServiceError::Refused(
                        serde_json::from_value(json!({
                            "code": "chat_conflict",
                            "message": "Chat settings changed in another device."
                        }))
                        .expect("failure"),
                    )),
                )
            });
            settle(&mut rt);
            assert!(
                !super::appearance(rt.state.stream()).separators,
                "back to what is saved"
            );
            assert!(rt.find("chat-settings-error").is_some());
            assert!(
                rt.state
                    .stream()
                    .chat
                    .settings
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("another device"))
            );
            assert_eq!(
                calls(&rt)
                    .last()
                    .map(|(method, path, _)| (*method, path.clone())),
                Some((Method::Get, "/api/chat/preferences".to_string()))
            );
        }

        #[test]
        fn an_unreadable_answer_is_shown_with_a_retry() {
            let mut rt = scene("chat");
            press(&mut rt, "chat-settings-open");
            rt.update(|s, _| { let s = s.stream_mut();
                super::receive(
                    s,
                    super::Purpose::Preferences,
                    Ok(json!({ "revision": 0, "preferences": { "appearance": { "fontSize": "huge" } } })),
                )
            });
            settle(&mut rt);
            assert!(rt.find("chat-preferences-error").is_some());
            rt.state.stream_mut().commands.sent.clear();
            press(&mut rt, "chat-preferences-retry");
            assert_eq!(
                calls(&rt),
                vec![(Method::Get, "/api/chat/preferences".to_string(), None)]
            );
        }

        #[test]
        fn sections_switch_in_a_list_when_wide_and_in_chips_when_docked() {
            let mut rt = scene("chat-settings");
            for (section, shows) in [
                (
                    "chat-settings-section-appearance",
                    "chat-appearance-settings",
                ),
                (
                    "chat-settings-section-highlights",
                    "chat-highlight-settings",
                ),
                ("chat-settings-section-ignores", "chat-ignore-settings"),
                ("chat-settings-section-channels", "chat-monitored"),
                ("chat-settings-section-logs", "chat-log-search-view"),
            ] {
                press(&mut rt, section);
                assert!(rt.find(shows).is_some(), "{section} shows {shows}");
            }
            let mut rt = scene("chat-settings-docked");
            settle(&mut rt);
            let ([_, _, width, _], _) = rt.presented("chat-settings-nav").expect("chips");
            assert!(width > 200.0, "chips span the docked panel: {width}");
            press(&mut rt, "chat-settings-section-channels");
            assert!(rt.find("chat-monitored").is_some());
        }
    }
}
