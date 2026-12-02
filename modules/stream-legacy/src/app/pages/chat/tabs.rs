//! Channel tabs: this person's channel, then each joined workspace's, then the channels they added (in their saved
//! order). Each tab shows its avatar (or initial), a ring while live, an unread dot and a count of mentions of this
//! person since it last showed. Added channels are dragged to reorder (saved with `PUT /api/chat/monitored/order`) and
//! removed from their close button or context menu; the "+" tab adds one by login. Selection stays on this device.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{
    Cursor, El, Key, KeyEvent, Phase, PointerPress, ScrollSpec, SurfaceFit, TextEdit, col, el, row,
    text,
};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, MenuItem, Placement,
    Popover, TextInput, context_menu,
};
use serde_json::{Value, json};
use stream_contract::{
    OwnerChatChannel, OwnerChatChannelKind, OwnerChatChannelReader, OwnerChatMonitored,
    TwitchChatFrame, TwitchChatMessage, TwitchMessagePart,
};

use super::header::{self, HeaderMenu, Purpose};
use super::{ChatView, fallback_color, shown};
use crate::app::pages::moderation;
use crate::app::state::State;
use crate::app::{icons, theme, ui};
use crate::service::chat::ChatEvent;
use crate::service::client::{Method, ServiceError, parse};

/// The service's sanity bound on added channels (`chatWorkspaceLimits.channels`), when it has not said. It is not the
/// EventSub budget: channels past that are read over IRC.
const LIMIT: usize = 500;

/// Messages and mentions of this person that arrived in a channel while it was not on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unread {
    pub messages: u32,
    pub mentions: u32,
}

/// This person as chat names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Me {
    pub id: String,
    pub login: String,
}

impl Me {
    /// This person: the owner of the first channel, their own.
    pub fn of(s: &State) -> Option<Me> {
        s.chat
            .channels
            .iter()
            .find(|channel| channel.kind == OwnerChatChannelKind::Own)
            .map(|channel| Me {
                id: channel.user_id.to_string(),
                login: channel.login.to_lowercase(),
            })
    }
}

/// Whether `message` names this person: a mention, a reply to them, or their login as a word.
pub fn mentions(message: &TwitchChatMessage, me: &Me) -> bool {
    let tagged = message.parts.iter().any(|part| {
        matches!(part, TwitchMessagePart::Mention { user_id, .. } if user_id.as_str() == me.id)
    });
    let replied = message
        .reply
        .as_ref()
        .and_then(|reply| reply.user_id.as_ref())
        .is_some_and(|user| user.as_str() == me.id);
    let named = message
        .text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| word.eq_ignore_ascii_case(&me.login));
    tagged || replied || named
}

impl Unread {
    /// Counts `messages`, leaving out this person's own.
    pub fn add(&mut self, messages: &[TwitchChatMessage], me: &Me) {
        for message in messages
            .iter()
            .filter(|message| message.user_id.as_str() != me.id)
        {
            self.messages = self.messages.saturating_add(1);
            if mentions(message, me) {
                self.mentions = self.mentions.saturating_add(1);
            }
        }
    }
}

/// Counts what a chat event adds to a channel that is not on screen. Full frames (on connecting and every reconnect)
/// count nothing: they repeat history.
pub(super) fn count(s: &mut State, event: &ChatEvent) {
    let ChatEvent::Frame(frame) = event else {
        return;
    };
    let TwitchChatFrame::Delta {
        added, channel_id, ..
    } = frame.as_ref()
    else {
        return;
    };
    let channel = channel_id.to_string();
    let on_screen = header::showing(s, &channel);
    let Some(me) = Me::of(s).filter(|_| !on_screen && !added.is_empty()) else {
        return;
    };
    s.chat
        .header
        .unread
        .entry(channel)
        .or_default()
        .add(added, &me);
}

pub(crate) fn channel_label(channel: &OwnerChatChannel) -> String {
    match channel.kind {
        OwnerChatChannelKind::Own => format!("{} (you)", channel.login),
        OwnerChatChannelKind::Joined | OwnerChatChannelKind::Monitored => channel.login.clone(),
    }
}

/// The "+" tab's field.
#[derive(Default)]
pub struct AddTab {
    pub login: TextEdit,
    pub sending: bool,
    pub error: Option<String>,
}

/// An added channel's tab being dragged: how far the pointer moved, and where it would land among the added tabs.
#[derive(Clone, Debug, PartialEq)]
pub struct TabDrag {
    pub channel: String,
    pub dx: f32,
    pub target: Option<usize>,
}

/// Shows `channel`, clearing what it had unread.
pub fn select(s: &mut State, channel: &str) {
    s.chat.main.menu = None;
    if s.chat
        .channels
        .iter()
        .all(|known| known.user_id.as_str() != channel)
    {
        return;
    }
    s.chat.selected = Some(channel.to_string());
    s.chat.main.picked = None;
    s.chat.header.unread.remove(channel);
    let polling = s.chat.tools == Some(ChatView::Main);
    moderation::load(s, channel, polling);
}

/// A typed Twitch login, as Twitch spells logins: 1–25 letters, digits or underscores, lower case.
pub fn validate(typed: &str) -> Result<String, String> {
    let login = typed.trim().trim_start_matches('@').to_lowercase();
    if login.is_empty() {
        return Err("Type a Twitch username.".into());
    }
    if login.len() > 25
        || !login
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err("Twitch usernames are 1–25 letters, numbers or underscores.".into());
    }
    Ok(login)
}

