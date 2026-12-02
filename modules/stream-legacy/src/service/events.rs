//! The service's `/api/events` stream on its own thread: parsed contract events, reconnecting with backoff. Every
//! reconnect starts with a full snapshot, so nothing is replayed.

use std::io::BufRead;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Deserialize;
use stream_contract::{HostEventChange, HostEventClosed, HostEventSnapshot};

use super::client::ServiceClient;
use super::sse::SseParser;

/// What the stream reports to the app.
#[derive(Debug)]
pub enum StreamEvent {
    Snapshot(Box<HostEventSnapshot>),
    Change(Box<HostEventChange>),
    /// The host ended this session's stream (revoked, or replaced by a newer window); do not reopen it.
    Closed(HostEventClosed),
    /// The connection dropped or the host could not serve a domain; reconnecting.
    Interrupted(String),
}

/// Why one connection ended.
#[derive(Debug, PartialEq, Eq)]
pub enum StreamEnd {
    /// The host closed it for good.
    Closed,
    /// Reopen after a delay.
    Retry(String),
}

#[derive(Deserialize)]
struct Unavailable {
    message: String,
}

/// Reads one connection until it ends, forwarding each event.
pub fn read_stream(reader: impl BufRead, sink: &mut impl FnMut(StreamEvent)) -> StreamEnd {
    let mut parser = SseParser::default();
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                return StreamEnd::Retry(format!("the event stream was interrupted: {error}"));
            }
        };
        let event = match parser.line(&line) {
            Ok(Some(event)) => event,
            Ok(None) => continue,
            Err(_) => return StreamEnd::Retry("an event exceeded the size limit".into()),
        };
        let parsed = match event.event.as_str() {
            "snapshot" => {
                serde_json::from_str(&event.data).map(|s| StreamEvent::Snapshot(Box::new(s)))
            }
            "change" => serde_json::from_str(&event.data).map(|c| StreamEvent::Change(Box::new(c))),
            "closed" => match serde_json::from_str::<HostEventClosed>(&event.data) {
                Ok(closed) => {
                    sink(StreamEvent::Closed(closed));
                    return StreamEnd::Closed;
                }
                Err(error) => Err(error),
            },
            "unavailable" => match serde_json::from_str::<Unavailable>(&event.data) {
                Ok(unavailable) => return StreamEnd::Retry(unavailable.message),
                Err(error) => Err(error),
            },
            // Unknown events come from a newer service; skipping them keeps older clients working.
            _ => continue,
        };
        match parsed {
            Ok(event) => sink(event),
            Err(error) => {
                return StreamEnd::Retry(format!(
                    "the service sent an event this app does not understand ({error}); update the app and the service together"
                ));
            }
        }
    }
    StreamEnd::Retry("the service closed the event stream".into())
}

const BACKOFF: [Duration; 5] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];

/// Waits `delay`, waking early when `stop` is set; returns whether to keep going.
fn pause(delay: Duration, stop: &AtomicBool) -> bool {
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while waited < delay {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(step);
        waited += step;
    }
    !stop.load(Ordering::Relaxed)
}

/// Keeps a stream open until `stop` is set or the host closes it. A stream blocked in a read notices `stop` when the
/// next heartbeat arrives (within 20 s).
pub fn spawn(
    client: ServiceClient,
    stop: Arc<AtomicBool>,
    sink: impl FnMut(StreamEvent) + Send + 'static,
) -> JoinHandle<()> {
    reconnecting(
        move || client.open_events(),
        |reader, sink| read_stream(reader, &mut |event| sink(event)),
        StreamEvent::Interrupted,
        stop,
        sink,
    )
}

/// Keeps a stream open: `read` forwards its events, and after anything but a deliberate close the reason goes to
/// `sink` through `interrupted` and the stream reopens with backoff, until `stop` is set.
pub fn reconnecting<E: Send + 'static>(
    open: impl Fn() -> Result<Box<dyn BufRead + Send>, super::client::ServiceError> + Send + 'static,
    read: impl Fn(Box<dyn BufRead + Send>, &mut dyn FnMut(E)) -> StreamEnd + Send + 'static,
    interrupted: fn(String) -> E,
    stop: Arc<AtomicBool>,
    mut sink: impl FnMut(E) + Send + 'static,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut failures = 0usize;
        while !stop.load(Ordering::Relaxed) {
            let end = match open() {
                Ok(reader) => {
                    let mut delivered = false;
                    let end = read(reader, &mut |event| {
                        delivered = true;
                        if !stop.load(Ordering::Relaxed) {
                            sink(event);
                        }
                    });
                    if delivered {
                        failures = 0;
                    }
                    end
                }
                Err(error) => StreamEnd::Retry(error.message()),
            };
            match end {
                StreamEnd::Closed => return,
                StreamEnd::Retry(reason) => {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    sink(interrupted(reason));
                    let delay = BACKOFF[failures.min(BACKOFF.len() - 1)];
                    failures += 1;
                    if !pause(delay, &stop) {
                        return;
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const SNAPSHOT: &str =
        include_str!("../../../../crates/stream-contract/tests/fixtures/event-snapshot.json");

    fn collect(text: String) -> (Vec<StreamEvent>, StreamEnd) {
        let mut events = Vec::new();
        let end = read_stream(Cursor::new(text), &mut |event| events.push(event));
        (events, end)
    }

    #[test]
    fn forwards_a_real_snapshot_then_changes_and_skips_unknown_events() {
        let compact: serde_json::Value = serde_json::from_str(SNAPSHOT).expect("fixture");
        let text = format!(
            "event: snapshot\ndata: {compact}\n\n: ping\n\nevent: future\ndata: {{}}\n\nevent: change\ndata: {{\"domain\":\"grants\",\"revision\":2,\"value\":{{\"role\":\"owner\",\"grants\":[\"calls\"]}}}}\n\n"
        );
        let (events, end) = collect(text);
        assert!(matches!(
            events.as_slice(),
            [StreamEvent::Snapshot(_), StreamEvent::Change(_)]
        ));
        assert_eq!(
            end,
            StreamEnd::Retry("the service closed the event stream".into())
        );
    }

    #[test]
    fn stops_for_good_when_the_host_closes_the_session() {
        let (events, end) = collect(
            "event: closed\ndata: {\"reason\":\"revoked\",\"message\":\"Pairing revoked.\"}\n\n"
                .into(),
        );
        assert!(matches!(events.as_slice(), [StreamEvent::Closed(_)]));
        assert_eq!(end, StreamEnd::Closed);
    }

    #[test]
    fn retries_on_unavailable_and_on_events_it_cannot_read() {
        let (_, end) =
            collect("event: unavailable\ndata: {\"message\":\"Storage is busy.\"}\n\n".into());
        assert_eq!(end, StreamEnd::Retry("Storage is busy.".into()));
        let (events, end) = collect("event: change\ndata: {\"domain\":\"nope\"}\n\n".into());
        assert!(events.is_empty());
        assert!(matches!(end, StreamEnd::Retry(reason) if reason.contains("does not understand")));
    }
}
