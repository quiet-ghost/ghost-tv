//! A channel's earlier messages, above the ones its live view keeps, as Chatterino and Twitch's own chat show them.
//! When a channel opens with few messages, and whenever the list is scrolled to its top, the next page before the
//! oldest message shown is read from this device's service (`/api/chat/history/:channelId`: saved logs, then recent
//! chat from recent-messages.robotty.de) and put above without moving what is on screen. Earlier messages never pass
//! through the chat stream, so they count for no unread badge or mention. Live messages the kept window lets go of
//! stay here too, so nothing vanishes from between the two. Bounded: a few hundred rows while following the newest,
//! at most `CAP` while scrolled back.

use crate::StreamState;
use ghost_kernel::Shell;
use std::collections::{HashMap, HashSet};

use rune::{El, Tx, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use serde_json::Value;
use stream_contract::{ChatHistoryPage, TwitchChatMessage};

use super::{ChatView, Purpose as ChatPurpose, request_images, settings};
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, ui};
use crate::service::client::{Method, ServiceError, parse};

/// Rows read per scroll back.
pub const PAGE: usize = 200;
/// Rows read when a channel opens with fewer than `FEW`.
pub const OPENING: usize = 500;
pub const FEW: usize = 200;
/// The most earlier rows a channel keeps while scrolled back; the saved-log search reaches further.
pub const CAP: usize = 5000;
/// The earlier rows kept while following the newest message.
pub const RESTING: usize = 500;

/// Where reading earlier messages stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Paging {
    /// Nothing asked yet.
    #[default]
    Unread,
    /// A page is on its way; `anchor` is the row on screen it keeps in place.
    Loading {
        before: Option<String>,
        anchor: Option<String>,
    },
    /// Older saved messages remain.
    More,
    /// The start of saved history.
    Start,
    /// `CAP` rows are kept; older ones are in the saved-log search.
    Capped,
    Failed(String),
}

/// A channel's rows above its kept live messages.
#[derive(Clone, Debug, Default)]
pub struct History {
    /// Read from the service, oldest first; the "Earlier messages" line goes under them.
    pub loaded: Vec<TwitchChatMessage>,
    /// Live messages the kept window let go of, oldest first.
    pub passed: Vec<TwitchChatMessage>,
    pub paging: Paging,
    /// Rows drawn above the list's usual window, as scrolling back reveals them.
    pub reveal: usize,
    /// Pages asked for, which key the top row so it reports coming on screen again after each.
    pub asks: u32,
}

impl History {
    pub fn len(&self) -> usize {
        self.loaded.len() + self.passed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every earlier row, oldest first.
    pub fn rows(&self) -> impl Iterator<Item = &TwitchChatMessage> {
        self.loaded.iter().chain(self.passed.iter())
    }

    fn ids(&self) -> HashSet<&str> {
        self.rows().map(|message| message.id.as_str()).collect()
    }

    /// Drops the oldest rows past `keep`; older saved messages are then there to read again.
    fn trim(&mut self, keep: usize) {
        let mut over = self.len().saturating_sub(keep);
        if over == 0 {
            return;
        }
        let from_loaded = over.min(self.loaded.len());
        self.loaded.drain(..from_loaded);
        over -= from_loaded;
        self.passed.drain(..over);
        if matches!(self.paging, Paging::Start | Paging::Capped) {
            self.paging = Paging::More;
        }
    }

    /// Removes rows the live view now holds itself.
    fn without(&mut self, live: &HashSet<&str>) {
        self.loaded
            .retain(|message| !live.contains(message.id.as_str()));
        self.passed
            .retain(|message| !live.contains(message.id.as_str()));
    }
}

/// The oldest message `channel` shows: its first earlier row, else its first kept one.
fn oldest<'a>(s: &'a State, channel: &str) -> Option<&'a TwitchChatMessage> {
    s.chat
        .history
        .get(channel)
        .and_then(|history| history.rows().next())
        .or_else(|| {
            s.chat
                .snapshots
                .get(channel)
                .and_then(|snapshot| snapshot.messages.first())
        })
}