fn added(s: &State) -> usize {
    s.chat
        .channels
        .iter()
        .filter(|channel| channel.kind == OwnerChatChannelKind::Monitored)
        .count()
}

fn limit(s: &State) -> usize {
    match &s.chat.settings.monitored {
        Some(Ok(monitored)) => usize::try_from(monitored.limit.get()).unwrap_or(LIMIT),
        _ => LIMIT,
    }
}

fn add(s: &mut State) {
    if s.chat.header.add.sending {
        return;
    }
    let login = match validate(&s.chat.header.add.login.text) {
        Ok(login) => login,
        Err(message) => {
            s.chat.header.add.error = Some(message);
            return;
        }
    };
    if let Some(known) = s
        .chat
        .channels
        .iter()
        .find(|channel| channel.login == login)
    {
        let id = known.user_id.to_string();
        s.chat.header.add = AddTab::default();
        select(s, &id);
        return;
    }
    if added(s) >= limit(s) {
        s.chat.header.add.error = Some(format!(
            "You have added {} channels, the most chat follows. Remove one first.",
            limit(s)
        ));
        return;
    }
    s.chat.header.add.sending = true;
    s.chat.header.add.error = None;
    header::call(
        s,
        Purpose::Monitor,
        Method::Post,
        "/api/chat/monitored".into(),
        Some(json!({ "login": login })),
    );
}

/// Removes an added channel. Its saved logs stay until deleted in the chat settings.
pub fn remove(s: &mut State, channel: &str) {
    s.chat.main.menu = None;
    if s.chat.header.busy {
        return;
    }
    s.chat.header.busy = true;
    s.chat.header.error = None;
    header::call(
        s,
        Purpose::Unmonitor(channel.to_string()),
        Method::Delete,
        format!("/api/chat/monitored/{}", ui::encode(channel)),
        None,
    );
}

/// The added channels' IDs in tab order.
fn order(channels: &[OwnerChatChannel]) -> Vec<String> {
    channels
        .iter()
        .filter(|channel| channel.kind == OwnerChatChannelKind::Monitored)
        .map(|channel| channel.user_id.to_string())
        .collect()
}

/// Where a dragged tab would land with the pointer at `x`: before the first other added tab whose middle is right of
/// it.
pub fn drop_index(rects: &[(String, [f32; 4])], order: &[String], dragged: &str, x: f32) -> usize {
    order
        .iter()
        .filter(|id| id.as_str() != dragged)
        .filter_map(|id| rects.iter().find(|(known, _)| known == id))
        .filter(|(_, rect)| x > rect[0] + rect[2] / 2.0)
        .count()
}

/// Moves added channel `id` before the `index`-th other added channel. Its new order, when anything moved.
pub fn place(channels: &mut Vec<OwnerChatChannel>, id: &str, index: usize) -> Option<Vec<String>> {
    let before = order(channels);
    let from = channels.iter().position(|channel| {
        channel.user_id.as_str() == id && channel.kind == OwnerChatChannelKind::Monitored
    })?;
    let moved = channels.remove(from);
    let first = channels
        .iter()
        .position(|channel| channel.kind == OwnerChatChannelKind::Monitored)
        .unwrap_or(channels.len());
    let at = (first + index).min(channels.len());
    channels.insert(at, moved);
    let after = order(channels);
    (after != before).then_some(after)
}

/// Puts the tabs back in `before` order (a reorder the service refused).
fn restore(channels: &mut [OwnerChatChannel], before: &[String]) {
    let rank = |channel: &OwnerChatChannel| {
        before
            .iter()
            .position(|id| id == channel.user_id.as_str())
            .unwrap_or(usize::MAX)
    };
    let first = channels
        .iter()
        .position(|channel| channel.kind == OwnerChatChannelKind::Monitored)
        .unwrap_or(channels.len());
    channels[first..].sort_by_key(rank);
}

/// Drops `id` at `index` among the added tabs and saves the order; the tabs move at once and move back if refused.
pub fn reorder(s: &mut State, id: &str, index: usize) {
    if s.chat.header.busy {
        return;
    }
    let before = order(&s.chat.channels);
    if let Some(after) = place(&mut s.chat.channels, id, index) {
        s.chat.header.busy = true;
        s.chat.header.error = None;
        header::call(
            s,
            Purpose::Reorder { before },
            Method::Put,
            "/api/chat/monitored/order".into(),
            Some(json!({ "channelIds": after })),
        );
    }
}

