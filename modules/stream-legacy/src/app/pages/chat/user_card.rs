//! The user card: who someone is and how they relate to the channel (avatar, name in their chat colour, badges, roles,
//! subscription, follow and account age, ban state), read by this device's service with this person's own Twitch
//! sign-in (`/api/chat/users/:channelId/:userId/card`); their recent and saved messages; and the moderation Twitch
//! permits this person on them, grouped, each control reflecting the user's current state.
//!
//! It is a modal dialog rather than a popover anchored at the clicked name: names are spans inside wrapped message text
//! that keeps scrolling, with no stable anchor; the docked chat can be 300 points wide, where a popover would cover the
//! messages it came from anyway; and a modal keeps focus, Escape and the confirmation steps in one place.
//!
//! Writes go through the moderation commands one at a time and are never resent; whatever the answer, the card's
//! status is read again afterwards, so it shows what Twitch did.

use crate::StreamState;
use chrono::{DateTime, Datelike, Utc};
use ghost_kernel::Shell;
use rune::{
    Color, El, Icon, InlineIcon, ScrollSpec, SurfaceFit, TextEdit, TextStyle, col, el, icon, row,
    spacer, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Kit, SegmentedControl, TextInput};
use serde_json::{Value, json};
use stream_contract::{
    ChatLogPage, TwitchChatMessage, TwitchModerationSnapshot,
    TwitchModerationSnapshotModeratorActionsItem as Action,
    TwitchModerationSnapshotModeratorRole as Role, TwitchSubGifter, TwitchSubTier, TwitchUserBan,
    TwitchUserCard, TwitchUserCardBan, TwitchUserCardFollow, TwitchUserCardProfile,
    TwitchUserCardReason, TwitchUserCardSubscription, TwitchUserFollow,
    TwitchUserProfileBroadcasterType, TwitchUserRolePart, TwitchUserSubscription,
};

use super::settings::{self as chat_settings, LogSearch};
use super::{ChatView, commands};
use crate::app::pages::{chat, moderation};
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, images, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// Reasons offered beside the reason field.
const REASONS: [&str; 5] = [
    "Spam",
    "Harassment",
    "Spoilers",
    "Backseating",
    "Read channel rules",
];
/// Timeout lengths offered beside a field for any other length.
const TIMEOUTS: [(&str, u32); 4] = [("1m", 60), ("10m", 600), ("1h", 3600), ("1d", 86_400)];
/// Twitch's longest timeout: 14 days.
const MAX_TIMEOUT: u32 = 1_209_600;
/// How long a pin lasts: seconds, or until the stream ends (`None`).
const PIN_FOR: [(&str, Option<u32>); 4] = [
    ("5m", Some(300)),
    ("20m", Some(1200)),
    ("30m", Some(1800)),
    ("Stream", None),
];
/// Suspicious-user treatments, in Twitch's codes.
const TREATMENTS: [(&str, &str); 3] = [
    ("None", "NO_TREATMENT"),
    ("Monitor", "ACTIVE_MONITORING"),
    ("Restrict", "RESTRICTED"),
];
const AVATAR: f32 = 56.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The card's facts for this user in this channel.
    Card { channel: String, user_id: String },
    /// A page of the card's saved logs for this user, older than the cursor when there is one.
    Logs {
        user_id: String,
        before: Option<u64>,
    },
}

/// The message a user card was opened from, which Delete and Pin act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub id: String,
    pub text: String,
}

/// What the user card shows under its facts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UserTab {
    /// Their messages in this channel's kept chat.
    #[default]
    Messages,
    /// Their saved messages in this channel, from this computer's logs.
    Logs,
}

/// What Twitch said about the user, through the service.
#[derive(Clone, Debug)]
pub enum Facts {
    Loading,
    Ready(Box<TwitchUserCard>),
    Failed(String),
}

/// A write that asks before it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirm {
    Ban,
    MakeModerator,
}

/// The user card for one user in one channel.
#[derive(Clone, Debug)]
pub struct UserCard {
    pub channel: String,
    pub user_id: String,
    pub name: String,
    pub login: String,
    pub color: Color,
    pub message: Option<Picked>,
    pub tab: UserTab,
    /// The cursor each saved-log page up to the shown one was read with; the first page has none. Empty until the
    /// logs are first shown.
    pub pages: Vec<Option<u64>>,
    pub logs: Option<Result<ChatLogPage, String>>,
    pub facts: Facts,
    /// Index into `TIMEOUTS`, used while no other length is typed in `ModerationPage::seconds`.
    pub timeout: usize,
    pub confirm: Option<Confirm>,
    /// The chat view it was opened from, whose composer a mention goes into.
    pub view: ChatView,
}

impl UserCard {
    fn new(channel: &str, user_id: &str, login: &str, name: String, color: Color) -> Self {
        Self {
            channel: channel.into(),
            user_id: user_id.into(),
            name,
            login: login.into(),
            color,
            message: None,
            tab: UserTab::default(),
            pages: Vec::new(),
            logs: None,
            facts: Facts::Loading,
            // 10 minutes, Twitch's usual timeout.
            timeout: 1,
            confirm: None,
            view: ChatView::Main,
        }
    }

    fn facts(&self) -> Option<&TwitchUserCard> {
        match &self.facts {
            Facts::Ready(card) => Some(card),
            _ => None,
        }
    }
}

/// Every message chat holds for `channel`, oldest first: the earlier rows (saved history, live ones the window let go
/// of), then the kept live ones.
fn held<'a>(s: &'a State, channel: &str) -> Vec<&'a TwitchChatMessage> {
    let earlier = s
        .chat
        .history
        .get(channel)
        .into_iter()
        .flat_map(|history| history.rows());
    let live = s
        .chat
        .snapshots
        .get(channel)
        .into_iter()
        .flat_map(|snapshot| snapshot.messages.iter());
    earlier.chain(live).collect()
}

/// The latest message by `user_id` in `channel` that chat holds.
fn latest<'a>(s: &'a State, channel: &str, user_id: &str) -> Option<&'a TwitchChatMessage> {
    held(s, channel)
        .into_iter()
        .rev()
        .find(|message| message.user_id.as_str() == user_id)
}

/// Opens the user card for the sender of `message` in `channel`, acting on that message.
pub fn open_user(s: &mut State, channel: &str, message: &TwitchChatMessage) {
    let mut card = UserCard::new(
        channel,
        message.user_id.as_str(),
        message.login.as_str(),
        message.name.to_string(),
        chat::name_color(message),
    );
    card.message = Some(Picked {
        id: message.id.to_string(),
        text: message.text.to_string(),
    });
    show(s, card);
}

/// Opens the user card for a user named by login (a mention, `/user`), with no message to act on. Their name and
/// colour come from their latest kept message, else `name` (Twitch's display name) or the login.
pub fn open_card(s: &mut State, channel: &str, user_id: &str, login: &str, name: Option<&str>) {
    let (name, color) = match latest(s, channel, user_id) {
        Some(message) => (message.name.to_string(), chat::name_color(message)),
        None => (
            name.unwrap_or(login).to_string(),
            chat::fallback_color(user_id),
        ),
    };
    show(s, UserCard::new(channel, user_id, login, name, color));
}

/// Shows `card` with an empty reason, reads its facts, and checks this person's role there again.
fn show(s: &mut State, card: UserCard) {
    let channel = card.channel.clone();
    s.moderation.user = Some(card);
    s.moderation.reason = TextEdit::default();
    s.moderation.seconds = TextEdit::default();
    s.moderation.pin_for = 0;
    s.moderation.error = None;
    read(s, false);
    moderation::refresh(s, &channel);
}

fn call(purpose: Purpose, path: String) -> Call {
    Call {
        purpose: AppPurpose::Chat(chat::Purpose::Card(purpose)),
        method: Method::Get,
        path,
        body: None,
    }
}

/// Reads the open card's facts; `fresh` skips the service's short cache (after an action).
fn read(s: &mut State, fresh: bool) {
    let Some(card) = &s.moderation.user else {
        return;
    };
    let path = format!(
        "/api/chat/users/{}/{}/card{}",
        card.channel,
        card.user_id,
        if fresh { "?fresh=1" } else { "" }
    );
    let purpose = Purpose::Card {
        channel: card.channel.clone(),
        user_id: card.user_id.clone(),
    };
    s.commands.send(Command::Call(call(purpose, path)));
}

