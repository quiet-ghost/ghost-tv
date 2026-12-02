//! Native chat, read and sent with this person's own Twitch sign-in on their own service (`/api/chat`): their channel,
//! the channel of every workspace they joined, and channels they added in the chat settings. Frames from the stream keep a bounded copy per channel; sends are
//! never retried automatically, because Twitch may have delivered a message whose answer was lost. A line starting with
//! `/` is a Twitch-style command (`commands`): typing `/` lists them, and a command that names a user resolves its
//! login before acting through the moderation routes.

mod banners;
mod chatters;
mod composer;
pub mod divider;
mod feed;
pub mod history;
mod messages;
mod modes;
mod tabs;

pub mod header;
pub(crate) mod header_scenes;
mod rules;

pub mod appearance;
mod appearance_settings;
pub mod commands;
pub mod emote_scenes;
pub mod emotes;
mod logs;
pub mod settings;
pub mod user_card;

use crate::StreamState;
use ghost_kernel::Shell;
use std::collections::HashMap;

use rune::{El, ScrollSpec, TextEdit, col, row};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use serde_json::{Value, json};
use stream_contract::{
    ChatChannel, OwnerChatChannel, OwnerChatChannelKind, TwitchBadgeCatalogue, TwitchChatFrame,
    TwitchChatMessage, TwitchChatSnapshot, TwitchModerationSnapshotModeratorActionsItem as Action,
    TwitchSendResult,
};

use crate::app::pages::home_dashboard::{self, PanelId};
use crate::app::pages::{moderation, workspaces};
use crate::app::state::{Call, Command, Page, Purpose as AppPurpose, State};
use crate::app::{theme, ui};
use crate::service::chat::ChatEvent;
use crate::service::client::{Method, ServiceError, parse};

use commands::{ChatCommand, UserAction};
use composer::{composer, set_composer};
use header::header;
use messages::{badge_key, load_badges, message_list};

pub use messages::Follow;
use settings::ChatSettings;

pub(crate) use header::channel_label;
pub use messages::{Badge, BadgeArt, fallback_color, message_badges, name_color};
pub(crate) use messages::{message_line, request_images};

/// Messages a channel keeps (`TwitchChat.maxMessages` on the service).
const KEPT: usize = 1000;
/// Messages drawn at once; older ones stay kept but off screen.
const SHOWN: usize = 250;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A message sent from a view's composer.
    Send(ChatView),
    /// A channel's badge art, by channel ID.
    Badges(String),
    /// A channel's emotes, by channel ID.
    Emotes(String),
    /// Added channels and saved logs.
    Settings(settings::Purpose),
    /// A login named by a command, looked up before acting.
    Resolve(Resolve),
    /// The header's tabs, modes and chatters.
    Header(header::Purpose),
    /// The user card's facts and saved logs.
    Card(user_card::Purpose),
    /// A page of a channel's earlier messages, by channel ID.
    History(String),
}

/// A login a command named in `channel` (typed in `view`), and what happens once Twitch says who it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolve {
    pub view: ChatView,
    pub channel: String,
    pub login: String,
    pub then: Then,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    Act(UserAction),
    /// Opens the user's card.
    Card,
}

/// The `/` command list under the composer: which row is highlighted, and whether Escape closed it for this text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Suggest {
    pub active: usize,
    pub dismissed: bool,
}

/// The docked chat's width in points, kept for the session and held to a readable range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockWidth(f32);

impl DockWidth {
    pub const MIN: f32 = 300.0;
    pub const MAX: f32 = 560.0;

    pub fn new(points: f32) -> Self {
        if points.is_finite() {
            Self(points.round().clamp(Self::MIN, Self::MAX))
        } else {
            Self::default()
        }
    }

    pub fn points(self) -> f32 {
        self.0
    }
}

impl Default for DockWidth {
    fn default() -> Self {
        Self(360.0)
    }
}

/// Which chat is drawn: the Chat page or the docked chat (`Main`, showing the selected channel), or Home's Chat panel
/// (`Home`, always the owner's own channel). Both can be on screen at once, so each keeps its own composer, list
/// position and message actions, and keys its elements apart (`key`). The mod tools, the settings, the chatters
/// drawer and the emote picker show in one view at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatView {
    #[default]
    Main,
    Home,
}

impl ChatView {
    pub const ALL: [ChatView; 2] = [ChatView::Main, ChatView::Home];

    /// The channel this view shows.
    pub fn channel(self, s: &State) -> Option<&OwnerChatChannel> {
        match self {
            ChatView::Main => shown(s),
            ChatView::Home => own(s),
        }
    }

    /// Whether this view is on screen: the Chat page or the docked chat, or Home's Chat panel.
    pub fn visible(self, s: &State) -> bool {
        match self {
            ChatView::Main => s.page == Page::Chat || s.chat.docked,
            ChatView::Home => home_dashboard::shows(s, PanelId::Chat),
        }
    }

    /// An element key inside this view: the main view's as named, Home's prefixed so both can be drawn together.
    pub fn key(self, name: &str) -> String {
        match self {
            ChatView::Main => name.to_string(),
            ChatView::Home => format!("home-{name}"),
        }
    }
}