fn drag_step(s: &mut State, id: &str, phase: Phase, cancelled: bool, x: f32, dx: f32) {
    match phase {
        Phase::Down => {
            s.chat.header.drag = Some(TabDrag {
                channel: id.to_string(),
                dx: 0.0,
                target: None,
            })
        }
        Phase::Move => {
            let order = order(&s.chat.channels);
            let target = drop_index(&s.chat.header.rects, &order, id, x);
            if let Some(drag) = s.chat.header.drag.as_mut() {
                drag.dx = dx;
                if dx.abs() > 4.0 {
                    drag.target = Some(target);
                }
            }
        }
        Phase::Up => {
            let target = s.chat.header.drag.take().and_then(|drag| drag.target);
            if let Some(index) = target.filter(|_| !cancelled) {
                reorder(s, id, index);
            }
        }
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Monitor => {
            s.chat.header.add.sending = false;
            match parse::<OwnerChatMonitored>(result) {
                Ok(monitored) => {
                    let login = validate(&s.chat.header.add.login.text).ok();
                    let newest = monitored
                        .channels
                        .iter()
                        .find(|channel| {
                            channel.login.as_ref().map(|known| known.as_str()) == login.as_deref()
                        })
                        .map(|channel| channel.user_id.to_string());
                    s.chat.settings.monitored = Some(Ok(monitored));
                    s.chat.header.add = AddTab::default();
                    s.chat.main.menu = None;
                    // The tab appears when the chat stream lists it; until then the shown channel stays.
                    if let Some(id) = newest {
                        s.chat.selected = Some(id);
                    }
                }
                Err(error) => s.chat.header.add.error = Some(error.message()),
            }
        }
        Purpose::Unmonitor(id) => {
            s.chat.header.busy = false;
            match parse::<OwnerChatMonitored>(result) {
                Ok(monitored) => {
                    s.chat.settings.monitored = Some(Ok(monitored));
                    s.chat.header.unread.remove(&id);
                    if s.chat.selected.as_deref() == Some(id.as_str()) {
                        s.chat.selected = None;
                    }
                }
                Err(error) => s.chat.header.error = Some(error.message()),
            }
        }
        Purpose::Reorder { before } => {
            s.chat.header.busy = false;
            match parse::<OwnerChatMonitored>(result) {
                Ok(monitored) => s.chat.settings.monitored = Some(Ok(monitored)),
                Err(error) => {
                    restore(&mut s.chat.channels, &before);
                    s.chat.header.error = Some(error.message());
                }
            }
        }
        _ => {}
    }
}

/// A round avatar `size` points wide: the profile image once loaded, else the login's initial in its colour.
pub fn avatar(s: &State, k: &Kit, channel: &OwnerChatChannel, size: f32) -> El {
    let id = channel.user_id.as_str();
    let pixels = s
        .chat
        .header
        .status
        .get(id)
        .and_then(|status| status.avatar_url.as_ref())
        .and_then(|url| s.images.pixels(url));
    match pixels {
        Some(pixels) => el()
            .w(size)
            .h(size)
            .radius(size / 2.0)
            .clip_soft(0.0)
            .pixels_fit(&pixels, SurfaceFit::Fill),
        None => {
            let tone = fallback_color(id);
            let initial: String = channel
                .login
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase())
                .into_iter()
                .collect();
            row()
                .w(size)
                .h(size)
                .radius(size / 2.0)
                .fill(k.alpha(tone, 0.22))
                .center()
                .child(text(initial).font(k.ty.small_medium).color(tone))
        }
    }
}

/// What a tab says when hovered: the channel, whether it is live, and what is unread.
fn describe(s: &State, channel: &OwnerChatChannel) -> String {
    let id = channel.user_id.as_str();
    let mut parts = vec![match channel.kind {
        OwnerChatChannelKind::Own => format!("{} · your channel", channel.login),
        OwnerChatChannelKind::Joined => format!("{} · a workspace you joined", channel.login),
        OwnerChatChannelKind::Monitored => format!("{} · drag to reorder", channel.login),
    }];
    if let Some(live) = s
        .chat
        .header
        .status
        .get(id)
        .and_then(|status| status.live.as_ref())
    {
        parts.push(format!(
            "Live with {} viewers: {}",
            crate::app::pages::home::grouped(live.viewers),
            live.title.as_str()
        ));
    }
    if let Some(reader) = reader(channel) {
        parts.push(format!("Read over {reader}"));
    }
    if let Some(unread) = s.chat.header.unread.get(id) {
        match unread.mentions {
            0 => parts.push(format!("{} new", unread.messages)),
            1 => parts.push("1 mention".into()),
            mentions => parts.push(format!("{mentions} mentions")),
        }
    }
    parts.join("\n")
}

