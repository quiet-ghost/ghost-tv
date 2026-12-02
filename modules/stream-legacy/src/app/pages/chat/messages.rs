//! One chat message as a Twitch-style line (badges, name colours, emotes as images once loaded, mentions, cheers), the
//! message list with Twitch's own kinds (announcements, subs, raids and other notices, highlighted and first messages)
//! and the moderation kept beside them (deleted messages, timeouts, bans, clears), highlights and ignores, following
//! the newest message until scrolled up, and the actions that float beside a hovered or picked line.

use crate::StreamState;
use ghost_kernel::Shell;
use std::borrow::Cow;
use std::collections::HashMap;

use rune::tok::TextStyle;
use rune::{
    Color, El, InlineIcon, Key, KeyEvent, Link, LinkPaint, Pixels, ScrollSpec, Span, Tx, col, el,
    icon, rich, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};
use serde_json::{Value, json};
use stream_contract::{
    ChatPreferences, ChatPreferencesAppearance, ChatPreferencesAppearanceClock as Clock,
    OwnerChatChannelKind, TwitchChatMessage, TwitchChatMessageReplyVariant0 as Reply,
    TwitchChatModeration as Moderation, TwitchChatNotice as Notice,
    TwitchChatNoticeVariant0Color as AnnouncementColor, TwitchChatState, TwitchMessagePart,
    TwitchMessagePartText, TwitchModerationSnapshotModeratorActionsItem as Action,
};

use super::appearance::{self, LineStyle, Rows};
use super::divider::{self, Placer};
use super::emotes::{self, EmoteSet, Piece};
use super::feed::{self, Entry, Removed};
use super::history::{self, History};
use super::rules::{Class, Mark, Rules};
use super::{ChatView, Purpose, SHOWN, settings};
use crate::app::images::animation::{Motion, Where};
use crate::app::images::{self, Images};
use crate::app::pages::moderation;
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::Method;

/// Badges drawn before a name, from the first of the message's own.
const BADGES_SHOWN: usize = 3;

/// One badge version's art and its Twitch title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub title: String,
    pub url: String,
}

/// A channel's badge art by `setId/version`, as the service merged it (the channel's versions over the global ones).
/// Loading or failed art draws nothing; a failed load is asked for again with the channel's next full frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadgeArt {
    Loading,
    Ready(HashMap<String, Badge>),
    Failed,
}

pub(super) fn badge_key(set_id: &str, version: &str) -> String {
    format!("{set_id}/{version}")
}

/// The badges a message draws, in its own order: of its first few, those with art for the channel. A version without
/// art draws nothing rather than another tier's.
pub fn message_badges<'a>(
    art: Option<&'a BadgeArt>,
    message: &TwitchChatMessage,
) -> Vec<&'a Badge> {
    let Some(BadgeArt::Ready(known)) = art else {
        return Vec::new();
    };
    message
        .badges
        .iter()
        .take(BADGES_SHOWN)
        .filter_map(|badge| known.get(&badge_key(badge.set_id.as_str(), badge.version.as_str())))
        .collect()
}

/// Asks for the images `messages` show: native emotes, and badges once the channel's art is known.
pub(crate) fn request_images(s: &mut State, messages: &[TwitchChatMessage]) {
    let mut urls = Vec::new();
    for message in messages {
        for part in &message.parts {
            if let TwitchMessagePart::Emote { id, animated, .. } = part {
                urls.push(images::emote_url(id.as_str(), *animated));
            }
        }
        // Third-party emotes (and zero-width stacks) the channel's sets name in it.
        urls.extend(emotes::message_images(
            s.chat.emotes.set(message.channel_id.as_str()),
            &message.parts,
        ));
        let art = s.chat.badges.get(message.channel_id.as_str());
        urls.extend(
            message_badges(art, message)
                .into_iter()
                .map(|badge| badge.url.clone()),
        );
    }
    for url in urls {
        images::request(s, url);
    }
}

/// Asks for a channel's badge art unless it is loading or loaded.
pub(super) fn load_badges(s: &mut State, channel: &str) {
    if matches!(
        s.chat.badges.get(channel),
        Some(BadgeArt::Loading | BadgeArt::Ready(_))
    ) {
        return;
    }
    s.chat.badges.insert(channel.to_string(), BadgeArt::Loading);
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Chat(Purpose::Badges(channel.to_string())),
        method: Method::Get,
        path: format!("/api/chat/badges/{channel}"),
        body: None,
    }));
}

/// Readable stand-ins for viewers without a chosen colour, as Twitch assigns one.
const NAME_COLORS: [&str; 10] = [
    "#eb6f92", "#f6c177", "#ebbcba", "#9ccfd8", "#c4a7e7", "#7fb4ca", "#a3be8c", "#e5a07a",
    "#d3869b", "#8ec07c",
];

/// The stable stand-in colour for a viewer without a chosen one.
pub fn fallback_color(user_id: &str) -> Color {
    let index = user_id.bytes().fold(0usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte as usize)
    });
    rune::color::hex(NAME_COLORS[index % NAME_COLORS.len()]).unwrap_or(Color::WHITE)
}

/// A name colour that stays readable on the dark chat: the viewer's own, lifted when too dark, else a stable pick.
pub fn name_color(message: &TwitchChatMessage) -> Color {
    let Some(color) = message
        .color
        .as_ref()
        .and_then(|color| rune::color::hex(color.as_str()))
    else {
        return fallback_color(message.user_id.as_str());
    };
    if color.luminance() >= 0.12 {
        return color;
    }
    // Lift dark choices toward white so they read on the chat background.
    let lift = |c: f32| c + (1.0 - c) * 0.55;
    Color {
        r: lift(color.r),
        g: lift(color.g),
        b: lift(color.b),
        a: 1.0,
    }
}

/// Stands in for an emote drawn as an image: the image sits before it, and it has no width of its own.
const EMOTE_SLOT: &str = "\u{200B}";

/// Stands in for a badge drawn as an image before the name; the non-breaking space keeps badges apart and on the name's
/// line.
const BADGE_SLOT: &str = "\u{200B}\u{00A0}";

/// The link id of a message's sender name.
const NAME_LINK: &str = "name";

/// Opens the user card a pressed name or mention in `view` names, in a kept live message or an earlier row.
fn open_link(s: &mut State, view: ChatView, channel: &str, message_id: &str, link: &str) {
    s.chat.view_mut(view).picked = None;
    if let Some(mention) = link.strip_prefix("mention:") {
        if let Some((user_id, login)) = mention.split_once(':') {
            moderation::open_card(s, channel, user_id, login, None);
            super::user_card::opened_in(s, view);
        }
        return;
    }
    // Kept live messages, then the earlier rows above them (read from saved history, or live ones the window let go of).
    let message = s
        .chat
        .snapshots
        .get(channel)
        .and_then(|snapshot| {
            snapshot
                .messages
                .iter()
                .find(|message| message.id.as_str() == message_id)
        })
        .or_else(|| {
            s.chat.history.get(channel).and_then(|history| {
                history
                    .rows()
                    .find(|message| message.id.as_str() == message_id)
            })
        })
        .cloned();
    if let Some(message) = message {
        moderation::open_user(s, channel, &message);
        super::user_card::opened_in(s, view);
    }
}

/// How one line draws beyond its message: the time as the settings write it (or none), whether Twitch deleted it
/// (shown to moderators, dimmed and marked "deleted"; Rune's text has no strikethrough), the saved appearance's
/// font, sizes and colours, and the chat view it is drawn in (which keys it and takes its presses).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub time: Option<String>,
    pub deleted: bool,
    pub style: LineStyle,
    pub view: ChatView,
}

/// `HH:MM` (or `H:MM` on a 12-hour clock, with `:SS` when asked) from the service's RFC 3339 receive time.
pub fn timestamp(at: &str, twelve: bool, seconds: bool) -> Option<String> {
    let hour: u32 = at.get(11..13)?.parse().ok()?;
    let minute = at.get(14..16)?;
    let second = at.get(17..19).filter(|_| seconds);
    let hour = if twelve {
        // A figure space is as wide as a tabular digit, so 1:05 lines up under 12:05.
        format!("{:\u{2007}>2}", (hour + 11) % 12 + 1)
    } else {
        format!("{hour:02}")
    };
    Some(match second {
        Some(second) => format!("{hour}:{minute}:{second}"),
        None => format!("{hour}:{minute}"),
    })
}

