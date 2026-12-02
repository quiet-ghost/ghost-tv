//! The chat header: channel tabs (`tabs`) with the quick channel switcher at their end (Ctrl+K), then the shown channel's chat modes as pills (`modes`), its pinned message
//! and, on the owner's own channel, a running poll, prediction or hype train (`banners`); the chatters drawer opens
//! from here (`chatters`). The header measures its width: under `NARROW` the buttons fold into one menu; the tabs
//! always scroll sideways with faded edges.
//!
//! While chat shows, `watch` (a frame hook) keeps three bounded reads going on this device's service: every channel's
//! avatar and live state each minute, the shown channel's public chat modes, and where this person moderates, its
//! moderation snapshot (pin, Shield Mode, permissions). Each stops once chat or the channel is no longer on screen.

use crate::StreamState;
use ghost_kernel::Shell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rune::{El, PointerPress, col, row, text};
use rune_kit::{IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement};
use serde_json::Value;
use stream_contract::{
    OwnerChatChannelStatus, OwnerChatModes, OwnerChatStatus, TwitchChatState,
    TwitchModerationSnapshot,
};

use super::{ChatView, banners, chatters, modes, on_screen, settings, shown, tabs};
use crate::app::pages::moderation;
use crate::app::state::{Call, Command, Connection, Page, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

pub(crate) use tabs::channel_label;

/// Shortcuts chat answers wherever the shell shows: Ctrl+K (⌘K) opens the channel switcher.
pub fn on_key(s: &mut State, event: &rune::KeyEvent) -> bool {
    matches!(s.connection, Some(Connection::Connected { .. }))
        && s.signed_in()
        && !s.settings.open
        && tabs::on_key(s, event)
}

/// Under this width the header's buttons fold into one menu.
pub const NARROW: f32 = 560.0;
/// Under this width tabs other than the shown one show only their avatar.
pub const COMPACT: f32 = 420.0;
/// How often every channel's avatar and live state is read while chat shows.
const STATUS_EVERY: Duration = Duration::from_secs(60);
/// How often the shown channel's public chat modes are read.
const MODES_EVERY: Duration = Duration::from_secs(30);
/// How often the shown channel's moderation snapshot is read where this person moderates.
const MODERATION_EVERY: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Every channel's avatar and live state.
    Status,
    /// A channel's public chat modes.
    Modes(String),
    /// A channel's moderation snapshot, read for the header's pills and pinned message.
    Moderation(String),
    /// Adding a channel from the "+" tab.
    Monitor,
    /// Removing an added channel, by channel ID.
    Unmonitor(String),
    /// A new order of the added channels; `before` is the order to put back if the service refuses it.
    Reorder { before: Vec<String> },
    /// A page of chatters from `cursor` (`None`: the first); `poll` re-reads the first page while the drawer shows.
    Chatters {
        channel: String,
        cursor: Option<String>,
        poll: bool,
    },
}

/// A menu open in the header; one at a time.
#[derive(Clone, Debug, PartialEq)]
pub enum HeaderMenu {
    /// The quick switcher: every channel, searchable.
    Switcher,
    /// The "+" tab's field.
    Add,
    /// The buttons, folded at narrow widths.
    More,
    /// Every chat mode, for a moderator to turn on or off.
    Modes,
    /// One mode's choices, from its pill.
    Pill(modes::Pill),
    /// A tab's context menu.
    Tab { channel: String, at: PointerPress },
}

#[derive(Default)]
pub struct HeaderState {
    /// Unread messages and mentions per channel since it last showed.
    pub unread: HashMap<String, tabs::Unread>,
    pub add: tabs::AddTab,
    pub switcher: tabs::Switcher,
    pub drag: Option<tabs::TabDrag>,
    /// Where each tab was laid out, by channel ID, for drops.
    pub rects: Vec<(String, [f32; 4])>,
    /// Avatar and live state by channel ID.
    pub status: HashMap<String, OwnerChatChannelStatus>,
    pub status_polling: bool,
    /// Public chat modes by channel ID.
    pub modes: HashMap<String, OwnerChatModes>,
    /// Channels whose modes read is scheduled.
    pub modes_polling: HashSet<String>,
    /// Channels whose moderation read is scheduled by the header.
    pub moderation_polling: HashSet<String>,
    pub pinned_collapsed: bool,
    pub chatters: chatters::Drawer,
    /// Turning Shield Mode on in this channel waits for confirmation.
    pub confirm_shield: Option<String>,
    /// A remove or reorder is on its way.
    pub busy: bool,
    pub error: Option<String>,
}

