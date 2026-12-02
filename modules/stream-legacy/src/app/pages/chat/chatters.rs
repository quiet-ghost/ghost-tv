//! The chatters drawer: who is connected to the shown channel's chat (Helix Get Chatters through
//! `/api/chat/chatters/:channelId`), grouped Broadcaster / Moderators / VIPs / Viewers, with a search and the count
//! Twitch gives. Twitch lists chatters only to the channel's broadcaster and moderators, so elsewhere the drawer says
//! so and reads nothing. On the owner's own channel roles come from Twitch's moderator and VIP lists; in channels they
//! moderate, from chat badges where the chatter wrote recently. The first page is re-read every 30 seconds while the
//! drawer shows; later pages load on request, up to `MAX`. A name opens the user card.

use crate::StreamState;
use ghost_kernel::Shell;
use std::time::Duration;

use rune::{Color, El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, TextInput};
use serde_json::Value;
use stream_contract::{ChatChatterRole, OwnerChattersPage};

use super::header::{self, Purpose};
use super::{ChatView, fallback_color, name_color};
use crate::app::pages::moderation;
use crate::app::state::{Command, State};
use crate::app::ui;
use crate::service::client::{Method, ServiceError, parse};

/// Chatters kept at most (five of Twitch's pages).
const MAX: usize = 5000;
/// Rows drawn at once; search narrows the rest.
const ROWS: usize = 300;
/// How often the first page is re-read while the drawer shows it alone.
const EVERY: Duration = Duration::from_secs(30);
/// Beside the messages at this panel width and over; otherwise the drawer replaces them.
const BESIDE: f32 = 640.0;

/// A group in the drawer, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Broadcaster,
    Moderators,
    Vips,
    Viewers,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Group::Broadcaster => "Broadcaster",
            Group::Moderators => "Moderators",
            Group::Vips => "VIPs",
            Group::Viewers => "Viewers",
        }
    }
}

/// One person in chat; `role` is `None` where Twitch did not say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chatter {
    pub user_id: String,
    pub login: String,
    pub name: String,
    pub role: Option<Group>,
}

/// The chatters read for one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roster {
    pub channel: String,
    pub chatters: Vec<Chatter>,
    /// Roles come from Twitch's lists (the owner's own channel).
    pub listed: bool,
    pub total: i64,
    pub cursor: Option<String>,
    pub pages: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    Loading { channel: String },
    Ready(Roster),
    Failed { channel: String, message: String },
}

impl Read {
    fn channel(&self) -> &str {
        match self {
            Read::Loading { channel } | Read::Failed { channel, .. } => channel,
            Read::Ready(roster) => &roster.channel,
        }
    }
}

#[derive(Default)]
pub struct Drawer {
    /// The view the drawer shows in, beside or in place of its messages.
    pub open: Option<ChatView>,
    pub read: Option<Read>,
    /// The first page's re-read is scheduled.
    pub polling: bool,
    /// A later page is on its way.
    pub more: bool,
    pub search: TextEdit,
}

fn role(role: ChatChatterRole) -> Group {
    match role {
        ChatChatterRole::Broadcaster => Group::Broadcaster,
        ChatChatterRole::Moderator => Group::Moderators,
        ChatChatterRole::Vip => Group::Vips,
        ChatChatterRole::Viewer => Group::Viewers,
    }
}

/// The page's chatters with their roles, when it has them.
fn chatters(page: &OwnerChattersPage) -> (bool, Vec<Chatter>) {
    match page {
        OwnerChattersPage::Listed { chatters, .. } => (
            true,
            chatters
                .iter()
                .map(|chatter| Chatter {
                    user_id: chatter.user_id.to_string(),
                    login: chatter.login.to_string(),
                    name: chatter.name.to_string(),
                    role: Some(role(chatter.role)),
                })
                .collect(),
        ),
        OwnerChattersPage::Unlisted { chatters, .. } => (
            false,
            chatters
                .iter()
                .map(|chatter| Chatter {
                    user_id: chatter.user_id.to_string(),
                    login: chatter.login.to_string(),
                    name: chatter.name.to_string(),
                    role: None,
                })
                .collect(),
        ),
    }
}

fn page_parts(page: &OwnerChattersPage) -> (i64, Option<String>) {
    match page {
        OwnerChattersPage::Listed { total, cursor, .. }
        | OwnerChattersPage::Unlisted { total, cursor, .. } => {
            (*total, cursor.as_ref().map(|cursor| cursor.to_string()))
        }
    }
}