/// After a moderation action in `channel` is answered (or failed), the open card there reads its status again.
pub fn acted(s: &mut State, channel: &str) {
    let Some(card) = s
        .moderation
        .user
        .as_mut()
        .filter(|card| card.channel == channel)
    else {
        return;
    };
    card.confirm = None;
    read(s, true);
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Card { channel, user_id } => {
            let Some(card) = s.moderation.user.as_mut() else {
                return;
            };
            // An answer for a card closed or replaced meanwhile is dropped.
            if card.channel != channel || card.user_id != user_id {
                return;
            }
            match parse::<TwitchUserCard>(result) {
                Ok(facts) => {
                    let avatar = match &facts.profile {
                        TwitchUserCardProfile::Ready { value } => {
                            value.profile_image_url.as_ref().map(|url| url.to_string())
                        }
                        TwitchUserCardProfile::Unavailable { .. } => None,
                    };
                    card.facts = Facts::Ready(Box::new(facts));
                    if let Some(url) = avatar {
                        images::request(s, url);
                    }
                }
                // A refresh that fails keeps what was shown, with the reason beside it.
                Err(error) => match card.facts {
                    Facts::Ready(_) => s.moderation.error = Some(error.message()),
                    _ => card.facts = Facts::Failed(error.message()),
                },
            }
        }
        Purpose::Logs { user_id, before } => {
            let Some(card) = s.moderation.user.as_mut() else {
                return;
            };
            // A page for another user, or one the card has paged away from, is dropped.
            if card.user_id != user_id || card.pages.last().copied() != Some(before) {
                return;
            }
            let page = parse::<ChatLogPage>(result).map_err(|error| error.message());
            let messages: Vec<TwitchChatMessage> = match &page {
                Ok(page) => page
                    .entries
                    .iter()
                    .map(|entry| entry.message.clone())
                    .collect(),
                Err(_) => Vec::new(),
            };
            card.logs = Some(page);
            chat::request_images(s, &messages);
        }
    }
}

/// Reads the card's saved-log page that starts at `before` (`None`: the newest).
fn read_logs(s: &mut State, before: Option<u64>) {
    let Some(card) = &s.moderation.user else {
        return;
    };
    let search = LogSearch {
        channel: Some(card.channel.clone()),
        user: TextEdit::new(card.login.clone()),
        ..LogSearch::default()
    };
    let purpose = Purpose::Logs {
        user_id: card.user_id.clone(),
        before,
    };
    let path = chat_settings::search_path(&search, before);
    s.commands.send(Command::Call(call(purpose, path)));
}

/// Shows the card's messages or its saved logs; the logs are read the first time they are shown.
pub fn pick_tab(s: &mut State, tab: UserTab) {
    let Some(card) = s.moderation.user.as_mut() else {
        return;
    };
    card.tab = tab;
    if tab == UserTab::Logs && card.pages.is_empty() {
        card.pages = vec![None];
        read_logs(s, None);
    }
}

fn older_logs(s: &mut State) {
    let Some(card) = s.moderation.user.as_mut() else {
        return;
    };
    let Some(Ok(ChatLogPage {
        next: Some(next), ..
    })) = &card.logs
    else {
        return;
    };
    let cursor = next.get();
    card.pages.push(Some(cursor));
    card.logs = None;
    read_logs(s, Some(cursor));
}

fn newer_logs(s: &mut State) {
    let Some(card) = s.moderation.user.as_mut() else {
        return;
    };
    if card.pages.len() > 1 {
        card.pages.pop();
        card.logs = None;
        let before = card.pages.last().copied().flatten();
        read_logs(s, before);
    }
}

fn close(s: &mut State) {
    s.moderation.user = None;
}

/// Notes that the open card was opened from `view`, so a mention goes into its composer.
pub fn opened_in(s: &mut State, view: ChatView) {
    if let Some(card) = &mut s.moderation.user {
        card.view = view;
    }
}

/// Closes the card and puts `@login` into the composer of the view it came from, after what was being written.
fn mention(s: &mut State) {
    let Some(card) = s.moderation.user.take() else {
        return;
    };
    let view = card.view;
    let typed = s.chat.view(view).composer.text.trim_end().to_string();
    let text = if typed.is_empty() {
        format!("@{} ", card.login)
    } else {
        format!("{typed} @{} ", card.login)
    };
    super::set_composer(s, view, &text);
    s.chat.view_mut(view).composer.focused = true;
}

/// The typed timeout (`90`, `5m`, `1h`, `2d`; a bare number is seconds), within Twitch's 1 second to 14 days.
fn custom_seconds(typed: &str) -> Result<u32, String> {
    match commands::duration(typed.trim(), 1) {
        Some(seconds) if (1..=MAX_TIMEOUT).contains(&seconds) => Ok(seconds),
        _ => Err(
            "Enter a timeout such as 90, 5m, 2h or 3d: from 1 second to 14 days. No action was sent."
                .into(),
        ),
    }
}

/// The timeout the card would send, in seconds: the typed length, else the picked preset.
fn timeout_seconds(s: &State, card: &UserCard) -> Result<u32, String> {
    let typed = s.moderation.seconds.text.trim();
    if !typed.is_empty() {
        return custom_seconds(typed);
    }
    Ok(TIMEOUTS
        .get(card.timeout)
        .map_or(600, |(_, seconds)| *seconds))
}

/// A pin duration from `PIN_FOR`.
fn pin_duration(index: usize) -> Value {
    match PIN_FOR.get(index) {
        Some((_, None)) => json!({ "kind": "stream" }),
        Some((_, Some(seconds))) => json!({ "kind": "seconds", "seconds": seconds }),
        None => json!({ "kind": "seconds", "seconds": 300 }),
    }
}

/// The permission Twitch needs for `action`, as the sign-in names it.
fn scope(action: Action) -> &'static str {
    match action {
        Action::Ban | Action::Timeout | Action::Unban => "moderator:manage:banned_users",
        Action::Warn => "moderator:manage:warnings",
        Action::AddVip | Action::RemoveVip => "channel:manage:vips",
        Action::AddModerator | Action::RemoveModerator => "channel:manage:moderators",
        Action::Suspicious => "moderator:manage:suspicious_users",
        _ => "moderator:manage:chat_messages",
    }
}

fn reason(s: &State) -> String {
    s.moderation.reason.text.trim().to_string()
}

/// How a command about the card's user is built from the window as it is when pressed.
type Build = fn(&State, &UserCard) -> Result<Value, String>;

/// Sends a command about the card's user, built when pressed.
fn send(build: Build) -> impl Fn(&mut Shell) + 'static {
    move |s: &mut Shell| {
        let s = s.stream_mut();
        let Some(card) = s.moderation.user.as_ref() else {
            return;
        };
        let channel = card.channel.clone();
        match build(s, card) {
            Ok(command) => {
                if let Some(card) = s.moderation.user.as_mut() {
                    card.confirm = None;
                }
                moderation::act(s, &channel, command);
            }
            Err(message) => s.moderation.error = Some(message),
        }
    }
}

/// Sends `{ kind, userId }` about the card's user.
fn simple(kind: &'static str) -> impl Fn(&mut Shell) + 'static {
    move |s: &mut Shell| {
        let s = s.stream_mut();
        let Some(card) = s.moderation.user.as_ref() else {
            return;
        };
        let (channel, user) = (card.channel.clone(), card.user_id.clone());
        if let Some(card) = s.moderation.user.as_mut() {
            card.confirm = None;
        }
        moderation::act(s, &channel, json!({ "kind": kind, "userId": user }));
    }
}

fn ask(confirm: Confirm) -> impl Fn(&mut Shell) + 'static {
    move |s: &mut Shell| {
        let s = s.stream_mut();
        if let Some(card) = s.moderation.user.as_mut() {
            card.confirm = Some(confirm);
        }
    }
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

fn chip<F: Fn(&mut Shell) + 'static>(k: &Kit, label: &str, f: F) -> El {
    Button::new(label)
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .on_press(f)
        .build(k)
}

