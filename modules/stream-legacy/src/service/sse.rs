//! A minimal Server-Sent Events parser for the service's `/api/events` stream: `event:` and `data:` fields, comment
//! heartbeats (`: ping`), and a blank line that dispatches the event.

/// One dispatched event. `event` defaults to `message`, as the SSE specification says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Upper bound on one event's data; the service's largest snapshot is far smaller.
const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub struct SseParser {
    event: Option<String>,
    data: Vec<String>,
    size: usize,
}

/// A line pushed the pending event past `MAX_EVENT_BYTES`; the stream should be dropped and reopened.
#[derive(Debug, PartialEq, Eq)]
pub struct EventTooLarge;

impl SseParser {
    /// Feeds one line without its line ending; returns the event a blank line completes.
    pub fn line(&mut self, line: &str) -> Result<Option<SseEvent>, EventTooLarge> {
        if line.is_empty() {
            if self.data.is_empty() {
                self.event = None;
                return Ok(None);
            }
            let event = SseEvent {
                event: self.event.take().unwrap_or_else(|| "message".into()),
                data: self.data.join("\n"),
            };
            self.data.clear();
            self.size = 0;
            return Ok(Some(event));
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => {
                self.size += value.len() + 1;
                if self.size > MAX_EVENT_BYTES {
                    return Err(EventTooLarge);
                }
                self.data.push(value.to_string());
            }
            // `id` and `retry` are unused: every reconnect starts with a fresh snapshot.
            _ => {}
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parser: &mut SseParser, text: &str) -> Vec<SseEvent> {
        text.split('\n')
            .filter_map(|line| parser.line(line).ok().flatten())
            .collect()
    }

    #[test]
    fn dispatches_named_events_and_skips_heartbeats() {
        let mut parser = SseParser::default();
        let events = feed(
            &mut parser,
            "event: snapshot\ndata: {\"a\":1}\n\n: ping\n\nevent: change\ndata: {\"b\":2}\n\n",
        );
        assert_eq!(
            events,
            vec![
                SseEvent {
                    event: "snapshot".into(),
                    data: "{\"a\":1}".into()
                },
                SseEvent {
                    event: "change".into(),
                    data: "{\"b\":2}".into()
                },
            ]
        );
    }

    #[test]
    fn joins_multi_line_data_and_defaults_the_event_name() {
        let mut parser = SseParser::default();
        assert_eq!(
            feed(&mut parser, "data: one\ndata:two\n\n"),
            vec![SseEvent {
                event: "message".into(),
                data: "one\ntwo".into()
            }]
        );
    }

    #[test]
    fn rejects_oversized_events() {
        let mut parser = SseParser::default();
        let chunk = "x".repeat(1024 * 1024);
        let mut result = Ok(None);
        for _ in 0..9 {
            result = parser.line(&format!("data: {chunk}"));
            if result.is_err() {
                break;
            }
        }
        assert_eq!(result, Err(EventTooLarge));
    }
}