/// What one chat view keeps of its own: the composer and what it is doing, the list's position and the message whose
/// actions show.
#[derive(Default)]
pub struct ViewState {
    pub composer: TextEdit,
    /// Replying to this message: (id, name).
    pub reply: Option<(String, String)>,
    pub sending: bool,
    pub error: Option<String>,
    pub suggest: Suggest,
    /// The `:` and `@` lists and Tab completion.
    pub complete: emotes::Complete,
    /// The message whose actions are showing.
    pub picked: Option<String>,
    /// The message under the pointer, whose actions float beside it.
    pub hover: Option<String>,
    /// A ban from a message's actions, waiting for confirmation: the message ID.
    pub confirm_ban: Option<String>,
    /// Following the newest message, or paused by scrolling up.
    pub follow: Follow,
    /// A menu open in this view's header.
    pub menu: Option<header::HeaderMenu>,
    /// The header's laid-out width; `None` until measured, read as wide.
    pub width: Option<f32>,
}

impl ViewState {
    /// Under `header::NARROW` the header's buttons fold into one menu.
    pub fn narrow(&self) -> bool {
        self.width.is_some_and(|width| width < header::NARROW)
    }

    /// Under `header::COMPACT` tabs other than the shown one show only their avatar.
    pub fn compact(&self) -> bool {
        self.width.is_some_and(|width| width < header::COMPACT)
    }
}

#[derive(Default)]
pub struct ChatPage {
    pub channels: Vec<OwnerChatChannel>,
    /// The channel picked in the tabs; otherwise the shown workspace's channel.
    pub selected: Option<String>,
    pub snapshots: HashMap<String, TwitchChatSnapshot>,
    /// The Chat page and docked chat.
    pub main: ViewState,
    /// Home's Chat panel.
    pub home: ViewState,
    /// Why the stream is down, while it reconnects.
    pub interrupted: Option<String>,
    /// The view whose messages the moderation tools replace.
    pub tools: Option<ChatView>,
    /// Chat stays beside every page.
    pub docked: bool,
    pub dock_width: DockWidth,
    /// Badge art by channel ID.
    pub badges: HashMap<String, BadgeArt>,
    /// Added channels and saved logs; replaces a view's messages while open.
    pub settings: ChatSettings,
    /// Tabs, unread counts, chat modes and the chatters drawer.
    pub header: header::HeaderState,
    /// Each channel's emotes, the picker.
    pub emotes: emotes::Emotes,
    /// Where each channel's "New messages" line goes after time away.
    pub new_line: divider::NewLine,
    /// Each channel's earlier messages above the kept ones, by channel ID.
    pub history: HashMap<String, history::History>,
}

impl ChatPage {
    pub fn view(&self, view: ChatView) -> &ViewState {
        match view {
            ChatView::Main => &self.main,
            ChatView::Home => &self.home,
        }
    }

    pub fn view_mut(&mut self, view: ChatView) -> &mut ViewState {
        match view {
            ChatView::Main => &mut self.main,
            ChatView::Home => &mut self.home,
        }
    }
}

/// The views on screen now, with the channel each shows.
pub fn on_screen(s: &State) -> Vec<(ChatView, &OwnerChatChannel)> {
    ChatView::ALL
        .into_iter()
        .filter(|view| view.visible(s))
        .filter_map(|view| view.channel(s).map(|channel| (view, channel)))
        .collect()
}

/// The channel listed as the owner's own.
pub fn own(s: &State) -> Option<&OwnerChatChannel> {
    s.chat
        .channels
        .iter()
        .find(|channel| channel.kind == OwnerChatChannelKind::Own)
}

/// The channel whose mod tools are open.
pub fn tools_channel(s: &State) -> Option<&str> {
    let view = s.chat.tools?;
    view.channel(s).map(|channel| channel.user_id.as_str())
}

/// The channel on screen: the picked tab, else the joined workspace's channel when one is shown, else the first.
pub fn shown(s: &State) -> Option<&OwnerChatChannel> {
    let page = &s.chat;
    let wanted = page
        .selected
        .clone()
        .or_else(|| workspaces::current(s).map(|workspace| workspace.host.user_id.to_string()));
    wanted
        .and_then(|id| {
            page.channels
                .iter()
                .find(|channel| channel.user_id.to_string() == id)
        })
        .or_else(|| page.channels.first())
}

/// Applies one event from this device's chat stream, asking for the images its messages show. A channel's full frame
/// (on connecting and every reconnect) also asks for its badge art, unless that is loading or loaded.
pub fn apply(s: &mut State, event: ChatEvent) {
    if let ChatEvent::Frame(frame) = &event {
        match frame.as_ref() {
            TwitchChatFrame::Full { snapshot } => {
                // The saved display and highlight settings load with the first chat shown.
                if s.chat.settings.preferences.is_none() {
                    settings::load_preferences(s);
                }
                load_badges(s, snapshot.channel_id.as_str());
                emotes::load(s, snapshot.channel_id.as_str());
                request_images(s, &snapshot.messages)
            }
            TwitchChatFrame::Delta { added, .. } => request_images(s, added),
        }
    }
    tabs::count(s, &event);
    apply_event(s, event);
}