/// The moderator snapshot this person has in the card's channel: their role, and the actions Twitch permits.
struct Authority<'a> {
    role: &'a Role,
    actions: &'a [Action],
    /// This person's own Twitch user ID.
    actor: &'a str,
}

/// What every part of the card draws from.
struct View<'a> {
    s: &'a State,
    k: &'a Kit,
    card: &'a UserCard,
    authority: Option<Authority<'a>>,
}

/// Whether a role part says yes; `None` while unknown.
fn role(part: &TwitchUserRolePart) -> Option<bool> {
    match part {
        TwitchUserRolePart::Ready { value } => Some(value.value),
        TwitchUserRolePart::Unavailable { .. } => None,
    }
}

/// Their ban state, once known; an expired timeout is none.
fn ban(facts: &TwitchUserCard, now: DateTime<Utc>) -> Option<&TwitchUserBan> {
    match &facts.ban {
        TwitchUserCardBan::Ready { value } => match value {
            TwitchUserBan::TimedOut { until, .. }
                if time(until.as_str()).is_none_or(|until| until <= now) =>
            {
                Some(&TwitchUserBan::None)
            }
            ban => Some(ban),
        },
        TwitchUserCardBan::Unavailable { .. } => None,
    }
}

impl View<'_> {
    /// `action` is permitted and nothing else is being sent.
    fn can(&self, action: Action) -> bool {
        !self.s.moderation.busy
            && self
                .authority
                .as_ref()
                .is_some_and(|authority| authority.actions.contains(&action))
    }

    /// Why `action` is not offered here, when Twitch would allow this role with another permission.
    fn missing(&self, action: Action) -> Option<String> {
        let authority = self.authority.as_ref()?;
        (!authority.actions.contains(&action)).then(|| {
            format!(
                "Needs the {} permission: use Update Twitch permissions.",
                scope(action)
            )
        })
    }

    fn broadcaster(&self) -> bool {
        self.authority
            .as_ref()
            .is_some_and(|authority| *authority.role == Role::Broadcaster)
    }

    /// Whether the user is a moderator here, by Twitch or by their latest badge.
    fn target_moderator(&self) -> bool {
        self.card
            .facts()
            .and_then(|facts| role(&facts.moderator))
            .unwrap_or_else(|| {
                latest(self.s, &self.card.channel, &self.card.user_id).is_some_and(|message| {
                    message
                        .badges
                        .iter()
                        .any(|badge| badge.set_id.as_str() == "moderator")
                })
            })
    }

    /// Why nothing can be done to this user here, when that is so.
    fn untouchable(&self) -> Option<&'static str> {
        let authority = self.authority.as_ref()?;
        if self.card.user_id == authority.actor {
            Some("This is you.")
        } else if self.card.user_id == self.card.channel {
            Some("This is the broadcaster; nobody can moderate them in their own channel.")
        } else if *authority.role == Role::Moderator && self.target_moderator() {
            Some(
                "They moderate this channel too; Twitch lets only the broadcaster act on moderators.",
            )
        } else {
            None
        }
    }
}

/// The user card as a modal over the window, while it is open for `channel`.
pub fn modal(s: &State, k: &Kit, layer: &mut Vec<El>, channel: &str) {
    let Some(card) = s
        .moderation
        .user
        .as_ref()
        .filter(|card| card.channel == channel)
    else {
        return;
    };
    let authority = match s.moderation.snapshots.get(channel) {
        Some(TwitchModerationSnapshot::Moderator {
            role,
            actions,
            actor_id,
            ..
        }) => Some(Authority {
            role,
            actions,
            actor: actor_id.as_str(),
        }),
        _ => None,
    };
    let v = View {
        s,
        k,
        card,
        authority,
    };
    let now = Utc::now();
    let mut body = col()
        .key("mod-user")
        .w_full()
        .gap(14.0)
        .px(16.0)
        .pb(16.0)
        .child(identity(&v, now))
        .child(facts(&v, now))
        .child(links(&v));
    if let Some(error) = &s.moderation.error {
        body = body.child(ui::error_text(k, "mod-user-error", error));
    }
    if v.authority.is_some() {
        body = body.child(ui::divider(k)).child(actions(&v, now));
    }
    body = body
        .child(ui::divider(k))
        .child(
            SegmentedControl::new(
                &["Messages", "Saved logs"],
                Some(match card.tab {
                    UserTab::Messages => 0,
                    UserTab::Logs => 1,
                }),
            )
            .label("User card view")
            .on_pick(|s: &mut Shell, index, _| {
                let s = s.stream_mut();
                pick_tab(
                    s,
                    if index == 0 {
                        UserTab::Messages
                    } else {
                        UserTab::Logs
                    },
                )
            })
            .build(k)
            .key("mod-user-tabs"),
        )
        .child(match card.tab {
            UserTab::Messages => recent(&v),
            UserTab::Logs => saved(&v),
        });
    let room = s
        .chat
        .channels
        .iter()
        .find(|known| known.user_id.as_str() == channel)
        .map_or_else(|| "this channel".to_string(), |known| known.login.clone());
    Dialog::new("mod-user", format!("In {room}'s chat"))
        .open(true)
        .width(460.0)
        .fit()
        .on_close(|s: &mut Shell| close(s.stream_mut()))
        .child(
            col()
                .w_full()
                .max_h(600.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .build(k, layer);
}

/// Their profile picture as a circle, or their initial in their colour until it loads.
fn avatar(v: &View) -> El {
    let k = v.k;
    let url = v.card.facts().and_then(|facts| match &facts.profile {
        TwitchUserCardProfile::Ready { value } => value.profile_image_url.as_ref(),
        TwitchUserCardProfile::Unavailable { .. } => None,
    });
    let circle = el()
        .key("mod-user-avatar")
        .w(AVATAR)
        .h(AVATAR)
        .radius(AVATAR / 2.0)
        .clip_soft(0.0);
    match url.and_then(|url| v.s.images.pixels(url)) {
        Some(pixels) => circle.pixels_fit(&pixels, SurfaceFit::Fill),
        None => row()
            .key("mod-user-avatar")
            .w(AVATAR)
            .h(AVATAR)
            .radius(AVATAR / 2.0)
            .fill(k.alpha(v.card.color, 0.16))
            .center()
            .child(
                text(
                    v.card
                        .name
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_default(),
                )
                .font(TextStyle {
                    size: 22.0,
                    ..k.ty.body_medium
                })
                .color(v.card.color),
            ),
    }
}

/// Avatar, name in their colour, @login and badges, then their roles and ban state as pills.
fn identity(v: &View, now: DateTime<Utc>) -> El {
    let (s, k, card) = (v.s, v.k, v.card);
    let r = theme::rose();
    let mut name = row().w_full().gap(6.0).center_y().flex_wrap().child(
        text(card.name.clone())
            .key("mod-user-name")
            .selectable(true)
            .font(
                TextStyle {
                    size: 18.0,
                    ..k.ty.body_medium
                }
                .lh(24.0),
            )
            .color(card.color),
    );
    if let Some(message) = latest(s, &card.channel, &card.user_id) {
        for badge in chat::message_badges(s.chat.badges.get(card.channel.as_str()), message) {
            if let Some(pixels) = s.images.pixels(&badge.url) {
                name = name.child(
                    text("\u{200B}")
                        .inline_icon(0, InlineIcon::image(pixels).size(18.0).gap(0.0))
                        .description(badge.title.clone()),
                );
            }
        }
    }
    let mut pills: Vec<(String, Color)> = Vec::new();
    let mut pill = |label: String, tone: Color| pills.push((label, tone));
    if card.user_id == card.channel {
        pill("Broadcaster".into(), r.love);
    }
    if let Some(facts) = card.facts() {
        if role(&facts.moderator) == Some(true) {
            pill("Moderator".into(), r.foam);
        }
        if role(&facts.vip) == Some(true) {
            pill("VIP".into(), r.rose);
        }
        if let TwitchUserCardProfile::Ready { value } = &facts.profile {
            match value.broadcaster_type {
                TwitchUserProfileBroadcasterType::Partner => pill("Partner".into(), r.iris),
                TwitchUserProfileBroadcasterType::Affiliate => pill("Affiliate".into(), r.subtle),
                TwitchUserProfileBroadcasterType::None => {}
            }
        }
        match ban(facts, now) {
            Some(TwitchUserBan::Banned { .. }) => pill("Banned".into(), r.love),
            Some(TwitchUserBan::TimedOut { until, .. }) => pill(
                match time(until.as_str()) {
                    Some(until) => format!("Timed out · {}", left(until, now)),
                    None => "Timed out".into(),
                },
                r.gold,
            ),
            _ => {}
        }
    }
    let mut who = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(name)
        .child(ui::caption(k, format!("@{}", card.login)));
    if !pills.is_empty() {
        who = who.child(
            pills
                .into_iter()
                .fold(
                    row().w_full().gap(6.0).flex_wrap().instant_changes(),
                    |line, (label, tone)| line.child(ui::badge(k, label, tone)),
                )
                .key("mod-user-pills")
                .mt(4.0),
        );
    }
    row()
        .w_full()
        .gap(14.0)
        .center_y()
        .child(avatar(v))
        .child(who)
}

/// One quiet fact: an icon and a sentence; unavailable facts are fainter and say why.
fn fact(k: &Kit, key: &'static str, glyph: &'static Icon, copy: String, known: bool) -> El {
    let tone = if known { k.c.text_base } else { k.c.text_faint };
    row()
        .key(key)
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            icon(glyph, 14.0)
                .color(if known {
                    k.c.text_muted
                } else {
                    k.c.text_faint
                })
                .mt(2.0),
        )
        .child(
            text(copy)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .font(k.ty.small)
                .color(tone),
        )
}

fn tier(tier: &TwitchSubTier) -> &'static str {
    match tier {
        TwitchSubTier::Tier1 => "Tier 1",
        TwitchSubTier::Tier2 => "Tier 2",
        TwitchSubTier::Tier3 => "Tier 3",
    }
}

