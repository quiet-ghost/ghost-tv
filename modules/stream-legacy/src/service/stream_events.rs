//! This device's live stream manager (`/api/stream/events`): a full snapshot on connecting, then a new one whenever
//! Twitch reports a change (polls, predictions, going live, follows, ads), at most two a second. It always comes from
//! this device's service, with the owner's own sign-in.

use std::io::BufRead;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

use serde::Deserialize;
use stream_contract::TwitchStreamSnapshot;

use super::client::ServiceClient;
use super::events::{StreamEnd, reconnecting};
use super::sse::SseParser;

#[derive(Debug)]
pub enum StreamManagerEvent {
    Snapshot(Box<TwitchStreamSnapshot>),
    /// The stream dropped or the stream manager is unavailable (signed out, Twitch down); it reopens by itself.
    Interrupted(String),
}

#[derive(Deserialize)]
struct Unavailable {
    message: String,
}

pub fn read_stream_manager(
    reader: impl BufRead,
    sink: &mut dyn FnMut(StreamManagerEvent),
) -> StreamEnd {
    let mut parser = SseParser::default();
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                return StreamEnd::Retry(format!(
                    "the stream manager's updates were interrupted: {error}"
                ));
            }
        };
        let event = match parser.line(&line) {
            Ok(Some(event)) => event,
            Ok(None) => continue,
            Err(_) => {
                return StreamEnd::Retry("a stream manager update exceeded the size limit".into());
            }
        };
        let parsed = match event.event.as_str() {
            "snapshot" => serde_json::from_str(&event.data)
                .map(|snapshot| StreamManagerEvent::Snapshot(Box::new(snapshot))),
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
                    "the service sent a stream manager update this app does not understand ({error}); update the app and the service together"
                ));
            }
        }
    }
    StreamEnd::Retry("the service closed the stream manager's updates".into())
}

pub fn spawn(
    client: ServiceClient,
    stop: Arc<AtomicBool>,
    sink: impl FnMut(StreamManagerEvent) + Send + 'static,
) -> JoinHandle<()> {
    reconnecting(
        move || client.open_stream("/api/stream/events"),
        |reader, sink| read_stream_manager(reader, sink),
        StreamManagerEvent::Interrupted,
        stop,
        sink,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const SNAPSHOT: &str =
        include_str!("../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");

    #[test]
    fn reads_snapshots_skips_heartbeats_and_retries_when_unavailable() {
        let compact: serde_json::Value = serde_json::from_str(SNAPSHOT).expect("fixture");
        let text = format!(
            "event: snapshot\ndata: {compact}\n\nevent: heartbeat\ndata: {{}}\n\nevent: future\ndata: {{}}\n\nevent: snapshot\ndata: {compact}\n\nevent: unavailable\ndata: {{\"message\":\"Sign in with Twitch first.\"}}\n\n"
        );
        let mut events = Vec::new();
        let end = read_stream_manager(Cursor::new(text), &mut |event| events.push(event));
        assert!(matches!(
            events.as_slice(),
            [
                StreamManagerEvent::Snapshot(_),
                StreamManagerEvent::Snapshot(_)
            ]
        ));
        assert_eq!(end, StreamEnd::Retry("Sign in with Twitch first.".into()));
    }

    #[test]
    fn an_unreadable_snapshot_reconnects_instead_of_showing_it() {
        let mut events = Vec::new();
        let end = read_stream_manager(
            Cursor::new("event: snapshot\ndata: {\"channelId\":1}\n\n"),
            &mut |event| events.push(event),
        );
        assert!(events.is_empty());
        assert!(matches!(end, StreamEnd::Retry(reason) if reason.contains("does not understand")));
    }
}
