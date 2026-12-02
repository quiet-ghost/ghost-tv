//! Settings: a modal opened from the sidebar's gear (or Ctrl+P), with four panes in the manner of Hex's settings —
//! Tools, Hosting, Twitch account and About. Tools are this install owner's preference (`/api/host/preferences`):
//! stream tools are always on; the gambling and ledger tools can each be turned off, and are then hidden from the
//! sidebar and cannot be opened. A joined workspace shows the host's tools by their grants, as before.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::tok::TextStyle;
use rune::{El, KeyEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::shell::SidebarRow;
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Spinner, Switch};
use serde_json::json;
use stream_contract::{HostPreferences, HostSignInStatus, HostTunnelState, OptionalTool};

use super::state::{Call, Command, Connection, Page, Pending, Purpose as AppPurpose, State};
use super::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// The optional tools, in the order Settings lists them, with the page each one shows.
pub const TOOLS: [(OptionalTool, Page); 7] = [
    (OptionalTool::Calls, Page::Calls),
    (OptionalTool::Hunts, Page::Hunts),
    (OptionalTool::GamePicker, Page::Picker),
    (OptionalTool::AntePrices, Page::Ante),
    (OptionalTool::Reports, Page::Reports),
    (OptionalTool::Imports, Page::Imports),
    (OptionalTool::Account, Page::Wallet),
];

/// One short line per optional tool, for its row in Settings.
fn detail(tool: OptionalTool) -> &'static str {
    match tool {
        OptionalTool::Calls => "Viewers call slots in chat; spin for the next one.",
        OptionalTool::Hunts => "Collect bonuses and open them on stream.",
        OptionalTool::GamePicker => "Random games from the Rainbet catalogue.",
        OptionalTool::AntePrices => "Ante costs for every indexed slot.",
        OptionalTool::Reports => "Profit and RTP from your imported history.",
        OptionalTool::Imports => "Rainbet bet and wallet CSV exports.",
        OptionalTool::Account => "Deposits, withdrawals and the balance check.",
    }
}

/// What the gambling switch in the first run adds, in one line.
pub const GAMBLING_ADDS: &str = "Adds game calls, bonus hunts, the game picker, ante prices, reports, imports and the account balance check.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Tools,
    Chat,
    Hosting,
    Account,
    About,
}

impl Section {
    const ALL: [Section; 5] = [
        Section::Tools,
        Section::Chat,
        Section::Hosting,
        Section::Account,
        Section::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::Tools => "Tools",
            Section::Chat => "Chat",
            Section::Hosting => "Hosting",
            Section::Account => "Twitch account",
            Section::About => "About",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Section::Tools => {
                "Choose which tools this install shows. Turning one off keeps its data."
            }
            Section::Chat => "How chat looks and what it highlights, hides and saves.",
            Section::Hosting => "Let the crew you invite reach this install.",
            Section::Account => "The Twitch account that owns this install.",
            Section::About => "This app and the service it runs.",
        }
    }

    fn icon(self) -> &'static rune::Icon {
        match self {
            Section::Tools => &icons::GRID,
            Section::Chat => &icons::CHAT,
            Section::Hosting => &icons::RADIO,
            Section::Account => &icons::USER,
            Section::About => &icons::INFO,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Section::Tools => "settings-tools",
            Section::Chat => "settings-chat",
            Section::Hosting => "settings-hosting-section",
            Section::Account => "settings-account",
            Section::About => "settings-about",
        }
    }
}

/// Which answer came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Load,
    Save,
}

/// Signing in again from Settings while the owner stays signed in: its progress is kept here, so the shell stays.
#[derive(Clone, Debug)]
pub enum Renewal {
    Starting,
    Status(HostSignInStatus),
}

#[derive(Default)]
pub struct Settings {
    pub open: bool,
    pub section: Section,
    /// The owner's saved preferences; `None` until read, and every tool shows meanwhile.
    pub preferences: Option<HostPreferences>,
    /// The tools a save asked for, shown at once while the service confirms.
    pub saving: Option<Vec<OptionalTool>>,
    pub error: Option<String>,
    pub renewal: Option<Renewal>,
    /// A save is waiting for the service; the next one waits for its revision.
    pub in_flight: bool,
    /// Changes made while a save was in flight, sent once it answers.
    pub queued: Option<Patch>,
}