fn months(count: u64) -> String {
    format!("{count} month{}", if count == 1 { "" } else { "s" })
}

/// Their subscription in words.
fn subscription(part: &TwitchUserCardSubscription) -> (String, bool) {
    match part {
        TwitchUserCardSubscription::Unavailable { message, .. } => (message.to_string(), false),
        TwitchUserCardSubscription::Ready { value } => match value {
            TwitchUserSubscription::None => ("Not subscribed".into(), true),
            TwitchUserSubscription::Subscribed {
                tier: level,
                gifter,
                months: count,
            } => {
                let mut parts = vec!["Subscribed".to_string(), tier(level).to_string()];
                if let Some(count) = count {
                    parts.push(months(count.get()));
                }
                match gifter {
                    Some(TwitchSubGifter::User { name, .. }) => {
                        parts.push(format!("gifted by {}", name.as_str()))
                    }
                    Some(TwitchSubGifter::Anonymous) => parts.push("gifted anonymously".into()),
                    None => {}
                }
                (parts.join(" · "), true)
            }
            TwitchUserSubscription::Badge {
                tier: level,
                months: count,
            } => {
                let mut parts = vec!["Subscribed".to_string()];
                if let Some(level) = level {
                    parts.push(tier(level).to_string());
                }
                if let Some(count) = count {
                    parts.push(months(count.get()));
                }
                (
                    format!("{} (from their chat badge)", parts.join(" · ")),
                    true,
                )
            }
        },
    }
}

/// Following, subscription, account age and any ban details, each from its own part.
fn facts(v: &View, now: DateTime<Utc>) -> El {
    let k = v.k;
    let facts = match &v.card.facts {
        Facts::Loading => {
            return ui::note(k, "Reading their profile from Twitch…").key("mod-user-facts");
        }
        Facts::Failed(message) => return ui::error_text(k, "mod-user-facts", message),
        Facts::Ready(facts) => facts,
    };
    let mut list = col()
        .key("mod-user-facts")
        .w_full()
        .gap(6.0)
        .instant_changes();
    let (copy, known) = subscription(&facts.subscription);
    if !matches!(
        &facts.subscription,
        TwitchUserCardSubscription::Unavailable {
            reason: TwitchUserCardReason::NotApplicable,
            ..
        }
    ) {
        list = list.child(fact(k, "mod-user-sub", &icons::STAR, copy, known));
    }
    match &facts.follow {
        TwitchUserCardFollow::Ready {
            value: TwitchUserFollow::Following(since),
        } => {
            let copy = match time(since.as_str()) {
                Some(at) => format!("Following for {} · since {}", span(at, now), date(at)),
                None => "Following".into(),
            };
            list = list.child(fact(k, "mod-user-follow", &icons::HEART, copy, true));
        }
        TwitchUserCardFollow::Ready {
            value: TwitchUserFollow::NotFollowing,
        } => {
            list = list.child(fact(
                k,
                "mod-user-follow",
                &icons::HEART,
                "Not following".into(),
                true,
            ));
        }
        TwitchUserCardFollow::Unavailable {
            reason: TwitchUserCardReason::NotApplicable,
            ..
        } => {}
        TwitchUserCardFollow::Unavailable { message, .. } => {
            list = list.child(fact(
                k,
                "mod-user-follow",
                &icons::HEART,
                message.to_string(),
                false,
            ));
        }
    }
    match &facts.profile {
        TwitchUserCardProfile::Ready { value } => {
            let copy = match time(value.created_at.as_str()) {
                Some(at) => format!("Account created {} ago · {}", span(at, now), date(at)),
                None => "Account created".into(),
            };
            list = list.child(fact(k, "mod-user-created", &icons::CALENDAR, copy, true));
        }
        TwitchUserCardProfile::Unavailable { message, .. } => {
            list = list.child(fact(
                k,
                "mod-user-created",
                &icons::CALENDAR,
                message.to_string(),
                false,
            ));
        }
    }
    let banned = match ban(facts, now) {
        Some(TwitchUserBan::Banned {
            since,
            reason,
            moderator,
        }) => Some(("Banned", since, reason, moderator)),
        Some(TwitchUserBan::TimedOut {
            since,
            reason,
            moderator,
            ..
        }) => Some(("Timed out", since, reason, moderator)),
        _ => None,
    };
    if let Some((what, since, reason, moderator)) = banned {
        let mut copy = what.to_string();
        if let Some(moderator) = moderator {
            copy.push_str(&format!(" by {}", moderator.as_str()));
        }
        if let Some(at) = time(since.as_str()) {
            copy.push_str(&format!(" · {}", date(at)));
        }
        if let Some(reason) = reason {
            copy.push_str(&format!(" · “{}”", reason.as_str()));
        }
        list = list.child(fact(k, "mod-user-ban-detail", &icons::BAN, copy, true));
    }
    list
}

/// Mention, copy and open on Twitch: things anyone can do.
fn links(v: &View) -> El {
    let k = v.k;
    let login = v.card.login.clone();
    let url = format!("https://www.twitch.tv/{}", v.card.login);
    let link = |label: &str, glyph: &'static Icon| {
        Button::new(label)
            .icon(glyph)
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
    };
    row()
        .w_full()
        .gap(4.0)
        .flex_wrap()
        .child(
            link("Mention", &icons::AT_SIGN)
                .on_press(|s: &mut Shell| mention(s.stream_mut()))
                .build(k)
                .key("mod-user-mention"),
        )
        .child(
            link("Copy name", &icons::COPY)
                .on_press_tx(move |_: &mut Shell, tx| tx.copy(login.clone()))
                .build(k)
                .key("mod-user-copy"),
        )
        .child(
            link("Open on Twitch", &icons::EXTERNAL)
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    if tx.open_url(&url).is_err() {
                        s.moderation.error =
                            Some(format!("Could not open the browser. Visit {url}."));
                    }
                })
                .build(k)
                .key("mod-user-twitch"),
        )
}