pub(super) fn call(
    s: &mut State,
    purpose: Purpose,
    method: Method,
    path: String,
    body: Option<Value>,
) {
    s.commands
        .send(Command::Call(request(purpose, method, path, body)));
}

pub(super) fn request(purpose: Purpose, method: Method, path: String, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Chat(super::Purpose::Header(purpose)),
        method,
        path,
        body,
    }
}

fn later(s: &mut State, after: Duration, call: Call) {
    s.commands.send(Command::Later { after, call });
}

fn status_call() -> Call {
    request(
        Purpose::Status,
        Method::Get,
        "/api/chat/status".into(),
        None,
    )
}

fn modes_call(channel: &str) -> Call {
    request(
        Purpose::Modes(channel.into()),
        Method::Get,
        format!("/api/chat/modes/{}", ui::encode(channel)),
        None,
    )
}

fn moderation_call(channel: &str) -> Call {
    request(
        Purpose::Moderation(channel.into()),
        Method::Get,
        format!("/api/moderation/{}", ui::encode(channel)),
        None,
    )
}

/// Reads every chat channel's status once (avatars and live dots), unless a read is already running; it keeps
/// polling only while chat shows.
pub fn read_status(s: &mut State) {
    if !s.chat.header.status_polling {
        s.chat.header.status_polling = true;
        s.commands.send(Command::Call(status_call()));
    }
}

/// Whether chat is on screen: as its page, docked beside another, or as a Home panel.
pub fn visible(s: &State) -> bool {
    ChatView::ALL.into_iter().any(|view| view.visible(s))
}

/// Whether a view on screen shows `channel` now.
pub(super) fn showing(s: &State, channel: &str) -> bool {
    on_screen(s)
        .iter()
        .any(|(_, shown)| shown.user_id.as_str() == channel)
}

/// Frame hook (`main.rs`): while chat shows for a connected window, clears the unread count of each channel on screen
/// and starts the reads the header needs that are not running. True when it changed something.
pub fn watch(s: &mut State) -> bool {
    if !matches!(s.connection, Some(Connection::Connected { .. })) || !visible(s) {
        return false;
    }
    let mut channels: Vec<String> = on_screen(s)
        .into_iter()
        .map(|(_, channel)| channel.user_id.to_string())
        .collect();
    channels.dedup();
    if channels.is_empty() {
        return false;
    }
    let mut changed = false;
    if !s.chat.header.status_polling {
        s.chat.header.status_polling = true;
        s.commands.send(Command::Call(status_call()));
        changed = true;
    }
    for channel in channels {
        changed |= s.chat.header.unread.remove(&channel).is_some();
        if s.chat.header.modes_polling.insert(channel.clone()) {
            s.commands.send(Command::Call(modes_call(&channel)));
            changed = true;
        }
        // One read of the moderation snapshot tells whether this person moderates; moderators' snapshots are re-read.
        let known = s.moderation.snapshots.get(&channel);
        let wanted = known.is_none()
            || matches!(known, Some(TwitchModerationSnapshot::Moderator { .. }))
                && !s.moderation.polling.contains(&channel);
        if wanted && s.chat.header.moderation_polling.insert(channel.clone()) {
            s.commands.send(Command::Call(moderation_call(&channel)));
            changed = true;
        }
    }
    changed || chatters::watch(s)
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Status => {
            // A failed read keeps the last avatars and live dots; the next minute reads again.
            if let Ok(status) = parse::<OwnerChatStatus>(result) {
                s.chat.header.status = status
                    .channels
                    .into_iter()
                    .map(|channel| (channel.user_id.to_string(), channel))
                    .collect();
                let urls: Vec<String> = s
                    .chat
                    .header
                    .status
                    .values()
                    .filter_map(|channel| channel.avatar_url.as_ref().map(|url| url.to_string()))
                    .collect();
                for url in urls {
                    crate::app::images::request_kept(s, url);
                }
            }
            if visible(s) {
                later(s, STATUS_EVERY, status_call());
            } else {
                s.chat.header.status_polling = false;
            }
        }
        Purpose::Modes(channel) => {
            if let Ok(modes) = parse::<OwnerChatModes>(result) {
                s.chat.header.modes.insert(channel.clone(), modes);
            }
            if showing(s, &channel) {
                later(s, MODES_EVERY, modes_call(&channel));
            } else {
                s.chat.header.modes_polling.remove(&channel);
            }
        }
        Purpose::Moderation(channel) => {
            if let Ok(snapshot) = parse::<TwitchModerationSnapshot>(result) {
                s.moderation.snapshots.insert(channel.clone(), snapshot);
            }
            let moderator = matches!(
                s.moderation.snapshots.get(&channel),
                Some(TwitchModerationSnapshot::Moderator { .. })
            );
            // The mod tools' own poll takes over while they are open.
            if moderator && showing(s, &channel) && !s.moderation.polling.contains(&channel) {
                later(s, MODERATION_EVERY, moderation_call(&channel));
            } else {
                s.chat.header.moderation_polling.remove(&channel);
            }
        }
        Purpose::Monitor | Purpose::Unmonitor(_) | Purpose::Reorder { .. } => {
            tabs::receive(s, purpose, result)
        }
        Purpose::Chatters {
            channel,
            cursor,
            poll,
        } => chatters::receive(s, &channel, cursor, poll, result),
    }
}

