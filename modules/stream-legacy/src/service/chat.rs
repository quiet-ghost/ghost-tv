//! This device's own chat stream (`/api/chat/events`): the channel list, then a full frame per channel followed by
//! deltas. It always comes from this device's service, whichever workspace is on screen.

use std::io::BufRead;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

use serde::Deserialize;
use stream_contract::{OwnerChatChannel, TwitchChatFrame};

use super::client::ServiceClient;
use super::events::{StreamEnd, reconnecting};
use super::sse::SseParser;

#[derive(Debug)]
pub enum ChatEvent {
    Channels(Vec<OwnerChatChannel>),
    Frame(Box<TwitchChatFrame>),
    /// The stream dropped or chat is unavailable; it reopens by itself.
    Interrupted(String),
}

#[derive(Deserialize)]
struct Unavailable {
    message: String,
}

pub fn read_chat(reader: impl BufRead, sink: &mut dyn FnMut(ChatEvent)) -> StreamEnd {
    let mut parser = SseParser::default();
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                return StreamEnd::Retry(format!("the chat stream was interrupted: {error}"));
            }
        };
        let event = match parser.line(&line) {
            Ok(Some(event)) => event,
            Ok(None) => continue,
            Err(_) => return StreamEnd::Retry("a chat event exceeded the size limit".into()),
        };
        let parsed = match event.event.as_str() {
            "channels" => serde_json::from_str(&event.data).map(ChatEvent::Channels),
            "chat" => {
                serde_json::from_str(&event.data).map(|frame| ChatEvent::Frame(Box::new(frame)))
            }
            "unavailable" => match serde_json::from_str::<Unavailable>(&event.data) {
                Ok(unavailable) => return StreamEnd::Retry(unavailable.message),
                Err(error) => Err(error),
            },
            _ => continue,
        };
        match parsed {
            Ok(event) => sink(event),
            Err(error) => {
                return StreamEnd::Retry(format!(
                    "the service sent chat this app does not understand ({error}); update the app and the service together"
                ));
            }
        }
    }
    StreamEnd::Retry("the service closed the chat stream".into())
}

pub fn spawn(
    client: ServiceClient,
    stop: Arc<AtomicBool>,
    sink: impl FnMut(ChatEvent) + Send + 'static,
) -> JoinHandle<()> {
    reconnecting(
        move || client.open_stream("/api/chat/events"),
        |reader, sink| read_chat(reader, sink),
        ChatEvent::Interrupted,
        stop,
        sink,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_channels_then_frames_and_retries_when_unavailable() {
        let text = concat!(
            "event: channels\ndata: [{\"userId\":\"1001\",\"login\":\"sampleviewer\",\"kind\":\"own\"}]\n\n",
            "event: heartbeat\ndata: {}\n\n",
            "event: chat\ndata: {\"kind\":\"full\",\"snapshot\":{\"channelId\":\"1001\",\"epoch\":\"00000000-0000-4000-8000-000000000001\",",
            "\"revision\":0,\"receivedCount\":0,\"retainedBytes\":0,\"state\":\"live\",\"gaps\":0,\"messages\":[]}}\n\n",
            "event: unavailable\ndata: {\"message\":\"Sign in with Twitch before opening chat.\"}\n\n",
        );
        let mut events = Vec::new();
        let end = read_chat(Cursor::new(text), &mut |event| events.push(event));
        assert!(
            matches!(events.first(), Some(ChatEvent::Channels(channels)) if channels.len() == 1)
        );
        assert!(matches!(events.get(1), Some(ChatEvent::Frame(_))));
        assert_eq!(
            end,
            StreamEnd::Retry("Sign in with Twitch before opening chat.".into())
        );
    }
}