/// A short list that scrolls within the card.
fn list_box(k: &Kit, key: &str, stick_bottom: bool) -> El {
    col()
        .key(key)
        .w_full()
        .h(132.0)
        .gap(4.0)
        .padding(8.0)
        .radius(6.0)
        .fill(k.c.layer_02)
        .scroll(ScrollSpec { stick_bottom })
}

/// Their messages in the kept chat of this channel, oldest first.
fn recent(v: &View) -> El {
    let (s, k, card) = (v.s, v.k, v.card);
    let messages: Vec<&TwitchChatMessage> = held(s, &card.channel)
        .into_iter()
        .filter(|message| message.user_id.as_str() == card.user_id)
        .collect();
    let mut list = list_box(k, "mod-user-messages", true);
    if messages.is_empty() {
        return list.child(ui::note(
            k,
            format!("{} has not written in the chat shown here.", card.name),
        ));
    }
    let skip = messages.len().saturating_sub(50);
    let art = s.chat.badges.get(card.channel.as_str());
    for message in messages.into_iter().skip(skip) {
        list = list.child(chat::message_line(
            k,
            &s.images,
            message,
            &chat::message_badges(art, message),
            false,
        ));
    }
    list
}

/// Their saved messages in this channel, newest first, a page at a time.
fn saved(v: &View) -> El {
    let (s, k, card) = (v.s, v.k, v.card);
    let mut list = list_box(k, "mod-user-logs", false);
    match &card.logs {
        None => list = list.child(ui::caption(k, "Searching saved logs…")),
        Some(Err(message)) => list = list.child(ui::error_text(k, "mod-user-logs-error", message)),
        Some(Ok(page)) if page.entries.is_empty() => {
            list = list.child(ui::note(
                k,
                if card.pages.len() > 1 {
                    "No older saved messages."
                } else if !chat_settings::policy(&page.status.policy).0 {
                    "Nothing saved. Turn on saved logs in chat settings to keep messages on this computer."
                } else {
                    "Nothing saved from them in this channel yet."
                },
            ))
        }
        Some(Ok(page)) => {
            for entry in &page.entries {
                let message = &entry.message;
                list = list.child(
                    col()
                        .w_full()
                        .gap(2.0)
                        .child(ui::caption(
                            k,
                            message.received_at.get(..10).unwrap_or_default().to_string(),
                        ))
                        .child(chat::message_line(k, &s.images, message, &[], false)),
                );
            }
        }
    }
    let has_older = matches!(&card.logs, Some(Ok(page)) if page.next.is_some());
    let mut column = col().w_full().gap(6.0).child(list);
    if has_older || card.pages.len() > 1 {
        column = column.child(
            row()
                .gap(8.0)
                .child(
                    button(
                        k,
                        "Newer",
                        ButtonVariant::Ghost,
                        card.pages.len() <= 1,
                        |s: &mut Shell| newer_logs(s.stream_mut()),
                    )
                    .key("mod-user-newer"),
                )
                .child(
                    button(
                        k,
                        "Older",
                        ButtonVariant::Ghost,
                        !has_older,
                        |s: &mut Shell| older_logs(s.stream_mut()),
                    )
                    .key("mod-user-older"),
                ),
        );
    }
    column
}

/// A labelled group of controls.
fn group(k: &Kit, title: &str, body: El) -> El {
    col()
        .w_full()
        .gap(8.0)
        .child(
            text(title.to_uppercase())
                .font(TextStyle {
                    tracking: 0.6,
                    ..k.ty.small_medium
                })
                .color(k.c.text_faint),
        )
        .child(body)
}

/// A control Twitch does not permit with this sign-in: shown disabled, with why.
fn with_reason(k: &Kit, control: El, reason: Option<String>) -> El {
    match reason {
        None => control,
        Some(reason) => col().gap(4.0).child(control).child(ui::note(k, reason)),
    }
}

/// The moderation this person may take on the user here, grouped; only shown to moderators and the broadcaster.
fn actions(v: &View, now: DateTime<Utc>) -> El {
    let k = v.k;
    let mut column = col().key("mod-user-actions").w_full().gap(16.0);
    if let Some(confirm) = v.card.confirm {
        return column.child(confirmation(v, confirm));
    }
    if let Some(why) = v.untouchable() {
        column = column.child(ui::note(k, why).key("mod-user-untouchable"));
    } else {
        column = column.child(enforce(v, now));
        if v.broadcaster() {
            column = column.child(roles(v));
        }
        // Twitch treats moderators as trusted; suspicious-user treatment is for everyone else.
        if !v.target_moderator() {
            column = column.child(suspicious(v));
        }
    }
    if v.card.message.is_some() {
        column = column.child(picked(v));
    }
    column
}

/// "Ban Viewer?" with Cancel and the action, in place of the controls.
fn confirmation(v: &View, confirm: Confirm) -> El {
    let k = v.k;
    let name = &v.card.name;
    let (question, detail, label, variant, action, kind): (String, &str, &str, _, _, Build) =
        match confirm {
            Confirm::Ban => (
                format!("Ban {name} from this channel?"),
                "They can no longer chat until a moderator unbans them. A permanent ban also removes their game calls.",
                "Ban",
                ButtonVariant::Danger,
                Action::Ban,
                |s, card| Ok(json!({ "kind": "ban", "userId": card.user_id, "reason": reason(s) })),
            ),
            Confirm::MakeModerator => (
                format!("Make {name} a moderator?"),
                "They can ban, time out and delete messages for everyone in your chat.",
                "Make moderator",
                ButtonVariant::Submit,
                Action::AddModerator,
                |_, card| Ok(json!({ "kind": "add_moderator", "userId": card.user_id })),
            ),
        };
    col()
        .key("mod-user-confirmation")
        .w_full()
        .gap(10.0)
        .padding(12.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .child(
            text(question)
                .wrap()
                .w_full()
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(ui::note(k, detail))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(spacer())
                .child(
                    button(k, "Cancel", ButtonVariant::Ghost, false, |s: &mut Shell| {
                        let s = s.stream_mut();
                        if let Some(card) = s.moderation.user.as_mut() {
                            card.confirm = None;
                        }
                    })
                    .key("mod-user-cancel"),
                )
                .child(
                    button(k, label, variant, !v.can(action), send(kind)).key("mod-user-confirm"),
                ),
        )
}

/// Reason, timeout, ban or unban, and warn.
fn enforce(v: &View, now: DateTime<Utc>) -> El {
    let (s, k, card) = (v.s, v.k, v.card);
    let templates = REASONS.iter().fold(
        row().w_full().gap(4.0).flex_wrap(),
        |templates, template| {
            templates.child(chip(k, template, move |s: &mut Shell| {
                let s = s.stream_mut();
                s.moderation.reason = TextEdit::new(*template)
            }))
        },
    );
    let reason_field = TextInput::new(&s.moderation.reason)
        .placeholder("Reason (needed to warn)")
        .label("Moderation reason")
        .width(None)
        .on_edit(|s: &mut Shell| {
            let s = s.stream_mut();
            &mut s.moderation.reason
        })
        .build(k)
        .key("mod-user-reason")
        .w_full();
    let lengths: Vec<&str> = TIMEOUTS.iter().map(|(label, _)| *label).collect();
    // A typed length takes over from the presets until a preset is picked again.
    let typed = !s.moderation.seconds.text.trim().is_empty();
    let label = match timeout_seconds(s, card) {
        Ok(seconds) => format!("Timeout {}", short(seconds)),
        Err(_) => "Timeout".to_string(),
    };
    let timeout = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            SegmentedControl::new(&lengths, (!typed).then_some(card.timeout))
                .label("Timeout length")
                .width(Some(200.0))
                .on_pick(|s: &mut Shell, index, _| {
                    let s = s.stream_mut();
                    s.moderation.seconds = TextEdit::default();
                    if let Some(card) = s.moderation.user.as_mut() {
                        card.timeout = index;
                    }
                })
                .build(k)
                .key("mod-user-durations"),
        )
        .child(
            TextInput::new(&s.moderation.seconds)
                .placeholder("Other")
                .label("Another timeout length, such as 90, 5m, 2h or 3d")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.moderation.seconds
                })
                .build(k)
                .key("mod-user-seconds")
                .w(64.0),
        );
    let timeout = timeout.child(spacer()).child(
        Button::new(&label)
            .icon(&icons::CLOCK)
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .disabled(!v.can(Action::Timeout))
            .on_press(send(|s, card| {
                let seconds = timeout_seconds(s, card)?;
                Ok(json!({
                    "kind": "timeout", "userId": card.user_id, "seconds": seconds, "reason": reason(s)
                }))
            }))
            .build(k)
            .key("mod-user-timeout"),
    );
    // Ban or Unban, whichever applies; both while the ban list cannot be read here.
    let state = card.facts().and_then(|facts| ban(facts, now));
    let unban_label = match state {
        Some(TwitchUserBan::TimedOut { .. }) => "Remove timeout",
        _ => "Unban",
    };
    let mut verdicts = row().w_full().gap(8.0).center_y().flex_wrap();
    if !matches!(state, Some(TwitchUserBan::Banned { .. })) {
        verdicts = verdicts.child(
            Button::new("Ban")
                .icon(&icons::BAN)
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Regular)
                .disabled(!v.can(Action::Ban))
                .on_press(ask(Confirm::Ban))
                .build(k)
                .key("mod-user-ban"),
        );
    }
    if !matches!(state, Some(TwitchUserBan::None)) {
        verdicts = verdicts.child(
            button(
                k,
                unban_label,
                ButtonVariant::Outline,
                !v.can(Action::Unban),
                simple("unban"),
            )
            .key("mod-user-unban"),
        );
    }
    let warn = Button::new("Warn")
        .icon(&icons::ALERT)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .disabled(!v.can(Action::Warn) || reason(s).is_empty())
        .help("Twitch shows them the reason and they must acknowledge it")
        .on_press(send(|s, card| {
            Ok(json!({ "kind": "warn", "userId": card.user_id, "reason": reason(s) }))
        }))
        .build(k)
        .key("mod-user-warn");
    let verdicts = verdicts.child(spacer()).child(warn);
    let missing = [Action::Timeout, Action::Warn]
        .into_iter()
        .find_map(|action| v.missing(action));
    group(
        k,
        "Moderate",
        with_reason(
            k,
            col()
                .w_full()
                .gap(8.0)
                .child(reason_field)
                .child(templates)
                .child(timeout)
                .child(verdicts),
            missing,
        ),
    )
}