fn path(channel: &str, cursor: Option<&str>) -> String {
    match cursor {
        Some(cursor) => format!(
            "/api/chat/chatters/{}?after={}",
            ui::encode(channel),
            ui::encode(cursor)
        ),
        None => format!("/api/chat/chatters/{}", ui::encode(channel)),
    }
}

fn first_page(channel: &str, poll: bool) -> crate::app::state::Call {
    header::request(
        Purpose::Chatters {
            channel: channel.into(),
            cursor: None,
            poll,
        },
        Method::Get,
        path(channel, None),
        None,
    )
}

/// Reads `channel`'s first page and keeps re-reading it while the drawer shows.
fn start(s: &mut State, channel: &str) {
    let drawer = &mut s.chat.header.chatters;
    if drawer
        .read
        .as_ref()
        .is_none_or(|read| read.channel() != channel)
    {
        drawer.read = Some(Read::Loading {
            channel: channel.into(),
        });
        drawer.more = false;
    }
    drawer.polling = true;
    s.commands.send(Command::Call(first_page(channel, true)));
}

/// The channel the open drawer shows, while its view is on screen.
fn drawn(s: &State) -> Option<String> {
    let view = s.chat.header.chatters.open.filter(|view| view.visible(s))?;
    view.channel(s).map(|channel| channel.user_id.to_string())
}

/// Opens the drawer in `view` (moving it from another view), or closes it there; opening reads that view's channel's
/// chatters where Twitch lists them.
pub fn toggle(s: &mut State, view: ChatView) {
    if s.chat.header.chatters.open == Some(view) {
        s.chat.header.chatters.open = None;
        return;
    }
    s.chat.header.chatters.open = Some(view);
    s.chat.view_mut(view).menu = None;
    if s.chat.settings.open == Some(view) {
        s.chat.settings.open = None;
    }
    if s.chat.tools == Some(view) {
        s.chat.tools = None;
    }
    if let Some(channel) = view.channel(s).map(|channel| channel.user_id.to_string())
        && moderation::moderates(s, &channel)
        && !s.chat.header.chatters.polling
    {
        start(s, &channel);
    }
}

/// Frame hook part: starts reading the drawer's channel once it shows and this person moderates there (the channel
/// changed, or the role became known). True when it did.
pub fn watch(s: &mut State) -> bool {
    let Some(channel) = drawn(s) else {
        return false;
    };
    let channel = channel.as_str();
    let drawer = &s.chat.header.chatters;
    let stale = drawer
        .read
        .as_ref()
        .is_none_or(|read| read.channel() != channel);
    if drawer.polling && !stale || !moderation::moderates(s, channel) {
        return false;
    }
    if drawer.polling && stale {
        // The old channel's re-read stops when it returns; the new channel starts now.
        s.chat.header.chatters.read = None;
    }
    start(s, channel);
    true
}

/// Reads the next page, while there is one and fewer than `MAX` are kept.
fn more(s: &mut State) {
    let Some(Read::Ready(roster)) = &s.chat.header.chatters.read else {
        return;
    };
    let Some(cursor) = roster.cursor.clone() else {
        return;
    };
    if s.chat.header.chatters.more || roster.chatters.len() >= MAX {
        return;
    }
    let channel = roster.channel.clone();
    s.chat.header.chatters.more = true;
    header::call(
        s,
        Purpose::Chatters {
            channel: channel.clone(),
            cursor: Some(cursor.clone()),
            poll: false,
        },
        Method::Get,
        path(&channel, Some(&cursor)),
        None,
    );
}

