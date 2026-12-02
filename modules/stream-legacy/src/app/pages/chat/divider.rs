//! The "New messages" line: when this person leaves a channel's chat (another tab, another page, settings or mod tools
//! in its place, the window hidden, minimised or in the background) and later comes back, a line marks the first
//! message that arrived meanwhile, as Discord does. It is per channel and in memory: it stays for that visit, the next
//! return replaces it, and a return with nothing new shows none. It floats over the top edge of that message's row,
//! taking no room, so drawing it never moves a row.

use std::collections::HashMap;

use rune::{El, row, text};
use rune_kit::Kit;

use super::{ChatView, on_screen};
use crate::app::state::State;
use crate::app::theme;

/// What is known of a channel's last visit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Left while `last` was its newest message (`None`: it had none).
    Away { last: Option<String> },
    /// Back, with messages after `after` (`None`: every kept message) new since the last visit.
    Since { after: Option<String> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewLine {
    /// The channels being looked at now (one per view on screen, at most two); empty while chat is out of sight.
    pub seen: Vec<String>,
    pub marks: HashMap<String, Mark>,
}

/// The channels this person is looking at: a view on screen shows their messages in a focused window.
fn looking(s: &State) -> Vec<String> {
    if !s.window_focused {
        return Vec::new();
    }
    let page = &s.chat;
    let mut seen: Vec<String> = on_screen(s)
        .into_iter()
        .filter(|(view, _)| page.settings.open != Some(*view) && page.tools != Some(*view))
        .map(|(_, channel)| channel.user_id.to_string())
        .collect();
    seen.dedup();
    seen
}

fn newest(s: &State, channel: &str) -> Option<Option<String>> {
    let snapshot = s.chat.snapshots.get(channel)?;
    Some(
        snapshot
            .messages
            .last()
            .map(|message| message.id.to_string()),
    )
}

/// Frame hook (`main.rs`): notes when chat stops showing a channel and, when it shows one again, whether anything
/// arrived meanwhile. True when it changed something.
pub fn watch(s: &mut State) -> bool {
    let now = looking(s);
    if now == s.chat.new_line.seen {
        return false;
    }
    let before = std::mem::take(&mut s.chat.new_line.seen);
    for left in before.iter().filter(|channel| !now.contains(channel)) {
        if let Some(last) = newest(s, left) {
            s.chat
                .new_line
                .marks
                .insert(left.clone(), Mark::Away { last });
        }
    }
    for back in now.iter().filter(|channel| !before.contains(channel)) {
        let newest = newest(s, back);
        let marks = &mut s.chat.new_line.marks;
        if let Some(Mark::Away { last }) = marks.get(back).cloned() {
            // Nothing new (or chat not read yet): no line this visit.
            match newest {
                Some(newest) if newest != last => {
                    marks.insert(back.clone(), Mark::Since { after: last });
                }
                _ => {
                    marks.remove(back);
                }
            }
        }
    }
    s.chat.new_line.seen = now;
    true
}

/// Where the line goes in `channel`: the ID of the message it marks the start of what arrived after, if any.
pub(super) fn after(s: &State, channel: &str) -> Option<Option<String>> {
    match s.chat.new_line.marks.get(channel) {
        Some(Mark::Since { after }) => Some(after.clone()),
        _ => None,
    }
}

/// Walks the list's messages in order and says which one the line goes above: the first drawn one after the mark.
/// A mark no longer kept (pruned) makes every kept message new.
pub(super) struct Placer<'a> {
    after: Option<&'a str>,
    passed: bool,
    placed: bool,
}

impl<'a> Placer<'a> {
    pub fn new(mark: Option<&'a Option<String>>, kept: impl Iterator<Item = &'a str>) -> Self {
        let Some(after) = mark else {
            return Self {
                after: None,
                passed: false,
                placed: true,
            };
        };
        let after = after.as_deref();
        let kept = after.is_some_and(|after| kept.into_iter().any(|id| id == after));
        Self {
            after,
            passed: !kept,
            placed: false,
        }
    }