/// A VIP or moderator toggle: what it is called, and its actions to add and remove.
struct RoleToggle {
    key: &'static str,
    what: &'static str,
    add: (Action, &'static str, &'static str),
    remove: (Action, &'static str, &'static str),
    /// Adding asks first.
    confirm: Option<Confirm>,
}

const VIP: RoleToggle = RoleToggle {
    key: "mod-user-vip",
    what: "a VIP",
    add: (Action::AddVip, "add_vip", "Make VIP"),
    remove: (Action::RemoveVip, "remove_vip", "Remove VIP"),
    confirm: None,
};
const MODERATOR: RoleToggle = RoleToggle {
    key: "mod-user-moderator",
    what: "a moderator",
    add: (Action::AddModerator, "add_moderator", "Make moderator"),
    remove: (
        Action::RemoveModerator,
        "remove_moderator",
        "Remove moderator",
    ),
    confirm: Some(Confirm::MakeModerator),
};

/// One button reflecting their current status: Make or Remove, never both.
fn role_toggle(v: &View, toggle: &RoleToggle, part: Option<&TwitchUserRolePart>) -> El {
    let k = v.k;
    match part.and_then(role) {
        None => ui::note(
            k,
            match part {
                Some(TwitchUserRolePart::Unavailable { message, .. }) => message.to_string(),
                _ => format!("Checking whether they are {}…", toggle.what),
            },
        )
        .key(toggle.key),
        Some(true) => {
            let (action, kind, label) = toggle.remove;
            with_reason(
                k,
                button(
                    k,
                    label,
                    ButtonVariant::Outline,
                    !v.can(action),
                    simple(kind),
                )
                .key(toggle.key),
                v.missing(action),
            )
        }
        Some(false) => {
            let (action, kind, label) = toggle.add;
            let control = match toggle.confirm {
                Some(confirm) => button(
                    k,
                    label,
                    ButtonVariant::Outline,
                    !v.can(action),
                    ask(confirm),
                ),
                None => button(
                    k,
                    label,
                    ButtonVariant::Outline,
                    !v.can(action),
                    simple(kind),
                ),
            };
            with_reason(k, control.key(toggle.key), v.missing(action))
        }
    }
}

/// One toggle each for VIP and moderator, reflecting their current status; the broadcaster's alone.
fn roles(v: &View) -> El {
    let facts = v.card.facts();
    group(
        v.k,
        "Roles",
        row()
            .w_full()
            .gap(8.0)
            .flex_wrap()
            .child(role_toggle(v, &VIP, facts.map(|facts| &facts.vip)))
            .child(role_toggle(
                v,
                &MODERATOR,
                facts.map(|facts| &facts.moderator),
            )),
    )
}

/// The treatment Twitch's suspicious-user feed last reported for them, when it did.
fn treatment(s: &State, channel: &str, user_id: &str) -> Option<usize> {
    let TwitchModerationSnapshot::Moderator { feed, .. } = s.moderation.snapshots.get(channel)?
    else {
        return None;
    };
    let status = feed
        .suspicious
        .iter()
        .rev()
        .find(|entry| entry.user_id.as_str() == user_id)?
        .status
        .to_string();
    TREATMENTS.iter().position(|(_, code)| *code == status)
}

/// None, Monitor or Restrict as one control, showing their treatment when Twitch reported it.
fn suspicious(v: &View) -> El {
    let (s, k, card) = (v.s, v.k, v.card);
    let current = treatment(s, &card.channel, &card.user_id);
    let disabled = !v.can(Action::Suspicious);
    let labels: Vec<&str> = TREATMENTS.iter().map(|(label, _)| *label).collect();
    let control = SegmentedControl::new(&labels, current)
        .label("Suspicious-user treatment")
        .fit()
        .on_pick(move |s: &mut Shell, index, _| {
            let s = s.stream_mut();
            let Some(card) = s.moderation.user.as_ref() else {
                return;
            };
            let Some((_, status)) = TREATMENTS.get(index) else {
                return;
            };
            if disabled || current == Some(index) {
                return;
            }
            let (channel, user) = (card.channel.clone(), card.user_id.clone());
            moderation::act(
                s,
                &channel,
                json!({ "kind": "suspicious", "userId": user, "status": status }),
            );
        })
        .build(k)
        .key("mod-user-suspicious");
    let note = match (current, v.missing(Action::Suspicious)) {
        (_, Some(missing)) => Some(missing),
        (None, None) => Some(
            "Their treatment shows here once Twitch's suspicious-user feed reports it.".to_string(),
        ),
        _ => None,
    };
    group(k, "Suspicious user", with_reason(k, control, note))
}

/// Pin or delete the message the card was opened from.
fn picked(v: &View) -> El {
    let (s, k, card) = (v.s, v.k, v.card);
    let text_line = card
        .message
        .as_ref()
        .map(|picked| picked.text.clone())
        .unwrap_or_default();
    let labels: Vec<&str> = PIN_FOR.iter().map(|(label, _)| *label).collect();
    group(
        k,
        "This message",
        col()
            .w_full()
            .gap(8.0)
            .child(
                text(text_line)
                    .wrap()
                    .w_full()
                    .max_lines(2)
                    .font(k.ty.small)
                    .color(k.c.text_muted),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(
                        SegmentedControl::new(&labels, Some(s.moderation.pin_for))
                            .label("Pin for")
                            .fit()
                            .on_pick(|s: &mut Shell, index, _| { let s = s.stream_mut(); s.moderation.pin_for = index })
                            .build(k),
                    )
                    .child(
                        button(
                            k,
                            "Pin",
                            ButtonVariant::Ghost,
                            !v.can(Action::Pin),
                            send(|s, card| {
                                let id = picked_id(card)?;
                                Ok(json!({
                                    "kind": "pin", "messageId": id, "duration": pin_duration(s.moderation.pin_for)
                                }))
                            }),
                        )
                        .key("mod-user-pin"),
                    )
                    .child(spacer())
                    .child(
                        button(
                            k,
                            "Delete",
                            ButtonVariant::Ghost,
                            !v.can(Action::Delete),
                            send(|_, card| {
                                Ok(json!({ "kind": "delete", "messageId": picked_id(card)? }))
                            }),
                        )
                        .key("mod-user-delete"),
                    ),
            ),
    )
}

