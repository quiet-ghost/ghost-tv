//! Home's Whispers panel: the owner's whisper inbox from this device's own service (`/api/whispers`), live over
//! `/api/whispers/events`. The list shows each conversation's latest message, time and unread dot; opening one shows
//! its messages as bubbles with a composer (Enter sends, never resent automatically); New whisper starts one by login.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, ScrollSpec, TextEdit, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, TextInput};
use serde_json::{Value, json};
use stream_contract::{
    TwitchWhisperConversation, TwitchWhisperDirection, TwitchWhisperInbox, TwitchWhisperReceiving,
    TwitchWhisperSummary,
};

use super::home_dashboard::{self, PanelId};
use crate::app::state::{Call, Command, Page, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};
use crate::service::whisper_events::WhisperEvent;

/// Twitch's limit for a whisper to someone who has not whispered the owner before.
const MAX_CHARACTERS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A conversation read again after the inbox showed it changed.
    Conversation,
    /// A conversation opened (or shown while new whispers arrive): marks it read.
    Read,
    Send,
}

#[derive(Default)]
pub struct WhispersPanel {
    pub inbox: Option<Result<TwitchWhisperInbox, String>>,
    /// The live updates dropped while an inbox shows; they reconnect by themselves.
    pub interrupted: Option<String>,
    /// The conversation on screen, by Twitch user ID; `None` shows the list.
    pub open: Option<String>,
    pub conversation: Option<TwitchWhisperConversation>,
    pub composer: TextEdit,
    /// Starting a new whisper: the login field shows above the composer.
    pub composing: bool,
    pub login: TextEdit,
    /// A send waits for Twitch; the composer does not send twice.
    pub sending: bool,
    pub error: Option<String>,
}

fn call(purpose: Purpose, method: Method, path: String, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Whispers(purpose),
        method,
        path,
        body,
    }
}

/// Whether the panel is on screen: Home, with the Whispers panel shown.
fn shown(s: &State) -> bool {
    s.page == Page::Home
        && home_dashboard::layout(s)
            .iter()
            .any(|slot| slot.panel == PanelId::Whispers && slot.visible)
}

fn summary<'a>(inbox: &'a TwitchWhisperInbox, user_id: &str) -> Option<&'a TwitchWhisperSummary> {
    inbox
        .conversations
        .iter()
        .find(|entry| entry.user.user_id.as_str() == user_id)
}

/// Applies one event from the live inbox: an open conversation that changed is read again, and marked read while
/// the panel shows it.
pub fn apply(s: &mut State, event: WhisperEvent) {
    match event {
        WhisperEvent::Inbox(inbox) => {
            s.whispers.interrupted = None;
            let refresh = s.whispers.open.as_deref().and_then(|open| {
                let entry = summary(&inbox, open)?;
                let stale = s
                    .whispers
                    .conversation
                    .as_ref()
                    .is_none_or(|shown| shown.revision != entry.revision);
                stale.then(|| (open.to_string(), entry.unread > 0))
            });
            s.whispers.inbox = Some(Ok(*inbox));
            if let Some((user_id, unread)) = refresh {
                if unread && shown(s) {
                    mark_read(s, &user_id);
                } else {
                    s.commands.send(Command::Call(call(
                        Purpose::Conversation,
                        Method::Get,
                        format!("/api/whispers/{user_id}"),
                        None,
                    )));
                }
            }
        }
        WhisperEvent::Interrupted(reason) => {
            if matches!(s.whispers.inbox, Some(Ok(_))) {
                s.whispers.interrupted = Some(reason);
            } else {
                s.whispers.inbox = Some(Err(reason));
            }
        }
    }
}

fn mark_read(s: &mut State, user_id: &str) {
    s.commands.send(Command::Call(call(
        Purpose::Read,
        Method::Post,
        format!("/api/whispers/{user_id}/read"),
        None,
    )));
}

/// Opens a conversation and marks it read.
pub fn open(s: &mut State, user_id: &str) {
    let panel = &mut s.whispers;
    if panel.open.as_deref() != Some(user_id) {
        panel.conversation = None;
        panel.composer = TextEdit::default();
    }
    panel.open = Some(user_id.to_string());
    panel.composing = false;
    panel.error = None;
    mark_read(s, user_id);
}

/// Back to the list.
fn close(s: &mut State) {
    let panel = &mut s.whispers;
    panel.open = None;
    panel.conversation = None;
    panel.composing = false;
    panel.error = None;
}