/// The parts of the preferences a save changes; `None` keeps the saved value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub tools: Option<Vec<OptionalTool>>,
    /// `homeLayouts`, as `home_layout::Layouts::json` writes it.
    pub layouts: Option<serde_json::Value>,
    /// `quickActions`.
    pub quick_actions: Option<serde_json::Value>,
    /// `recentEmotes`: the chat picker's Recent, newest first.
    pub recent_emotes: Option<Vec<String>>,
}

impl Patch {
    /// This patch with `newer`'s parts over its own.
    fn merge(self, newer: Patch) -> Patch {
        Patch {
            tools: newer.tools.or(self.tools),
            layouts: newer.layouts.or(self.layouts),
            quick_actions: newer.quick_actions.or(self.quick_actions),
            recent_emotes: newer.recent_emotes.or(self.recent_emotes),
        }
    }

    fn body(&self, revision: i64) -> serde_json::Value {
        let mut body = json!({ "expectedRevision": revision });
        if let Some(tools) = &self.tools {
            body["enabledTools"] = json!(tools);
        }
        if let Some(layouts) = &self.layouts {
            body["homeLayouts"] = layouts.clone();
        }
        if let Some(actions) = &self.quick_actions {
            body["quickActions"] = actions.clone();
        }
        if let Some(names) = &self.recent_emotes {
            body["recentEmotes"] = json!(names);
        }
        body
    }
}

/// The enabled optional tools on this install: the save in progress, else the saved ones; `None` while unknown.
fn enabled_tools(s: &State) -> Option<&[OptionalTool]> {
    s.settings.saving.as_deref().or(s
        .settings
        .preferences
        .as_ref()
        .map(|preferences| preferences.enabled_tools.as_slice()))
}

/// Whether this install shows `tool`. Until the preference is read every tool shows, so nobody loses one.
pub fn tool_enabled(s: &State, tool: OptionalTool) -> bool {
    enabled_tools(s).is_none_or(|tools| tools.contains(&tool))
}

/// Whether any gambling and ledger tool is on: the first run's single switch.
pub fn tracks_gambling(s: &State) -> bool {
    TOOLS.iter().any(|(tool, _)| tool_enabled(s, *tool))
}

pub fn load(s: &mut State) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Settings(Purpose::Load),
        method: Method::Get,
        path: "/api/host/preferences".into(),
        body: None,
    }));
}

/// Sends `patch` against the revision last read, or, while another save is in flight, after it answers: two saves
/// at once would refuse each other's revision.
fn send(s: &mut State, patch: Patch) {
    if s.settings.in_flight {
        let queued = s.settings.queued.take().unwrap_or_default();
        s.settings.queued = Some(queued.merge(patch));
        return;
    }
    let Some(preferences) = &s.settings.preferences else {
        return;
    };
    let body = patch.body(preferences.revision);
    s.settings.in_flight = true;
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Settings(Purpose::Save),
        method: Method::Put,
        path: "/api/host/preferences".into(),
        body: Some(body),
    }));
}

/// Saves `tools` as the enabled set, conditional on the revision last read.
pub fn save(s: &mut State, tools: Vec<OptionalTool>) {
    if s.settings.preferences.is_none() {
        s.settings.error =
            Some("Tool preferences are still loading. Try again in a moment.".into());
        load(s);
        return;
    }
    let tools: Vec<OptionalTool> = TOOLS
        .iter()
        .map(|(tool, _)| *tool)
        .filter(|tool| tools.contains(tool))
        .collect();
    s.settings.error = None;
    s.settings.saving = Some(tools.clone());
    send(
        s,
        Patch {
            tools: Some(tools),
            ..Patch::default()
        },
    );
}

/// Saves the desktop Home's layouts or quick actions, conditional on the revision last read.
pub fn save_home(s: &mut State, patch: Patch) {
    if s.settings.preferences.is_none() {
        s.home.error = Some(
            "Your Home layout could not be saved yet: preferences are still loading. Try again in a moment; it shows as arranged until then."
                .into(),
        );
        load(s);
        return;
    }
    send(s, patch);
}

/// Remembers the chat picker's recent emotes with the install's preferences. Before they are read the names stay in
/// this session only: they are not worth an error.
pub fn save_recent_emotes(s: &mut State, names: Vec<String>) {
    if s.settings.preferences.is_none() {
        return;
    }
    send(
        s,
        Patch {
            recent_emotes: Some(names),
            ..Patch::default()
        },
    );
}