/// One message as a Twitch-style line: time, badges and coloured name, text with emotes (as images once loaded) and
/// mentions. With `pressable`, the name and mentions open the user card.
pub(crate) fn message_line(
    k: &Kit,
    images: &Images,
    message: &TwitchChatMessage,
    badges: &[&Badge],
    pressable: bool,
) -> El {
    let look = Look {
        time: timestamp(message.received_at.as_str(), false, false),
        ..Look::default()
    };
    line_with(k, images, None, message, badges, pressable, &look)
}

/// [`message_line`] as `look` draws it, with the channel's third-party emotes drawn where whole words name them.
pub(crate) fn line_with(
    k: &Kit,
    images: &Images,
    emote_set: Option<&EmoteSet>,
    message: &TwitchChatMessage,
    badges: &[&Badge],
    pressable: bool,
    look: &Look,
) -> El {
    let style = &look.style;
    let palette = &style.palette;
    let color = palette.name(name_color(message));
    let body = if look.deleted {
        palette.faint
    } else {
        palette.text
    };
    let mut links: Vec<Link> = Vec::new();
    let mut content = String::new();
    let mut spans = Vec::new();
    let mut inline: Vec<(usize, Pixels, f32)> = Vec::new();
    if let Some(time) = &look.time {
        content.push_str(time);
        content.push_str("  ");
        spans.push(
            Span::new(0, content.len())
                .color(palette.faint)
                .size(style.small),
        );
    }
    let mut badge_icons: Vec<(usize, Pixels)> = Vec::new();
    let mut titles: Vec<&str> = Vec::new();
    for badge in badges {
        if let Some(pixels) = images.pixels(&badge.url) {
            badge_icons.push((content.len(), pixels));
            titles.push(&badge.title);
            content.push_str(BADGE_SLOT);
        }
    }
    let start = content.len();
    content.push_str(message.name.as_str());
    let name = Span::new(start, content.len()).color(color);
    spans.push(if style.bold_names { name.bold() } else { name });
    links.push(
        Link::new(start..content.len(), NAME_LINK)
            .role("button")
            .label(format!("Open {}'s card", message.name.as_str()))
            .hover(LinkPaint::new().underline(color)),
    );
    content.push_str(": ");
    if let Some(bits) = message.bits {
        let start = content.len();
        content.push_str(&format!("◆ {} bits  ", bits.get()));
        spans.push(
            Span::new(start, content.len())
                .bold()
                .color(theme::rose().gold),
        );
    }
    let parts = reply_body(message);
    for piece in emotes::pieces(&parts, emote_set) {
        let start = content.len();
        match piece {
            Piece::Text(text) | Piece::Literal(text) => content.push_str(text),
            Piece::Mention { text, user_id } => {
                content.push_str(text);
                spans.push(Span::new(start, content.len()).bold().color(body));
                let login = text.trim_start_matches('@').to_ascii_lowercase();
                links.push(
                    Link::new(start..content.len(), format!("mention:{user_id}:{login}"))
                        .role("button")
                        .label(format!("Open {login}'s card"))
                        .hover(LinkPaint::new().underline(palette.text)),
                );
            }
            // Drawn at the line's height and its own width (a wide 7TV emote stays wide), zero-width ones over it.
            Piece::Emote(stack) => match emotes::inline(images, &stack) {
                Some((pixels, width)) => {
                    content.push_str(EMOTE_SLOT);
                    inline.push((start, pixels, width));
                }
                None => {
                    content.push_str(&stack.name);
                    spans.push(
                        Span::new(start, content.len())
                            .color(theme::rose().iris)
                            .bg(k.alpha(palette.text, 0.08), 2.0),
                    );
                }
            },
        }
    }
    if look.deleted {
        let start = content.len();
        content.push_str("  deleted");
        spans.push(
            Span::new(start, content.len())
                .italic()
                .size(style.small)
                .color(theme::rose().love),
        );
    }
    let view = look.view;
    let mut line = rich(content, spans)
        .key(view.key(&format!("chat-line-{}", message.id.as_str())))
        .w_full()
        .font(style.text)
        .color(body)
        .selectable(true);
    if pressable {
        let (channel, id) = (message.channel_id.to_string(), message.id.to_string());
        line =
            links
                .into_iter()
                .fold(line, El::link)
                .on_link(move |s: &mut Shell, link: &str, _| {
                    let s = s.stream_mut();
                    open_link(s, view, &channel, &id, link)
                });
    }
    if !titles.is_empty() {
        line = line.description(titles.join(", "));
    }
    let line = badge_icons.into_iter().fold(line, |line, (at, pixels)| {
        line.inline_icon(at, InlineIcon::image(pixels).size(style.badge).gap(0.0))
    });
    // Emotes come sized for the standard emote height; they scale with the text and the saved emote size.
    let scale = style.emote / appearance::EMOTE;
    let line = inline.into_iter().fold(line, |line, (at, pixels, width)| {
        line.inline_icon(at, InlineIcon::image(pixels).size(width * scale).gap(2.0))
    });
    match &message.reply {
        Some(reply) => col()
            .w_full()
            .gap(1.0)
            .child(reply_line(message, reply, pressable, look))
            .child(line),
        None => line,
    }
}

/// Whether `part` is the `@name` Twitch puts at the start of a reply, naming the person replied to.
fn names_parent(part: &TwitchMessagePart, reply: &Reply) -> bool {
    let TwitchMessagePart::Mention { text, .. } = part else {
        return false;
    };
    let named = text.trim().trim_start_matches('@');
    reply
        .login
        .as_deref()
        .is_some_and(|login| named.eq_ignore_ascii_case(login))
        || named.eq_ignore_ascii_case(reply.name.as_str())
}

/// A reply's text without the leading `@name`, which the line above it already shows (as Chatterino does).
fn reply_body(message: &TwitchChatMessage) -> Cow<'_, [TwitchMessagePart]> {
    let Some(reply) = &message.reply else {
        return Cow::Borrowed(&message.parts);
    };
    let Some((first, rest)) = message.parts.split_first() else {
        return Cow::Borrowed(&message.parts);
    };
    if !names_parent(first, reply) {
        return Cow::Borrowed(&message.parts);
    }
    let mut kept = rest.to_vec();
    if let Some(TwitchMessagePart::Text { text }) = kept.first() {
        let trimmed = text.trim_start();
        if trimmed.is_empty() {
            kept.remove(0);
        } else if let Ok(text) = TwitchMessagePartText::try_from(trimmed) {
            kept[0] = TwitchMessagePart::Text { text };
        }
    }
    // A reply that is only the mention keeps it, so the line is never empty.
    if kept.is_empty() {
        return Cow::Borrowed(&message.parts);
    }
    Cow::Owned(kept)
}

/// The quiet line above a reply: an arrow, who it replies to (opening their card) and the start of what they wrote.
fn reply_line(message: &TwitchChatMessage, reply: &Reply, pressable: bool, look: &Look) -> El {
    let (style, palette) = (&look.style, &look.style.palette);
    let mut content = String::from("Replying to ");
    let mut spans = vec![Span::new(0, content.len()).color(palette.faint)];
    let start = content.len();
    content.push('@');
    content.push_str(reply.name.as_str());
    let name_range = start..content.len();
    spans.push(Span::new(start, content.len()).color(palette.muted).bold());
    if let Some(text) = reply.text.as_deref().filter(|text| !text.trim().is_empty()) {
        let start = content.len();
        content.push_str(": ");
        // One line: newlines in the parent never break it.
        content.push_str(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        spans.push(Span::new(start, content.len()).color(palette.faint));
    }
    let view = look.view;
    let mut words = rich(content, spans)
        .key(view.key(&format!("chat-reply-{}", message.id.as_str())))
        .font(TextStyle {
            size: style.small,
            line_height: (style.small * 1.3).round(),
            ..style.text
        })
        .color(palette.faint)
        .truncate()
        .grow(1.0)
        .min_w(0.0);
    if pressable && let Some(user_id) = &reply.user_id {
        let login = reply.login.as_deref().map_or_else(
            || reply.name.to_ascii_lowercase(),
            |login| login.to_string(),
        );
        let link = format!("mention:{}:{login}", user_id.as_str());
        let (channel, id) = (message.channel_id.to_string(), message.id.to_string());
        words = words
            .link(
                Link::new(name_range, link)
                    .role("button")
                    .label(format!("Open {}'s card", reply.name.as_str()))
                    .hover(LinkPaint::new().underline(palette.muted)),
            )
            .on_link(move |s: &mut Shell, link: &str, _| {
                let s = s.stream_mut();
                open_link(s, view, &channel, &id, link)
            });
    }
    row()
        .w_full()
        .gap(4.0)
        .center_y()
        .child(icon(&icons::REPLY, style.small).color(palette.faint))
        .child(words)
}

/// A message Twitch deleted, as someone who does not moderate the channel sees it: the name, and nothing of the text.
fn removed_line(message: &TwitchChatMessage, look: &Look) -> El {
    let (style, palette) = (&look.style, &look.style.palette);
    let mut content = String::new();
    let mut spans = Vec::new();
    if let Some(time) = &look.time {
        content.push_str(time);
        content.push_str("  ");
        spans.push(
            Span::new(0, content.len())
                .color(palette.faint)
                .size(style.small),
        );
    }
    let start = content.len();
    content.push_str(message.name.as_str());
    let name = Span::new(start, content.len()).color(palette.name(name_color(message)));
    spans.push(if style.bold_names { name.bold() } else { name });
    content.push_str(": ");
    let start = content.len();
    content.push_str("message deleted");
    spans.push(
        Span::new(start, content.len())
            .italic()
            .color(palette.faint),
    );
    rich(content, spans)
        .key(look.view.key(&format!("chat-line-{}", message.id.as_str())))
        .w_full()
        .font(style.text)
        .color(palette.muted)
}

/// Following the newest message, or paused because this person scrolled up in `channel` when it had received `at`
/// messages. Hovering never pauses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Follow {
    #[default]
    Live,
    Paused {
        channel: String,
        at: i64,
    },
}