fn start_new(s: &mut State) {
    close(s);
    s.whispers.composing = true;
    s.whispers.login = TextEdit::default();
    s.whispers.composer = TextEdit::default();
}

/// The send request for what is typed, or why it cannot be sent.
fn request(panel: &WhispersPanel) -> Result<Value, String> {
    let message = panel.composer.text.trim();
    if message.is_empty() {
        return Err("Type a message first.".into());
    }
    if message.chars().count() > MAX_CHARACTERS {
        return Err(format!(
            "Whispers are limited to {MAX_CHARACTERS} characters; this one has {}.",
            message.chars().count()
        ));
    }
    let to = if panel.composing {
        let login = panel.login.text.trim().trim_start_matches('@');
        if login.is_empty() {
            return Err("Enter the Twitch login to whisper.".into());
        }
        json!({ "kind": "login", "login": login.to_lowercase() })
    } else if let Some(user_id) = &panel.open {
        json!({ "kind": "user", "userId": user_id })
    } else {
        return Err("Open a conversation or start a new whisper.".into());
    };
    Ok(json!({ "to": to, "text": message }))
}

/// Sends what is typed, once: a failure keeps the text and is never resent automatically.
pub fn send(s: &mut State) {
    if s.whispers.sending {
        return;
    }
    match request(&s.whispers) {
        Ok(body) => {
            s.whispers.sending = true;
            s.whispers.error = None;
            s.commands.send(Command::Call(call(
                Purpose::Send,
                Method::Post,
                "/api/whispers".into(),
                Some(body),
            )));
        }
        Err(message) => s.whispers.error = Some(message),
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let conversation = parse::<TwitchWhisperConversation>(result).map_err(|error| error.message());
    match purpose {
        Purpose::Conversation | Purpose::Read => match conversation {
            Ok(conversation) => {
                if s.whispers.open.as_deref() == Some(conversation.user.user_id.as_str()) {
                    s.whispers.conversation = Some(conversation);
                }
            }
            Err(message) => s.whispers.error = Some(message),
        },
        Purpose::Send => {
            s.whispers.sending = false;
            match conversation {
                Ok(conversation) => {
                    let panel = &mut s.whispers;
                    panel.open = Some(conversation.user.user_id.to_string());
                    panel.conversation = Some(conversation);
                    panel.composing = false;
                    panel.composer.clear();
                    panel.login.clear();
                }
                Err(message) => s.whispers.error = Some(message),
            }
        }
    }
}

fn inbox(s: &State) -> Option<&TwitchWhisperInbox> {
    match &s.whispers.inbox {
        Some(Ok(inbox)) => Some(inbox),
        _ => None,
    }
}

/// `HH:MM` (UTC) from an RFC 3339 time.
fn time_of_day(at: &str) -> String {
    match at.split_once('T') {
        Some((_, time)) if time.len() >= 5 => time[..5].to_string(),
        _ => String::new(),
    }
}

/// The title bar's extras: the unread count and New whisper.
pub fn controls(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let unread = inbox(s).map_or(0, |inbox| inbox.unread);
    let mut bar = row().gap(6.0).center_y();
    if unread > 0 {
        bar = bar.child(
            row()
                .key("whispers-unread")
                .px(8.0)
                .py(2.0)
                .radius(999.0)
                .fill(k.alpha(r.iris, 0.18))
                .child(
                    text(format!("{unread} unread"))
                        .font(k.ty.small_medium)
                        .color(r.iris),
                ),
        );
    }
    bar.child(
        IconButton::new(&icons::PLUS)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .label("New whisper")
            .help("New whisper")
            .disabled(inbox(s).is_none_or(|inbox| !inbox.can_send))
            .on_press(|s: &mut Shell| start_new(s.stream_mut()))
            .build(k)
            .key("whispers-new"),
    )
}

/// One conversation in the list: name, latest message, its time and an unread dot.
fn conversation_row(k: &Kit, entry: &TwitchWhisperSummary) -> El {
    let r = theme::rose();
    let user_id = entry.user.user_id.to_string();
    let unread = entry.unread > 0;
    let preview = match entry.last.direction {
        TwitchWhisperDirection::Sent => format!("You: {}", entry.last.text.as_str()),
        TwitchWhisperDirection::Received => entry.last.text.to_string(),
    };
    let line = row()
        .w_full()
        .gap(10.0)
        .px(8.0)
        .py(6.0)
        .center_y()
        .radius(k.radius.md)
        .child(
            row()
                .w(30.0)
                .h(30.0)
                .radius(15.0)
                .fill(k.alpha(r.iris, 0.14))
                .center_y()
                .justify_center()
                .child(
                    text(
                        entry
                            .user
                            .name
                            .chars()
                            .next()
                            .map(|first| first.to_uppercase().to_string())
                            .unwrap_or_default(),
                    )
                    .font(k.ty.small_medium)
                    .color(r.iris),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(entry.user.name.as_str())
                        .font(if unread { k.ty.ui_medium } else { k.ty.ui })
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(
                    text(preview)
                        .font(k.ty.small)
                        .color(if unread {
                            k.c.text_base
                        } else {
                            k.c.text_muted
                        })
                        .truncate(),
                ),
        )
        .child(
            col()
                .items_end()
                .gap(4.0)
                .child(ui::caption(k, time_of_day(entry.last.at.as_str())))
                .child(if unread {
                    el().key(format!("whisper-unread-{user_id}"))
                        .w(8.0)
                        .h(8.0)
                        .radius(4.0)
                        .fill(r.iris)
                } else {
                    el().w(8.0).h(8.0)
                }),
        );
    let id = user_id.clone();
    k.interactive(line)
        .key(format!("whisper-{user_id}"))
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            open(s, &id)
        })
}