/// A save is in flight or waiting: what Home shows is newer than the saved preferences.
pub fn saving_home(s: &State) -> bool {
    s.settings.in_flight || s.settings.queued.is_some()
}

/// Turns one tool on or off.
pub fn toggle(s: &mut State, tool: OptionalTool) {
    let mut tools: Vec<OptionalTool> = TOOLS
        .iter()
        .map(|(tool, _)| *tool)
        .filter(|held| tool_enabled(s, *held))
        .collect();
    match tools.iter().position(|held| *held == tool) {
        Some(index) => {
            tools.remove(index);
        }
        None => tools.push(tool),
    }
    save(s, tools);
}

/// The first run's choice: every gambling and ledger tool, or none.
pub fn set_gambling(s: &mut State, on: bool) {
    let tools = if on {
        TOOLS.iter().map(|(tool, _)| *tool).collect()
    } else {
        Vec::new()
    };
    save(s, tools);
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<serde_json::Value, ServiceError>) {
    let result = parse::<HostPreferences>(result);
    match (purpose, result) {
        (Purpose::Load, Ok(preferences)) => {
            s.settings.preferences = Some(preferences);
            s.settings.error = None;
            crate::app::pages::home_dashboard::adopt(s);
        }
        // An older service without preferences: every tool keeps showing.
        (Purpose::Load, Err(error)) => s.settings.error = Some(error.message()),
        (Purpose::Save, Ok(preferences)) => {
            s.settings.in_flight = false;
            s.settings.preferences = Some(preferences);
            match s.settings.queued.take() {
                // What is on screen is newer still: it is saved next, against this revision.
                Some(queued) => {
                    s.settings.saving = queued.tools.clone();
                    send(s, queued);
                }
                None => {
                    s.settings.saving = None;
                    crate::app::pages::home_dashboard::adopt(s);
                }
            }
        }
        (Purpose::Save, Err(error)) => {
            s.settings.in_flight = false;
            s.settings.queued = None;
            s.settings.saving = None;
            s.settings.error = Some(error.message());
            // A conflict means another window changed them: show what is saved now.
            load(s);
        }
    }
    // The page on screen may just have been turned off.
    if !s.enabled(s.page) {
        s.open(Page::Home);
    }
}

pub fn open(s: &mut State) {
    s.settings.open = true;
    s.settings.error = None;
    if s.settings.preferences.is_none() {
        load(s);
    }
}

pub fn close(s: &mut State) {
    s.settings.open = false;
}

/// The shell's shortcuts: Ctrl+P (⌘P) for Settings, then chat's (Ctrl+K opens the channel switcher).
pub fn shortcuts(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    on_key(s, event, tx) || crate::app::pages::chat::header::on_key(s, event)
}

/// Ctrl+P (⌘P on macOS) opens or closes Settings wherever the shell shows.
pub fn on_key(s: &mut State, event: &KeyEvent, _: &mut Tx) -> bool {
    let shell = matches!(s.connection, Some(Connection::Connected { .. }))
        && s.onboarding.is_none()
        && s.signed_in();
    if !shell || !event.is_command('p') || event.mods.shift || event.mods.alt {
        return false;
    }
    if s.settings.open {
        close(s);
    } else {
        open(s);
    }
    true
}

/// Starts the owner's Device Code sign-in again, which also asks Twitch for any permissions added since.
pub fn renew(s: &mut State) {
    s.settings.renewal = Some(Renewal::Starting);
    s.send(Command::StartSignIn, Some(Pending::SignIn));
}

/// Takes a sign-in status that belongs to a renewal started here; true when it did. The owner stays signed in
/// while a renewal waits or fails; a completed one replaces the signed-in owner.
pub fn take_sign_in(s: &mut State, status: &HostSignInStatus) -> bool {
    if s.settings.renewal.is_none() {
        return false;
    }
    match status {
        HostSignInStatus::Waiting { .. } | HostSignInStatus::Failed { .. } => {
            s.settings.renewal = Some(Renewal::Status(status.clone()));
            true
        }
        HostSignInStatus::SignedIn { .. } => {
            s.settings.renewal = Some(Renewal::Status(status.clone()));
            s.sign_in = Some(status.clone());
            true
        }
        // Anything else is the service's own news (it restarted, or its tokens stopped opening).
        _ => {
            s.settings.renewal = None;
            false
        }
    }
}