pub fn receive(
    s: &mut State,
    channel: &str,
    cursor: Option<String>,
    poll: bool,
    result: Result<Value, ServiceError>,
) {
    let drawer = &mut s.chat.header.chatters;
    if poll {
        drawer.polling = false;
    }
    if cursor.is_some() {
        drawer.more = false;
    }
    let current = drawer
        .read
        .as_ref()
        .is_some_and(|read| read.channel() == channel);
    if !current {
        return;
    }
    let page = parse::<OwnerChattersPage>(result);
    match (cursor, page) {
        (None, Ok(page)) => {
            let (listed, chatters) = chatters(&page);
            let (total, next) = page_parts(&page);
            // A fresh first page replaces what showed only while no later page was added to it.
            let keep = matches!(&drawer.read, Some(Read::Ready(roster)) if roster.pages > 1);
            if !keep {
                drawer.read = Some(Read::Ready(Roster {
                    channel: channel.into(),
                    chatters,
                    listed,
                    total,
                    cursor: next,
                    pages: 1,
                }));
            }
        }
        (None, Err(error)) => {
            if !matches!(drawer.read, Some(Read::Ready(_))) {
                drawer.read = Some(Read::Failed {
                    channel: channel.into(),
                    message: error.message(),
                });
            }
        }
        (Some(after), Ok(page)) => {
            if let Some(Read::Ready(roster)) = &mut drawer.read
                && roster.cursor.as_deref() == Some(after.as_str())
            {
                let (_, chatters) = chatters(&page);
                let (total, next) = page_parts(&page);
                let room = MAX.saturating_sub(roster.chatters.len());
                let fresh: Vec<Chatter> = chatters
                    .into_iter()
                    .filter(|chatter| {
                        !roster
                            .chatters
                            .iter()
                            .any(|known| known.user_id == chatter.user_id)
                    })
                    .take(room)
                    .collect();
                roster.chatters.extend(fresh);
                roster.total = total;
                roster.cursor = next;
                roster.pages += 1;
            }
        }
        (Some(_), Err(error)) => s.chat.header.error = Some(error.message()),
    }
    let drawer = &s.chat.header.chatters;
    let alone = matches!(&drawer.read, Some(Read::Ready(roster)) if roster.pages == 1)
        || matches!(&drawer.read, Some(Read::Failed { .. }));
    let showing = drawn(s).as_deref() == Some(channel);
    if poll && alone && showing && !drawer.polling {
        s.chat.header.chatters.polling = true;
        s.commands.send(Command::Later {
            after: EVERY,
            call: first_page(channel, true),
        });
    }
}

/// The group a chatter shows in: their listed role, else the broadcaster by ID, else their latest kept message's badge.
pub fn group(s: &State, channel: &str, chatter: &Chatter) -> Group {
    if let Some(role) = chatter.role {
        return role;
    }
    if chatter.user_id == channel {
        return Group::Broadcaster;
    }
    let badges = s.chat.snapshots.get(channel).and_then(|snapshot| {
        snapshot
            .messages
            .iter()
            .rev()
            .find(|message| message.user_id.as_str() == chatter.user_id)
    });
    let has = |set: &str| {
        badges.is_some_and(|message| {
            message
                .badges
                .iter()
                .any(|badge| badge.set_id.as_str() == set)
        })
    };
    if has("broadcaster") {
        Group::Broadcaster
    } else if has("moderator") || has("lead_moderator") {
        Group::Moderators
    } else if has("vip") {
        Group::Vips
    } else {
        Group::Viewers
    }
}

/// The chatters matching `query` (by name or login, any case), grouped in order and sorted by name in each group.
pub fn grouped<'a>(s: &State, roster: &'a Roster, query: &str) -> Vec<(Group, Vec<&'a Chatter>)> {
    let query = query.trim().trim_start_matches('@').to_lowercase();
    let mut groups: Vec<(Group, Vec<&Chatter>)> = Vec::new();
    for chatter in roster.chatters.iter().filter(|chatter| {
        query.is_empty()
            || chatter.login.to_lowercase().contains(&query)
            || chatter.name.to_lowercase().contains(&query)
    }) {
        let at = group(s, &roster.channel, chatter);
        match groups.iter_mut().find(|(known, _)| *known == at) {
            Some((_, members)) => members.push(chatter),
            None => groups.push((at, vec![chatter])),
        }
    }
    groups.sort_by_key(|(at, _)| *at);
    for (_, members) in &mut groups {
        members.sort_by_cached_key(|chatter| chatter.name.to_lowercase());
    }
    groups
}

fn colour(s: &State, channel: &str, user: &str) -> Color {
    s.chat
        .snapshots
        .get(channel)
        .and_then(|snapshot| {
            snapshot
                .messages
                .iter()
                .rev()
                .find(|message| message.user_id.as_str() == user)
        })
        .map_or_else(|| fallback_color(user), name_color)
}