/// All rows `channel` has: earlier and kept.
pub fn total(s: &State, channel: &str) -> usize {
    s.chat.history.get(channel).map_or(0, History::len)
        + s.chat
            .snapshots
            .get(channel)
            .map_or(0, |snapshot| snapshot.messages.len())
}

/// The path for the page before `before` (its ID and time).
pub fn path(channel: &str, before: Option<&TwitchChatMessage>, limit: usize) -> String {
    let mut query = Vec::new();
    if let Some(message) = before {
        query.push(format!("beforeId={}", ui::encode(message.id.as_str())));
        query.push(format!(
            "beforeAt={}",
            ui::encode(message.received_at.as_str())
        ));
    }
    query.push(format!("limit={limit}"));
    format!(
        "/api/chat/history/{}?{}",
        ui::encode(channel),
        query.join("&")
    )
}

/// The list's top row came on screen: draws more of what is kept, or asks for the page before the oldest row.
/// `hidden` is how many kept rows sit above the drawn ones, `anchor` the first drawn row's key.
pub fn earlier(s: &mut State, channel: &str, hidden: usize, anchor: Option<String>, tx: &mut Tx) {
    let history = s.chat.history.entry(channel.to_string()).or_default();
    if hidden > 0 {
        history.reveal += PAGE.min(hidden);
        if let Some(anchor) = &anchor {
            tx.keep_on_screen(anchor.clone());
        }
        // Rows still kept above wait for the next time the top shows; once all are drawn, the page before them is
        // read at once, since the top is near.
        if hidden > PAGE {
            return;
        }
    }
    if !matches!(
        s.chat.history.get(channel).map(|history| &history.paging),
        Some(Paging::Unread | Paging::More)
    ) {
        return;
    }
    ask(s, channel, anchor);
}

/// Asks for the page before `channel`'s oldest row (a retry after a failure too).
pub fn ask(s: &mut State, channel: &str, anchor: Option<String>) {
    let count = total(s, channel);
    let limit = if count < FEW { OPENING } else { PAGE };
    let before = oldest(s, channel).cloned();
    let history = s.chat.history.entry(channel.to_string()).or_default();
    if matches!(history.paging, Paging::Loading { .. }) {
        return;
    }
    history.paging = Paging::Loading {
        before: before.as_ref().map(|message| message.id.to_string()),
        anchor,
    };
    history.asks += 1;
    let path = path(channel, before.as_ref(), limit);
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Chat(ChatPurpose::History(channel.to_string())),
        method: Method::Get,
        path,
        body: None,
    }));
}

/// A page of earlier messages came back: new rows go above, the row on screen stays where it is.
pub fn receive(s: &mut State, channel: String, result: Result<Value, ServiceError>) {
    let shown: Option<String> = oldest(s, &channel).map(|message| message.id.to_string());
    let live: HashSet<String> = s
        .chat
        .snapshots
        .get(&channel)
        .map(|snapshot| {
            snapshot
                .messages
                .iter()
                .map(|message| message.id.to_string())
                .collect()
        })
        .unwrap_or_default();
    let Some(history) = s.chat.history.get_mut(&channel) else {
        return;
    };
    let Paging::Loading { before, anchor } = history.paging.clone() else {
        return;
    };
    // The oldest row changed meanwhile (trimmed, or a full frame came): this page no longer joins on.
    if before != shown {
        history.paging = Paging::More;
        return;
    }
    let page = match parse::<ChatHistoryPage>(result) {
        Ok(page) => page,
        Err(error) => {
            history.paging = Paging::Failed(error.message());
            return;
        }
    };
    let known = history.ids();
    let mut seen: HashSet<String> = HashSet::new();
    let added: Vec<TwitchChatMessage> = page
        .messages
        .into_iter()
        .filter(|message| {
            let id = message.id.as_str();
            !known.contains(id) && !live.contains(id) && seen.insert(id.to_string())
        })
        .collect();
    let count = added.len();
    history.paging = if !page.more || count == 0 {
        Paging::Start
    } else if history.len() + count >= CAP {
        Paging::Capped
    } else {
        Paging::More
    };
    history.reveal += count;
    let mut loaded = added.clone();
    loaded.append(&mut history.loaded);
    history.loaded = loaded;
    if history.len() > CAP {
        // Past the cap the newest earlier rows stay; the oldest of this page go.
        let over = history.len() - CAP;
        history.loaded.drain(..over.min(history.loaded.len()));
        history.paging = Paging::Capped;
    }
    if count > 0 {
        s.keep_on_screen = anchor;
    }
    request_images(s, &added);
}

