//! The chat composer: replying, the `/` command list, `:` emote and `@` chatter completion, Tab completion, the
//! emote picker, sending, a character count near Twitch's limit, why sending is off, and errors under it.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{Align, El, Key, KeyEvent, Side, col, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, PopupItem, PopupList, TextInput};
use stream_contract::{OwnerChatChannel, TwitchChatState};

use super::emotes::{self, Suggestion, Trigger};
use super::{ChatView, Suggest, commands, send};
use crate::app::pages::moderation;
use crate::app::state::State;
use crate::app::{icons, theme, ui};

/// Twitch's limit for one message, in characters.
const LIMIT: usize = 500;
/// The count shows from here on.
const COUNT_FROM: usize = 400;

/// Replaces `view`'s composer text, keeping its focus, with the caret at the end and the command list reopened.
pub(super) fn set_composer(s: &mut State, view: ChatView, text: &str) {
    let pane = s.chat.view_mut(view);
    pane.composer.replace_text(text);
    pane.suggest = Suggest::default();
}

/// Why nothing can be sent in `channel` now, while its chat is cut off.
fn blocked(s: &State, channel: &OwnerChatChannel) -> Option<String> {
    let state = &s.chat.snapshots.get(channel.user_id.as_str())?.state;
    match state {
        TwitchChatState::Revoked => Some(
            "Twitch withdrew this sign-in's chat permission, so nothing can be sent. Reconnect Twitch in Settings → Twitch account."
                .into(),
        ),
        TwitchChatState::Unavailable => Some(format!(
            "Chat in {} is unavailable right now, so sending is off. It reconnects on its own; your text stays.",
            channel.login
        )),
        TwitchChatState::Connecting | TwitchChatState::Live | TwitchChatState::Gap => None,
    }
}

/// The commands offered for `view`'s composer text in `channel` while the list is open.
fn suggested(s: &State, view: ChatView, channel: &str) -> Option<Vec<&'static commands::Spec>> {
    let pane = s.chat.view(view);
    if pane.suggest.dismissed {
        return None;
    }
    commands::suggestions(&pane.composer.text, |action| {
        moderation::permits(s, channel, action)
    })
}

/// Puts the picked command into `view`'s composer, ready for its arguments.
fn complete(s: &mut State, view: ChatView, name: &str) {
    s.chat.view_mut(view).error = None;
    set_composer(s, view, &format!("/{name} "));
}

/// Keys `view`'s composer takes: the command list's first (arrows move, Tab or Enter picks, Escape closes), then
/// completion's (`emotes::complete_key`).
fn composer_key(s: &mut State, view: ChatView, channel: &str, event: &KeyEvent) -> bool {
    let Some(found) = suggested(s, view, channel) else {
        return emotes::complete_key(s, view, channel, event);
    };
    let key = &event.key;
    let count = found.len();
    let suggest = &mut s.chat.view_mut(view).suggest;
    let active = suggest.active.min(count.saturating_sub(1));
    match key {
        Key::Escape => suggest.dismissed = true,
        Key::Down if count > 0 => suggest.active = (active + 1) % count,
        Key::Up if count > 0 => suggest.active = active.checked_sub(1).unwrap_or(count - 1),
        Key::Tab | Key::Enter => match found.get(active) {
            Some(spec) => complete(s, view, spec.name),
            // Nothing matches: Enter sends, so the unknown command is explained.
            None => return false,
        },
        _ => return false,
    }
    true
}