/// The hosting switch with its status and notice: in Settings and the first run alike.
pub fn hosting(s: &State, k: &Kit, key: &'static str) -> El {
    let Some(remote) = &s.remote else {
        return ui::paragraph(
            k,
            "Hosting is not available on this install: it needs Twitch sign-in configured.",
        );
    };
    let on = !matches!(remote.state, HostTunnelState::Off);
    let status = match &remote.state {
        HostTunnelState::Off => "Off: crew cannot reach this install.".to_string(),
        HostTunnelState::Connecting => "Connecting…".to_string(),
        HostTunnelState::Online { url } => format!("Online at {url}"),
        HostTunnelState::Reconnecting { url } => format!("Reconnecting to {url}…"),
        HostTunnelState::Failed { message, .. } => message.clone(),
    };
    col()
        .w_full()
        .gap(10.0)
        .child(ui::item(
            ui::titled(k, "Host for crew", status),
            Switch::new(on)
                .label("Host for crew")
                .hide_label()
                .disabled(s.pending == Some(Pending::Hosting))
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    let command = if on {
                        Command::StopHosting
                    } else {
                        Command::StartHosting
                    };
                    s.send(command, Some(Pending::Hosting));
                })
                .build(k)
                .key(key),
        ))
        .child(ui::caption(k, remote.notice.clone()).wrap().w_full())
}

/// A grouped block of rows, as Hex's settings group them.
fn group(k: &Kit, rows: Vec<El>) -> El {
    let mut block = col()
        .w_full()
        .radius(k.radius.lg)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak);
    let count = rows.len();
    for (index, item) in rows.into_iter().enumerate() {
        block = block.child(item);
        if index + 1 < count {
            block = block.child(ui::divider(k));
        }
    }
    block
}

/// One 48 point row: an icon, a title with one line under it, and the control on the right.
fn setting(k: &Kit, glyph: &'static rune::Icon, title: &str, detail: &str, control: El) -> El {
    row()
        .w_full()
        .min_h(48.0)
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(icon(glyph, 16.0).color(k.c.icon_muted))
        .child(ui::titled(k, title, detail).grow(1.0))
        .child(control)
}

fn group_title(k: &Kit, title: &str) -> El {
    text(title).font(k.ty.small_medium).color(k.c.text_muted)
}

fn tools(s: &State, k: &Kit) -> El {
    let saving = s.settings.saving.is_some();
    let rows = TOOLS
        .iter()
        .map(|(tool, page)| {
            let tool = *tool;
            setting(
                k,
                page.icon(),
                page.label(),
                detail(tool),
                Switch::new(tool_enabled(s, tool))
                    .label(page.label())
                    .hide_label()
                    .disabled(saving || s.settings.preferences.is_none())
                    .on_toggle(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        toggle(s, tool)
                    })
                    .build(k)
                    .key(format!("settings-tool-{tool}")),
            )
        })
        .collect();
    let mut pane = col()
        .w_full()
        .gap(10.0)
        .child(group_title(k, "Always on"))
        .child(ui::caption(
            k,
            "Home, Chat, Giveaways, Widgets and Members.",
        ))
        .child(group_title(k, "Gambling & ledger").mt(8.0))
        .child(group(k, rows));
    if matches!(s.target, super::state::Target::Remote(_)) {
        pane = pane.child(ui::caption(
            k,
            "These apply to this device's own workspace; a joined workspace shows the tools its host granted.",
        ));
    }
    pane
}