/// Messages `channel` received since `view` paused there; `None` while following.
pub(super) fn paused(s: &State, view: ChatView, channel: &str) -> Option<usize> {
    let Follow::Paused { channel: held, at } = &s.chat.view(view).follow else {
        return None;
    };
    if held != channel {
        return None;
    }
    let received = s
        .chat
        .snapshots
        .get(channel)
        .map_or(*at, |snapshot| snapshot.received_count);
    Some(usize::try_from(received.saturating_sub(*at)).unwrap_or(0))
}

/// Whether any view is paused in `channel`, so its earlier rows stay.
pub(super) fn paused_anywhere(s: &State, channel: &str) -> bool {
    ChatView::ALL
        .into_iter()
        .any(|view| paused(s, view, channel).is_some())
}

/// `view`'s list reports whether it shows its newest message: scrolling up pauses, reaching the end follows again.
fn at_bottom(s: &mut State, view: ChatView, channel: &str, at: bool) {
    if at {
        s.chat.view_mut(view).follow = Follow::Live;
        // Another view still reading back in this channel keeps its earlier rows.
        if !paused_anywhere(s, channel) {
            history::rest(s, channel);
        }
    } else if paused(s, view, channel).is_none() {
        let received = s
            .chat
            .snapshots
            .get(channel)
            .map_or(0, |snapshot| snapshot.received_count);
        s.chat.view_mut(view).follow = Follow::Paused {
            channel: channel.to_string(),
            at: received,
        };
    }
}

/// Back to the newest message in `view`, following again.
pub(super) fn resume(s: &mut State, view: ChatView, tx: &mut Tx) {
    s.chat.view_mut(view).follow = Follow::Live;
    tx.scroll_to_bottom(view.key(LIST));
}

/// Keys while `view`'s list has focus: End or Ctrl+End jump to the newest message; Escape puts a picked message
/// down.
fn list_key(s: &mut State, view: ChatView, event: &KeyEvent, tx: &mut Tx) -> bool {
    let pane = s.chat.view_mut(view);
    match event.key {
        Key::End => {
            resume(s, view, tx);
            true
        }
        Key::Escape if pane.picked.is_some() || pane.confirm_ban.is_some() => {
            pane.picked = None;
            pane.confirm_ban = None;
            true
        }
        _ => false,
    }
}

/// The list's key: the scroll viewport that follows the newest message.
const LIST: &str = "chat-messages";
/// A pin from a message's actions lasts five minutes, as the user card's first choice.
const PIN_SECONDS: u32 = 300;
/// A timeout from a message's actions.
const TIMEOUT_SECONDS: u32 = 600;

/// What a message's floating actions in `view` offer: reply, copy, and where this person moderates, the actions
/// Twitch permits.
fn actions_bar(
    s: &State,
    k: &Kit,
    view: ChatView,
    message: &TwitchChatMessage,
    moderating: Option<&str>,
) -> El {
    let id = message.id.to_string();
    let small = |glyph: &'static rune::Icon, label: &str| {
        IconButton::new(glyph)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .label(label)
            .help(label)
    };
    let mut bar = row()
        .key(view.key("chat-actions"))
        .gap(2.0)
        .padding(1.0)
        .radius(8.0)
        .center_y()
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak);
    bar = k.elevate(bar, &k.elevation.floating);
    if s.chat.view(view).confirm_ban.as_deref() == Some(id.as_str())
        && let Some(channel) = moderating
    {
        let (channel, user) = (channel.to_string(), message.user_id.to_string());
        return bar
            .px(6.0)
            .gap(6.0)
            .child(
                text(format!("Ban {}?", message.name.as_str()))
                    .font(k.ty.small_medium)
                    .color(k.c.text_base),
            )
            .child(
                Button::new("Ban")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .disabled(s.moderation.busy)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        let pane = s.chat.view_mut(view);
                        pane.confirm_ban = None;
                        pane.picked = None;
                        moderation::act(
                            s,
                            &channel,
                            json!({ "kind": "ban", "userId": user, "reason": "" }),
                        );
                    })
                    .build(k)
                    .key(view.key("chat-action-ban-confirm")),
            )
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        s.chat.view_mut(view).confirm_ban = None
                    })
                    .build(k)
                    .key(view.key("chat-action-ban-cancel")),
            );
    }
    if message.notice.is_none() {
        let reply = (id.clone(), message.name.to_string());
        bar = bar.child(
            small(&icons::REPLY, "Reply")
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    let pane = s.chat.view_mut(view);
                    pane.reply = Some(reply.clone());
                    pane.picked = None;
                    tx.focus(view.key("chat-composer"), false);
                })
                .build(k)
                .key(view.key("chat-action-reply")),
        );
    }
    let copied = message.text.to_string();
    let card = (message.channel_id.to_string(), id.clone());
    bar = bar
        .child(
            small(k.glyph.copy, "Copy text")
                .on_press_tx(move |_: &mut Shell, tx| tx.copy(copied.clone()))
                .build(k)
                .key(view.key("chat-action-copy")),
        )
        .child(
            small(&icons::USERS, "User card")
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    open_link(s, view, &card.0, &card.1, NAME_LINK)
                })
                .build(k)
                .key(view.key("chat-user")),
        );
    let Some(channel) = moderating else {
        return bar;
    };
    let user = message.user_id.to_string();
    let mut offered: Vec<(&'static rune::Icon, &str, &str, Action, Value)> = Vec::new();
    if message.notice.is_none() {
        offered.push((
            &icons::PIN,
            "Pin",
            "pin",
            Action::Pin,
            json!({ "kind": "pin", "messageId": id, "duration": { "kind": "seconds", "seconds": PIN_SECONDS } }),
        ));
        offered.push((
            &icons::TRASH,
            "Delete",
            "delete",
            Action::Delete,
            json!({ "kind": "delete", "messageId": id }),
        ));
    }
    offered.push((
        &icons::CLOCK,
        "Timeout 10m",
        "timeout",
        Action::Timeout,
        json!({ "kind": "timeout", "userId": user, "seconds": TIMEOUT_SECONDS, "reason": "" }),
    ));
    for (glyph, label, name, action, command) in offered {
        if !moderation::permits(s, channel, action) {
            continue;
        }
        let channel = channel.to_string();
        bar = bar.child(
            small(glyph, label)
                .disabled(s.moderation.busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.view_mut(view).picked = None;
                    moderation::act(s, &channel, command.clone());
                })
                .build(k)
                .key(view.key(&format!("chat-action-{name}"))),
        );
    }
    if moderation::permits(s, channel, Action::Ban) {
        bar = bar.child(
            small(&icons::BAN, "Ban")
                .disabled(s.moderation.busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.view_mut(view).confirm_ban = Some(id.clone())
                })
                .build(k)
                .key(view.key("chat-action-ban")),
        );
    }
    bar
}