/// After a frame: live messages the kept window let go of (`gone`, oldest first) stay as earlier rows once the channel
/// has any, and earlier rows the live view now holds go.
pub fn frame(s: &mut State, channel: &str, gone: Vec<TwitchChatMessage>) {
    let following = !super::messages::paused_anywhere(s, channel);
    let Some(snapshot) = s.chat.snapshots.get(channel) else {
        return;
    };
    let live: HashSet<&str> = snapshot
        .messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    let Some(history) = s.chat.history.get_mut(channel) else {
        return;
    };
    history.without(&live);
    if history.paging != Paging::Unread || !history.is_empty() {
        let known = history.ids();
        let gone: Vec<TwitchChatMessage> = gone
            .into_iter()
            .filter(|message| !known.contains(message.id.as_str()))
            .collect();
        history.passed.extend(gone);
    }
    history.trim(if following { RESTING } else { CAP });
}

/// Back at the newest message: far earlier rows go, and the list draws its usual window again.
pub fn rest(s: &mut State, channel: &str) {
    if let Some(history) = s.chat.history.get_mut(channel) {
        history.trim(RESTING);
        history.reveal = 0;
    }
}

/// Channels no longer listed keep nothing.
pub fn retain(histories: &mut HashMap<String, History>, listed: impl Fn(&String) -> bool) {
    histories.retain(|id, _| listed(id));
}