/// Opens `menu` in `view`'s header, or closes it when it is the one open there.
pub(super) fn toggle_menu(s: &mut State, view: ChatView, menu: HeaderMenu) {
    let pane = s.chat.view_mut(view);
    pane.menu = if pane.menu.as_ref() == Some(&menu) {
        None
    } else {
        Some(menu)
    };
}

fn close_menu(s: &mut State, view: ChatView) {
    s.chat.view_mut(view).menu = None;
}

/// Opens or closes the mod tools in `view`, in place of its messages.
fn open_tools(s: &mut State, view: ChatView) {
    close_menu(s, view);
    let open = s.chat.tools != Some(view);
    s.chat.tools = open.then_some(view);
    if s.chat.settings.open == Some(view) {
        s.chat.settings.open = None;
    }
    if let Some(channel) = view.channel(s).map(|channel| channel.user_id.to_string()) {
        moderation::load(s, &channel, open);
    }
}

fn open_settings(s: &mut State, view: ChatView) {
    close_menu(s, view);
    settings::toggle(s, view);
}

fn toggle_dock(s: &mut State) {
    close_menu(s, ChatView::Main);
    s.chat.docked = !s.chat.docked;
}

fn open_page(s: &mut State) {
    close_menu(s, ChatView::Main);
    s.open(Page::Chat);
}

/// From Home: the full Chat page, on the owner's channel Home showed.
fn open_page_on(s: &mut State, channel: &str) {
    close_menu(s, ChatView::Home);
    tabs::select(s, channel);
    s.open(Page::Chat);
}

fn browser_url(login: &str) -> String {
    format!("https://www.twitch.tv/popout/{login}/chat?popout=")
}

/// `view`'s connection state as a dot, with what it means.
fn state_dot(s: &State, k: &Kit, view: ChatView) -> El {
    let r = theme::rose();
    let state = view
        .channel(s)
        .and_then(|channel| s.chat.snapshots.get(channel.user_id.as_str()))
        .map(|snapshot| &snapshot.state);
    let (tone, help) = match (state, &s.chat.interrupted) {
        (_, Some(_)) => (r.gold, "Reconnecting to chat…"),
        (Some(TwitchChatState::Live), None) => (r.foam, "Chat is connected"),
        (Some(TwitchChatState::Gap), None) => (r.gold, "Some messages were missed"),
        (Some(TwitchChatState::Unavailable), None) => (r.love, "Chat is unavailable here"),
        (Some(TwitchChatState::Revoked), None) => (r.love, "Twitch revoked chat access"),
        _ => (k.c.icon_faint, "Connecting to chat…"),
    };
    row()
        .key(view.key("chat-state"))
        .w(14.0)
        .h(28.0)
        .center()
        .help(help)
        .child(row().w(6.0).h(6.0).radius(3.0).fill(tone))
}

fn icon_button(glyph: &'static rune::Icon, help: &str, on: bool) -> IconButton {
    IconButton::new(glyph)
        .variant(if on {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::Ghost
        })
        .label(help)
        .help(help)
}

fn dock_label(s: &State) -> &'static str {
    if s.chat.docked {
        "Unpin chat"
    } else {
        "Pin chat beside every page"
    }
}