/// The glyph a notice row leads with.
fn notice_glyph(notice: &Notice) -> &'static rune::Icon {
    match notice {
        Notice::Announcement { .. } => &icons::MEGAPHONE,
        Notice::Sub { .. }
        | Notice::Resub { .. }
        | Notice::PrimePaidUpgrade { .. }
        | Notice::GiftPaidUpgrade { .. } => &icons::STAR,
        Notice::SubGift { .. }
        | Notice::CommunitySubGift { .. }
        | Notice::PayItForward { .. }
        | Notice::GiftedDropsSummary { .. } => &icons::GIFT,
        Notice::Raid { .. } | Notice::Unraid { .. } => &icons::ROCKET,
        Notice::BitsBadgeTier { .. } => &icons::GEM,
        Notice::CharityDonation { .. } => &icons::HEART,
        Notice::WatchStreak { .. } => &icons::FLAME,
        Notice::Modiversary { .. } => &icons::SHIELD,
        Notice::Other { .. } => &icons::SPARKLES,
    }
}

/// Twitch's sentence for a notice, and its accent: announcements by their colour, raids in gold, the rest in iris.
fn notice_parts(notice: &Notice) -> (&str, Color) {
    let r = theme::rose();
    match notice {
        Notice::Announcement { color, system } => (
            system.as_str(),
            match color {
                AnnouncementColor::Blue => r.foam,
                AnnouncementColor::Green => r.pine,
                AnnouncementColor::Orange => r.gold,
                AnnouncementColor::Purple => r.iris,
                AnnouncementColor::Primary => r.rose,
            },
        ),
        Notice::Raid { system } | Notice::Unraid { system } => (system.as_str(), r.gold),
        Notice::Sub { system }
        | Notice::Resub { system }
        | Notice::SubGift { system }
        | Notice::CommunitySubGift { system }
        | Notice::GiftPaidUpgrade { system }
        | Notice::PrimePaidUpgrade { system }
        | Notice::PayItForward { system }
        | Notice::BitsBadgeTier { system }
        | Notice::CharityDonation { system }
        | Notice::WatchStreak { system }
        | Notice::Modiversary { system }
        | Notice::GiftedDropsSummary { system }
        | Notice::Other { system } => (system.as_str(), r.iris),
    }
}

/// A notice's header: its glyph and Twitch's sentence (or "Announcement"), small and in the notice's accent.
fn notice_head(k: &Kit, style: &LineStyle, notice: &Notice, name: &str) -> El {
    let (system, accent) = notice_parts(notice);
    let copy = match notice {
        Notice::Announcement { .. } => "Announcement".to_string(),
        _ if system.trim().is_empty() => name.to_string(),
        _ => system.trim().to_string(),
    };
    row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(icon(notice_glyph(notice), style.small + 3.0).color(accent))
        .child(
            text(copy)
                .wrap()
                .grow(1.0)
                .shrink()
                .font(TextStyle {
                    size: style.small,
                    line_height: 0.0,
                    family: style.text.family,
                    ..k.ty.small_medium
                })
                .color(match notice {
                    Notice::Announcement { .. } => accent,
                    _ => style.palette.text,
                }),
        )
}

/// A drawn moderation row in `view`: its glyph and sentence, small and faint.
fn moderation_row(
    k: &Kit,
    view: ChatView,
    style: &LineStyle,
    line: &Moderation,
    look_time: Option<String>,
) -> El {
    let glyph: &'static rune::Icon = match line {
        Moderation::Ban { .. } => &icons::BAN,
        Moderation::Timeout { .. } | Moderation::ClearUser { .. } => &icons::CLOCK,
        Moderation::Clear { .. } | Moderation::Delete { .. } => &icons::ERASER,
    };
    let copy = match look_time {
        Some(time) => format!("{time}  {}", feed::sentence(line)),
        None => feed::sentence(line),
    };
    row()
        .key(view.key(&format!("chat-mod-row-{}", feed::line_id(line))))
        .w_full()
        .px(6.0)
        .py(3.0)
        .gap(6.0)
        .center_y()
        .child(icon(glyph, style.small + 1.0).color(style.palette.faint))
        .child(
            text(copy)
                .key(view.key(&format!("chat-mod-{}", feed::line_id(line))))
                .wrap()
                .grow(1.0)
                .shrink()
                .font(TextStyle {
                    size: style.small,
                    line_height: 0.0,
                    family: style.text.family,
                    ..k.ty.small
                })
                .color(style.palette.faint),
        )
}

/// What the list knows while drawing: the view and its channel, whether this person moderates it, the rules and
/// display settings, the owner's identity for mentions, and whether rows answer the pointer (a preview's do not).
struct Ctx<'a> {
    view: ChatView,
    channel: &'a str,
    moderating: Option<&'a str>,
    rules: Rules,
    appearance: &'a ChatPreferencesAppearance,
    style: LineStyle,
    rows: Rows,
    owner: Option<(&'a str, &'a str)>,
    /// Whether animated emotes play; rows with them watch whether they are on screen only then.
    motion: Motion,
    interactive: bool,
}

impl<'a> Ctx<'a> {
    fn new(
        s: &'a State,
        k: &Kit,
        preferences: &'a ChatPreferences,
        view: ChatView,
        channel: &'a str,
        moderating: Option<&'a str>,
    ) -> Self {
        let appearance = preferences
            .appearance
            .as_ref()
            .unwrap_or_else(|| appearance::defaults());
        Self {
            view,
            channel,
            moderating,
            rules: Rules::new(preferences),
            appearance,
            style: LineStyle::of(appearance, &s.chat.settings.fonts, k),
            rows: Rows::of(appearance),
            owner: owner(s),
            interactive: true,
            motion: emotes::motion(s),
        }
    }

    fn time(&self, at: &str) -> Option<String> {
        let appearance = self.appearance;
        let twelve = matches!(appearance.clock, Clock::X12h);
        timestamp(at, twelve, appearance.timestamp_seconds).filter(|_| appearance.timestamps)
    }

    /// Moderators see what Twitch deleted unless they turned that off.
    fn reveals_deleted(&self) -> bool {
        self.moderating.is_some() && self.appearance.show_deleted
    }

    /// The list's background, which the "New messages" label sits on.
    fn background(&self, k: &Kit) -> Color {
        self.style.palette.background.unwrap_or(k.c.layer_01)
    }
}

/// One message row: its marks, accent bar and tint (or every other row's tint, by `ordinal`), the line, and its
/// floating actions while hovered or picked.
fn message_row(
    s: &State,
    k: &Kit,
    cx: &Ctx,
    message: &TwitchChatMessage,
    removed: Removed,
    ordinal: i64,
) -> Option<El> {
    let class = cx.rules.classify(message, cx.owner);
    if class == Class::Hidden {
        return None;
    }
    let reveal = cx.reveals_deleted();
    if removed == Removed::Cleared && !reveal {
        return None;
    }
    let view = cx.view;
    let look = Look {
        time: cx.time(message.received_at.as_str()),
        deleted: removed != Removed::No,
        style: cx.style,
        view,
    };
    let message_id = message.id.to_string();
    let mark = match class {
        Class::Shown(mark) => mark,
        Class::Dimmed | Class::Hidden => None,
    };
    let accent = match &message.notice {
        Some(notice) => Some(notice_parts(notice).1),
        None => mark.map(Mark::color),
    };
    let badges = if cx.appearance.badges {
        message_badges(s.chat.badges.get(cx.channel), message)
    } else {
        Vec::new()
    };
    let line = if look.deleted && !reveal {
        removed_line(message, &look)
    } else {
        line_with(
            k,
            &s.images,
            s.chat.emotes.set(cx.channel),
            message,
            &badges,
            cx.interactive,
            &look,
        )
    };
    let mut body = col().w_full().gap(2.0).grow(1.0).shrink();
    if let Some(label) = mark
        .and_then(Mark::label)
        .filter(|_| message.notice.is_none())
    {
        body = body.child(
            text(label)
                .font(TextStyle {
                    size: cx.style.small,
                    line_height: 0.0,
                    family: cx.style.text.family,
                    ..k.ty.small_medium
                })
                .color(mark.map_or(cx.style.palette.muted, Mark::color)),
        );
    }
    match &message.notice {
        Some(notice) => {
            body = body.child(notice_head(k, &cx.style, notice, message.name.as_str()));
            if !message.text.trim().is_empty() {
                body = body.child(line);
            }
        }
        None => body = body.child(line),
    }
    let pane = s.chat.view(view);
    let hovered = cx.interactive && pane.hover.as_deref() == Some(message_id.as_str());
    let picked = cx.interactive && pane.picked.as_deref() == Some(message_id.as_str());
    let mut item = row()
        .key(view.key(&format!("chat-row-{message_id}")))
        .w_full()
        .px(6.0)
        .py(cx.rows.pad)
        .gap(6.0)
        .items_stretch()
        .radius(6.0)
        .role("listitem");
    if cx.rows.alternating && ordinal % 2 == 1 {
        item = item.fill(cx.style.palette.alternate);
    }
    if let Some(accent) = accent {
        item = item
            .fill(k.alpha(accent, if message.notice.is_some() { 0.08 } else { 0.10 }))
            .child(el().w(2.0).radius(1.0).fill(accent));
    }
    item = item.child(body);
    if class == Class::Dimmed {
        item = item.opacity(0.45);
    }
    if !cx.interactive {
        return Some(item);
    }
    let (hover_id, press_id) = (message_id.clone(), message_id.clone());
    item = item
        .focusable(true)
        .on_hover_change(move |s: &mut Shell, inside, _| {
            let s = s.stream_mut();
            let pane = s.chat.view_mut(view);
            if inside {
                pane.hover = Some(hover_id.clone());
            } else if pane.hover.as_deref() == Some(hover_id.as_str()) {
                pane.hover = None;
            }
        })
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            let pane = s.chat.view_mut(view);
            pane.confirm_ban = None;
            pane.picked = if pane.picked.as_deref() == Some(press_id.as_str()) {
                None
            } else {
                Some(press_id.clone())
            };
        });
    item = if picked {
        item.fill(k.c.layer_02)
    } else {
        k.interactive(item)
    };
    // Actions float over the line's top right, inside its row (so the pointer on them still hovers this message), and
    // showing them never moves the list.
    // A picked message keeps its actions; the pointer shows them elsewhere only while nothing is picked.
    // Animated emotes play only while their row is on screen.
    if cx.motion == Motion::Play && !(look.deleted && !reveal) {
        let keys = emotes::animated_images(s.chat.emotes.set(cx.channel), &message.parts);
        if !keys.is_empty() {
            item = item.child(emotes::watcher(
                &view.key(&format!("chat-{message_id}")),
                Where::Chat(cx.channel.to_string()),
                keys,
            ));
        }
    }
    let shows = picked || (hovered && pane.picked.is_none());
    if shows && !(look.deleted && !reveal) {
        item = item.child(actions_bar(s, k, view, message, cx.moderating).pin(
            None,
            Some(0.0),
            Some(4.0),
            None,
        ));
    }
    Some(item)
}