fn bubble(k: &Kit, text_value: &str, at: &str, sent: bool) -> El {
    let r = theme::rose();
    let body = col()
        .max_w(300.0)
        .gap(2.0)
        .px(10.0)
        .py(6.0)
        .radius(k.radius.lg)
        .fill(if sent {
            k.alpha(r.iris, 0.22)
        } else {
            k.c.layer_02
        })
        .child(
            text(text_value.to_string())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        )
        .child(ui::caption(k, time_of_day(at)));
    let line = row().w_full();
    if sent {
        line.child(spacer()).child(body)
    } else {
        line.child(body).child(spacer())
    }
}

fn composer(s: &State, k: &Kit) -> El {
    let panel = &s.whispers;
    let can_send = inbox(s).is_some_and(|inbox| inbox.can_send);
    let placeholder = match &panel.conversation {
        Some(conversation) if !panel.composing => {
            format!("Whisper {}", conversation.user.name.as_str())
        }
        _ => "Write a whisper".to_string(),
    };
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            TextInput::new(&panel.composer)
                .placeholder(placeholder)
                .label("Whisper")
                .width(None)
                .disabled(!can_send)
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.whispers.composer
                })
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    send(s)
                })
                .build(k)
                .key("whisper-composer")
                .grow(1.0)
                .shrink(),
        )
        .child(
            IconButton::new(&icons::SEND)
                .variant(IconButtonVariant::Contrast)
                .label("Send whisper")
                .disabled(panel.sending || !can_send)
                .on_press(|s: &mut Shell| send(s.stream_mut()))
                .build(k)
                .key("whisper-send"),
        )
}

fn back(k: &Kit) -> El {
    IconButton::new(&icons::CHEVRON_LEFT)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .label("All whispers")
        .help("All whispers")
        .on_press(|s: &mut Shell| close(s.stream_mut()))
        .build(k)
        .key("whispers-back")
}

fn conversation_view(s: &State, k: &Kit, user_id: &str) -> El {
    let panel = &s.whispers;
    let shown = panel
        .conversation
        .as_ref()
        .filter(|conversation| conversation.user.user_id.as_str() == user_id);
    let listed = inbox(s).and_then(|inbox| summary(inbox, user_id));
    let (name, login) = match (shown, listed) {
        (Some(conversation), _) => (
            conversation.user.name.to_string(),
            conversation.user.login.to_string(),
        ),
        (None, Some(entry)) => (entry.user.name.to_string(), entry.user.login.to_string()),
        (None, None) => (String::new(), String::new()),
    };
    let header = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(back(k))
        .child(
            text(name)
                .key("whisper-name")
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        )
        .child(ui::caption(k, format!("@{login}")).truncate());
    let mut list = col().w_full().gap(6.0).key("whisper-messages");
    match shown {
        Some(conversation) => {
            if conversation.earlier {
                list = list.child(ui::note(k, "Older messages are not kept."));
            }
            for message in &conversation.messages {
                list = list.child(bubble(
                    k,
                    message.text.as_str(),
                    message.at.as_str(),
                    message.direction == TwitchWhisperDirection::Sent,
                ));
            }
        }
        None => list = list.child(ui::caption(k, "Reading the conversation…")),
    }
    col()
        .w_full()
        .gap(10.0)
        .child(header)
        .child(
            col()
                .w_full()
                .h(300.0)
                .min_h(0.0)
                .child(list.scroll(ScrollSpec { stick_bottom: true })),
        )
        .child(composer(s, k))
}