fn row_for(s: &State, k: &Kit, channel: &str, chatter: &Chatter) -> El {
    let (id, login, name) = (
        chatter.user_id.clone(),
        chatter.login.clone(),
        chatter.name.clone(),
    );
    let room = channel.to_string();
    row()
        .key(format!("chat-chatter-{}", chatter.user_id))
        .w_full()
        .h(26.0)
        .px(8.0)
        .center_y()
        .radius(k.radius.sm)
        .cursor(rune::Cursor::Pointer)
        .hover(k.c.layer_02)
        .help(format!("Open {}'s card", chatter.name))
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            moderation::open_card(s, &room, &id, &login, Some(&name));
            if let Some(view) = s.chat.header.chatters.open {
                super::user_card::opened_in(s, view);
            }
        })
        .child(
            text(chatter.name.clone())
                .font(k.ty.ui)
                .color(colour(s, channel, &chatter.user_id))
                .truncate(),
        )
}

fn body(s: &State, k: &Kit, channel: &str, login: &str) -> El {
    let drawer = &s.chat.header.chatters;
    let mut list = col().key("chat-chatters-list").w_full().gap(2.0);
    if !moderation::moderates(s, channel) {
        return list.child(ui::note(
            k,
            format!(
                "Twitch lists who is in chat only to the broadcaster and moderators, and you do not moderate {login}."
            ),
        ));
    }
    match &drawer.read {
        None | Some(Read::Loading { .. }) => list.child(ui::note(k, "Reading who is in chat…")),
        Some(Read::Failed { message, .. }) => list
            .child(ui::error_text(k, "chat-chatters-error", message))
            .child(
                row().pt(6.0).child(
                    Button::new("Try again")
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut Shell| {
                            let s = s.stream_mut();
                            if let Some(channel) = drawn(s)
                                && !s.chat.header.chatters.polling
                            {
                                start(s, &channel);
                            }
                        })
                        .build(k),
                ),
            ),
        Some(Read::Ready(roster)) => {
            let groups = grouped(s, roster, &drawer.search.text);
            let mut drawn = 0;
            if groups.is_empty() {
                list = list.child(ui::note(
                    k,
                    if drawer.search.text.trim().is_empty() {
                        "Nobody is in chat right now."
                    } else {
                        "Nobody in chat matches that name."
                    },
                ));
            }
            for (at, members) in groups {
                if drawn >= ROWS {
                    break;
                }
                list = list.child(
                    row()
                        .key(format!("chat-chatters-group-{}", at.label()))
                        .w_full()
                        .pt(8.0)
                        .pb(2.0)
                        .px(8.0)
                        .gap(6.0)
                        .child(
                            text(at.label().to_uppercase())
                                .font(k.ty.small_medium)
                                .color(k.c.text_faint),
                        )
                        .child(ui::caption(k, home_count(members.len()))),
                );
                for chatter in members.into_iter().take(ROWS - drawn) {
                    list = list.child(row_for(s, k, channel, chatter));
                    drawn += 1;
                }
            }
            let kept = roster.chatters.len();
            let total = crate::app::pages::home::grouped(roster.total);
            let searching = !drawer.search.text.trim().is_empty();
            let partial = drawn >= ROWS || i64::try_from(kept).unwrap_or(i64::MAX) < roster.total;
            let footnote = if searching {
                Some(format!(
                    "{} matching among {} read of {total} in chat.",
                    home_count(drawn),
                    home_count(kept)
                ))
            } else {
                partial.then(|| {
                    format!(
                        "Showing {} of {total} in chat. Search to find someone.",
                        home_count(drawn)
                    )
                })
            };
            if let Some(footnote) = footnote {
                list = list.child(ui::note(k, footnote).pt(8.0).px(8.0));
            }
            if roster.cursor.is_some() && kept < MAX {
                list = list.child(
                    row().px(8.0).pt(4.0).child(
                        Button::new(if drawer.more {
                            "Loading…"
                        } else {
                            "Load more"
                        })
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(drawer.more)
                        .on_press(|s: &mut Shell| more(s.stream_mut()))
                        .build(k)
                        .key("chat-chatters-more"),
                    ),
                );
            }
            if !roster.listed {
                list = list.child(
                    ui::note(
                        k,
                        "Moderators and VIPs are known here from their chat badges: Twitch lists them only to the broadcaster.",
                    )
                    .pt(8.0)
                    .px(8.0),
                );
            }
            list
        }
    }
}