fn tab(s: &State, k: &Kit, layer: &mut Vec<El>, channel: &OwnerChatChannel, selected: bool) -> El {
    let r = theme::rose();
    let id = channel.user_id.to_string();
    let header = &s.chat.header;
    let live = header
        .status
        .get(&id)
        .is_some_and(|status| status.live.is_some());
    let unread = header.unread.get(&id).copied().unwrap_or_default();
    let monitored = channel.kind == OwnerChatChannelKind::Monitored;
    let dragging = header.drag.as_ref().filter(|drag| drag.channel == id);
    let mut face = avatar(s, k, channel, 18.0);
    if live {
        face = row()
            .w(22.0)
            .h(22.0)
            .radius(11.0)
            .border(1.5, r.love)
            .center()
            .child(face);
    }
    let mut body = row()
        .key(format!("chat-tab-{id}"))
        .h(30.0)
        .pl(6.0)
        .pr(if monitored { 2.0 } else { 8.0 })
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .hover_group_focus()
        .help(describe(s, channel))
        .child(face);
    body = if selected {
        body.fill(k.c.layer_02)
    } else {
        body.hover(k.alpha(k.c.layer_02, 0.6))
    };
    if selected || !s.chat.main.compact() {
        body = body.child(
            text(channel.login.clone())
                .font(if selected { k.ty.ui_medium } else { k.ty.ui })
                .color(if selected {
                    k.c.text_base
                } else {
                    k.c.text_muted
                }),
        );
    }
    if unread.mentions > 0 {
        let label = if unread.mentions > 99 {
            "99+".to_string()
        } else {
            unread.mentions.to_string()
        };
        body = body.child(
            row()
                .key(format!("chat-tab-mentions-{id}"))
                .h(16.0)
                .min_w(16.0)
                .px(5.0)
                .radius(8.0)
                .fill(r.love)
                .center()
                .child(text(label).font(k.ty.small_medium).color(r.base)),
        );
    } else if unread.messages > 0 {
        body = body.child(
            row()
                .key(format!("chat-tab-unread-{id}"))
                .w(6.0)
                .h(6.0)
                .radius(3.0)
                .fill(r.iris),
        );
    }
    let pick = id.clone();
    body = body.on_press_tx(move |s: &mut Shell, tx| {
        let s = s.stream_mut();
        select(s, &pick);
        tx.scroll_into_view(format!("chat-tab-{pick}"));
    });
    if monitored {
        let gone = id.clone();
        body = body.child(
            IconButton::new(&rune_kit::glyphs::CLOSE)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label(format!("Remove {}", channel.login))
                .help("Remove this channel")
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    remove(s, &gone)
                })
                .build(k)
                .key(format!("chat-tab-close-{id}"))
                .group_opacity(if selected { 1.0 } else { 0.0 }, 1.0),
        );
        let measured = id.clone();
        let dragged = id.clone();
        body = body
            .cursor(if dragging.is_some() {
                Cursor::Grabbing
            } else {
                Cursor::Pointer
            })
            .on_layout_tx(move |s: &mut Shell, rect, tx| {
                let s = s.stream_mut();
                tx.live_only();
                match s
                    .chat
                    .header
                    .rects
                    .iter_mut()
                    .find(|(known, _)| *known == measured)
                {
                    Some(entry) => entry.1 = rect,
                    None => s.chat.header.rects.push((measured.clone(), rect)),
                }
            })
            .on_drag(move |s: &mut Shell, drag: &mut rune::Drag, _| {
                let s = s.stream_mut();
                drag_step(
                    s,
                    &dragged,
                    drag.phase,
                    drag.cancelled(),
                    drag.window_point()[0],
                    drag.dx,
                )
            });
        let opened = id.clone();
        body = body.on_secondary_press(move |s: &mut Shell, at: PointerPress, _| {
            let s = s.stream_mut();
            s.chat.main.menu = Some(HeaderMenu::Tab {
                channel: opened.clone(),
                at,
            })
        });
        if let Some(drag) = dragging {
            body = k
                .elevate(body.border(1.0, k.c.border_focus), &k.elevation.raised)
                .offset(drag.dx, 0.0)
                .raise();
        }
        let at = match &s.chat.main.menu {
            Some(HeaderMenu::Tab { channel, at }) if *channel == id => Some(*at),
            _ => None,
        };
        let gone = id.clone();
        let url = format!(
            "https://www.twitch.tv/popout/{}/chat?popout=",
            channel.login
        );
        return context_menu(format!("chat-tab-menu-{id}"), body, at)
            .min_width(200.0)
            .on_close(|s: &mut Shell| {
                let s = s.stream_mut();
                s.chat.main.menu = None
            })
            .item(
                MenuItem::new("Open in the browser")
                    .icon(&icons::EXTERNAL)
                    .on_select_tx(move |s: &mut Shell, tx| {
                        let s = s.stream_mut();
                        s.chat.main.menu = None;
                        if tx.open_url(&url).is_err() {
                            s.chat.main.error =
                                Some(format!("Could not open the browser. Visit {url}."));
                        }
                    }),
            )
            .item(
                MenuItem::new("Remove channel")
                    .icon(&icons::TRASH)
                    .danger(true)
                    .on_select(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        remove(s, &gone)
                    }),
            )
            .build(k, layer);
    }
    body
}

/// Where a dragged tab would land.
fn indicator() -> El {
    el().key("chat-tab-drop")
        .w(2.0)
        .h(22.0)
        .radius(1.0)
        .fill(theme::rose().iris)
}

/// The "+" tab and its field.
pub(super) fn add_tab(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let open = s.chat.main.menu == Some(HeaderMenu::Add);
    let full = added(s) >= limit(s);
    let trigger = IconButton::new(&icons::PLUS)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .label("Add a channel")
        .help("Add a channel")
        .expanded(open)
        .on_press(|s: &mut Shell| {
            let s = s.stream_mut();
            s.chat.header.add = AddTab::default();
            s.chat.header.add.login.focused = true;
            header::toggle_menu(s, ChatView::Main, HeaderMenu::Add);
        })
        .build(k)
        .key("chat-tab-add");
    let typed = &s.chat.header.add;
    let field = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            TextInput::new(&typed.login)
                .placeholder(if full {
                    "Remove a channel to add another"
                } else {
                    "Twitch username"
                })
                .label("Channel to add")
                .invalid(typed.error.is_some())
                .disabled(full)
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.header.add.error = None;
                    &mut s.chat.header.add.login
                })
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    add(s)
                })
                .build(k)
                .key("chat-tab-add-login")
                .grow(1.0),
        )
        .child(
            Button::new(if typed.sending { "Adding…" } else { "Add" })
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Regular)
                .disabled(full || typed.sending)
                .on_press(|s: &mut Shell| add(s.stream_mut()))
                .build(k)
                .key("chat-tab-add-submit"),
        );
    let mut popover = Popover::new("chat-tab-add-popover")
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomStart)
        .title("Add a channel")
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.chat.main.menu = None;
            s.chat.header.add = AddTab::default();
        });
    // The kit's description neither wraps nor mutes, so the note, field and count are laid out here, as wide as the
    // field.
    let note = if full {
        format!(
            "You have added {} channels, the most chat follows. Remove one to add another.",
            limit(s)
        )
    } else {
        "Read a channel's chat here with your own sign-in.".to_string()
    };
    let mut body = rune::col()
        .w(ADD_WIDTH)
        .gap(10.0)
        .pb(4.0)
        .child(ui::note(k, note).key("chat-tab-add-note"))
        .child(field);
    if let Some(error) = &typed.error {
        body = body.child(ui::error_text(k, "chat-tab-add-error", error));
    }
    popover = popover.child(body);
    popover.build(k, layer)
}