fn new_view(s: &State, k: &Kit) -> El {
    let panel = &s.whispers;
    col()
        .w_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(back(k))
                .child(text("New whisper").font(k.ty.ui_medium).color(k.c.text_base)),
        )
        .child(
            TextInput::new(&panel.login)
                .placeholder("Twitch login")
                .label("Recipient")
                .width(None)
                .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut s.whispers.login })
                .on_submit(|s: &mut Shell, _| { let s = s.stream_mut(); send(s) })
                .build(k)
                .key("whisper-login"),
        )
        .child(composer(s, k))
        .child(ui::note(
            k,
            "Twitch needs a verified phone number to send whispers, and some people only accept them from friends.",
        ))
}

fn list_view(k: &Kit, inbox: &TwitchWhisperInbox) -> El {
    if inbox.conversations.is_empty() {
        return col()
            .w_full()
            .gap(10.0)
            .key("whispers-empty")
            .child(ui::note(
                k,
                "Whispers sent to you appear here as they arrive. ghost-stream keeps the latest 50 conversations until it restarts.",
            ))
            .child(
                Button::new("New whisper")
                    .icon(&icons::PLUS)
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Regular)
                    .disabled(!inbox.can_send)
                    .on_press(|s: &mut Shell| start_new(s.stream_mut()))
                    .build(k)
                    .key("whispers-start"),
            );
    }
    let mut list = col().w_full().gap(2.0).key("whispers-list");
    for entry in &inbox.conversations {
        list = list.child(conversation_row(k, entry));
    }
    col()
        .w_full()
        .max_h(360.0)
        .min_h(0.0)
        .child(list.scroll(ScrollSpec {
            stick_bottom: false,
        }))
}