/// The buttons every view has, side by side: chatters, mod tools where this person moderates, settings, and the
/// channel's chat in the browser.
fn view_buttons(s: &State, k: &Kit, view: ChatView) -> El {
    let mut bar = row()
        .key(view.key("chat-header-buttons"))
        .gap(2.0)
        .center_y();
    let current = view.channel(s);
    bar = bar.child(
        icon_button(
            &icons::USERS,
            "Chatters",
            s.chat.header.chatters.open == Some(view),
        )
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            chatters::toggle(s, view)
        })
        .build(k)
        .key(view.key("chat-chatters-open")),
    );
    if let Some(channel) = current
        && moderation::moderates(s, channel.user_id.as_str())
    {
        bar = bar.child(
            icon_button(&icons::SHIELD, "Mod tools", s.chat.tools == Some(view))
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    open_tools(s, view)
                })
                .build(k)
                .key(view.key("chat-tools")),
        );
    }
    bar = bar.child(
        icon_button(
            &icons::SETTINGS,
            "Chat settings",
            s.chat.settings.open == Some(view),
        )
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            open_settings(s, view)
        })
        .build(k)
        .key(view.key("chat-settings-open")),
    );
    if let Some(channel) = current {
        let url = browser_url(&channel.login);
        bar = bar.child(
            icon_button(&icons::EXTERNAL, "Open Twitch chat in the browser", false)
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    open_url(s, view, tx, &url)
                })
                .build(k)
                .key(view.key("chat-browser")),
        );
    }
    bar
}

/// The main view's buttons side by side, for wide headers: the shared ones, then pinning and the page.
fn buttons(s: &State, k: &Kit, docked: bool) -> El {
    let mut bar = view_buttons(s, k, ChatView::Main).child(
        icon_button(&icons::PANEL_RIGHT, dock_label(s), s.chat.docked)
            .on_press(|s: &mut Shell| toggle_dock(s.stream_mut()))
            .build(k)
            .key("chat-pin"),
    );
    if docked {
        bar = bar.child(
            icon_button(&icons::EXPAND, "Open chat as a page", false)
                .on_press(|s: &mut Shell| open_page(s.stream_mut()))
                .build(k)
                .key("chat-page"),
        );
    }
    bar
}

fn open_url(s: &mut State, view: ChatView, tx: &mut rune::Tx, url: &str) {
    close_menu(s, view);
    if tx.open_url(url).is_err() {
        s.chat.view_mut(view).error = Some(format!("Could not open the browser. Visit {url}."));
    }
}

/// The same buttons in one menu, for narrow headers.
fn more(s: &State, k: &Kit, layer: &mut Vec<El>, docked: bool) -> El {
    let main = ChatView::Main;
    let open = s.chat.main.menu == Some(HeaderMenu::More);
    let trigger = icon_button(&icons::MORE, "More chat controls", open)
        .expanded(open)
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            toggle_menu(s, main, HeaderMenu::More)
        })
        .build(k)
        .key("chat-more");
    let mut menu = Menu::new("chat-more-menu")
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomEnd)
        .min_width(220.0)
        .on_close(move |s: &mut Shell| {
            let s = s.stream_mut();
            close_menu(s, main)
        })
        .item(
            MenuItem::new("Chatters")
                .icon(&icons::USERS)
                .checked(s.chat.header.chatters.open == Some(main))
                .on_select(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    close_menu(s, main);
                    chatters::toggle(s, main);
                }),
        );
    let current = shown(s);
    if let Some(channel) = current
        && moderation::moderates(s, channel.user_id.as_str())
    {
        menu = menu.item(
            MenuItem::new("Mod tools")
                .icon(&icons::SHIELD)
                .checked(s.chat.tools == Some(main))
                .on_select(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    open_tools(s, main)
                }),
        );
    }
    menu = menu.item(
        MenuItem::new("Chat settings")
            .icon(&icons::SETTINGS)
            .checked(s.chat.settings.open == Some(main))
            .on_select(move |s: &mut Shell| {
                let s = s.stream_mut();
                open_settings(s, main)
            }),
    );
    if let Some(channel) = current {
        let url = browser_url(&channel.login);
        menu = menu.item(
            MenuItem::new("Open in the browser")
                .icon(&icons::EXTERNAL)
                .on_select_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    open_url(s, main, tx, &url)
                }),
        );
    }
    menu = menu.separator().item(
        MenuItem::new(dock_label(s))
            .icon(&icons::PANEL_RIGHT)
            .on_select(|s: &mut Shell| toggle_dock(s.stream_mut())),
    );
    if docked {
        menu = menu.item(
            MenuItem::new("Open chat as a page")
                .icon(&icons::EXPAND)
                .on_select(|s: &mut Shell| open_page(s.stream_mut())),
        );
    }
    menu.build(k, layer)
}