/// The add popover's content width: rune-kit's popover is at most 320 wide, with 12 of padding each side.
const ADD_WIDTH: f32 = 296.0;

/// The tabs in a row that scrolls sideways with faded edges, then the "+" tab.
pub fn strip(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let current = shown(s).map(|channel| channel.user_id.to_string());
    let drag = s.chat.header.drag.as_ref();
    let target = drag.and_then(|drag| drag.target);
    let dragged = drag.map(|drag| drag.channel.as_str());
    let mut tabs = row().key("chat-tabs-row").gap(2.0).center_y().h(36.0);
    let mut place = 0;
    for channel in &s.chat.channels {
        let id = channel.user_id.as_str();
        if channel.kind == OwnerChatChannelKind::Monitored && Some(id) != dragged {
            if target == Some(place) {
                tabs = tabs.child(indicator());
            }
            place += 1;
        }
        tabs = tabs.child(tab(s, k, layer, channel, current.as_deref() == Some(id)));
    }
    if target == Some(place) {
        tabs = tabs.child(indicator());
    }
    tabs = tabs.child(add_tab(s, k, layer));
    row()
        .key("chat-tabs")
        .min_w(0.0)
        .child(tabs)
        .scroll_x()
        .scroll_edge_fade(20.0)
        .scroll_margin(24.0)
}

/// The quick switcher: what is typed, and which match Enter opens.
#[derive(Default)]
pub struct Switcher {
    pub query: TextEdit,
    pub highlight: usize,
}

/// Opens the switcher with an empty search, or closes it.
pub fn toggle_switcher(s: &mut State) {
    if s.chat.main.menu == Some(HeaderMenu::Switcher) {
        s.chat.main.menu = None;
        return;
    }
    s.chat.header.switcher = Switcher::default();
    s.chat.header.switcher.query.focused = true;
    s.chat.main.menu = Some(HeaderMenu::Switcher);
}

/// The channels whose login holds what is typed (`@` ignored): those it starts first, each group in tab order.
pub fn matches(s: &State) -> Vec<&OwnerChatChannel> {
    let query = s
        .chat
        .header
        .switcher
        .query
        .text
        .trim()
        .trim_start_matches('@')
        .to_lowercase();
    let (mut first, rest): (Vec<_>, Vec<_>) = s
        .chat
        .channels
        .iter()
        .filter(|channel| channel.login.to_lowercase().contains(&query))
        .partition(|channel| channel.login.to_lowercase().starts_with(&query));
    first.extend(rest);
    first
}

/// How the service reads a channel, as the switcher and the tab's tooltip say it.
pub fn reader(channel: &OwnerChatChannel) -> Option<&'static str> {
    match channel.reader? {
        OwnerChatChannelReader::Eventsub => Some("EventSub"),
        OwnerChatChannelReader::Irc => Some("IRC, read-only"),
    }
}

fn pick(s: &mut State, tx: &mut rune::Tx, id: &str) {
    select(s, id);
    tx.scroll_into_view(format!("chat-tab-{id}"));
}

/// The search field's keys: Up and Down move the highlight, Enter opens it, Escape closes.
fn switcher_key(s: &mut State, event: &KeyEvent, tx: &mut rune::Tx) -> bool {
    let count = matches(s).len();
    let switcher = &mut s.chat.header.switcher;
    match event.key {
        Key::Escape => s.chat.main.menu = None,
        Key::Down => switcher.highlight = (switcher.highlight + 1).min(count.saturating_sub(1)),
        Key::Up => switcher.highlight = switcher.highlight.saturating_sub(1),
        Key::Enter => {
            let highlight = switcher.highlight;
            if let Some(id) = matches(s)
                .get(highlight)
                .map(|channel| channel.user_id.to_string())
            {
                pick(s, tx, &id);
            }
        }
        _ => return false,
    }
    true
}

/// Ctrl+K (⌘K on macOS) opens the switcher wherever chat can show, bringing chat up when it is not on screen.
pub fn on_key(s: &mut State, event: &KeyEvent) -> bool {
    if !event.is_command('k') || event.mods.shift || event.mods.alt || s.chat.channels.is_empty() {
        return false;
    }
    if !ChatView::Main.visible(s) {
        s.open(crate::app::state::Page::Chat);
    }
    toggle_switcher(s);
    true
}