/// The panel's body (content only; the tile gives the title bar and padding).
pub fn body(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let Some(result) = &s.whispers.inbox else {
        return ui::caption(k, "Reading your whispers…");
    };
    let inbox = match result {
        Ok(inbox) => inbox,
        Err(message) => return ui::error_text(k, "whispers-unavailable", message),
    };
    let mut body = col().w_full().gap(10.0);
    match &inbox.receiving {
        TwitchWhisperReceiving::Unavailable(message) => {
            body = body.child(ui::error_text(k, "whispers-receiving", message));
        }
        TwitchWhisperReceiving::Interrupted(message) => {
            body = body.child(
                row()
                    .key("whispers-receiving")
                    .gap(6.0)
                    .center_y()
                    .child(icon(&icons::INFO, 14.0).color(r.gold))
                    .child(ui::caption(k, message.as_str()).wrap().grow(1.0)),
            );
        }
        TwitchWhisperReceiving::Connecting | TwitchWhisperReceiving::Live => {}
    }
    if let Some(reason) = &s.whispers.interrupted {
        body = body.child(ui::caption(k, format!("Reconnecting… ({reason})")).wrap());
    }
    if !inbox.can_send && !matches!(inbox.receiving, TwitchWhisperReceiving::Unavailable(_)) {
        body = body.child(ui::note(
            k,
            "Sign in again (Settings → Twitch account) to send whispers.",
        ));
    }
    body = if s.whispers.composing {
        body.child(new_view(s, k))
    } else if let Some(user_id) = &s.whispers.open {
        body.child(conversation_view(s, k, user_id))
    } else {
        body.child(list_view(k, inbox))
    };
    if let Some(error) = &s.whispers.error {
        body = body.child(ui::error_text(k, "whisper-error", error));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    const INBOX: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/whisper-inbox.json");
    const CONVERSATION: &str = include_str!(
        "../../../../../crates/stream-contract/tests/fixtures/whisper-conversation.json"
    );

    fn inbox() -> TwitchWhisperInbox {
        serde_json::from_str(INBOX).expect("fixture")
    }

    fn conversation() -> Value {
        serde_json::from_str(CONVERSATION).expect("fixture")
    }

    fn last_call(s: &State) -> Option<&Call> {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => Some(call),
            _ => None,
        }
    }

    #[test]
    fn opening_a_conversation_marks_it_read_and_shows_its_answer() {
        let mut s = State::default();
        apply(&mut s, WhisperEvent::Inbox(Box::new(inbox())));
        assert!(s.commands.sent.is_empty(), "nothing open, nothing read");
        open(&mut s, "2002");
        let call = last_call(&s).expect("a read");
        assert_eq!(call.method, Method::Post);
        assert_eq!(call.path, "/api/whispers/2002/read");
        receive(&mut s, Purpose::Read, Ok(conversation()));
        assert_eq!(
            s.whispers
                .conversation
                .as_ref()
                .map(|shown| shown.messages.len()),
            Some(3)
        );
        // An answer for a conversation no longer open is not shown.
        close(&mut s);
        receive(&mut s, Purpose::Read, Ok(conversation()));
        assert!(s.whispers.conversation.is_none());
    }

    #[test]
    fn a_newer_whisper_in_the_open_conversation_reads_it_again() {
        let mut s = State::default();
        let mut listed = inbox();
        open(&mut s, "2002");
        receive(&mut s, Purpose::Read, Ok(conversation()));
        let sent = s.commands.sent.len();
        // The same revision changes nothing.
        let revision = s.whispers.conversation.as_ref().map_or(0, |c| c.revision);
        if let Some(entry) = listed
            .conversations
            .iter_mut()
            .find(|entry| entry.user.user_id.as_str() == "2002")
        {
            entry.revision = revision;
        }
        apply(&mut s, WhisperEvent::Inbox(Box::new(listed.clone())));
        assert_eq!(s.commands.sent.len(), sent);
        // A newer one with unread messages, panel hidden (the default layout): read without marking.
        if let Some(entry) = listed
            .conversations
            .iter_mut()
            .find(|entry| entry.user.user_id.as_str() == "2002")
        {
            entry.revision = revision + 1;
            entry.unread = 1;
        }
        apply(&mut s, WhisperEvent::Inbox(Box::new(listed.clone())));
        assert_eq!(
            last_call(&s).map(|call| call.path.as_str()),
            Some("/api/whispers/2002")
        );
        // Shown on Home: the same change marks it read.
        s.home.layouts.current_mut().slots = home_dashboard::default_layout();
        for slot in &mut s.home.layouts.current_mut().slots {
            if slot.panel == PanelId::Whispers {
                slot.visible = true;
            }
        }
        apply(&mut s, WhisperEvent::Inbox(Box::new(listed)));
        assert_eq!(
            last_call(&s).map(|call| call.path.as_str()),
            Some("/api/whispers/2002/read")
        );
    }

    #[test]
    fn sends_to_the_open_conversation_or_a_login_once_and_keeps_text_on_failure() {
        let mut s = State::default();
        apply(&mut s, WhisperEvent::Inbox(Box::new(inbox())));
        open(&mut s, "2002");
        s.whispers.composer = TextEdit::new("  see you at 8 ");
        send(&mut s);
        let call = last_call(&s).expect("a send").clone();
        assert_eq!(call.path, "/api/whispers");
        assert_eq!(
            call.body,
            Some(json!({ "to": { "kind": "user", "userId": "2002" }, "text": "see you at 8" }))
        );
        // Pressing again while Twitch answers sends nothing more.
        let count = s.commands.sent.len();
        send(&mut s);
        assert_eq!(s.commands.sent.len(), count);
        receive(
            &mut s,
            Purpose::Send,
            Err(ServiceError::Local(
                "Twitch did not deliver it. Nothing was sent.".into(),
            )),
        );
        assert!(!s.whispers.sending);
        assert_eq!(s.whispers.composer.text, "  see you at 8 ");
        assert!(s.whispers.error.is_some());
        assert_eq!(s.commands.sent.len(), count, "a failure is not resent");

        start_new(&mut s);
        s.whispers.login = TextEdit::new("@NewViewer");
        s.whispers.composer = TextEdit::new("welcome!");
        send(&mut s);
        assert_eq!(
            last_call(&s).and_then(|call| call.body.clone()),
            Some(json!({ "to": { "kind": "login", "login": "newviewer" }, "text": "welcome!" }))
        );
        receive(&mut s, Purpose::Send, Ok(conversation()));
        assert!(!s.whispers.composing);
        assert_eq!(s.whispers.open.as_deref(), Some("2002"));
        assert!(s.whispers.composer.text.is_empty());
    }

    #[test]
    fn refuses_an_empty_or_too_long_whisper_locally() {
        let mut s = State::default();
        start_new(&mut s);
        s.whispers.composer = TextEdit::new("hi");
        send(&mut s);
        assert!(s.commands.sent.is_empty());
        assert!(
            s.whispers
                .error
                .as_deref()
                .is_some_and(|error| error.contains("login"))
        );
        s.whispers.login = TextEdit::new("slotfan");
        s.whispers.composer = TextEdit::new("x".repeat(501));
        send(&mut s);
        assert!(s.commands.sent.is_empty());
    }
}