pub(super) fn composer(
    s: &State,
    k: &Kit,
    layer: &mut Vec<El>,
    view: ChatView,
    channel: &OwnerChatChannel,
) -> El {
    let page = s.chat.view(view);
    let id = channel.user_id.as_str();
    let input = view.key("chat-composer");
    let mut column = col().w_full().gap(6.0).px(12.0).pb(12.0).pt(8.0);
    if let Some((_, name)) = &page.reply {
        column = column.child(
            row()
                .key(view.key("chat-reply"))
                .w_full()
                .gap(6.0)
                .pl(8.0)
                .pr(2.0)
                .py(2.0)
                .center_y()
                .radius(6.0)
                .fill(k.c.layer_02)
                .child(icon_glyph(k, &icons::REPLY))
                .child(
                    text(format!("Replying to @{name}"))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate()
                        .grow(1.0)
                        .shrink(),
                )
                .child(
                    IconButton::new(k.glyph.close)
                        .variant(IconButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .label("Cancel reply")
                        .help("Cancel reply")
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            s.chat.view_mut(view).reply = None
                        })
                        .build(k)
                        .key(view.key("chat-reply-cancel")),
                ),
        );
    }
    let found = suggested(s, view, id);
    if let Some(found) = &found {
        let active = page.suggest.active.min(found.len().saturating_sub(1));
        PopupList::new(view.key("chat-commands"), input.clone())
            .anchored(input.clone(), Side::Top, Align::Start, 6.0)
            .width(276.0)
            .max_height(28.0 * 8.0)
            .items(found.iter().map(|spec| {
                PopupItem::new(spec.name, spec.usage)
                    .description(spec.hint)
                    .disabled(spec.name == "me")
            }))
            .active((!found.is_empty()).then_some(active))
            .empty_message("No matching commands")
            .label("Chat commands")
            .on_active(move |s: &mut Shell, index| {
                let s = s.stream_mut();
                s.chat.view_mut(view).suggest.active = index
            })
            .on_choose(move |s: &mut Shell, name: &str, _| {
                let s = s.stream_mut();
                complete(s, view, name)
            })
            // No scrim: the composer and chat stay pressable; Escape closes the list.
            .build(k, layer);
    } else if let Some(spec) = commands::named(&page.composer.text) {
        column = column.child(
            ui::caption(k, format!("{} · {}", spec.usage, spec.hint))
                .key(view.key("chat-command-usage"))
                .wrap()
                .w_full(),
        );
    } else if let Some(list) = emotes::suggestions(s, view, id) {
        completion(s, k, layer, view, id, &list);
    }
    let reason = blocked(s, channel);
    let off = reason.is_some();
    let count = page.composer.text.chars().count();
    let mut trailing = row().gap(2.0).center_y();
    if count >= COUNT_FROM {
        let r = theme::rose();
        let tone = if count > LIMIT {
            k.c.danger.fg
        } else if count > LIMIT - 20 {
            r.gold
        } else {
            k.c.text_faint
        };
        trailing = trailing.child(
            text(format!("{count}/{LIMIT}"))
                .key(view.key("chat-count"))
                .font(k.ty.small)
                .color(tone)
                .label(format!("{count} of {LIMIT} characters"))
                .mr(2.0),
        );
    }
    trailing = trailing.child(emotes::button(s, k, view, id, off));
    emotes::picker(s, k, layer, view, id);
    let (typed, keyed, sent, pressed) = (
        id.to_string(),
        id.to_string(),
        id.to_string(),
        id.to_string(),
    );
    column = column.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                TextInput::new(&page.composer)
                    .placeholder(match &reason {
                        Some(_) => "Sending is off in this channel".to_string(),
                        None => format!("Send a message to {}", channel.login),
                    })
                    .label("Chat message")
                    .width(None)
                    .disabled(off)
                    .trailing(trailing)
                    .on_edit(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut s.chat.view_mut(view).composer
                    })
                    .on_key(move |s: &mut Shell, event, _| {
                        let s = s.stream_mut();
                        composer_key(s, view, &keyed, event)
                    })
                    .on_change(move |s: &mut Shell, _| {
                        let s = s.stream_mut();
                        s.chat.view_mut(view).suggest = Suggest::default();
                        emotes::edited(s, view, &typed);
                    })
                    .on_submit(move |s: &mut Shell, _| {
                        let s = s.stream_mut();
                        send(s, view, &sent)
                    })
                    .build(k)
                    .key(input)
                    .grow(1.0)
                    .shrink(),
            )
            .child(
                IconButton::new(&icons::SEND)
                    .variant(IconButtonVariant::Contrast)
                    .label("Send")
                    .disabled(page.sending || off)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        send(s, view, &pressed)
                    })
                    .build(k)
                    .key(view.key("chat-send")),
            ),
    );
    if let Some(reason) = reason {
        column = column.child(ui::note(k, reason).key(view.key("chat-send-off")));
    }
    // The card shows moderation errors while it is open.
    let moderation_error = s
        .moderation
        .error
        .as_ref()
        .filter(|_| s.moderation.user.is_none());
    for error in [page.error.as_ref(), moderation_error]
        .into_iter()
        .flatten()
    {
        column = column.child(ui::error_text(k, "chat-error", error).key(view.key("chat-error")));
    }
    column
}

/// The `:` emote or `@` chatter list over `view`'s composer.
fn completion(
    s: &State,
    k: &Kit,
    layer: &mut Vec<El>,
    view: ChatView,
    channel: &str,
    list: &emotes::Suggestions,
) {
    let (key, label, empty) = match list.trigger {
        Trigger::Emote => ("chat-emote-complete", "Emotes", "No matching emotes"),
        Trigger::Mention => (
            "chat-mention-complete",
            "Chatters",
            "Nobody here by that name yet",
        ),
    };
    let active = s
        .chat
        .view(view)
        .complete
        .active
        .min(list.items.len().saturating_sub(1));
    let items: Vec<PopupItem> = list
        .items
        .iter()
        .map(|item| match item {
            Suggestion::Emote { name, url, origin } => PopupItem::new(name.as_str(), name.as_str())
                .description(origin.as_str())
                .leading(emotes::art(k, &s.images, url, 22.0, 2.0)),
            Suggestion::Chatter { login, name, color } => {
                PopupItem::new(login.as_str(), format!("@{name}"))
                    .leading(row().w(8.0).h(8.0).radius(4.0).fill(*color).mx(4.0))
            }
        })
        .collect();
    let channel = channel.to_string();
    let input = view.key("chat-composer");
    PopupList::new(view.key(key), input.clone())
        .anchored(input, Side::Top, Align::Start, 6.0)
        .width(300.0)
        .max_height(36.0 * 7.0)
        .items(items)
        .active((!list.items.is_empty()).then_some(active))
        .empty_message(empty)
        .label(label)
        .on_active(move |s: &mut Shell, index| {
            let s = s.stream_mut();
            s.chat.view_mut(view).complete.active = index
        })
        .on_choose(move |s: &mut Shell, id: &str, _| {
            let s = s.stream_mut();
            emotes::choose(s, view, &channel, id)
        })
        // No scrim: the composer and chat stay pressable; Escape closes the list.
        .build(k, layer);
}