fn account(s: &State, k: &Kit) -> El {
    let login = match &s.sign_in {
        Some(HostSignInStatus::SignedIn { owner }) => owner.login.clone(),
        _ => String::new(),
    };
    let busy = s.pending == Some(Pending::SignIn);
    let renew_button = |label: &str| {
        Button::new(label)
            .variant(ButtonVariant::Neutral)
            .disabled(busy)
            .on_press(|s: &mut Shell| renew(s.stream_mut()))
            .build(k)
            .key("settings-renew")
    };
    let owner = setting(
        k,
        &icons::USER,
        &format!("@{login}"),
        "Owns this install: its channel, history and crew.",
        renew_button("Sign in again"),
    );
    let mut pane = col().w_full().gap(10.0).child(group(k, vec![owner])).child(
        ui::caption(
            k,
            "Signing in again also asks Twitch for permissions added since. History, crew and settings stay.",
        )
        .wrap()
        .w_full(),
    );
    let progress = |copy: &str| {
        row()
            .gap(8.0)
            .center_y()
            .child(Spinner::new().build(k))
            .child(ui::caption(k, copy.to_string()))
    };
    pane = match &s.settings.renewal {
        None => pane,
        Some(Renewal::Starting) => pane.child(progress("Asking Twitch for a code…")),
        Some(Renewal::Status(HostSignInStatus::Waiting {
            user_code,
            verification_uri,
            ..
        })) => {
            let (code, uri) = (user_code.clone(), verification_uri.clone());
            pane.child(
                group(
                    k,
                    vec![
                        col()
                            .w_full()
                            .padding(14.0)
                            .gap(10.0)
                            .child(ui::caption(k, "Enter this code on Twitch"))
                            .child(
                                text(user_code.clone())
                                    .key("settings-user-code")
                                    .selectable(true)
                                    .font(TextStyle {
                                        size: 22.0,
                                        ..k.ty.mono
                                    })
                                    .color(k.c.text_base),
                            )
                            .child(
                                row()
                                    .gap(8.0)
                                    .center_y()
                                    .child(
                                        Button::new("Open Twitch")
                                            .variant(ButtonVariant::Neutral)
                                            .on_press_tx(move |s: &mut Shell, tx| { let s = s.stream_mut();
                                                if tx.open_url(&uri).is_err() {
                                                    s.settings.error = Some(format!(
                                                        "Could not open the browser. Visit {uri} and enter the code."
                                                    ));
                                                }
                                            })
                                            .build(k)
                                            .key("settings-open-twitch"),
                                    )
                                    .child(
                                        Button::new("Copy code")
                                            .variant(ButtonVariant::Ghost)
                                            .on_press_tx(move |_: &mut Shell, tx| {
                                                tx.copy(code.clone())
                                            })
                                            .build(k),
                                    )
                                    .child(rune::spacer())
                                    .child(progress("Waiting for Twitch…")),
                            ),
                    ],
                ),
            )
        }
        Some(Renewal::Status(HostSignInStatus::Failed { message, .. })) => {
            pane.child(ui::error_text(k, "settings-renew-failed", message))
        }
        Some(Renewal::Status(HostSignInStatus::SignedIn { owner })) => pane.child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&rune_kit::glyphs::CHECK, 16.0).color(theme::rose().foam))
                .child(ui::line(
                    k,
                    "settings-renewed",
                    format!("Signed in again as @{}.", owner.login),
                )),
        ),
        Some(Renewal::Status(_)) => pane,
    };
    pane
}

/// Chat's settings live with chat (one place, saved with the owner's chat settings); this opens them there.
fn chat_settings(k: &Kit) -> El {
    use super::pages::chat::settings::{self as chat, Section as ChatSection};
    let open = |section: ChatSection| {
        move |s: &mut Shell| {
            let s = s.stream_mut();
            use super::pages::chat::ChatView;
            close(s);
            // Where chat shows: the Chat page or docked chat first, else Home's panel, else the Chat page opens.
            let view = if !ChatView::Main.visible(s) && ChatView::Home.visible(s) {
                ChatView::Home
            } else {
                ChatView::Main
            };
            if !view.visible(s) {
                s.open(Page::Chat);
            }
            chat::open_on(s, view, section);
        }
    };
    let button = |label: &str, key: &'static str, section: ChatSection| {
        Button::new(label)
            .variant(ButtonVariant::Neutral)
            .on_press(open(section))
            .build(k)
            .key(key)
    };
    group(
        k,
        vec![
            setting(
                k,
                &icons::TYPE,
                "Appearance",
                "Font, text size, spacing, timestamps and colours.",
                button("Open", "settings-chat-appearance", ChatSection::Appearance),
            ),
            setting(
                k,
                &icons::SPARKLES,
                "Highlights and ignores",
                "Tint or hide messages by word or user.",
                button("Open", "settings-chat-highlights", ChatSection::Highlights),
            ),
            setting(
                k,
                &icons::ARCHIVE,
                "Saved logs",
                "Chat kept on this computer, and its search.",
                button("Open", "settings-chat-logs", ChatSection::Logs),
            ),
        ],
    )
}