/// `view`'s list top row: it reads the next page as it comes on screen, and says where history stands.
pub fn top_row(
    s: &State,
    k: &Kit,
    view: ChatView,
    channel: &str,
    hidden: usize,
    anchor: Option<String>,
) -> El {
    let history = s.chat.history.get(channel);
    let paging = history.map_or(Paging::Unread, |history| history.paging.clone());
    let asks = history.map_or(0, |history| history.asks);
    let shown = hidden == 0;
    let copy = match &paging {
        _ if !shown => "Loading earlier messages…".to_string(),
        Paging::Unread | Paging::Loading { .. } | Paging::More => {
            "Loading earlier messages…".to_string()
        }
        Paging::Start => "Start of saved history".to_string(),
        Paging::Capped => format!(
            "Showing the latest {} earlier messages",
            super::logs::grouped(CAP as i64)
        ),
        Paging::Failed(message) => format!("Earlier messages could not load: {message}"),
    };
    let id = channel.to_string();
    let mut line = row()
        // A new key after each page, so the row reports coming on screen again; drawing more of what is kept does
        // not, since the row may stay in view while those rows grow in.
        .key(view.key(&format!("chat-history-top-{asks}")))
        .w_full()
        .px(6.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .justify_center()
        .role("status")
        .child(
            text(copy)
                .key(view.key("chat-history-state"))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .shrink(),
        );
    match paging {
        Paging::Failed(_) if shown => {
            let anchor = anchor.clone();
            line = line.child(
                Button::new("Retry")
                    .icon(&icons::REFRESH)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        if let Some(history) = s.chat.history.get_mut(&id) {
                            history.paging = Paging::More;
                        }
                        ask(s, &id, anchor.clone());
                    })
                    .build(k)
                    .key(view.key("chat-history-retry")),
            );
        }
        Paging::Capped if shown => {
            line = line.child(
                Button::new("Search saved logs")
                    .icon(&icons::SEARCH)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        settings::open_on(s, view, settings::Section::Logs)
                    })
                    .build(k)
                    .key(view.key("chat-history-search")),
            );
        }
        _ => {}
    }
    let id = channel.to_string();
    line.on_visible(move |s: &mut Shell, on, tx| {
        let s = s.stream_mut();
        if on {
            earlier(s, &id, hidden, anchor.clone(), tx);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{EPOCH, calls, channel, frame, message, scene, settle};
    use super::super::{Follow, apply};
    use super::*;
    use crate::app::scenes::SCENES;
    use crate::app::state::Page;
    use crate::app::view::view;
    use crate::service::chat::ChatEvent;
    use rune::Env;
    use rune::Runtime;
    use serde_json::json;

    /// `count` kept messages `m0`… in the owner's channel, as one full frame.
    fn live(s: &mut State, count: usize) {
        let messages: Vec<Value> = (0..count)
            .map(|index| message(&format!("m{index}"), &format!("live {index}")))
            .collect();
        apply(
            s,
            frame(json!({ "kind": "full", "snapshot": {
                "channelId": "1001", "epoch": EPOCH, "revision": 1, "receivedCount": count,
                "retainedBytes": 10, "state": "live", "gaps": 0, "messages": messages
            }})),
        );
    }

    /// A page of `count` earlier messages `prefix0`…, oldest first.
    fn page(prefix: &str, count: usize, more: bool) -> Value {
        let messages: Vec<Value> = (0..count)
            .map(|index| {
                let mut earlier = message(&format!("{prefix}{index}"), "earlier");
                earlier["receivedAt"] = json!(format!("2026-11-10T11:{:02}:00.000Z", index % 60));
                earlier
            })
            .collect();
        json!({ "channelId": "1001", "messages": messages, "more": more, "recent": "not_needed" })
    }

    fn chat_state() -> State {
        let mut s = State {
            page: Page::Chat,
            ..State::default()
        };
        apply(
            &mut s,
            ChatEvent::Channels(vec![
                channel("1001", "sampleviewer", "own"),
                channel("4004", "membera", "joined"),
            ]),
        );
        s
    }

    /// Frames until rows growing in have landed.
    fn land(rt: &mut Runtime<Shell>) {
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn history_calls(rt: &Runtime<Shell>) -> Vec<String> {
        calls(rt)
            .into_iter()
            .map(|(_, path, _)| path)
            .filter(|path| path.starts_with("/api/chat/history/"))
            .collect()
    }

    #[test]
    fn earlier_messages_never_count_as_unread_or_mentions() {
        let mut s = chat_state();
        s.chat.selected = Some("1001".into());
        let mut mention = message("x1", "@sampleviewer hi");
        mention["channelId"] = json!("4004");
        mention["parts"] =
            json!([{ "kind": "mention", "userId": "1001", "text": "@sampleviewer" }]);
        apply(
            &mut s,
            frame(json!({ "kind": "full", "snapshot": {
                "channelId": "4004", "epoch": EPOCH, "revision": 1, "receivedCount": 0,
                "retainedBytes": 0, "state": "live", "gaps": 0, "messages": []
            }})),
        );
        s.chat.history.insert(
            "4004".into(),
            History {
                paging: Paging::Loading {
                    before: None,
                    anchor: None,
                },
                ..History::default()
            },
        );
        receive(
            &mut s,
            "4004".into(),
            Ok(
                json!({ "channelId": "4004", "messages": [mention], "more": false, "recent": "loaded" }),
            ),
        );
        assert_eq!(s.chat.history["4004"].loaded.len(), 1);
        assert!(s.chat.header.unread.is_empty(), "history is not unread");
    }

    #[test]
    fn a_channel_with_few_messages_reads_500_earlier_ones_and_draws_the_earlier_line() {
        let mut rt = scene("chat");
        rt.update(|s, _| {
            let s = s.stream_mut();
            s.chat.history.remove("1001");
        });
        settle(&mut rt);
        let asked = history_calls(&rt);
        assert_eq!(
            asked,
            vec![
                "/api/chat/history/1001?beforeId=a&beforeAt=2026-11-10T12%3A00%3A00.000Z&limit=500"
                    .to_string()
            ]
        );
        rt.update(|s, tx| {
            let s = s.stream_mut();
            s.deliver(
                tx,
                crate::app::state::Purpose::Chat(super::super::Purpose::History("1001".into())),
                Ok(page("e", 5, false)),
            )
        });
        // New rows grow in; measure once they have landed.
        land(&mut rt);
        assert_eq!(rt.state.stream().chat.history["1001"].paging, Paging::Start);
        assert!(rt.find("chat-row-e0").is_some());
        // The line sits on the first live row, under the earlier ones.
        let (_, divider_y) = rt.find("chat-earlier-divider").expect("earlier line");
        let ([_, first_live, _, _], _) = rt.presented("chat-row-a").expect("first live row");
        let ([_, last_earlier, _, h], _) = rt.presented("chat-row-e4").expect("last earlier row");
        assert!(divider_y > last_earlier + h * 0.5 && divider_y <= first_live + 8.0);
        let state = rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("chat-history-state"))
            .and_then(|element| element.text);
        assert_eq!(state.as_deref(), Some("Start of saved history"));
        // Nothing more is asked once the start is reached.
        settle(&mut rt);
        assert_eq!(history_calls(&rt).len(), 1);
    }

    #[test]
    fn scrolling_to_the_top_reads_200_more_and_keeps_the_row_on_screen_in_place() {
        let mut s = State::default();
        let (_, setup) = SCENES
            .iter()
            .find(|(scene, _)| *scene == "chat")
            .expect("scene");
        setup(&mut s);
        live(&mut s, 300);
        s.chat.history.insert(
            "1001".into(),
            History {
                paging: Paging::More,
                ..History::default()
            },
        );
        let mut rt = Runtime::new(
            crate::testing::shell(s),
            crate::testing::shelled!(view),
            (1280.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        settle(&mut rt);
        rt.state.stream_mut().commands.sent.clear();
        assert!(
            rt.find("chat-row-m0").is_none(),
            "older kept rows wait above"
        );
        // At the top, the kept rows above the drawn window come first, without asking the service…
        // At the top, the kept rows above the drawn window are drawn, and as that leaves none hidden, the page before
        // the oldest is read at once.
        rt.update(|_, tx| tx.scroll_to_instant("chat-messages", 0.0, 0.0));
        settle(&mut rt);
        let ([_, held, _, _], _) = rt.presented("chat-row-m50").expect("row on screen");
        // The revealed rows grow in above the row on screen, which stays put.
        land(&mut rt);
        assert_eq!(
            rt.presented("chat-row-m50").map(|(rect, _)| rect[1]),
            Some(held)
        );
        assert_eq!(rt.state.stream().chat.history["1001"].reveal, 50);
        assert!(rt.find("chat-row-m0").is_some(), "every kept row is drawn");
        let asked = history_calls(&rt);
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("beforeId=m0") && asked[0].ends_with("limit=200"));
        assert!(matches!(
            &rt.state.stream().chat.history["1001"].paging,
            Paging::Loading { .. }
        ));
        // The top showing again while it is on its way asks nothing more.
        rt.update(|s, tx| {
            let s = s.stream_mut();
            earlier(s, "1001", 0, None, tx)
        });
        settle(&mut rt);
        assert_eq!(history_calls(&rt).len(), 1);
        let ([_, before, _, _], _) = rt.presented("chat-row-m0").expect("row on screen");
        rt.update(|s, tx| {
            let s = s.stream_mut();
            s.deliver(
                tx,
                crate::app::state::Purpose::Chat(super::super::Purpose::History("1001".into())),
                Ok(page("e", 200, true)),
            )
        });
        land(&mut rt);
        let ([_, after, _, _], _) = rt.presented("chat-row-m0").expect("row on screen");
        assert!(
            (after - before).abs() < 1.0,
            "the row stays put: {before} → {after}"
        );
        let history = &rt.state.stream().chat.history["1001"];
        assert_eq!(
            (history.loaded.len(), history.paging.clone()),
            (200, Paging::More)
        );
        assert!(
            rt.find("chat-row-e0").is_some(),
            "the new rows are drawn above"
        );
    }

    #[test]
    fn a_page_that_no_longer_joins_on_is_dropped_and_failures_offer_a_retry() {
        let mut s = chat_state();
        live(&mut s, 3);
        ask(&mut s, "1001", None);
        assert!(matches!(
            s.chat.history["1001"].paging,
            Paging::Loading { .. }
        ));
        // A second ask while one is on its way sends nothing.
        ask(&mut s, "1001", None);
        let asked = s
            .commands
            .sent
            .iter()
            .filter(|command| matches!(command, Command::Call(call) if call.path.starts_with("/api/chat/history/")))
            .count();
        assert_eq!(asked, 1);
        // The oldest row went meanwhile (pruned without being kept).
        if let Some(snapshot) = s.chat.snapshots.get_mut("1001") {
            snapshot.messages.remove(0);
        }
        receive(&mut s, "1001".into(), Ok(page("e", 3, true)));
        let history = &s.chat.history["1001"];
        assert_eq!(history.paging, Paging::More);
        assert!(history.loaded.is_empty());
        ask(&mut s, "1001", None);
        receive(
            &mut s,
            "1001".into(),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(matches!(s.chat.history["1001"].paging, Paging::Failed(_)));
    }

    #[test]
    fn rows_the_live_view_lets_go_of_stay_and_history_is_bounded() {
        let mut s = chat_state();
        s.chat.selected = Some("1001".into());
        live(&mut s, 3);
        s.chat.history.insert(
            "1001".into(),
            History {
                paging: Paging::Loading {
                    before: Some("m0".into()),
                    anchor: None,
                },
                ..History::default()
            },
        );
        // Duplicates of kept rows are dropped from a page.
        let mut duplicate = page("e", 600, true);
        if let Some(messages) = duplicate["messages"].as_array_mut() {
            messages.push(message("m1", "already live"));
        }
        receive(&mut s, "1001".into(), Ok(duplicate));
        assert_eq!(s.chat.history["1001"].loaded.len(), 600);
        // A delta that lets m0 go keeps it above the live ones.
        apply(
            &mut s,
            frame(json!({
                "kind": "delta", "channelId": "1001", "epoch": EPOCH, "baseRevision": 1, "revision": 2,
                "receivedCount": 4, "retainedBytes": 20, "state": "live", "gaps": 0,
                "added": [message("m3", "new")], "removed": ["m0"]
            })),
        );
        let history = &s.chat.history["1001"];
        assert_eq!(
            history.passed.last().map(|row| row.id.to_string()),
            Some("m0".into())
        );
        // Following the newest, only RESTING earlier rows stay; the oldest went, so more can be read again.
        assert_eq!(history.len(), RESTING);
        assert_eq!(history.paging, Paging::More);
        // Scrolled back, up to CAP stay.
        s.chat.main.follow = Follow::Paused {
            channel: "1001".into(),
            at: 4,
        };
        if let Some(history) = s.chat.history.get_mut("1001") {
            let before = history.rows().next().map(|row| row.id.to_string());
            history.paging = Paging::Loading {
                before,
                anchor: None,
            };
        }
        for round in 0..30 {
            receive(
                &mut s,
                "1001".into(),
                Ok(page(&format!("r{round}-"), 200, true)),
            );
            if let Some(history) = s.chat.history.get_mut("1001")
                && history.paging == Paging::More
            {
                let before = history.rows().next().map(|row| row.id.to_string());
                history.paging = Paging::Loading {
                    before,
                    anchor: None,
                };
            }
        }
        let history = &s.chat.history["1001"];
        assert_eq!(
            (history.len(), history.paging.clone()),
            (CAP, Paging::Capped)
        );
        // Back at the newest message the far rows go.
        rest(&mut s, "1001");
        assert_eq!(s.chat.history["1001"].len(), RESTING);
        assert_eq!(s.chat.history["1001"].reveal, 0);
        // A channel no longer listed keeps nothing.
        apply(
            &mut s,
            ChatEvent::Channels(vec![channel("4004", "membera", "joined")]),
        );
        assert!(s.chat.history.is_empty());
    }
}
