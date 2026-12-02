//! This device owner's whisper inbox, live (`/api/whispers/events`): the whole inbox on connecting, then again whenever
//! a whisper arrives, one is sent or read, or receiving changes. It always comes from this device's service.

use std::io::BufRead;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

use serde::Deserialize;
use stream_contract::TwitchWhisperInbox;

use super::client::ServiceClient;
use super::events::{StreamEnd, reconnecting};
use super::sse::SseParser;

#[derive(Debug)]
pub enum WhisperEvent {
    Inbox(Box<TwitchWhisperInbox>),
    /// The stream dropped or whispers are unavailable (signed out); it reopens by itself.
    Interrupted(String),
}

#[derive(Deserialize)]
struct Unavailable {
    message: String,
}

pub fn read_whispers(reader: impl BufRead, sink: &mut dyn FnMut(WhisperEvent)) -> StreamEnd {
    let mut parser = SseParser::default();
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                return StreamEnd::Retry(format!("whisper updates were interrupted: {error}"));
            }
        };
        let event = match parser.line(&line) {
            Ok(Some(event)) => event,
            Ok(None) => continue,
            Err(_) => return StreamEnd::Retry("a whisper update exceeded the size limit".into()),
        };
        let parsed = match event.event.as_str() {
            "inbox" => {
                serde_json::from_str(&event.data).map(|inbox| WhisperEvent::Inbox(Box::new(inbox)))
            }
            "unavailable" => match serde_json::from_str::<Unavailable>(&event.data) {
                Ok(unavailable) => return StreamEnd::Retry(unavailable.message),
                Err(error) => Err(error),
            },
            // Heartbeats, and events from a newer service.
            _ => continue,
        };
        match parsed {
            Ok(event) => sink(event),
            Err(error) => {
                return StreamEnd::Retry(format!(
                    "the service sent a whisper update this app does not understand ({error}); update the app and the service together"
                ));
            }
        }
    }
    StreamEnd::Retry("the service closed whisper updates".into())
}

pub fn spawn(
    client: ServiceClient,
    stop: Arc<AtomicBool>,
    sink: impl FnMut(WhisperEvent) + Send + 'static,
) -> JoinHandle<()> {
    reconnecting(
        move || client.open_stream("/api/whispers/events"),
        |reader, sink| read_whispers(reader, sink),
        WhisperEvent::Interrupted,
        stop,
        sink,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const INBOX: &str =
        include_str!("../../../../crates/stream-contract/tests/fixtures/whisper-inbox.json");

    #[test]
    fn reads_inboxes_skips_heartbeats_and_retries_when_unavailable() {
        let compact: serde_json::Value = serde_json::from_str(INBOX).expect("fixture");
        let text = format!(
            "event: inbox\ndata: {compact}\n\nevent: heartbeat\ndata: {{}}\n\nevent: future\ndata: {{}}\n\nevent: unavailable\ndata: {{\"message\":\"Sign in with Twitch first.\"}}\n\n"
        );
        let mut events = Vec::new();
        let end = read_whispers(Cursor::new(text), &mut |event| events.push(event));
        assert!(matches!(events.as_slice(), [WhisperEvent::Inbox(inbox)] if inbox.unread == 3));
        assert_eq!(end, StreamEnd::Retry("Sign in with Twitch first.".into()));
    }

    #[test]
    fn an_unreadable_inbox_reconnects_instead_of_showing_it() {
        let mut events = Vec::new();
        let end = read_whispers(
            Cursor::new("event: inbox\ndata: {\"unread\":\"x\"}\n\n"),
            &mut |event| events.push(event),
        );
        assert!(events.is_empty());
        assert!(matches!(end, StreamEnd::Retry(reason) if reason.contains("does not understand")));
    }
}