fn about(s: &State, k: &Kit) -> El {
    let service = match &s.connection {
        Some(Connection::Connected { origin }) => origin.clone(),
        _ => "Not connected".into(),
    };
    let build = if super::build::development() {
        "Development build"
    } else {
        "Release build"
    };
    let value = |copy: String| {
        text(copy)
            .selectable(true)
            .font(k.ty.ui)
            .color(k.c.text_muted)
    };
    group(
        k,
        vec![
            setting(
                k,
                &icons::INFO,
                "ghost-stream",
                build,
                value(super::build::VERSION.into()).key("settings-version"),
            ),
            setting(
                k,
                &icons::LAPTOP,
                "Service",
                "Runs on this computer; the app starts it.",
                value(service),
            ),
            setting(
                k,
                &icons::SETTINGS,
                "Open Settings",
                "From anywhere in the app.",
                value(
                    if cfg!(target_os = "macos") {
                        "⌘P"
                    } else {
                        "Ctrl+P"
                    }
                    .into(),
                ),
            ),
        ],
    )
}

fn pane(s: &State, k: &Kit) -> El {
    let section = s.settings.section;
    let body = match section {
        Section::Tools => tools(s, k),
        Section::Chat => chat_settings(k),
        Section::Hosting => group(
            k,
            vec![
                col()
                    .w_full()
                    .padding(14.0)
                    .child(hosting(s, k, "settings-hosting")),
            ],
        ),
        Section::Account => account(s, k),
        Section::About => about(s, k),
    };
    let mut content = col()
        .w_full()
        .gap(14.0)
        .child(
            col()
                .gap(2.0)
                .child(
                    text(section.label())
                        .key("settings-pane-title")
                        .font(k.ty.body_medium)
                        .color(k.c.text_base),
                )
                .child(ui::caption(k, section.description())),
        )
        .child(body);
    let notice = s.settings.error.as_deref().or(s.notice.as_deref());
    if let Some(notice) = notice {
        content = content.child(ui::error_text(k, "settings-error", notice));
    }
    col()
        .key("settings-pane")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .px(24.0)
        .pt(4.0)
        .pb(20.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
}

fn nav(s: &State, k: &Kit) -> El {
    Section::ALL.iter().fold(
        col().w(176.0).h_full().gap(2.0).px(10.0).pb(16.0),
        |list, section| {
            let section = *section;
            list.child(
                SidebarRow::new(section.label())
                    .icon(section.icon())
                    .selected(s.settings.section == section)
                    .on_select(move |s: &mut Shell, tx| {
                        let s = s.stream_mut();
                        tx.settle();
                        s.settings.section = section;
                    })
                    .build(k)
                    .key(section.key()),
            )
        },
    )
}

/// The modal itself, drawn into the window's overlay layer while open.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    Dialog::new("settings", "Settings")
        .open(s.settings.open)
        .width(680.0)
        .fit()
        .on_close(|s: &mut Shell| close(s.stream_mut()))
        .child(
            row()
                .w_full()
                .h(480.0)
                .child(nav(s, k))
                .child(row().w(1.0).h_full().fill(k.c.border_weak))
                .child(pane(s, k)),
        )
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preferences(revision: i64, tools: &[OptionalTool]) -> serde_json::Value {
        json!({
            "revision": revision, "enabledTools": tools,
            "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] },
            "quickActions": [],
        })
    }

    #[test]
    fn every_tool_shows_until_the_preference_is_read() {
        let s = State::default();
        assert!(TOOLS.iter().all(|(tool, _)| tool_enabled(&s, *tool)));
        assert!(tracks_gambling(&s));
    }

    #[test]
    fn toggling_saves_against_the_revision_read_and_shows_at_once() {
        let mut s = State::default();
        receive(
            &mut s,
            Purpose::Load,
            Ok(preferences(
                2,
                &[OptionalTool::Hunts, OptionalTool::Reports],
            )),
        );
        toggle(&mut s, OptionalTool::Hunts);
        assert!(!tool_enabled(&s, OptionalTool::Hunts), "shown off at once");
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no save")
        };
        assert_eq!(call.method, Method::Put);
        assert_eq!(
            call.body,
            Some(json!({ "expectedRevision": 2, "enabledTools": ["reports"] }))
        );
        receive(
            &mut s,
            Purpose::Save,
            Ok(preferences(3, &[OptionalTool::Reports])),
        );
        assert!(s.settings.saving.is_none());
        assert!(!tool_enabled(&s, OptionalTool::Hunts));
        assert!(tool_enabled(&s, OptionalTool::Reports));
    }

    #[test]
    fn a_refused_save_shows_why_and_reads_the_saved_preference_again() {
        let mut s = State::default();
        receive(&mut s, Purpose::Load, Ok(preferences(1, &[])));
        set_gambling(&mut s, true);
        assert!(tool_enabled(&s, OptionalTool::Imports));
        let refused: serde_json::Value = json!({
            "code": "owner_conflict", "message": "This install's preferences changed meanwhile."
        });
        let failure = serde_json::from_value(refused).map(ServiceError::Refused);
        let Ok(failure) = failure else {
            panic!("failure parses")
        };
        receive(&mut s, Purpose::Save, Err(failure));
        assert!(!tool_enabled(&s, OptionalTool::Imports), "back to saved");
        assert!(s.settings.error.is_some());
        assert!(matches!(
            s.commands.sent.last(),
            Some(Command::Call(call)) if call.method == Method::Get
        ));
    }

    #[test]
    fn saves_made_while_one_is_in_flight_wait_and_go_out_together_on_the_new_revision() {
        let mut s = State::default();
        receive(&mut s, Purpose::Load, Ok(preferences(2, &[])));
        let layouts = |name: &str| json!({ "active": 0, "layouts": [{ "name": name, "split": 0.6, "panels": [] }] });
        save_home(
            &mut s,
            Patch {
                layouts: Some(layouts("First")),
                ..Patch::default()
            },
        );
        save_home(
            &mut s,
            Patch {
                quick_actions: Some(json!(["clip"])),
                ..Patch::default()
            },
        );
        save_home(
            &mut s,
            Patch {
                layouts: Some(layouts("Second")),
                ..Patch::default()
            },
        );
        let puts = |s: &State| {
            s.commands
                .sent
                .iter()
                .filter(
                    |command| matches!(command, Command::Call(call) if call.method == Method::Put),
                )
                .count()
        };
        assert_eq!(puts(&s), 1, "one save at a time");
        assert!(saving_home(&s));
        receive(&mut s, Purpose::Save, Ok(preferences(3, &[])));
        assert_eq!(puts(&s), 2);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("the waiting changes were sent")
        };
        assert_eq!(
            call.body,
            Some(
                json!({ "expectedRevision": 3, "homeLayouts": layouts("Second"), "quickActions": ["clip"] })
            )
        );
        receive(&mut s, Purpose::Save, Ok(preferences(4, &[])));
        assert!(!saving_home(&s));
        assert_eq!(puts(&s), 2);
    }

    #[test]
    fn turning_off_the_page_on_screen_goes_home() {
        let mut s = State {
            page: Page::Reports,
            ..State::default()
        };
        receive(&mut s, Purpose::Load, Ok(preferences(1, &[])));
        assert_eq!(s.page, Page::Home);
    }

    #[test]
    fn a_renewal_keeps_the_owner_signed_in_until_it_completes() {
        let mut s = State::default();
        let signed_in = |login: &str| {
            serde_json::from_value::<HostSignInStatus>(json!({
                "kind": "signed-in", "owner": { "userId": "1001", "login": login }
            }))
        };
        let Ok(owner) = signed_in("sampleviewer") else {
            panic!("status parses")
        };
        s.set_sign_in(owner);
        renew(&mut s);
        assert_eq!(s.commands.sent.last(), Some(&Command::StartSignIn));
        let waiting = serde_json::from_value::<HostSignInStatus>(json!({
            "kind": "waiting", "userCode": "ABCDEFGH",
            "verificationUri": "https://www.twitch.tv/activate", "expiresAt": "2026-11-10T12:30:00.000Z"
        }));
        let Ok(waiting) = waiting else {
            panic!("status parses")
        };
        s.set_sign_in(waiting);
        assert!(s.signed_in(), "the shell stays while Twitch waits");
        assert!(s.onboarding.is_none());
        assert!(matches!(
            s.settings.renewal,
            Some(Renewal::Status(HostSignInStatus::Waiting { .. }))
        ));
        let Ok(renewed) = signed_in("sampleviewer") else {
            panic!("status parses")
        };
        s.set_sign_in(renewed);
        assert!(matches!(
            s.settings.renewal,
            Some(Renewal::Status(HostSignInStatus::SignedIn { .. }))
        ));
    }
}