fn icon_glyph(k: &Kit, glyph: &'static rune::Icon) -> El {
    rune::icon(glyph, 14.0).color(k.c.icon_muted)
}

#[cfg(test)]
mod tests {
    use super::super::{Purpose, receive};

    mod view {
        use super::super::super::test_support::{calls, compose, key, press, scene, settle, typed};
        use crate::StreamState;
        use rune::Key;
        use serde_json::json;

        #[test]
        fn the_composer_keeps_focus_after_a_message_is_sent() {
            let mut rt = scene("chat");
            compose(&mut rt, "gl");
            key(&mut rt, Key::Enter);
            assert!(rt.state.stream().chat.main.sending);
            super::receive(
                rt.state.stream_mut(),
                super::Purpose::Send(crate::app::pages::chat::ChatView::Main),
                Ok(json!({ "kind": "sent", "messageId": "m-1" })),
            );
            settle(&mut rt);
            assert!(rt.state.stream().chat.main.composer.text.is_empty());
            assert!(
                rt.state.stream().chat.main.composer.focused,
                "the caret stays in the composer"
            );
            typed(&mut rt, "next");
            assert_eq!(
                rt.state.stream().chat.main.composer.text,
                "next",
                "typing continues without a click"
            );
        }

        #[test]
        fn typing_a_slash_lists_the_permitted_commands_and_tab_completes_the_highlighted_one() {
            let mut rt = scene("chat");
            compose(&mut rt, "/");
            // A viewer here (no moderation snapshot): only what needs no role.
            assert!(rt.find("chat-commands-option-help").is_some());
            assert!(rt.find("chat-commands-option-ban").is_none());

            let mut rt = scene("chat-commands");
            assert!(rt.find("chat-commands-option-ban").is_some());
            press(&mut rt, "chat-composer");
            typed(&mut rt, "un");
            assert!(rt.find("chat-commands-option-unban").is_some());
            assert!(
                rt.find("chat-commands-option-ban").is_none(),
                "filtered as typed"
            );
            key(&mut rt, Key::Down);
            assert_eq!(rt.state.stream().chat.main.suggest.active, 1);
            key(&mut rt, Key::Tab);
            assert_eq!(rt.state.stream().chat.main.composer.text, "/untimeout ");
            // With an argument under way the list closes and the usage shows.
            assert!(rt.find("chat-commands-content").is_none());
            assert!(rt.find("chat-command-usage").is_some());
            assert!(calls(&rt).is_empty(), "completing sends nothing");

            // Escape closes the list for this text; editing opens it again.
            let mut rt = scene("chat-commands");
            press(&mut rt, "chat-composer");
            key(&mut rt, Key::Escape);
            assert!(rt.find("chat-commands-content").is_none());
            typed(&mut rt, "b");
            assert!(rt.find("chat-commands-option-ban").is_some());
            key(&mut rt, Key::Enter);
            assert_eq!(rt.state.stream().chat.main.composer.text, "/ban ");
        }

        #[test]
        fn a_count_shows_near_twitchs_limit() {
            let mut rt = scene("chat");
            compose(&mut rt, &"a".repeat(399));
            assert!(rt.find("chat-count").is_none());
            typed(&mut rt, "b");
            assert!(rt.find("chat-count").is_some());
        }

        #[test]
        fn sending_is_off_with_its_reason_while_chat_is_cut_off_and_the_text_stays() {
            let mut rt = scene("chat");
            compose(&mut rt, "gl");
            rt.update(|s, _| {
                let s = s.stream_mut();
                if let Some(snapshot) = s.chat.snapshots.get_mut("1001") {
                    snapshot.state = stream_contract::TwitchChatState::Revoked;
                }
            });
            settle(&mut rt);
            assert!(rt.find("chat-send-off").is_some());
            press(&mut rt, "chat-send");
            key(&mut rt, Key::Enter);
            assert!(calls(&rt).is_empty(), "nothing is sent");
            assert!(!rt.state.stream().chat.main.sending);
            assert_eq!(rt.state.stream().chat.main.composer.text, "gl");
        }

        #[test]
        fn the_reply_chip_cancels_the_reply() {
            let mut rt = scene("chat-reply-docked");
            assert!(rt.find("chat-reply").is_some());
            assert!(rt.find("chat-command-usage").is_some());
            press(&mut rt, "chat-reply-cancel");
            assert!(rt.state.stream().chat.main.reply.is_none());
            assert!(rt.find("chat-reply").is_none());
        }
    }
}