fn apply_event(s: &mut State, event: ChatEvent) {
    let page = &mut s.chat;
    // Live messages a frame let go of, which stay as the channel's earlier rows.
    let mut gone: Option<(String, Vec<TwitchChatMessage>)> = None;
    match event {
        ChatEvent::Channels(channels) => {
            let listed = |id: &String| {
                channels
                    .iter()
                    .any(|channel| channel.user_id.to_string() == *id)
            };
            page.snapshots.retain(|id, _| listed(id));
            page.badges.retain(|id, _| listed(id));
            page.emotes.retain(listed);
            history::retain(&mut page.history, listed);
            page.channels = channels;
            page.interrupted = None;
        }
        ChatEvent::Frame(frame) => {
            page.interrupted = None;
            match *frame {
                TwitchChatFrame::Full { snapshot } => {
                    let key = snapshot.channel_id.to_string();
                    let kept: std::collections::HashSet<String> = snapshot
                        .messages
                        .iter()
                        .map(|message| message.id.to_string())
                        .collect();
                    // After a service restart the new snapshot starts afresh; what was shown stays above it.
                    let before = page.snapshots.insert(key.clone(), snapshot);
                    let lost = before
                        .map(|old| {
                            old.messages
                                .into_iter()
                                .filter(|message| !kept.contains(message.id.as_str()))
                                .collect()
                        })
                        .unwrap_or_default();
                    gone = Some((key, lost));
                }
                TwitchChatFrame::Delta {
                    added,
                    removed,
                    base_revision,
                    channel_id,
                    epoch,
                    gaps,
                    moderation_added,
                    moderation_removed,
                    received_count,
                    retained_bytes,
                    revision,
                    state,
                } => {
                    let key = channel_id.to_string();
                    let Some(snapshot) = page.snapshots.get_mut(&key) else {
                        return;
                    };
                    if snapshot.epoch != epoch || snapshot.revision != base_revision {
                        // Out of step: drop it; the next full frame (after a reconnect) restores it.
                        page.snapshots.remove(&key);
                        page.interrupted =
                            Some("Chat fell out of step and is resynchronising.".into());
                        return;
                    }
                    let removed: Vec<String> =
                        removed.iter().map(|id| id.as_str().to_string()).collect();
                    let (mut lost, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut snapshot.messages)
                        .into_iter()
                        .partition(|message| removed.iter().any(|id| id == message.id.as_str()));
                    snapshot.messages = kept;
                    snapshot.messages.extend(added);
                    let overflow = snapshot.messages.len().saturating_sub(KEPT);
                    lost.extend(snapshot.messages.drain(..overflow));
                    snapshot.moderation.retain(|line| {
                        !moderation_removed
                            .iter()
                            .any(|id| id.as_str() == feed::line_id(line))
                    });
                    snapshot.moderation.extend(moderation_added);
                    snapshot.revision = revision;
                    snapshot.gaps = gaps;
                    snapshot.received_count = received_count;
                    snapshot.retained_bytes = retained_bytes;
                    snapshot.state = state;
                    gone = Some((key, lost));
                }
            }
        }
        ChatEvent::Interrupted(reason) => page.interrupted = Some(reason),
    }
    if let Some((channel, lost)) = gone {
        history::frame(s, &channel, lost);
    }
}

/// Sends what `view`'s composer holds to `channel` (the one that view showed when it was drawn), or runs its command.
fn send(s: &mut State, view: ChatView, channel: &str) {
    let pane = s.chat.view(view);
    let message = pane.composer.text.trim().to_string();
    if message.is_empty() || pane.sending {
        return;
    }
    if let Some(parsed) = commands::parse(&message) {
        let name = message
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        s.chat.view_mut(view).error = None;
        // Bad usage or a missing permission: the text stays so it can be corrected.
        if let Err(message) = parsed.and_then(|command| run(s, view, channel, &name, command)) {
            s.chat.view_mut(view).error = Some(message);
        }
        return;
    }
    let pane = s.chat.view_mut(view);
    if message.chars().count() > 500 {
        pane.error = Some("Twitch messages are limited to 500 characters.".into());
        return;
    }
    let mut body = json!({ "channelId": channel, "message": message });
    if let Some((id, _)) = &pane.reply {
        body["replyTo"] = json!(id);
    }
    pane.sending = true;
    pane.error = None;
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Chat(Purpose::Send(view)),
        method: Method::Post,
        path: "/api/chat/messages".into(),
        body: Some(body),
    }));
}

/// Whether this person may take `action` in `channel` now; otherwise why the command was not sent.
fn allowed(s: &State, channel: &str, name: &str, action: Action) -> Result<(), String> {
    let login = s
        .chat
        .channels
        .iter()
        .find(|known| known.user_id.as_str() == channel)
        .map_or_else(|| "this channel".to_string(), |known| known.login.clone());
    if !moderation::moderates(s, channel) {
        return Err(format!(
            "/{name} needs your moderator or broadcaster role in {login}. Nothing was sent."
        ));
    }
    if !moderation::permits(s, channel, action) {
        return Err(format!(
            "Twitch does not let your sign-in use /{name} in {login}: it may be the broadcaster's alone, or need a permission. Use Update Twitch permissions in the mod tools. Nothing was sent."
        ));
    }
    if s.moderation.busy {
        return Err(
            "Another moderation action is still on its way. Wait for it, then send again; nothing was sent."
                .into(),
        );
    }
    Ok(())
}