fn home_count(count: usize) -> String {
    crate::app::pages::home::grouped(i64::try_from(count).unwrap_or(i64::MAX))
}

/// The drawer itself.
fn drawer(s: &State, k: &Kit, channel: &str, login: &str, width: Option<f32>) -> El {
    let total = match &s.chat.header.chatters.read {
        Some(Read::Ready(roster)) if roster.channel == channel => {
            Some(crate::app::pages::home::grouped(roster.total))
        }
        _ => None,
    };
    let mut title = row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .child(text("Chatters").font(k.ty.ui_medium).color(k.c.text_base));
    if let Some(total) = total {
        title = title.child(ui::caption(k, total).key("chat-chatters-count"));
    }
    title = title.child(rune::spacer()).child(
        IconButton::new(&rune_kit::glyphs::CLOSE)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .label("Close chatters")
            .on_press(|s: &mut Shell| {
                let s = s.stream_mut();
                s.chat.header.chatters.open = None
            })
            .build(k)
            .key("chat-chatters-close"),
    );
    let search = TextInput::new(&s.chat.header.chatters.search)
        .placeholder("Search chatters")
        .label("Search chatters")
        .leading_icon(&rune_kit::glyphs::SEARCH)
        .on_edit(|s: &mut Shell| {
            let s = s.stream_mut();
            &mut s.chat.header.chatters.search
        })
        .build(k)
        .key("chat-chatters-search");
    let mut panel = col()
        .key("chat-chatters")
        .h_full()
        .min_h(0.0)
        .fill(k.c.layer_01)
        .child(title)
        .child(row().w_full().px(12.0).pb(8.0).child(search.grow(1.0)))
        .child(ui::divider(k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(4.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(16.0)
                .child(body(s, k, channel, login)),
        );
    panel = match width {
        Some(width) => panel.w(width),
        None => panel.w_full(),
    };
    panel
}

/// `view`'s messages with the drawer beside them while it is open there, or the drawer in their place on narrow
/// panels.
pub fn beside(s: &State, k: &Kit, view: ChatView, channel: &str, messages: El) -> El {
    if s.chat.header.chatters.open != Some(view) {
        return messages;
    }
    let login = view
        .channel(s)
        .map_or_else(String::new, |shown| shown.login.clone());
    let wide = s.chat.view(view).width.is_none_or(|width| width >= BESIDE);
    if !wide {
        return col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(drawer(s, k, channel, &login, None).grow(1.0));
    }
    row()
        .key("chat-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .child(messages),
        )
        .child(col().w(1.0).h_full().fill(k.c.border_weak))
        .child(drawer(s, k, channel, &login, Some(260.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::Page;
    use serde_json::json;

    fn moderated(s: &mut State) {
        super::super::apply(
            s,
            crate::service::chat::ChatEvent::Channels(vec![
                super::super::test_support::channel("1001", "sampleviewer", "own"),
                super::super::test_support::channel("4004", "membera", "joined"),
            ]),
        );
        s.page = Page::Chat;
        s.chat.selected = Some("4004".into());
        s.moderation.snapshots.insert(
            "4004".into(),
            serde_json::from_value(json!({
                "kind": "moderator", "actorId": "1001", "channelId": "4004", "role": "moderator",
                "actions": [], "readable": [], "missingScopes": [],
                "settings": { "kind": "unavailable", "message": "no" },
                "pinned": { "kind": "unavailable", "message": "no" },
                "shield": { "kind": "unavailable", "message": "no" },
                "feed": { "streams": [], "held": [], "suspicious": [], "activity": [] }
            }))
            .expect("snapshot"),
        );
    }

    fn page(cursor: Option<&str>) -> Value {
        json!({ "roles": "unlisted", "channelId": "4004", "total": 1200, "cursor": cursor,
            "fetchedAt": "2026-11-13T12:00:00.000Z", "chatters": [
                { "userId": "4004", "login": "membera", "name": "MemberA" },
                { "userId": "5005", "login": "crewmod", "name": "CrewMod" },
                { "userId": "3003", "login": "viewer", "name": "Viewer" },
                { "userId": "3004", "login": "another", "name": "another" }
            ] })
    }

    #[test]
    fn reads_only_where_this_person_moderates() {
        let mut s = State::default();
        super::super::apply(
            &mut s,
            crate::service::chat::ChatEvent::Channels(vec![super::super::test_support::channel(
                "4004", "membera", "joined",
            )]),
        );
        s.moderation.snapshots.insert(
            "4004".into(),
            serde_json::from_value(
                json!({ "kind": "viewer", "actorId": "1001", "channelId": "4004" }),
            )
            .expect("viewer"),
        );
        toggle(&mut s, crate::app::pages::chat::ChatView::Main);
        assert_eq!(
            s.chat.header.chatters.open,
            Some(crate::app::pages::chat::ChatView::Main)
        );
        assert!(s.commands.sent.is_empty());

        let mut s = State::default();
        moderated(&mut s);
        toggle(&mut s, crate::app::pages::chat::ChatView::Main);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(call.path, "/api/chat/chatters/4004");
    }

    #[test]
    fn groups_by_role_and_badges_and_searches_by_name_or_login() {
        let mut s = State::default();
        moderated(&mut s);
        // CrewMod wrote with a moderator badge.
        let mut line = super::super::test_support::message("m1", "hi");
        line["channelId"] = json!("4004");
        line["userId"] = json!("5005");
        line["badges"] = json!([{ "setId": "moderator", "version": "1" }]);
        super::super::apply(
            &mut s,
            super::super::test_support::frame(json!({ "kind": "full", "snapshot": {
                "channelId": "4004", "epoch": super::super::test_support::EPOCH, "revision": 1, "receivedCount": 1,
                "retainedBytes": 10, "state": "live", "gaps": 0, "messages": [line]
            }})),
        );
        toggle(&mut s, crate::app::pages::chat::ChatView::Main);
        receive(&mut s, "4004", None, true, Ok(page(Some("c2"))));
        let Some(Read::Ready(roster)) = &s.chat.header.chatters.read else {
            panic!("not ready")
        };
        let names = |groups: Vec<(Group, Vec<&Chatter>)>| -> Vec<(Group, Vec<String>)> {
            groups
                .into_iter()
                .map(|(at, members)| (at, members.into_iter().map(|c| c.name.clone()).collect()))
                .collect()
        };
        assert_eq!(
            names(grouped(&s, roster, "")),
            vec![
                (Group::Broadcaster, vec!["MemberA".to_string()]),
                (Group::Moderators, vec!["CrewMod".to_string()]),
                (
                    Group::Viewers,
                    vec!["another".to_string(), "Viewer".to_string()]
                ),
            ]
        );
        assert_eq!(
            names(grouped(&s, roster, "@VIEW")),
            vec![(Group::Viewers, vec!["Viewer".to_string()])]
        );
        // The re-read is scheduled while the drawer shows the first page alone.
        assert!(s.chat.header.chatters.polling);
        assert!(
            s.commands
                .sent
                .iter()
                .any(|command| matches!(command, Command::Later { .. }))
        );
    }

    #[test]
    fn later_pages_append_once_and_stop_the_re_read() {
        let mut s = State::default();
        moderated(&mut s);
        toggle(&mut s, crate::app::pages::chat::ChatView::Main);
        receive(&mut s, "4004", None, true, Ok(page(Some("c2"))));
        s.commands.sent.clear();
        more(&mut s);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(call.path, "/api/chat/chatters/4004?after=c2");
        more(&mut s);
        assert_eq!(s.commands.sent.len(), 1, "one page at a time");
        let mut next = page(None);
        next["chatters"] = json!([
            { "userId": "3003", "login": "viewer", "name": "Viewer" },
            { "userId": "3005", "login": "late", "name": "Late" }
        ]);
        receive(&mut s, "4004", Some("c2".into()), false, Ok(next));
        let Some(Read::Ready(roster)) = &s.chat.header.chatters.read else {
            panic!("not ready")
        };
        assert_eq!(roster.chatters.len(), 5);
        assert_eq!(roster.pages, 2);
        assert!(roster.cursor.is_none());
        // A first-page re-read no longer replaces the longer list, nor is rescheduled.
        s.chat.header.chatters.polling = true;
        s.commands.sent.clear();
        receive(&mut s, "4004", None, true, Ok(page(Some("c9"))));
        assert!(!s.chat.header.chatters.polling);
        assert!(s.commands.sent.is_empty());
        let Some(Read::Ready(roster)) = &s.chat.header.chatters.read else {
            panic!("not ready")
        };
        assert_eq!(roster.chatters.len(), 5);
    }
}