/// The "Chat paused" pill over `view`'s list bottom: new messages since, and a jump back to them.
fn paused_pill(k: &Kit, view: ChatView, new: usize) -> El {
    let copy = match new {
        0 => "Chat paused".to_string(),
        1 => "Chat paused · 1 new message".to_string(),
        n => format!("Chat paused · {n} new messages"),
    };
    let pill = row()
        .key(view.key("chat-resume"))
        .gap(6.0)
        .px(12.0)
        .py(6.0)
        .radius(999.0)
        .center_y()
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak)
        .role("button")
        .label("Jump to the newest message")
        .child(icon(&icons::ARROW_DOWN, 14.0).color(theme::rose().rose))
        .child(text(copy).font(k.ty.small_medium).color(k.c.text_base))
        .on_press_tx(move |s: &mut Shell, tx| {
            let s = s.stream_mut();
            resume(s, view, tx)
        });
    row()
        .w_full()
        .justify_center()
        .pin(Some(0.0), None, Some(0.0), Some(10.0))
        .child(k.elevate(k.interactive(pill), &k.elevation.floating))
}

/// The owner's Twitch user ID and login, for mentions: the channel listed as their own.
fn owner(s: &State) -> Option<(&str, &str)> {
    s.chat
        .channels
        .iter()
        .find(|channel| matches!(channel.kind, OwnerChatChannelKind::Own))
        .map(|channel| (channel.user_id.as_str(), channel.login.as_str()))
}