/// The ID of a user who wrote in `channel`'s kept chat, by login.
fn known_user(s: &State, channel: &str, login: &str) -> Option<String> {
    s.chat
        .snapshots
        .get(channel)?
        .messages
        .iter()
        .rev()
        .find(|message| message.login.as_str() == login)
        .map(|message| message.user_id.to_string())
}

/// Looks up `login` with this person's own Twitch sign-in, then does `then`; a failure shows in `view`.
fn resolve(s: &mut State, view: ChatView, channel: &str, login: &str, then: Then) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Chat(Purpose::Resolve(Resolve {
            view,
            channel: channel.into(),
            login: login.into(),
            then,
        })),
        method: Method::Get,
        path: format!("/api/chat/users/{}", ui::encode(login)),
        body: None,
    }));
}

/// Runs a parsed command (typed as `/name` in `view`) in `channel`, leaving the composer as it should be after.
/// Nothing reaches Twitch unless its action is permitted there.
fn run(
    s: &mut State,
    view: ChatView,
    channel: &str,
    name: &str,
    command: ChatCommand,
) -> Result<(), String> {
    match command {
        ChatCommand::Help => {
            // The full list opens over the composer.
            set_composer(s, view, "/");
            return Ok(());
        }
        ChatCommand::Card { login } => match known_user(s, channel, &login) {
            Some(id) => {
                moderation::open_card(s, channel, &id, &login, None);
                user_card::opened_in(s, view);
            }
            None => resolve(s, view, channel, &login, Then::Card),
        },
        ChatCommand::Delete => {
            allowed(s, channel, name, Action::Delete)?;
            let pane = s.chat.view(view);
            let Some(id) = pane
                .picked
                .clone()
                .or_else(|| pane.reply.as_ref().map(|(id, _)| id.clone()))
            else {
                return Err(
                    "Pick a message (click it) or reply to it, then send /delete. Nothing was sent."
                        .into(),
                );
            };
            s.chat.view_mut(view).picked = None;
            moderation::act(s, channel, json!({ "kind": "delete", "messageId": id }));
        }
        ChatCommand::Channel(change) => {
            allowed(s, channel, name, change.action())?;
            moderation::act(s, channel, change.command());
        }
        ChatCommand::User { login, act } => {
            allowed(s, channel, name, act.action())?;
            match known_user(s, channel, &login) {
                Some(id) => moderation::act(s, channel, act.command(&id)),
                None => resolve(s, view, channel, &login, Then::Act(act)),
            }
        }
    }
    set_composer(s, view, "");
    Ok(())
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Send(view) => {
            let pane = s.chat.view_mut(view);
            pane.sending = false;
            match parse::<TwitchSendResult>(result) {
                Ok(TwitchSendResult::Sent { .. }) => {
                    pane.composer.clear();
                    pane.reply = None;
                }
                Ok(TwitchSendResult::Dropped { message, .. }) => {
                    pane.error = Some(format!("Twitch did not send it: {message}"));
                }
                // Delivery is unknown: the text stays in the composer and nothing is resent automatically.
                Err(error) => pane.error = Some(error.message()),
            }
        }
        Purpose::Settings(purpose) => settings::receive(s, purpose, result),
        Purpose::Header(purpose) => header::receive(s, purpose, result),
        Purpose::Card(purpose) => user_card::receive(s, purpose, result),
        Purpose::Emotes(channel) => emotes::receive(s, channel, result),
        Purpose::History(channel) => history::receive(s, channel, result),
        Purpose::Resolve(Resolve {
            view,
            channel,
            login,
            then,
        }) => match parse::<ChatChannel>(result) {
            Ok(user) => match then {
                Then::Card => {
                    let name = user.name.to_string();
                    moderation::open_card(s, &channel, user.user_id.as_str(), &login, Some(&name));
                    user_card::opened_in(s, view);
                }
                Then::Act(act) => {
                    // Checked again: the role, the snapshot or another action may have changed meanwhile.
                    if let Err(message) = allowed(s, &channel, act.name(), act.action()) {
                        s.chat.view_mut(view).error = Some(message);
                        return;
                    }
                    moderation::act(s, &channel, act.command(user.user_id.as_str()));
                }
            },
            Err(error) => s.chat.view_mut(view).error = Some(error.message()),
        },
        Purpose::Badges(channel) => {
            // A channel dropped from the list meanwhile keeps nothing.
            if !s.chat.badges.contains_key(&channel) {
                return;
            }
            let art = match parse::<TwitchBadgeCatalogue>(result) {
                Ok(catalogue) => BadgeArt::Ready(
                    catalogue
                        .badges
                        .into_iter()
                        .map(|badge| {
                            (
                                badge_key(badge.set_id.as_str(), badge.version.as_str()),
                                Badge {
                                    title: badge.title.to_string(),
                                    url: badge.image_url.to_string(),
                                },
                            )
                        })
                        .collect(),
                ),
                // Chat reads on without badges.
                Err(_) => BadgeArt::Failed,
            };
            s.chat.badges.insert(channel.clone(), art);
            let shown: Vec<TwitchChatMessage> = s
                .chat
                .snapshots
                .get(&channel)
                .map(|snapshot| {
                    let skip = snapshot.messages.len().saturating_sub(SHOWN);
                    snapshot.messages[skip..].to_vec()
                })
                .unwrap_or_default();
            request_images(s, &shown);
        }
    }
}