    /// Whether the line goes above `id`, a message that is drawn (`drawn`) or passed over.
    pub fn above(&mut self, id: &str, drawn: bool) -> bool {
        if self.placed {
            return false;
        }
        if !self.passed {
            self.passed = self.after == Some(id);
            return false;
        }
        if drawn {
            self.placed = true;
        }
        drawn
    }
}

/// The line itself in `view`: a hairline across the row's top edge, labelled at its end; pinned over the row, so it
/// takes no room. `gap` is the room above the row, which the line sits in the middle of.
pub(super) fn line(k: &Kit, view: ChatView, gap: f32, background: rune::Color) -> El {
    labelled(
        k,
        view.key("chat-new-divider"),
        "New messages",
        theme::rose().love,
        gap,
        background,
    )
}

/// The same line, muted, under a channel's earlier messages (read from saved logs or recent chat) where live ones start.
pub(super) fn earlier(k: &Kit, view: ChatView, gap: f32, background: rune::Color) -> El {
    labelled(
        k,
        view.key("chat-earlier-divider"),
        "Earlier messages",
        k.c.text_muted,
        gap,
        background,
    )
}

fn labelled(
    k: &Kit,
    key: String,
    label: &'static str,
    accent: rune::Color,
    gap: f32,
    background: rune::Color,
) -> El {
    let tall = 14.0;
    row()
        .key(key)
        .h(tall)
        .center_y()
        .gap(6.0)
        .role("separator")
        .label(label)
        .pin(Some(0.0), Some(-(tall + gap) / 2.0), Some(0.0), None)
        .child(row().grow(1.0).h(1.0).fill(k.alpha(accent, 0.75)))
        .child(
            row()
                .px(6.0)
                .h(tall)
                .center_y()
                .radius(4.0)
                .fill(background)
                .border(1.0, k.alpha(accent, 0.75))
                .child(
                    text(label)
                        .font(rune::tok::TextStyle {
                            size: 10.0,
                            line_height: 12.0,
                            ..k.ty.small_medium
                        })
                        .color(accent),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{EPOCH, channel, frame, message};
    use super::super::{Follow, apply};
    use super::*;
    use crate::app::state::Page;
    use crate::service::chat::ChatEvent;
    use serde_json::json;

    fn chat() -> State {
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
        for id in ["1001", "4004"] {
            let mut first = message(&format!("{id}-a"), "hi");
            first["channelId"] = json!(id);
            apply(
                &mut s,
                frame(json!({ "kind": "full", "snapshot": {
                    "channelId": id, "epoch": EPOCH, "revision": 1, "receivedCount": 1, "retainedBytes": 10,
                    "state": "live", "gaps": 0, "messages": [first]
                }})),
            );
        }
        s
    }

    fn arrive(s: &mut State, channel: &str, ids: &[&str], revision: i64) {
        let added: Vec<_> = ids
            .iter()
            .map(|id| {
                let mut value = message(id, "new");
                value["channelId"] = json!(channel);
                value
            })
            .collect();
        apply(
            s,
            frame(json!({
                "kind": "delta", "channelId": channel, "epoch": EPOCH, "baseRevision": revision - 1,
                "revision": revision, "receivedCount": revision, "retainedBytes": 20, "state": "live", "gaps": 0,
                "added": added, "removed": []
            })),
        );
    }

    #[test]
    fn marks_what_arrived_while_away_per_channel_and_replaces_it_on_the_next_return() {
        let mut s = chat();
        assert!(watch(&mut s));
        assert_eq!(s.chat.new_line.seen, vec!["1001".to_string()]);
        // Another tab: 1001 is left, 4004 has no earlier visit and shows no line.
        s.chat.selected = Some("4004".into());
        watch(&mut s);
        assert_eq!(after(&s, "4004"), None);
        arrive(&mut s, "1001", &["n1", "n2"], 2);
        s.chat.selected = Some("1001".into());
        watch(&mut s);
        assert_eq!(after(&s, "1001"), Some(Some("1001-a".into())));
        // Messages arriving while looking keep the line where it was; jumping to the bottom does too.
        arrive(&mut s, "1001", &["n3"], 3);
        s.chat.main.follow = Follow::Live;
        assert!(!watch(&mut s));
        assert_eq!(after(&s, "1001"), Some(Some("1001-a".into())));
        // Away (the window in the background) with nothing new: the next visit has no line.
        s.window_focused = false;
        watch(&mut s);
        s.window_focused = true;
        watch(&mut s);
        assert_eq!(after(&s, "1001"), None);
        // Away again (another page) while one arrives: the line moves to it.
        s.page = Page::Reports;
        watch(&mut s);
        assert!(s.chat.new_line.seen.is_empty());
        arrive(&mut s, "1001", &["n4"], 4);
        s.page = Page::Chat;
        watch(&mut s);
        assert_eq!(after(&s, "1001"), Some(Some("n3".into())));
        // Settings in place of the messages count as away.
        s.chat.settings.open = Some(crate::app::pages::chat::ChatView::Main);
        watch(&mut s);
        arrive(&mut s, "1001", &["n5"], 5);
        s.chat.settings.open = None;
        watch(&mut s);
        assert_eq!(after(&s, "1001"), Some(Some("n4".into())));
    }

    #[test]
    fn places_the_line_above_the_first_drawn_message_after_the_mark() {
        let kept = ["a", "b", "c", "d"];
        let place = |mark: Option<Option<String>>, hidden: &[&str]| {
            let mut placer = Placer::new(mark.as_ref(), kept.iter().copied());
            kept.iter()
                .find(|id| placer.above(id, !hidden.contains(id)))
                .copied()
        };
        assert_eq!(place(None, &[]), None);
        assert_eq!(place(Some(Some("b".into())), &[]), Some("c"));
        // An ignored message is passed over; the line marks the next one drawn.
        assert_eq!(place(Some(Some("b".into())), &["c"]), Some("d"));
        // The marked message was pruned: everything kept is new.
        assert_eq!(place(Some(Some("gone".into())), &[]), Some("a"));
        assert_eq!(place(Some(None), &[]), Some("a"));
        assert_eq!(place(Some(Some("d".into())), &[]), None);
    }

    mod view {
        use super::super::super::test_support::{scene, settle};
        use crate::StreamState;
        use ghost_kernel::Shell;
        use rune::Runtime;

        fn top(rt: &Runtime<Shell>, key: &str) -> f32 {
            rt.presented(key).map(|([_, y, _, _], _)| y).expect(key)
        }

        #[test]
        fn the_line_marks_the_first_new_message_without_moving_a_row() {
            let mut rt = scene("chat-new-divider");
            settle(&mut rt);
            let ([_, line, _, tall], _) = rt.presented("chat-new-divider").expect("line");
            let (third, fourth) = (top(&rt, "chat-row-d3"), top(&rt, "chat-row-d4"));
            // Centred on the room between the last read message and the first new one.
            let middle = line + tall / 2.0;
            assert!(
                middle > third && middle <= fourth + 1.0,
                "{third} < {middle} <= {fourth}"
            );
            let rows: Vec<f32> = (1..=6)
                .map(|index| top(&rt, &format!("chat-row-d{index}")))
                .collect();
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.chat.new_line.marks.clear()
            });
            settle(&mut rt);
            assert!(rt.find("chat-new-divider").is_none());
            let without: Vec<f32> = (1..=6)
                .map(|index| top(&rt, &format!("chat-row-d{index}")))
                .collect();
            assert_eq!(rows, without, "the line takes no room");
        }
    }
}