/// One match: avatar, login, what is unread, and as a quiet detail whether it is live and how it is read.
fn switcher_row(s: &State, k: &Kit, channel: &OwnerChatChannel, index: usize, current: bool) -> El {
    let id = channel.user_id.to_string();
    let highlighted = s.chat.header.switcher.highlight == index;
    let live = s
        .chat
        .header
        .status
        .get(&id)
        .is_some_and(|status| status.live.is_some());
    let detail: Vec<&str> = [live.then_some("Live"), reader(channel)]
        .into_iter()
        .flatten()
        .collect();
    let mut body = row()
        .key(format!("chat-switch-{id}"))
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .role("option")
        .label(channel_label(channel))
        .child(avatar(s, k, channel, 20.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(channel_label(channel))
                        .font(if current { k.ty.ui_medium } else { k.ty.ui })
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(
                    text(detail.join(" · "))
                        .font(k.ty.small)
                        .color(k.c.text_faint)
                        .truncate(),
                ),
        );
    if let Some(unread) = s.chat.header.unread.get(&id) {
        body = body.child(
            text(if unread.mentions > 0 {
                format!("@{}", unread.mentions)
            } else {
                unread.messages.min(999).to_string()
            })
            .font(k.ty.small_medium)
            .color(if unread.mentions > 0 {
                theme::rose().love
            } else {
                k.c.text_muted
            }),
        );
    }
    body = if highlighted {
        body.fill(k.c.layer_02)
    } else {
        body.hover(k.alpha(k.c.layer_02, 0.6))
    };
    body.on_press_tx(move |s: &mut Shell, tx| {
        let s = s.stream_mut();
        pick(s, tx, &id)
    })
}

/// The switcher's trigger with tabs hidden: the shown channel's avatar and name with a chevron, and a count of unread
/// mentions elsewhere.
fn channel_trigger(s: &State, k: &Kit, open: bool, waiting: u32, help: String) -> El {
    let (face, name) = match shown(s) {
        Some(channel) => (Some(avatar(s, k, channel, 18.0)), channel_label(channel)),
        None => (None, "Channels".to_string()),
    };
    let love = theme::rose().love;
    Button::new(name.clone())
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .expanded(open)
        .help(help)
        .label_with(move |style, color| {
            let mut content = row().gap(6.0).center_y();
            if let Some(face) = face {
                content = content.child(face);
            }
            content = content
                .child(text(name).font(style).color(color).truncate().min_w(0.0))
                .child(rune::icon(&rune_kit::glyphs::CHEVRON_DOWN, 14.0).color(color));
            if waiting > 0 {
                content = content.child(
                    text(format!("@{waiting}"))
                        .font(style)
                        .color(love)
                        .key("chat-channels-mentions"),
                );
            }
            content
        })
        .on_press(|s: &mut Shell| toggle_switcher(s.stream_mut()))
        .build(k)
        .key("chat-channels")
}

/// The quick switcher: every channel, searchable by login, with the shown one marked. At the end of the tabs, or with
/// tabs hidden (`compact`) the header's channel dropdown, naming the shown channel.
pub fn switcher(s: &State, k: &Kit, layer: &mut Vec<El>, compact: bool) -> El {
    let open = s.chat.main.menu == Some(HeaderMenu::Switcher);
    let waiting: u32 = s
        .chat
        .header
        .unread
        .values()
        .map(|unread| unread.mentions)
        .sum();
    let help = if waiting > 0 {
        format!("All channels (Ctrl+K) · {waiting} unread mentions")
    } else {
        "All channels (Ctrl+K)".into()
    };
    let trigger = if compact {
        channel_trigger(s, k, open, waiting, help)
    } else {
        IconButton::new(&rune_kit::glyphs::CHEVRON_DOWN)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .label("All channels")
            .help(help)
            .expanded(open)
            .on_press(|s: &mut Shell| toggle_switcher(s.stream_mut()))
            .build(k)
            .key("chat-channels")
    };
    let mut popover = Popover::new("chat-channels-menu")
        .trigger(trigger)
        .open(open)
        .placement(if compact {
            Placement::BottomStart
        } else {
            Placement::BottomEnd
        })
        .title(format!("{} channels", s.chat.channels.len()))
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.chat.main.menu = None
        });
    if open {
        let current = shown(s).map(|channel| channel.user_id.to_string());
        let found = matches(s);
        let mut list = col()
            .key("chat-channels-list")
            .w_full()
            .gap(2.0)
            .role("listbox");
        if found.is_empty() {
            list = list.child(ui::caption(k, "No channel matches.").px(8.0).py(6.0));
        }
        for (index, channel) in found.iter().enumerate() {
            let here = current.as_deref() == Some(channel.user_id.as_str());
            list = list.child(switcher_row(s, k, channel, index, here));
        }
        let body = rune::col()
            .w(ADD_WIDTH)
            .gap(8.0)
            .pb(4.0)
            .child(
                TextInput::new(&s.chat.header.switcher.query)
                    .placeholder("Find a channel")
                    .label("Find a channel")
                    .leading_icon(&icons::SEARCH)
                    .width(None)
                    .on_edit(|s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut s.chat.header.switcher.query
                    })
                    .on_change(|s: &mut Shell, _| {
                        let s = s.stream_mut();
                        s.chat.header.switcher.highlight = 0
                    })
                    .on_key(|s: &mut Shell, a0, a1| switcher_key(s.stream_mut(), a0, a1))
                    .build(k)
                    .key("chat-channels-search"),
            )
            .child(list.max_h(360.0).min_h(0.0).scroll(ScrollSpec {
                stick_bottom: false,
            }));
        popover = popover.child(body);
    }
    popover.build(k, layer)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{EPOCH, channel, frame, message};
    use super::*;
    use crate::app::state::{Command, Page};
    use serde_json::json;

    fn me() -> Me {
        Me {
            id: "1001".into(),
            login: "sampleviewer".into(),
        }
    }

    fn line(value: serde_json::Value) -> TwitchChatMessage {
        serde_json::from_value(value).expect("message")
    }

    #[test]
    fn mentions_are_tags_replies_and_the_login_as_a_word() {
        let mut tagged = message("a", "@SampleViewer hi");
        tagged["parts"] = json!([{ "kind": "mention", "userId": "1001", "text": "@SampleViewer" }]);
        assert!(mentions(&line(tagged), &me()));
        let mut replied = message("b", "agreed");
        replied["reply"] = json!({ "messageId": "x", "userId": "1001", "name": "SampleViewer" });
        assert!(mentions(&line(replied), &me()));
        assert!(mentions(&line(message("c", "gg sampleviewer!")), &me()));
        assert!(!mentions(
            &line(message("d", "sampleviewerfan here")),
            &me()
        ));
        assert!(!mentions(&line(message("e", "hello chat")), &me()));
    }

    /// The owner's chat on the Chat page, showing their own channel, with two others listed.
    fn listed() -> State {
        let mut s = State {
            page: Page::Chat,
            ..State::default()
        };
        super::super::apply(
            &mut s,
            ChatEvent::Channels(vec![
                channel("1001", "sampleviewer", "own"),
                channel("4004", "membera", "joined"),
                channel("7001", "slotnight", "monitored"),
                channel("7002", "bonusbuys", "monitored"),
                channel("7003", "maxwin", "monitored"),
            ]),
        );
        for id in ["1001", "7001"] {
            super::super::apply(
                &mut s,
                frame(json!({ "kind": "full", "snapshot": {
                    "channelId": id, "epoch": EPOCH, "revision": 1, "receivedCount": 0, "retainedBytes": 0,
                    "state": "live", "gaps": 0, "messages": []
                }})),
            );
        }
        // Full frames ask for badge art; the tests look at what the header sends.
        s.commands.sent.clear();
        s
    }

    fn delta(channel: &str, base: u32, added: serde_json::Value) -> ChatEvent {
        frame(json!({
            "kind": "delta", "channelId": channel, "epoch": EPOCH, "baseRevision": base, "revision": base + 1,
            "receivedCount": 1, "retainedBytes": 10, "state": "live", "gaps": 0, "added": added, "removed": []
        }))
    }

    #[test]
    fn counts_unread_and_mentions_off_screen_and_clears_them_when_shown() {
        let mut s = listed();
        let mut mention = message("m2", "@sampleviewer gl");
        mention["channelId"] = json!("7001");
        mention["parts"] =
            json!([{ "kind": "mention", "userId": "1001", "text": "@sampleviewer" }]);
        let mut plain = message("m1", "hi");
        plain["channelId"] = json!("7001");
        let mut own = message("m3", "thanks");
        own["channelId"] = json!("7001");
        own["userId"] = json!("1001");
        super::super::apply(&mut s, delta("7001", 1, json!([plain, mention, own])));
        assert_eq!(
            s.chat.header.unread.get("7001"),
            Some(&Unread {
                messages: 2,
                mentions: 1
            })
        );
        // The shown channel counts nothing while chat is on screen…
        let mut here = message("h1", "hello");
        here["channelId"] = json!("1001");
        super::super::apply(&mut s, delta("1001", 1, json!([here.clone()])));
        assert!(!s.chat.header.unread.contains_key("1001"));
        // …but does while another page shows.
        s.page = Page::Home;
        here["id"] = json!("h2");
        super::super::apply(&mut s, delta("1001", 2, json!([here])));
        assert_eq!(
            s.chat.header.unread.get("1001").map(|u| u.messages),
            Some(1)
        );

        select(&mut s, "7001");
        assert!(!s.chat.header.unread.contains_key("7001"));
        assert_eq!(s.chat.selected.as_deref(), Some("7001"));
        // The frame hook clears the shown channel once chat is back on screen.
        s.page = Page::Chat;
        s.connection = Some(crate::app::state::Connection::Connected {
            origin: "http://127.0.0.1:3090".into(),
        });
        s.chat.selected = Some("1001".into());
        assert!(header::watch(&mut s));
        assert!(!s.chat.header.unread.contains_key("1001"));
    }

    #[test]
    fn the_frame_hook_reads_status_modes_and_moderation_once_each() {
        let mut s = listed();
        s.connection = Some(crate::app::state::Connection::Connected {
            origin: "http://127.0.0.1:3090".into(),
        });
        header::watch(&mut s);
        header::watch(&mut s);
        let paths: Vec<String> = s
            .commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some(call.path.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            paths,
            vec![
                "/api/chat/status".to_string(),
                "/api/chat/modes/1001".to_string(),
                "/api/moderation/1001".to_string(),
            ]
        );
        // A viewer's snapshot is not re-read; the modes keep polling while the channel shows.
        header::receive(
            &mut s,
            Purpose::Moderation("1001".into()),
            Ok(json!({ "kind": "viewer", "actorId": "1001", "channelId": "1001" })),
        );
        header::receive(
            &mut s,
            Purpose::Modes("1001".into()),
            Ok(
                json!({ "channelId": "1001", "slowSeconds": 30, "followerMinutes": null, "subscribers": false,
                "emotes": false, "unique": false, "fetchedAt": "2026-11-13T12:00:00.000Z" }),
            ),
        );
        let later: Vec<String> = s
            .commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Later { call, .. } => Some(call.path.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(later, vec!["/api/chat/modes/1001".to_string()]);
        // Once chat is off screen, the chain stops.
        s.page = Page::Home;
        header::receive(
            &mut s,
            Purpose::Modes("1001".into()),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(!s.chat.header.modes_polling.contains("1001"));
    }

    #[test]
    fn logins_are_checked_before_anything_is_sent() {
        assert_eq!(validate(" @SlotNight "), Ok("slotnight".into()));
        assert!(validate("").is_err());
        assert!(validate("bad login").is_err());
        assert!(validate(&"a".repeat(26)).is_err());

        let mut s = listed();
        s.chat.header.add.login = TextEdit::new("not a login");
        add(&mut s);
        assert!(s.commands.sent.is_empty());
        assert!(s.chat.header.add.error.is_some());
        // An existing channel is shown rather than added again.
        s.chat.header.add.login = TextEdit::new("MemberA");
        add(&mut s);
        assert_eq!(s.chat.selected.as_deref(), Some("4004"));
        s.chat.header.add.login = TextEdit::new("newchannel");
        add(&mut s);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(
            (call.method, call.path.as_str(), call.body.clone()),
            (
                Method::Post,
                "/api/chat/monitored",
                Some(json!({ "login": "newchannel" }))
            )
        );
        receive(
            &mut s,
            Purpose::Monitor,
            Ok(json!({ "channels": [
                { "userId": "7001", "login": "slotnight", "name": "SlotNight" },
                { "userId": "7009", "login": "newchannel", "name": "NewChannel" }
            ], "limit": 500 })),
        );
        assert_eq!(s.chat.selected.as_deref(), Some("7009"));
        assert!(s.chat.header.add.login.text.is_empty());
    }

    #[test]
    fn reorders_added_tabs_and_puts_them_back_when_refused() {
        let mut s = listed();
        let ids = |s: &State| -> Vec<String> {
            s.chat
                .channels
                .iter()
                .map(|channel| channel.user_id.to_string())
                .collect()
        };
        reorder(&mut s, "7003", 0);
        assert_eq!(ids(&s), vec!["1001", "4004", "7003", "7001", "7002"]);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(call.method, Method::Put);
        assert_eq!(
            call.body,
            Some(json!({ "channelIds": ["7003", "7001", "7002"] }))
        );
        // One at a time.
        reorder(&mut s, "7001", 2);
        assert_eq!(s.commands.sent.len(), 1);
        receive(
            &mut s,
            Purpose::Reorder {
                before: vec!["7001".into(), "7002".into(), "7003".into()],
            },
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert_eq!(ids(&s), vec!["1001", "4004", "7001", "7002", "7003"]);
        assert!(s.chat.header.error.is_some());
        // Dropping where it already is sends nothing.
        reorder(&mut s, "7001", 0);
        assert_eq!(s.commands.sent.len(), 1);
    }

    #[test]
    fn the_switcher_finds_channels_by_login_prefix_first_and_says_how_each_is_read() {
        let mut s = listed();
        toggle_switcher(&mut s);
        assert_eq!(s.chat.main.menu, Some(HeaderMenu::Switcher));
        assert_eq!(matches(&s).len(), 5);
        s.chat.header.switcher.query = TextEdit::new("@M");
        let found: Vec<&str> = matches(&s).iter().map(|c| c.login.as_str()).collect();
        // "membera" and "maxwin" start with it; "sampleviewer", listed first, only holds it.
        assert_eq!(found, vec!["membera", "maxwin", "sampleviewer"]);
        let irc: OwnerChatChannel = serde_json::from_value(
            json!({ "userId": "7009", "login": "late", "kind": "monitored", "reader": "irc" }),
        )
        .expect("channel");
        assert_eq!(reader(&irc), Some("IRC, read-only"));
        assert_eq!(reader(&s.chat.channels[0]), None);
        toggle_switcher(&mut s);
        assert_eq!(s.chat.main.menu, None);
    }

    #[test]
    fn drops_land_by_tab_middles() {
        let rects = vec![
            ("7001".to_string(), [100.0, 0.0, 80.0, 30.0]),
            ("7002".to_string(), [190.0, 0.0, 80.0, 30.0]),
            ("7003".to_string(), [280.0, 0.0, 80.0, 30.0]),
        ];
        let order: Vec<String> = ["7001", "7002", "7003"].map(String::from).to_vec();
        assert_eq!(drop_index(&rects, &order, "7003", 120.0), 0);
        assert_eq!(drop_index(&rects, &order, "7003", 150.0), 1);
        assert_eq!(drop_index(&rects, &order, "7001", 400.0), 2);
    }

    #[test]
    fn removing_a_tab_deletes_it_and_falls_back_from_it() {
        let mut s = listed();
        select(&mut s, "7002");
        s.commands.sent.clear();
        remove(&mut s, "7002");
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Delete, "/api/chat/monitored/7002")
        );
        receive(
            &mut s,
            Purpose::Unmonitor("7002".into()),
            Ok(json!({ "channels": [], "limit": 500 })),
        );
        assert!(s.chat.selected.is_none());
        assert!(!s.chat.header.busy);
    }
}