/// The chat: as a page, or docked beside every page (`docked`). Settings or mod tools replace the messages while open.
pub fn panel(s: &State, k: &Kit, layer: &mut Vec<El>, docked: bool) -> El {
    let top = header(s, k, layer, docked);
    body(s, k, layer, ChatView::Main, top)
}

/// Home's Chat panel: always the owner's own channel, under a slim header without tabs or the channel switcher.
pub fn home_panel(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let top = header::home(s, k, layer);
    body(s, k, layer, ChatView::Home, top)
}

/// The chat's window-level dialogs, drawn once however many views show: the user card while its channel is on
/// screen, and the Shield Mode confirmation.
pub fn modals(s: &State, k: &Kit, layer: &mut Vec<El>) {
    if let Some(card) = &s.moderation.user
        && header::showing(s, &card.channel)
    {
        user_card::modal(s, k, layer, &card.channel);
    }
    modes::dialog(s, k, layer);
}

/// One view under its header `top`: its channel's messages, or the settings or mod tools while open there.
fn body(s: &State, k: &Kit, layer: &mut Vec<El>, view: ChatView, top: El) -> El {
    let page = &s.chat;
    let mut column = col()
        .key(view.key("chat-panel"))
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(top)
        .child(ui::divider(k));
    if let Some(reason) = &page.interrupted {
        column = column.child(
            ui::caption(k, reason.clone())
                .px(12.0)
                .py(6.0)
                .wrap()
                .w_full(),
        );
    }
    let Some(channel) = view.channel(s) else {
        return column.child(
            col()
                .grow(1.0)
                .padding(16.0)
                .child(ui::paragraph(k, "Connecting to chat…")),
        );
    };
    let id = channel.user_id.to_string();
    if page.settings.open == Some(view) {
        return column.child(
            col()
                .key("chat-settings-view")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(settings::view(s, k, layer)),
        );
    }
    if page.tools == Some(view) {
        return column.child(
            col()
                .key("chat-tool-view")
                .grow(1.0)
                .min_h(0.0)
                .padding(12.0)
                .gap(12.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(moderation::tools(s, k, &id, channel)),
        );
    }
    let moderating = moderation::moderates(s, &id).then_some(id.as_str());
    if let Some(held) = moderation::held_count(s, &id).filter(|count| *count > 0) {
        column = column.child(
            row()
                .key(view.key("chat-automod"))
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .fill(k.alpha(theme::rose().gold, 0.12))
                .child(
                    ui::caption(
                        k,
                        format!(
                            "AutoMod is holding {held} message{}",
                            if held == 1 { "" } else { "s" }
                        ),
                    )
                    .grow(1.0),
                )
                .child(
                    Button::new("Review")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press({
                            let id = id.clone();
                            move |s: &mut Shell| {
                                let s = s.stream_mut();
                                s.chat.tools = Some(view);
                                s.chat.settings.open = None;
                                moderation::load(s, &id, true);
                            }
                        })
                        .build(k),
                ),
        );
    }
    column = column.child(chatters::beside(
        s,
        k,
        view,
        &id,
        message_list(s, k, view, &id, moderating),
    ));
    column
        .child(ui::divider(k))
        .child(composer(s, k, layer, view, channel))
}

/// Helpers the chat's tests share: channels, messages and frames as the service sends them, and a scene's runtime
/// with pointer and key input.
#[cfg(test)]
pub(super) mod test_support {
    use crate::StreamState;
    use ghost_kernel::Shell;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use serde_json::{Value, json};
    use stream_contract::OwnerChatChannel;

    use crate::app::scenes::SCENES;
    use crate::app::state::{Command, State};
    use crate::app::view::view;
    use crate::service::chat::ChatEvent;
    use crate::service::client::Method;

    pub(super) fn channel(id: &str, login: &str, kind: &str) -> OwnerChatChannel {
        serde_json::from_value(json!({ "userId": id, "login": login, "kind": kind }))
            .expect("channel")
    }

    pub(super) fn message(id: &str, text: &str) -> serde_json::Value {
        json!({
            "id": id, "channelId": "1001", "userId": "3003", "name": "Viewer", "login": "viewer", "text": text,
            "color": "#ff7f50", "badges": [], "parts": [{ "kind": "text", "text": text }], "reply": null,
            "source": null, "receivedAt": "2026-11-10T12:00:00.000Z"
        })
    }

    pub(super) fn frame(value: serde_json::Value) -> ChatEvent {
        ChatEvent::Frame(Box::new(serde_json::from_value(value).expect("frame")))
    }

    pub(super) const EPOCH: &str = "00000000-0000-4000-8000-000000000001";

    pub(super) fn scene(name: &str) -> Runtime<Shell> {
        scene_sized(name, (1280.0, 900.0))
    }

    /// A scene in a window `size` points large.
    pub(super) fn scene_sized(name: &str, size: (f32, f32)) -> Runtime<Shell> {
        let mut state = State::default();
        let (_, setup) = SCENES
            .iter()
            .find(|(scene, _)| *scene == name)
            .expect("scene");
        setup(&mut state);
        let mut rt = Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(view),
            size,
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.state.stream_mut().commands.sent.clear();
        rt
    }

    pub(super) fn settle(rt: &mut Runtime<Shell>) {
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    pub(super) fn press_at(rt: &mut Runtime<Shell>, x: f32, y: f32) {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    pub(super) fn press(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        press_at(rt, x, y);
    }

    pub(super) fn key(rt: &mut Runtime<Shell>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        settle(rt);
    }

    pub(super) fn typed(rt: &mut Runtime<Shell>, text: &str) {
        key(rt, Key::Text(text.into()));
    }

    /// Focuses the composer and types `text` into it.
    pub(super) fn compose(rt: &mut Runtime<Shell>, text: &str) {
        press(rt, "chat-composer");
        typed(rt, text);
    }

    pub(super) fn calls(rt: &Runtime<Shell>) -> Vec<(Method, String, Option<Value>)> {
        rt.state
            .stream()
            .commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some((call.method, call.path.clone(), call.body.clone())),
                _ => None,
            })
            .collect()
    }

    pub(super) fn actions(rt: &Runtime<Shell>) -> Vec<Value> {
        calls(rt)
            .into_iter()
            .filter(|(_, path, _)| path.ends_with("/actions"))
            .filter_map(|(_, _, body)| body)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{EPOCH, channel, frame, message};
    use super::*;

    #[test]
    fn applies_a_full_frame_then_deltas_in_step() {
        let mut s = State::default();
        apply(
            &mut s,
            ChatEvent::Channels(vec![
                channel("1001", "sampleviewer", "own"),
                channel("4004", "membera", "joined"),
            ]),
        );
        apply(
            &mut s,
            frame(json!({ "kind": "full", "snapshot": {
                "channelId": "1001", "epoch": EPOCH, "revision": 1, "receivedCount": 1, "retainedBytes": 10,
                "state": "live", "gaps": 0, "messages": [message("a", "first")]
            }})),
        );
        apply(
            &mut s,
            frame(json!({
                "kind": "delta", "channelId": "1001", "epoch": EPOCH, "baseRevision": 1, "revision": 2,
                "receivedCount": 2, "retainedBytes": 20, "state": "live", "gaps": 0,
                "added": [message("b", "second")], "removed": ["a"]
            })),
        );
        let texts: Vec<String> = s.chat.snapshots["1001"]
            .messages
            .iter()
            .map(|message| message.text.to_string())
            .collect();
        assert_eq!(texts, vec!["second".to_string()]);
        // A delta that does not follow on is dropped rather than applied to the wrong base.
        apply(
            &mut s,
            frame(json!({
                "kind": "delta", "channelId": "1001", "epoch": EPOCH, "baseRevision": 7, "revision": 8,
                "receivedCount": 3, "retainedBytes": 30, "state": "live", "gaps": 0, "added": [], "removed": []
            })),
        );
        assert!(!s.chat.snapshots.contains_key("1001"));
        assert!(s.chat.interrupted.is_some());
    }

    #[test]
    fn dock_width_stays_in_its_readable_range() {
        assert_eq!(DockWidth::default().points(), 360.0);
        assert_eq!(DockWidth::new(120.0).points(), DockWidth::MIN);
        assert_eq!(DockWidth::new(9000.0).points(), DockWidth::MAX);
        assert_eq!(DockWidth::new(420.4).points(), 420.0);
        assert_eq!(DockWidth::new(f32::NAN), DockWidth::default());
    }

    #[test]
    fn sends_to_the_shown_channel_and_keeps_the_text_when_delivery_is_unknown() {
        let mut s = State::default();
        apply(
            &mut s,
            ChatEvent::Channels(vec![
                channel("1001", "sampleviewer", "own"),
                channel("4004", "membera", "joined"),
            ]),
        );
        s.chat.selected = Some("4004".into());
        s.chat.main.composer = TextEdit::new(" gl! ");
        s.chat.main.reply = Some(("m-9".into(), "MemberA".into()));
        send(&mut s, crate::app::pages::chat::ChatView::Main, "4004");
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(
            call.body,
            Some(json!({ "channelId": "4004", "message": "gl!", "replyTo": "m-9" }))
        );
        assert!(call.purpose.local());
        receive(
            &mut s,
            Purpose::Send(crate::app::pages::chat::ChatView::Main),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert_eq!(s.chat.main.composer.text, " gl! ");
        assert!(s.chat.main.error.is_some());
        receive(
            &mut s,
            Purpose::Send(crate::app::pages::chat::ChatView::Main),
            Ok(json!({ "kind": "sent", "messageId": "m-1" })),
        );
        assert!(s.chat.main.composer.text.is_empty());
        assert!(s.chat.main.reply.is_none());
    }

    mod view {
        use super::super::test_support::{
            actions, calls, compose, key, press, scene, settle, typed,
        };
        use crate::StreamState;
        use crate::service::client::Method;
        use rune::Key;
        use serde_json::json;

        #[test]
        fn a_command_naming_a_kept_viewer_acts_at_once_and_clears_the_composer() {
            let mut rt = scene("chat-commands");
            press(&mut rt, "chat-composer");
            typed(&mut rt, "timeout @Viewer 5m caps");
            key(&mut rt, Key::Enter);
            assert_eq!(
                actions(&rt),
                vec![
                    json!({ "kind": "timeout", "userId": "3003", "seconds": 300, "reason": "caps" })
                ]
            );
            assert!(rt.state.stream().chat.main.composer.text.is_empty());
            assert!(rt.state.stream().chat.main.error.is_none());
            // Nothing else goes while it is on its way, and the text stays to send later.
            compose(&mut rt, "/clear");
            key(&mut rt, Key::Escape);
            key(&mut rt, Key::Enter);
            assert_eq!(actions(&rt).len(), 1);
            assert_eq!(rt.state.stream().chat.main.composer.text, "/clear");
            assert!(
                rt.state
                    .stream()
                    .chat
                    .main
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("still on its way"))
            );
        }

        #[test]
        fn an_unknown_login_is_looked_up_first_and_a_failed_lookup_sends_nothing() {
            let mut rt = scene("chat-commands");
            press(&mut rt, "chat-composer");
            typed(&mut rt, "raid slotnight");
            key(&mut rt, Key::Enter);
            assert_eq!(
                calls(&rt),
                vec![(Method::Get, "/api/chat/users/slotnight".to_string(), None)]
            );
            rt.update(|s, _| {
                let s = s.stream_mut();
                super::receive(
                    s,
                    super::Purpose::Resolve(super::Resolve {
                        view: crate::app::pages::chat::ChatView::Main,
                        channel: "1001".into(),
                        login: "slotnight".into(),
                        then: super::Then::Act(super::UserAction::Raid),
                    }),
                    Ok(json!({ "userId": "7001", "login": "slotnight", "name": "SlotNight" })),
                )
            });
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "raid", "userId": "7001" })]
            );

            let mut rt = scene("chat-commands");
            rt.update(|s, _| {
                let s = s.stream_mut();
                super::receive(
                    s,
                    super::Purpose::Resolve(super::Resolve {
                        view: crate::app::pages::chat::ChatView::Main,
                        channel: "1001".into(),
                        login: "nobody".into(),
                        then: super::Then::Act(super::UserAction::Shoutout),
                    }),
                    Err(crate::service::client::ServiceError::Unreachable(
                        "reset".into(),
                    )),
                )
            });
            assert!(calls(&rt).is_empty());
            assert!(rt.state.stream().chat.main.error.is_some());
        }

        #[test]
        fn bad_usage_and_missing_permissions_are_explained_and_nothing_is_sent() {
            let mut rt = scene("chat-commands");
            press(&mut rt, "chat-composer");
            typed(&mut rt, "warn viewer");
            key(&mut rt, Key::Enter);
            assert_eq!(
                rt.state.stream().chat.main.error.as_deref(),
                Some("Use /warn user reason. Nothing was sent.")
            );
            assert_eq!(
                rt.state.stream().chat.main.composer.text,
                "/warn viewer",
                "the text stays to fix"
            );
            assert!(rt.find("chat-error").is_some());

            // A viewer in the channel cannot ban.
            let mut rt = scene("chat");
            compose(&mut rt, "/ban viewer");
            key(&mut rt, Key::Enter);
            assert!(
                rt.state
                    .stream()
                    .chat
                    .main
                    .error
                    .as_deref()
                    .is_some_and(|error| error.starts_with("/ban needs your moderator"))
            );
            // /me cannot go through Twitch's API.
            let mut rt = scene("chat");
            compose(&mut rt, "/me waves");
            key(&mut rt, Key::Enter);
            assert!(
                rt.state
                    .stream()
                    .chat
                    .main
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("/me"))
            );
            assert!(calls(&rt).is_empty());
        }

        #[test]
        fn delete_acts_on_the_picked_message_and_help_lists_everything() {
            let mut rt = scene("chat-commands");
            press(&mut rt, "chat-composer");
            typed(&mut rt, "delete");
            key(&mut rt, Key::Escape);
            key(&mut rt, Key::Enter);
            assert!(actions(&rt).is_empty());
            assert!(
                rt.state
                    .stream()
                    .chat
                    .main
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("Pick a message"))
            );
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.reply = Some(("b".into(), "MemberA".into()))
            });
            settle(&mut rt);
            key(&mut rt, Key::Enter);
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "delete", "messageId": "b" })]
            );

            let mut rt = scene("chat");
            compose(&mut rt, "/help");
            key(&mut rt, Key::Escape);
            key(&mut rt, Key::Enter);
            assert_eq!(rt.state.stream().chat.main.composer.text, "/");
            assert!(rt.find("chat-commands-option-help").is_some());
        }
    }

    /// Home's Chat panel beside the Chat page's (or docked chat's) own choice of channel.
    mod home {
        use super::super::test_support::{
            EPOCH, calls, frame, key, press, scene, scene_sized, settle, typed,
        };
        use super::super::{ChatView, Purpose, apply, receive};
        use crate::StreamState;
        use crate::service::client::Method;
        use ghost_kernel::Shell;
        use rune::Key;
        use serde_json::{Value, json};

        fn sent(rt: &rune::Runtime<Shell>) -> Vec<Option<Value>> {
            calls(rt)
                .into_iter()
                .filter(|(method, path, _)| *method == Method::Post && path == "/api/chat/messages")
                .map(|(_, _, body)| body)
                .collect()
        }

        #[test]
        fn home_shows_the_owners_channel_whatever_the_chat_page_selected() {
            let rt = scene("home-chat");
            assert_eq!(rt.state.stream().chat.selected.as_deref(), Some("4004"));
            assert!(rt.find("home-chat-row-a").is_some(), "the owner's messages");
            assert!(
                rt.find("home-chat-row-h1").is_none(),
                "not the selected channel's"
            );
            assert!(rt.find("home-chat-channel-name").is_some());
            // Tabs, the switcher, adding a channel and pinning belong to the Chat page.
            for gone in [
                "chat-tabs",
                "chat-channels",
                "chat-tab-add",
                "chat-pin",
                "home-chat-tabs",
                "home-chat-channels",
                "home-chat-tab-add",
                "home-chat-pin",
                "home-chat-more",
            ] {
                assert!(rt.find(gone).is_none(), "{gone} shows on Home");
            }
            for shown in [
                "home-chat-chatters-open",
                "home-chat-settings-open",
                "home-chat-browser",
                "home-chat-page",
            ] {
                assert!(rt.find(shown).is_some(), "{shown} is missing on Home");
            }
        }

        #[test]
        fn sending_from_home_posts_to_the_owners_channel_and_each_view_keeps_its_draft() {
            // Wide and tall enough for Home's columns and its chat beside the docked chat.
            let mut rt = scene_sized("home-chat", (1800.0, 1400.0));
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.docked = true
            });
            settle(&mut rt);
            assert!(
                rt.find("chat-row-h1").is_some(),
                "the docked chat shows the selected channel"
            );
            press(&mut rt, "chat-composer");
            typed(&mut rt, "hi membera");
            press(&mut rt, "home-chat-composer");
            typed(&mut rt, "gl all");
            assert_eq!(rt.state.stream().chat.main.composer.text, "hi membera");
            assert_eq!(rt.state.stream().chat.home.composer.text, "gl all");
            key(&mut rt, Key::Enter);
            assert_eq!(
                sent(&rt),
                vec![Some(json!({ "channelId": "1001", "message": "gl all" }))]
            );
            assert!(rt.state.stream().chat.home.sending && !rt.state.stream().chat.main.sending);
            rt.update(|s, _| {
                let s = s.stream_mut();
                receive(
                    s,
                    Purpose::Send(ChatView::Home),
                    Ok(json!({ "kind": "sent", "messageId": "m-1" })),
                )
            });
            settle(&mut rt);
            assert!(rt.state.stream().chat.home.composer.text.is_empty());
            assert!(
                rt.state.stream().chat.home.composer.focused,
                "the caret stays in Home's composer"
            );
            assert_eq!(
                rt.state.stream().chat.main.composer.text,
                "hi membera",
                "the docked draft stays"
            );
            // The docked chat sends to the channel it shows.
            press(&mut rt, "chat-composer");
            key(&mut rt, Key::Enter);
            assert_eq!(
                sent(&rt).last(),
                Some(&Some(json!({ "channelId": "4004", "message": "hi membera" })))
            );
        }

        #[test]
        fn the_user_card_opens_from_home_and_a_mention_goes_into_homes_composer() {
            let mut rt = scene("home-chat");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.home.hover = Some("c".into())
            });
            settle(&mut rt);
            press(&mut rt, "home-chat-user");
            let card = rt.state.stream().moderation.user.as_ref().expect("a card");
            assert_eq!(
                (card.channel.as_str(), card.user_id.as_str(), card.view),
                ("1001", "5005", ChatView::Home)
            );
            assert!(rt.find("mod-user").is_some());
            press(&mut rt, "mod-user-mention");
            assert_eq!(rt.state.stream().chat.home.composer.text, "@crewmod ");
            assert!(rt.state.stream().chat.main.composer.text.is_empty());
        }

        #[test]
        fn the_owners_channel_counts_as_read_while_home_shows_it() {
            let mut rt = scene("home-chat");
            let line = |channel: &str, id: &str| {
                json!({
                    "id": id, "channelId": channel, "userId": "3003", "name": "Viewer", "login": "viewer",
                    "text": "hello", "color": null, "badges": [], "parts": [{ "kind": "text", "text": "hello" }],
                    "reply": null, "source": null, "receivedAt": "2026-11-10T12:02:00.000Z"
                })
            };
            rt.update(|s, _| { let s = s.stream_mut();
                apply(
                    s,
                    frame(json!({
                        "kind": "delta", "channelId": "1001", "epoch": EPOCH, "baseRevision": 3, "revision": 4,
                        "receivedCount": 4, "retainedBytes": 700, "state": "live", "gaps": 0,
                        "added": [line("1001", "d")], "removed": []
                    })),
                );
                apply(
                    s,
                    frame(json!({
                        "kind": "delta", "channelId": "4004", "epoch": "00000000-0000-4000-8000-000000000002",
                        "baseRevision": 2, "revision": 3, "receivedCount": 3, "retainedBytes": 400, "state": "live",
                        "gaps": 0, "added": [line("4004", "h3")], "removed": []
                    })),
                );
            });
            let unread = &rt.state.stream().chat.header.unread;
            assert!(!unread.contains_key("1001"), "Home shows it");
            assert!(unread.contains_key("4004"), "nothing shows it");
        }

        #[test]
        fn home_opens_the_chat_page_on_the_owners_channel() {
            let mut rt = scene("home-chat");
            press(&mut rt, "home-chat-page");
            assert_eq!(rt.state.stream().page, crate::app::state::Page::Chat);
            assert_eq!(rt.state.stream().chat.selected.as_deref(), Some("1001"));
        }
    }
}