/// The kept messages `view` draws for channel `id` with the moderation beside them, newest last. It follows the
/// newest message until scrolled up; while paused it keeps every row it drew and a pill counts what arrived since.
pub(super) fn message_list(
    s: &State,
    k: &Kit,
    view: ChatView,
    id: &str,
    moderating: Option<&str>,
) -> El {
    let page = &s.chat;
    let preferences = settings::preferences(s);
    let cx = Ctx::new(s, k, preferences, view, id, moderating);
    let new = paused(s, view, id);
    let channel = id.to_string();
    let mut list = col()
        .key(view.key(LIST))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .pt(8.0)
        .pb(if new.is_some() { 48.0 } else { 8.0 })
        .gap(cx.rows.gap)
        .role("list")
        .label("Chat messages");
    // Rune fades in rows a list gains; with fading off they land at once.
    if !cx.appearance.fade_in {
        list = list.instant_changes();
    }
    let history = page.history.get(id);
    let earlier = history.map_or(0, History::len);
    let loaded = history.map_or(0, |history| history.loaded.len());
    match page.snapshots.get(id) {
        Some(snapshot)
            if !snapshot.messages.is_empty() || !snapshot.moderation.is_empty() || earlier > 0 =>
        {
            // Earlier rows (read from the service, then live ones the kept window let go of) above the kept ones.
            let rows: Vec<&TwitchChatMessage> = history
                .into_iter()
                .flat_map(History::rows)
                .chain(snapshot.messages.iter())
                .collect();
            let entries = feed::entries(rows.iter().copied(), &snapshot.moderation);
            // While paused, rows that arrived since are drawn too, so the row being read stays put; scrolling back
            // draws more above (`reveal`).
            let reveal = history.map_or(0, |history| history.reveal);
            let skip = entries
                .len()
                .saturating_sub(SHOWN + new.unwrap_or(0) + reveal)
                .min(entries.len());
            let mark = divider::after(s, id);
            let mut placer = Placer::new(
                mark.as_ref(),
                snapshot.messages.iter().map(|message| message.id.as_str()),
            );
            // Every message's place among all this channel received, so alternating rows keep their tint as the list
            // moves on.
            let first = snapshot
                .received_count
                .saturating_sub(i64::try_from(snapshot.messages.len() + earlier).unwrap_or(0));
            let mut ordinal = first;
            let mut drawn = 0usize;
            let mut index = 0usize;
            let mut drawn_loaded = false;
            let mut earlier_line = false;
            let mut anchor: Option<String> = None;
            let mut body: Vec<El> = Vec::new();
            for (position, entry) in entries.iter().enumerate() {
                let shown = position >= skip;
                match entry {
                    Entry::Message(message, removed) => {
                        let row_index = index;
                        index += 1;
                        ordinal += 1;
                        let row = shown
                            .then(|| message_row(s, k, &cx, message, *removed, ordinal))
                            .flatten();
                        // The "New messages" line marks live messages only.
                        let above = row_index >= earlier
                            && placer.above(message.id.as_str(), row.is_some());
                        if let Some(mut row) = row {
                            if anchor.is_none() {
                                anchor =
                                    Some(view.key(&format!("chat-row-{}", message.id.as_str())));
                            }
                            if cx.rows.separators && drawn > 0 {
                                body.push(separator(&cx));
                            }
                            if row_index < loaded {
                                drawn_loaded = true;
                            }
                            if above {
                                row = row.child(divider::line(
                                    k,
                                    view,
                                    cx.rows.gap,
                                    cx.background(k),
                                ));
                            } else if row_index >= loaded && drawn_loaded && !earlier_line {
                                earlier_line = true;
                                row = row.child(divider::earlier(
                                    k,
                                    view,
                                    cx.rows.gap,
                                    cx.background(k),
                                ));
                            }
                            body.push(row);
                            drawn += 1;
                        }
                    }
                    Entry::Moderation(line) if shown => {
                        if cx.rows.separators && drawn > 0 {
                            body.push(separator(&cx));
                        }
                        body.push(moderation_row(
                            k,
                            view,
                            &cx.style,
                            line,
                            cx.time(feed::at(line)),
                        ));
                        drawn += 1;
                    }
                    Entry::Moderation(_) => {}
                }
            }
            list = list
                .child(history::top_row(s, k, view, id, skip, anchor))
                .children(body);
        }
        // A channel's tab shows at once; until the reader has joined it, its chat says so.
        Some(snapshot) if snapshot.state == TwitchChatState::Connecting => {
            list = list.child(ui::caption(k, "Connecting to chat…").px(6.0))
        }
        // Nothing yet: earlier messages are read at once.
        Some(_) => {
            list = list
                .child(history::top_row(s, k, view, id, 0, None))
                .child(ui::caption(k, "Welcome to the chat room!").px(6.0))
        }
        None => list = list.child(ui::caption(k, "Connecting to chat…").px(6.0)),
    }
    let list = list
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor()
        .on_at_bottom(move |s: &mut Shell, at| {
            let s = s.stream_mut();
            at_bottom(s, view, &channel, at)
        })
        .on_key(move |s: &mut Shell, event: &KeyEvent, tx: &mut Tx| {
            let s = s.stream_mut();
            list_key(s, view, event, tx)
        });
    let mut feed = col()
        .key(view.key("chat-feed"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(list);
    if let Some(background) = cx.style.palette.background {
        feed = feed.fill(background);
    }
    if let Some(new) = new {
        feed = feed.child(paused_pill(k, view, new));
    }
    feed
}

/// A hairline between rows, when the saved appearance asks for them.
fn separator(cx: &Ctx) -> El {
    row()
        .w_full()
        .h(1.0)
        .px(6.0)
        .child(row().w_full().h(1.0).fill(cx.style.palette.border))
}

/// Sample rows drawn exactly as the list draws them with the saved appearance, answering nothing: the appearance
/// settings' live preview.
pub(super) fn preview(s: &State, k: &Kit, channel: &str, messages: &[TwitchChatMessage]) -> El {
    let preferences = settings::preferences(s);
    let mut cx = Ctx::new(s, k, preferences, ChatView::Main, channel, None);
    cx.interactive = false;
    let mut list = col()
        .key("chat-appearance-preview")
        .w_full()
        .padding(8.0)
        .gap(cx.rows.gap)
        .radius(8.0)
        .border(1.0, k.c.border_weak)
        .fill(cx.background(k));
    for (index, message) in messages.iter().enumerate() {
        if cx.rows.separators && index > 0 {
            list = list.child(separator(&cx));
        }
        let ordinal = i64::try_from(index).unwrap_or(0);
        if let Some(row) = message_row(s, k, &cx, message, Removed::No, ordinal) {
            list = list.child(row);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{EPOCH, channel, frame, message};
    use super::super::{apply, receive};
    use super::*;
    use crate::service::chat::ChatEvent;
    use crate::service::client::ServiceError;
    use serde_json::json;

    fn badge_calls(s: &State) -> Vec<String> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some(call.path.clone()),
                _ => None,
            })
            .filter(|path| path.starts_with("/api/chat/badges/"))
            .collect()
    }

    fn badged(badges: serde_json::Value) -> TwitchChatMessage {
        let mut value = message("a", "hi");
        value["badges"] = badges;
        serde_json::from_value(value).expect("message")
    }

    fn full(channel: &str, messages: serde_json::Value) -> ChatEvent {
        frame(json!({ "kind": "full", "snapshot": {
            "channelId": channel, "epoch": EPOCH, "revision": 1, "receivedCount": 1, "retainedBytes": 10,
            "state": "live", "gaps": 0, "messages": messages
        }}))
    }

    #[test]
    fn asks_for_a_channels_badges_once_and_again_only_after_a_failure() {
        let mut s = State::default();
        apply(
            &mut s,
            ChatEvent::Channels(vec![
                channel("1001", "sampleviewer", "own"),
                channel("4004", "membera", "joined"),
            ]),
        );
        assert!(
            badge_calls(&s).is_empty(),
            "art waits for the channel's chat"
        );
        for _ in 0..2 {
            apply(&mut s, full("1001", json!([])));
            apply(&mut s, full("4004", json!([])));
        }
        assert_eq!(
            badge_calls(&s),
            vec!["/api/chat/badges/1001", "/api/chat/badges/4004"]
        );
        assert!(
            s.commands
                .sent
                .iter()
                .all(|command| matches!(command, Command::Call(call) if call.purpose.local()))
        );
        receive(
            &mut s,
            Purpose::Badges("4004".into()),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert_eq!(s.chat.badges.get("4004"), Some(&BadgeArt::Failed));
        // A reconnect's full frames ask again for the failed channel only.
        apply(&mut s, full("1001", json!([])));
        apply(&mut s, full("4004", json!([])));
        assert_eq!(
            badge_calls(&s).len(),
            3,
            "only the failed channel is asked again"
        );
        // A channel no longer listed forgets its art, and a late answer for it is dropped.
        apply(
            &mut s,
            ChatEvent::Channels(vec![channel("1001", "sampleviewer", "own")]),
        );
        receive(
            &mut s,
            Purpose::Badges("4004".into()),
            Ok(json!({ "badges": [], "unavailable": [] })),
        );
        assert!(!s.chat.badges.contains_key("4004"));
    }

    #[test]
    fn draws_the_first_three_of_a_messages_own_badges_that_have_art_in_order() {
        let mut s = State::default();
        let message = badged(json!([
            { "setId": "moderator", "version": "1" },
            { "setId": "subscriber", "version": "6" },
            { "setId": "subscriber", "version": "12" },
            { "setId": "vip", "version": "1" }
        ]));
        apply(
            &mut s,
            ChatEvent::Channels(vec![channel("1001", "sampleviewer", "own")]),
        );
        apply(
            &mut s,
            full(
                "1001",
                json!([serde_json::to_value(&message).expect("value")]),
            ),
        );
        let art = |name: &str| format!("https://static-cdn.jtvnw.net/badges/v1/{name}/2");
        // The service already put the channel's subscriber version over the global one.
        receive(
            &mut s,
            Purpose::Badges("1001".into()),
            Ok(json!({ "badges": [
                { "setId": "subscriber", "version": "12", "title": "1-Year Subscriber", "imageUrl": art("channel-sub") },
                { "setId": "moderator", "version": "1", "title": "Moderator", "imageUrl": art("moderator") },
                { "setId": "vip", "version": "1", "title": "VIP", "imageUrl": art("vip") },
                { "setId": "partner", "version": "1", "title": "Verified", "imageUrl": art("partner") }
            ], "unavailable": [] })),
        );
        let shown: Vec<&str> = message_badges(s.chat.badges.get("1001"), &message)
            .into_iter()
            .map(|badge| badge.title.as_str())
            .collect();
        // Subscriber 6 has no art, so nothing stands in for it; VIP is fourth and stays undrawn.
        assert_eq!(shown, vec!["Moderator", "1-Year Subscriber"]);
        assert!(message_badges(None, &message).is_empty());
        assert!(message_badges(Some(&BadgeArt::Loading), &message).is_empty());

        // Once art arrives, images are asked for only for the badges shown messages draw, and only once.
        apply(
            &mut s,
            full(
                "1001",
                json!([serde_json::to_value(&message).expect("value")]),
            ),
        );
        let fetched: Vec<String> = s
            .commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::FetchImage(url) => Some(url.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(fetched, vec![art("moderator"), art("channel-sub")]);
    }

    fn reply_to(parts: serde_json::Value) -> TwitchChatMessage {
        let mut value = message("r1", "text");
        value["parts"] = parts;
        value["reply"] = json!({
            "messageId": "p1", "userId": "6006", "name": "Ankshiz", "login": "ankshiz",
            "text": "Batman Catwoman GIF\nby Respective"
        });
        serde_json::from_value(value).expect("reply")
    }

    fn texts(parts: &[TwitchMessagePart]) -> Vec<String> {
        parts
            .iter()
            .map(|part| match part {
                TwitchMessagePart::Text { text }
                | TwitchMessagePart::Literal { text }
                | TwitchMessagePart::Mention { text, .. }
                | TwitchMessagePart::Emote { text, .. } => text.to_string(),
            })
            .collect()
    }

    #[test]
    fn a_reply_drops_the_leading_mention_of_whom_it_replies_to() {
        let reply = reply_to(json!([
            { "kind": "mention", "userId": "6006", "text": "@Ankshiz" },
            { "kind": "text", "text": " so good" }
        ]));
        assert_eq!(texts(&reply_body(&reply)), vec!["so good"]);
        // Someone else named first stays, and a reply that is only the mention keeps it.
        let other = reply_to(json!([
            { "kind": "mention", "userId": "7007", "text": "@Someone" },
            { "kind": "text", "text": " look" }
        ]));
        assert_eq!(texts(&reply_body(&other)), vec!["@Someone", " look"]);
        let only = reply_to(json!([{ "kind": "mention", "userId": "6006", "text": "@ankshiz" }]));
        assert_eq!(texts(&reply_body(&only)), vec!["@ankshiz"]);
    }

    #[test]
    fn a_reply_shows_whom_it_replies_to_and_their_words_on_one_line_above_it() {
        let reply = reply_to(json!([
            { "kind": "mention", "userId": "6006", "text": "@Ankshiz" },
            { "kind": "text", "text": " so good" }
        ]));
        let mut rt = rune::Runtime::new(
            reply,
            |message: &TwitchChatMessage, _| {
                line_with(
                    theme::kit(),
                    &Images::default(),
                    None,
                    message,
                    &[],
                    false,
                    &Look::default(),
                )
            },
            (800.0, 200.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let shown: Vec<String> = rt
            .elements()
            .into_iter()
            .filter_map(|element| element.text)
            .collect();
        assert!(
            shown
                .iter()
                .any(|text| text == "Replying to @Ankshiz: Batman Catwoman GIF by Respective"),
            "{shown:?}"
        );
        assert!(
            shown.iter().any(|text| text.ends_with("Viewer: so good")),
            "{shown:?}"
        );
    }

    #[test]
    fn writes_times_on_either_clock() {
        let at = "2026-11-10T00:05:09.000Z";
        assert_eq!(timestamp(at, false, false).as_deref(), Some("00:05"));
        assert_eq!(timestamp(at, true, false).as_deref(), Some("12:05"));
        // A one-digit hour is padded with a figure space, so every time is as wide as the next (with tabular digits).
        assert_eq!(
            timestamp("2026-11-10T13:05:09.000Z", true, true).as_deref(),
            Some("\u{2007}1:05:09")
        );
        let widths: std::collections::HashSet<usize> = (0..24)
            .filter_map(|hour| timestamp(&format!("2026-11-10T{hour:02}:05:09.000Z"), true, false))
            .map(|time| time.chars().count())
            .collect();
        assert_eq!(widths.len(), 1, "every hour writes as many characters");
        assert_eq!(
            timestamp("2026-11-10T12:00:00Z", true, false).as_deref(),
            Some("12:00")
        );
        assert_eq!(timestamp("unparsed", false, false), None);
    }

    #[test]
    fn counts_what_arrived_while_paused_in_that_channel_only() {
        let mut s = State::default();
        apply(
            &mut s,
            ChatEvent::Channels(vec![
                channel("1001", "sampleviewer", "own"),
                channel("4004", "membera", "joined"),
            ]),
        );
        apply(&mut s, full("1001", json!([message("a", "hi")])));
        assert_eq!(
            paused(&s, crate::app::pages::chat::ChatView::Main, "1001"),
            None
        );
        at_bottom(
            &mut s,
            crate::app::pages::chat::ChatView::Main,
            "1001",
            false,
        );
        assert_eq!(
            paused(&s, crate::app::pages::chat::ChatView::Main, "1001"),
            Some(0)
        );
        apply(
            &mut s,
            frame(json!({
                "kind": "delta", "channelId": "1001", "epoch": EPOCH, "baseRevision": 1, "revision": 2,
                "receivedCount": 4, "retainedBytes": 20, "state": "live", "gaps": 0,
                "added": [message("b", "x"), message("c", "y"), message("d", "z")], "removed": []
            })),
        );
        assert_eq!(
            paused(&s, crate::app::pages::chat::ChatView::Main, "1001"),
            Some(3)
        );
        // Scrolling further up keeps the first pause's count; another channel is not paused.
        at_bottom(
            &mut s,
            crate::app::pages::chat::ChatView::Main,
            "1001",
            false,
        );
        assert_eq!(
            paused(&s, crate::app::pages::chat::ChatView::Main, "1001"),
            Some(3)
        );
        assert_eq!(
            paused(&s, crate::app::pages::chat::ChatView::Main, "4004"),
            None
        );
        at_bottom(
            &mut s,
            crate::app::pages::chat::ChatView::Main,
            "1001",
            true,
        );
        assert_eq!(s.chat.main.follow, Follow::Live);
    }

    mod view {
        use super::super::super::test_support::{
            actions, frame, key, message, press, press_at, scene, settle,
        };
        use super::super::{Follow, LIST};
        use crate::StreamState;
        use crate::app::pages::chat::apply;
        use ghost_kernel::Shell;
        use rune::{Key, Runtime};
        use serde_json::json;

        /// What the element keyed `key` shows.
        fn text_of(rt: &Runtime<Shell>, key: &str) -> Option<String> {
            rt.elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .and_then(|element| element.text)
        }

        #[test]
        fn the_user_card_opens_from_an_earlier_message_as_from_a_live_one() {
            let mut rt = scene("chat-history");
            let earlier = rt
                .state
                .stream()
                .chat
                .history
                .get("1001")
                .and_then(|history| history.rows().next().cloned())
                .expect("an earlier row");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.picked = Some(earlier.id.to_string())
            });
            settle(&mut rt);
            press(&mut rt, "chat-user");
            assert_eq!(
                rt.state
                    .stream()
                    .moderation
                    .user
                    .as_ref()
                    .map(|card| card.user_id.as_str()),
                Some(earlier.user_id.as_str())
            );
            assert!(rt.find("mod-user").is_some(), "the card shows");
            assert!(
                !rt.elements().iter().any(|element| element
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains("has not written"))),
                "its messages include the earlier one"
            );
        }

        #[test]
        fn scrolling_up_pauses_hovering_does_not_and_the_pill_jumps_back() {
            let mut rt = scene("chat-paused");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.follow = Follow::Live
            });
            settle(&mut rt);
            let ([x, y, w, h], _) = rt.presented(LIST).expect("list");
            // The pointer resting on a line never pauses.
            rt.pointer_move(x + w / 2.0, y + h / 2.0);
            settle(&mut rt);
            assert_eq!(rt.state.stream().chat.main.follow, Follow::Live);
            assert!(rt.find("chat-resume").is_none());
            // A positive delta moves the content down, showing older messages.
            rt.wheel(x + w / 2.0, y + h / 2.0, 400.0);
            settle(&mut rt);
            assert!(
                matches!(&rt.state.stream().chat.main.follow, Follow::Paused { channel, .. } if channel == "1001"),
                "scrolled up: {:?}",
                rt.state.stream().chat.main.follow
            );
            assert!(rt.find("chat-resume").is_some());
            rt.update(|s, _| { let s = s.stream_mut();
                apply(
                    s,
                    frame(json!({
                        "kind": "delta", "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000002",
                        "baseRevision": 9, "revision": 10, "receivedCount": 42, "retainedBytes": 20, "state": "live",
                        "gaps": 0, "added": [message("n1", "new"), message("n2", "newer")], "removed": []
                    })),
                )
            });
            settle(&mut rt);
            assert!(
                rt.elements()
                    .iter()
                    .any(|element| element.text.as_deref() == Some("Chat paused · 2 new messages"))
            );
            press(&mut rt, "chat-resume");
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(rt.state.stream().chat.main.follow, Follow::Live);
            assert!(rt.find("chat-resume").is_none());
        }

        #[test]
        fn pruning_old_messages_while_paused_keeps_the_read_line_still() {
            let mut rt = scene("chat-paused");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.follow = Follow::Live
            });
            settle(&mut rt);
            let ([_, y, _, h], _) = rt.presented(LIST).expect("list");
            // Scrolled up and come to rest (a headless wheel stays "in a gesture" with no platform phases to end it).
            rt.update(|_, tx| tx.scroll_to_instant(LIST, 0.0, 300.0));
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
            assert!(matches!(
                rt.state.stream().chat.main.follow,
                Follow::Paused { .. }
            ));
            let read = (10..40)
                .map(|index| format!("chat-row-p{index}"))
                .find(|key| {
                    rt.presented(key)
                        .is_some_and(|([_, top, _, _], _)| top > y + 40.0 && top < y + h - 80.0)
                })
                .expect("a line on screen");
            let ([_, before, _, _], _) = rt.presented(&read).expect("read line");
            rt.update(|s, _| { let s = s.stream_mut();
                apply(
                    s,
                    frame(json!({
                        "kind": "delta", "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000002",
                        "baseRevision": 9, "revision": 10, "receivedCount": 43, "retainedBytes": 20, "state": "live",
                        "gaps": 0, "added": [message("n1", "a"), message("n2", "b"), message("n3", "c")],
                        "removed": ["p0", "p1", "p2"]
                    })),
                )
            });
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            let ([_, after, _, _], _) = rt.presented(&read).expect("read line");
            assert!(
                (after - before).abs() < 1.0,
                "{read} moved from {before} to {after}"
            );
        }

        #[test]
        fn hovering_offers_only_what_twitch_permits_and_ban_asks_first() {
            // A viewer in the channel: reply, copy and the card, nothing that moderates.
            let mut rt = scene("chat");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.hover = Some("b".into())
            });
            settle(&mut rt);
            for shown in ["chat-action-reply", "chat-action-copy", "chat-user"] {
                assert!(rt.find(shown).is_some(), "{shown}");
            }
            for hidden in [
                "chat-action-pin",
                "chat-action-delete",
                "chat-action-timeout",
                "chat-action-ban",
            ] {
                assert!(rt.find(hidden).is_none(), "{hidden}");
            }
            press(&mut rt, "chat-action-reply");
            assert_eq!(
                rt.state.stream().chat.main.reply,
                Some(("b".into(), "MemberA".into()))
            );

            // The broadcaster: every quick action, each sent as Twitch's own command.
            let mut rt = scene("chat-hover");
            press(&mut rt, "chat-action-ban");
            assert!(
                actions(&rt).is_empty(),
                "nothing is banned before confirming"
            );
            press(&mut rt, "chat-action-ban-cancel");
            assert!(rt.find("chat-action-ban-confirm").is_none());
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.hover = Some("b".into())
            });
            settle(&mut rt);
            press(&mut rt, "chat-action-ban");
            press(&mut rt, "chat-action-ban-confirm");
            assert_eq!(
                actions(&rt),
                vec![json!({ "kind": "ban", "userId": "4004", "reason": "" })]
            );
            for (button, sent) in [
                (
                    "chat-action-timeout",
                    json!({ "kind": "timeout", "userId": "4004", "seconds": 600, "reason": "" }),
                ),
                (
                    "chat-action-delete",
                    json!({ "kind": "delete", "messageId": "b" }),
                ),
                (
                    "chat-action-pin",
                    json!({ "kind": "pin", "messageId": "b", "duration": { "kind": "seconds", "seconds": 300 } }),
                ),
            ] {
                let mut rt = scene("chat-hover");
                press(&mut rt, button);
                assert_eq!(actions(&rt), vec![sent], "{button}");
            }
            // Picked from the keyboard (Enter on a line), the actions stay with it; Escape puts it down.
            let mut rt = scene("chat-hover");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.hover = None;
                s.chat.main.picked = Some("a".into());
            });
            settle(&mut rt);
            assert!(rt.find("chat-action-timeout").is_some());
            press(&mut rt, "chat-row-a");
            assert_eq!(rt.state.stream().chat.main.picked, None);
        }

        #[test]
        fn deleted_messages_read_to_moderators_and_show_as_deleted_to_viewers() {
            let mut rt = scene("chat-kinds");
            let shown = text_of(&rt, "chat-line-k9").expect("deleted line");
            assert!(
                shown.contains("buy followers cheap") && shown.ends_with("deleted"),
                "{shown}"
            );
            assert_eq!(
                text_of(&rt, "chat-mod-l3")
                    .map(|line| line.ends_with("Spammer was timed out for 10m by CrewMod: spam")),
                Some(true)
            );
            assert!(
                rt.find("chat-mod-l2").is_none(),
                "the timeout explains the cleared messages"
            );
            // Turning deleted messages off hides their text from a moderator too.
            rt.update(|s, _| { let s = s.stream_mut();
                crate::app::pages::chat::receive(
                    s,
                    crate::app::pages::chat::Purpose::Settings(
                        crate::app::pages::chat::settings::Purpose::Preferences,
                    ),
                    Ok(json!({ "revision": 1, "preferences": { "appearance": { "showDeleted": false } } })),
                )
            });
            settle(&mut rt);
            assert_eq!(
                text_of(&rt, "chat-line-k9").as_deref(),
                Some("12:01  Spammer: message deleted")
            );

            // Someone who does not moderate sees that a message was deleted, never what it said.
            let mut rt = scene("chat-kinds");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.moderation.snapshots.clear()
            });
            settle(&mut rt);
            assert_eq!(
                text_of(&rt, "chat-line-k9").as_deref(),
                Some("12:01  Spammer: message deleted")
            );
            assert!(rt.find("chat-row-k9").is_some());
            key(&mut rt, Key::Escape);
        }

        /// The animated scene with the app's emote frame hook, stepped a second.
        fn animated() -> Runtime<Shell> {
            let mut rt = scene("chat-emotes-animated");
            rt.poll = Some(|s, clock, tx| {
                crate::app::pages::chat::emotes::animate(s.stream_mut(), clock, tx)
            });
            settle(&mut rt);
            rt
        }

        const CAT: &str = "https://cdn.7tv.app/emote/catJAM/2x.webp";

        /// The frames catJAM shows over `steps` frames of a sixtieth of a second.
        fn frames_shown(
            rt: &mut Runtime<Shell>,
            steps: usize,
        ) -> std::collections::BTreeSet<usize> {
            (0..steps)
                .filter_map(|_| {
                    rt.frame(1.0 / 60.0);
                    rt.state.stream().images.animations.shown(CAT)
                })
                .collect()
        }

        #[test]
        fn emotes_on_rows_on_screen_play_and_stop_when_chat_is_not_shown() {
            let mut rt = animated();
            assert!(rt.state.stream().images.animations.is_watched("chat-e1"));
            assert!(
                frames_shown(&mut rt, 60).len() > 4,
                "catJAM plays its frames"
            );
            // Another page: chat is not on screen, so nothing steps.
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.page = crate::app::state::Page::Home
            });
            settle(&mut rt);
            let held = rt.state.stream().images.animations.shown(CAT);
            assert_eq!(
                frames_shown(&mut rt, 60).into_iter().collect::<Vec<_>>(),
                held.into_iter().collect::<Vec<_>>()
            );
            assert!(!rt.state.stream().images.animations.is_watched("chat-e1"));
        }

        #[test]
        fn rows_scrolled_off_screen_stop_watching_their_emotes() {
            let mut rt = animated();
            assert!(rt.state.stream().images.animations.is_watched("chat-e1"));
            // Enough new lines to push the first rows out of the list, which follows the newest.
            let added: Vec<_> = (0..80)
                .map(|index| message(&format!("n{index}"), "words"))
                .collect();
            rt.update(|s, _| { let s = s.stream_mut();
                apply(
                    s,
                    frame(json!({
                        "kind": "delta", "channelId": "1001", "epoch": "00000000-0000-4000-8000-000000000001",
                        "baseRevision": 10, "revision": 11, "receivedCount": 86, "retainedBytes": 2000,
                        "state": "live", "gaps": 0, "added": added, "removed": []
                    })),
                )
            });
            for _ in 0..90 {
                rt.frame(1.0 / 60.0);
            }
            assert!(
                !rt.state.stream().images.animations.is_watched("chat-e1"),
                "off screen"
            );
            let held = rt.state.stream().images.animations.shown(CAT);
            assert_eq!(
                frames_shown(&mut rt, 40).into_iter().collect::<Vec<_>>(),
                held.into_iter().collect::<Vec<_>>()
            );
        }

        #[test]
        fn animated_emotes_off_or_reduced_motion_show_first_frames() {
            for reduced in [false, true] {
                let mut rt = animated();
                let _ = frames_shown(&mut rt, 20);
                rt.update(|s, _| { let s = s.stream_mut();
                    if reduced {
                        s.chat.emotes.reduced_motion.set(true);
                    } else {
                        crate::app::pages::chat::receive(
                            s,
                            crate::app::pages::chat::Purpose::Settings(
                                crate::app::pages::chat::settings::Purpose::Preferences,
                            ),
                            Ok(json!({ "revision": 1, "preferences": { "appearance": { "animatedEmotes": false } } })),
                        )
                    }
                });
                // The window sets reduced motion from the system each view; hold it for this test.
                rt.state.stream().chat.emotes.reduced_motion.set(reduced);
                let shown = (0..40)
                    .filter_map(|_| {
                        rt.state.stream().chat.emotes.reduced_motion.set(reduced);
                        rt.frame(1.0 / 60.0);
                        rt.state.stream().images.animations.shown(CAT)
                    })
                    .collect::<std::collections::BTreeSet<_>>();
                assert_eq!(
                    shown.into_iter().collect::<Vec<_>>(),
                    vec![0],
                    "reduced: {reduced}"
                );
            }
        }

        #[test]
        fn names_and_the_user_action_open_the_user_card_and_escape_closes_it() {
            let mut rt = scene("chat");
            let ([x, y, _, h], _) = rt.presented("chat-line-a").expect("line");
            // "12:00  " then the name: press within the name's glyphs.
            press_at(&mut rt, x + 62.0, y + h / 2.0);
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
            key(&mut rt, Key::Escape);
            assert!(rt.state.stream().moderation.user.is_none());
            assert!(rt.find("mod-user").is_none());

            // Picking a message offers the card to viewers too.
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.main.picked = Some("b".into())
            });
            settle(&mut rt);
            press(&mut rt, "chat-user");
            assert_eq!(
                rt.state
                    .stream()
                    .moderation
                    .user
                    .as_ref()
                    .map(|card| card.login.as_str()),
                Some("membera")
            );
            assert!(rt.find("mod-user-messages").is_some());
            assert!(rt.find("mod-user-ban").is_none(), "no actions for a viewer");
        }
    }
}