fn picked_id(card: &UserCard) -> Result<String, String> {
    card.message
        .as_ref()
        .map(|picked| picked.id.clone())
        .ok_or_else(|| "No message is picked. No action was sent.".to_string())
}

fn time(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// `n` with its unit: "1 year", "3 months".
fn plural(n: i64, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// How long from `from` to `now`, in its largest whole calendar unit: "2 years", "5 months", "12 days", "3 hours".
fn span(from: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let mut months =
        i64::from(now.year() - from.year()) * 12 + i64::from(now.month()) - i64::from(from.month());
    if now.day() < from.day() {
        months -= 1;
    }
    let elapsed = now - from;
    if months >= 12 {
        plural(months / 12, "year")
    } else if months >= 1 {
        plural(months, "month")
    } else if elapsed.num_days() >= 1 {
        plural(elapsed.num_days(), "day")
    } else if elapsed.num_hours() >= 1 {
        plural(elapsed.num_hours(), "hour")
    } else {
        plural(elapsed.num_minutes().max(1), "minute")
    }
}

/// "3 Mar 2024".
fn date(at: DateTime<Utc>) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS
        .get(at.month0() as usize)
        .copied()
        .unwrap_or_default();
    format!("{} {month} {}", at.day(), at.year())
}

/// What is left of a timeout: "45s left", "8m left", "2h 5m left", "3d 4h left".
fn left(until: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (until - now).num_seconds().max(0);
    let (days, hours, minutes) = (
        seconds / 86_400,
        seconds % 86_400 / 3600,
        seconds % 3600 / 60,
    );
    match seconds {
        0..60 => format!("{seconds}s left"),
        60..3600 => format!("{}m left", (seconds + 59) / 60),
        3600..86_400 if minutes == 0 => format!("{hours}h left"),
        3600..86_400 => format!("{hours}h {minutes}m left"),
        _ if hours == 0 => format!("{days}d left"),
        _ => format!("{days}d {hours}h left"),
    }
}

/// A timeout length as the button names it: "90s", "10m", "1h", "1d", "1h 30m".
fn short(seconds: u32) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        _ if seconds.is_multiple_of(86_400) => format!("{}d", seconds / 86_400),
        _ if seconds.is_multiple_of(3600) => format!("{}h", seconds / 3600),
        _ if seconds.is_multiple_of(60) && seconds < 3600 => format!("{}m", seconds / 60),
        _ if seconds < 3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::pages::chat::test_support::{channel, message};
    use crate::service::chat::ChatEvent;

    fn at(text: &str) -> DateTime<Utc> {
        time(text).expect("time")
    }

    #[test]
    fn ages_dates_and_time_left_read_naturally() {
        let now = at("2026-11-13T12:00:00Z");
        assert_eq!(span(at("2024-03-03T19:12:00Z"), now), "2 years");
        assert_eq!(span(at("2025-11-14T12:00:00Z"), now), "11 months");
        assert_eq!(span(at("2026-10-13T12:00:00Z"), now), "1 month");
        assert_eq!(span(at("2026-11-01T12:00:00Z"), now), "12 days");
        assert_eq!(span(at("2026-11-13T09:00:00Z"), now), "3 hours");
        assert_eq!(span(at("2026-11-13T11:59:50Z"), now), "1 minute");
        assert_eq!(date(at("2024-03-03T19:12:00Z")), "3 Mar 2024");
        assert_eq!(left(at("2026-11-13T12:07:30Z"), now), "8m left");
        assert_eq!(left(at("2026-11-13T12:00:45Z"), now), "45s left");
        assert_eq!(left(at("2026-11-13T14:05:00Z"), now), "2h 5m left");
        assert_eq!(left(at("2026-11-16T16:00:00Z"), now), "3d 4h left");
        assert_eq!(short(600), "10m");
        assert_eq!(short(86_400), "1d");
        assert_eq!(short(90), "1m 30s");
        assert_eq!(short(5400), "1h 30m");
    }

    #[test]
    fn typed_timeouts_stay_within_twitchs_limits() {
        assert_eq!(custom_seconds(" 90 "), Ok(90));
        assert_eq!(custom_seconds("5m"), Ok(300));
        assert_eq!(custom_seconds("2w"), Ok(MAX_TIMEOUT));
        assert!(custom_seconds("0").is_err());
        assert!(custom_seconds("3w").is_err());
        assert!(custom_seconds("soon").is_err());
        assert_eq!(pin_duration(3), json!({ "kind": "stream" }));
    }

    fn opened() -> State {
        let mut s = State::default();
        chat::apply(
            &mut s,
            ChatEvent::Channels(vec![channel("1001", "sampleviewer", "own")]),
        );
        open_card(&mut s, "1001", "3003", "viewer", Some("Viewer"));
        s
    }

    fn paths(s: &State) -> Vec<String> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some(call.path.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn opening_reads_the_card_and_the_role_and_late_answers_for_another_card_are_dropped() {
        let mut s = opened();
        assert_eq!(
            paths(&s),
            vec![
                "/api/chat/users/1001/3003/card".to_string(),
                "/api/moderation/1001".to_string()
            ]
        );
        let facts: Value = serde_json::from_str(include_str!(
            "../../../../../../crates/stream-contract/tests/fixtures/user-card.json"
        ))
        .expect("fixture");
        receive(
            &mut s,
            Purpose::Card {
                channel: "1001".into(),
                user_id: "9999".into(),
            },
            Ok(facts.clone()),
        );
        assert!(matches!(
            s.moderation.user.as_ref().map(|card| &card.facts),
            Some(Facts::Loading)
        ));
        receive(
            &mut s,
            Purpose::Card {
                channel: "1001".into(),
                user_id: "3003".into(),
            },
            Ok(facts),
        );
        assert!(
            s.moderation
                .user
                .as_ref()
                .is_some_and(|card| card.facts().is_some())
        );
        // The profile picture is asked for from Twitch's CDN.
        assert!(s.commands.sent.iter().any(|command| matches!(
            command,
            Command::FetchImage(url) if url.starts_with("https://static-cdn.jtvnw.net/")
        )));
        // A failed refresh keeps the facts shown and says why.
        receive(
            &mut s,
            Purpose::Card {
                channel: "1001".into(),
                user_id: "3003".into(),
            },
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(
            s.moderation
                .user
                .as_ref()
                .is_some_and(|card| card.facts().is_some())
        );
        assert!(s.moderation.error.is_some());
    }

    #[test]
    fn a_failed_first_read_says_why() {
        let mut s = opened();
        receive(
            &mut s,
            Purpose::Card {
                channel: "1001".into(),
                user_id: "3003".into(),
            },
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(matches!(
            s.moderation.user.as_ref().map(|card| &card.facts),
            Some(Facts::Failed(_))
        ));
    }

    #[test]
    fn after_an_action_in_its_channel_the_card_reads_twitch_again_skipping_the_cache() {
        let mut s = opened();
        s.commands.sent.clear();
        acted(&mut s, "4004");
        assert!(paths(&s).is_empty(), "another channel");
        acted(&mut s, "1001");
        assert_eq!(paths(&s), vec!["/api/chat/users/1001/3003/card?fresh=1"]);
    }

    #[test]
    fn mention_puts_the_login_after_what_was_typed_and_closes_the_card() {
        let mut s = opened();
        s.chat.main.composer = TextEdit::new("gg ");
        mention(&mut s);
        assert_eq!(s.chat.main.composer.text, "gg @viewer ");
        assert!(s.chat.main.composer.focused);
        assert!(s.moderation.user.is_none());
        let mut s = opened();
        mention(&mut s);
        assert_eq!(s.chat.main.composer.text, "@viewer ");
        // Opening from a message keeps that message to act on.
        let picked: TwitchChatMessage =
            serde_json::from_value(message("m1", "hello")).expect("message");
        open_user(&mut s, "1001", &picked);
        assert_eq!(
            s.moderation
                .user
                .as_ref()
                .and_then(|card| card.message.as_ref())
                .map(|picked| picked.id.as_str()),
            Some("m1")
        );
    }

    mod view {
        use super::super::super::test_support::{actions, calls, scene, settle};
        use super::super::*;
        use rune::Runtime;

        /// Scrolls the card until `key` is inside it, then presses it.
        fn press(rt: &mut Runtime<Shell>, key: &str) {
            let ([x, y, _, h], _) = rt.presented("mod-user-dialog").expect("card");
            for _ in 0..30 {
                let (_, at) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
                if at > y + 60.0 && at < y + h - 8.0 {
                    break;
                }
                rt.wheel(
                    x + 8.0,
                    y + h / 2.0,
                    if at > y + h / 2.0 { -80.0 } else { 80.0 },
                );
                settle(rt);
            }
            let (px, py) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
            rt.pointer_down(px, py);
            rt.pointer_up(px, py);
            settle(rt);
        }

        fn change(rt: &mut Runtime<Shell>, f: impl FnOnce(&mut State)) {
            rt.update(|s, _| {
                let s = s.stream_mut();
                f(s)
            });
            settle(rt);
        }

        fn permit(rt: &mut Runtime<Shell>, keep: impl Fn(&Action) -> bool, add: &[Action]) {
            change(rt, |s| {
                if let Some(TwitchModerationSnapshot::Moderator { actions, .. }) =
                    s.moderation.snapshots.get_mut("1001")
                {
                    actions.retain(keep);
                    actions.extend_from_slice(add);
                }
            });
        }

        #[test]
        fn a_vip_subscriber_shows_every_fact_and_one_toggle_per_role() {
            let mut rt = scene("chat-card");
            for key in [
                "mod-user-avatar",
                "mod-user-pills",
                "mod-user-sub",
                "mod-user-follow",
                "mod-user-created",
                "mod-user-ban-detail",
                "mod-user-timeout",
                "mod-user-unban",
                "mod-user-vip",
                "mod-user-moderator",
                "mod-user-suspicious",
                "mod-user-pin",
            ] {
                assert!(rt.find(key).is_some(), "{key}");
            }
            // VIP already: the VIP toggle removes it, at once.
            press(&mut rt, "mod-user-vip");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "remove_vip", "userId": "3003" })]
            );
            // Nothing else goes while it is on its way.
            press(&mut rt, "mod-user-timeout");
            assert_eq!(actions(&rt).len(), 1);
        }

        #[test]
        fn ban_and_make_moderator_ask_first_and_the_card_rereads_after_twitch_answers() {
            let mut rt = scene("chat-card");
            change(&mut rt, |s| s.moderation.reason = TextEdit::new("Spam"));
            press(&mut rt, "mod-user-ban");
            assert!(actions(&rt).is_empty(), "a ban asks first");
            assert!(rt.find("mod-user-confirmation").is_some());
            press(&mut rt, "mod-user-cancel");
            assert!(rt.find("mod-user-confirmation").is_none());
            assert!(actions(&rt).is_empty());

            press(&mut rt, "mod-user-moderator");
            assert!(actions(&rt).is_empty(), "making a moderator asks first");
            press(&mut rt, "mod-user-confirm");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "add_moderator", "userId": "3003" })]
            );
            rt.state.stream_mut().commands.sent.clear();
            change(&mut rt, |s| {
                moderation::receive(
                    s,
                    moderation::Purpose::Act("1001".into()),
                    Ok(json!({ "ok": true })),
                )
            });
            let read: Vec<String> = calls(&rt).into_iter().map(|(_, path, _)| path).collect();
            assert!(read.contains(&"/api/moderation/1001".to_string()));
            assert!(read.contains(&"/api/chat/users/1001/3003/card?fresh=1".to_string()));

            // An ambiguous failure is not resent; the card still reads what Twitch now says.
            let mut rt = scene("chat-card");
            press(&mut rt, "mod-user-ban");
            press(&mut rt, "mod-user-confirm");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "ban", "userId": "3003", "reason": "" })]
            );
            rt.state.stream_mut().commands.sent.clear();
            change(&mut rt, |s| {
                moderation::receive(
                    s,
                    moderation::Purpose::Act("1001".into()),
                    Err(ServiceError::Unreachable("reset".into())),
                )
            });
            assert!(actions(&rt).is_empty());
            assert!(
                calls(&rt)
                    .iter()
                    .any(|(_, path, _)| path == "/api/chat/users/1001/3003/card?fresh=1")
            );
        }

        #[test]
        fn timeouts_use_the_picked_or_typed_length_and_refuse_a_bad_one() {
            let mut rt = scene("chat-card");
            press(&mut rt, "mod-user-timeout");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "timeout", "userId": "3003", "seconds": 600, "reason": "" })]
            );
            let mut rt = scene("chat-card");
            change(&mut rt, |s| s.moderation.seconds = TextEdit::new("0"));
            press(&mut rt, "mod-user-timeout");
            assert!(actions(&rt).is_empty());
            assert!(rt.state.stream().moderation.error.is_some());
            change(&mut rt, |s| s.moderation.seconds = TextEdit::new("2h"));
            press(&mut rt, "mod-user-timeout");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "timeout", "userId": "3003", "seconds": 7200, "reason": "" })]
            );
        }

        #[test]
        fn warn_needs_its_permission_and_a_reason() {
            let mut rt = scene("chat-card");
            press(&mut rt, "mod-user-warn");
            assert!(actions(&rt).is_empty(), "this sign-in lacks warnings");
            permit(&mut rt, |_| true, &[Action::Warn]);
            press(&mut rt, "mod-user-warn");
            assert!(actions(&rt).is_empty(), "no reason yet");
            change(&mut rt, |s| {
                s.moderation.reason = TextEdit::new("Read channel rules")
            });
            press(&mut rt, "mod-user-warn");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "warn", "userId": "3003", "reason": "Read channel rules" })]
            );
        }

        #[test]
        fn a_missing_permission_disables_the_toggle_instead_of_sending() {
            let mut rt = scene("chat-card");
            permit(&mut rt, |action| *action != Action::RemoveVip, &[]);
            press(&mut rt, "mod-user-vip");
            assert!(actions(&rt).is_empty());
        }

        #[test]
        fn a_moderator_shows_remove_moderator_only_and_no_suspicious_treatment() {
            let mut rt = scene("chat-card-mod");
            assert!(rt.find("mod-user-suspicious").is_none());
            press(&mut rt, "mod-user-moderator");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "remove_moderator", "userId": "5005" })]
            );
            // Another moderator cannot act on them at all.
            let mut rt = scene("chat-card-mod");
            change(&mut rt, |s| {
                if let Some(TwitchModerationSnapshot::Moderator { role, actor_id, .. }) =
                    s.moderation.snapshots.get_mut("1001")
                {
                    *role = Role::Moderator;
                    *actor_id = serde_json::from_value(json!("7007")).expect("id");
                }
            });
            assert!(rt.find("mod-user-untouchable").is_some());
            for key in ["mod-user-ban", "mod-user-timeout", "mod-user-moderator"] {
                assert!(rt.find(key).is_none(), "{key}");
            }
        }

        #[test]
        fn a_viewer_elsewhere_sees_facts_and_links_but_no_moderation() {
            let mut rt = scene("chat-card-viewer");
            assert!(rt.find("mod-user-sub").is_some());
            assert!(rt.find("mod-user-actions").is_none());
            assert!(rt.find("mod-user-ban").is_none());
            press(&mut rt, "mod-user-twitch");
            assert_eq!(
                rt.take_url_requests(),
                vec!["https://www.twitch.tv/viewer".to_string()]
            );
            press(&mut rt, "mod-user-mention");
            assert!(rt.find("mod-user").is_none());
            assert_eq!(rt.state.stream().chat.main.composer.text, "@viewer ");
        }
    }
}