/// Keeps `view`'s measured header width.
fn measured(view: ChatView) -> impl Fn(&mut Shell, [f32; 4]) + 'static {
    move |s: &mut Shell, [_, _, width, _]| {
        let s = s.stream_mut();
        let pane = s.chat.view_mut(view);
        let known = pane.width.unwrap_or(0.0);
        if (known - width).abs() > 1.0 {
            pane.width = Some(width);
        }
    }
}

/// Under the bar: the modes, the pinned message, the stream banner (`stream`) and an error, whichever apply.
fn stack(s: &State, k: &Kit, layer: &mut Vec<El>, view: ChatView, bar: El, stream: bool) -> El {
    let mut column = col().key(view.key("chat-header-stack")).w_full().child(bar);
    if let Some(strip) = modes::strip(s, k, layer, view) {
        column = column.child(strip);
    }
    if let Some(pinned) = banners::pinned(s, k, view) {
        column = column.child(pinned);
    }
    if stream && let Some(stream) = banners::stream(s, k) {
        column = column.child(stream);
    }
    if let Some(error) = &s.chat.header.error {
        column = column.child(
            row()
                .key(view.key("chat-header-error"))
                .w_full()
                .px(12.0)
                .py(4.0)
                .gap(8.0)
                .center_y()
                .child(
                    ui::error_text(k, "chat-header-error-text", error)
                        .key(view.key("chat-header-error-text"))
                        .grow(1.0),
                )
                .child(
                    IconButton::new(&rune_kit::glyphs::CLOSE)
                        .variant(IconButtonVariant::Ghost)
                        .label("Dismiss")
                        .on_press(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.chat.header.error = None
                        })
                        .build(k),
                ),
        );
    }
    column
}

/// The header: the tab row, then whichever of the modes, the pinned message and the stream banner apply.
pub(super) fn header(s: &State, k: &Kit, layer: &mut Vec<El>, docked: bool) -> El {
    let narrow = s.chat.main.narrow();
    let mut bar = row()
        .key("chat-header")
        .w_full()
        .h(44.0)
        .pl(8.0)
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .on_layout(measured(ChatView::Main))
        .child(state_dot(s, k, ChatView::Main));
    if settings::appearance(s).channel_tabs {
        bar = bar.child(tabs::strip(s, k, layer).grow(1.0).shrink().min_w(0.0));
        bar = bar.child(tabs::switcher(s, k, layer, false));
    } else {
        // The clean header: the shown channel as a dropdown, adding a channel beside it.
        bar = bar
            .child(tabs::switcher(s, k, layer, true).shrink().min_w(0.0))
            .child(tabs::add_tab(s, k, layer))
            .child(rune::el().grow(1.0));
    }
    bar = bar.child(if narrow {
        more(s, k, layer, docked)
    } else {
        buttons(s, k, docked)
    });
    stack(s, k, layer, ChatView::Main, bar, true)
}

/// Home's header: the owner's channel (its state, avatar and name, with no tabs or switcher), the shared buttons and
/// one that opens the full Chat page; then the modes and the pinned message. Home shows what runs on the stream
/// itself, so there is no stream banner.
pub(super) fn home(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let view = ChatView::Home;
    let mut bar = row()
        .key(view.key("chat-header"))
        .w_full()
        .h(44.0)
        .pl(8.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .on_layout(measured(view))
        .child(state_dot(s, k, view));
    if let Some(channel) = view.channel(s) {
        bar = bar.child(tabs::avatar(s, k, channel, 20.0)).child(
            text(channel_label(channel))
                .key(view.key("chat-channel-name"))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }
    bar = bar.child(rune::spacer()).child(view_buttons(s, k, view));
    if let Some(id) = view.channel(s).map(|channel| channel.user_id.to_string()) {
        bar = bar.child(
            icon_button(&icons::EXPAND, "Open the Chat page", false)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    open_page_on(s, &id)
                })
                .build(k)
                .key(view.key("chat-page")),
        );
    }
    stack(s, k, layer, view, bar, false)
}
