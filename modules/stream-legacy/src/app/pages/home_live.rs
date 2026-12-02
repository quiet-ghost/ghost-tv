//! Home's live updates: snapshots from this device's `/api/stream/events` replace the one shown as Twitch reports
//! changes, so polls, predictions, live status and follows move without Home polling. Typed stream info edits are
//! kept, as with a manual refresh; nothing here changes layout.

use stream_contract::{
    TwitchStreamBroadcast, TwitchStreamSnapshot, TwitchStreamSnapshotBroadcast as Broadcast,
};

use crate::app::images;
use crate::app::pages::{home, panel_preview};
use crate::app::state::State;
use crate::service::stream_events::StreamManagerEvent;

/// Applies one event from the live stream manager.
pub fn apply(s: &mut State, event: StreamManagerEvent) {
    match event {
        StreamManagerEvent::Snapshot(snapshot) => {
            s.home.interrupted = None;
            present(s, *snapshot);
        }
        // A snapshot already shown stays (it reconnects by itself); without one, the reason is what Home shows.
        StreamManagerEvent::Interrupted(reason) => {
            if matches!(s.home.snapshot, Some(Ok(_))) {
                s.home.interrupted = Some(reason);
            } else {
                s.home.snapshot = Some(Err(reason));
            }
        }
    }
}

/// A snapshot from a one-off read (Refresh, or after an action). The live stream may already have shown a newer one;
/// an older read is not shown over it.
pub fn present_read(s: &mut State, snapshot: TwitchStreamSnapshot) {
    if let Some(Ok(shown)) = &s.home.snapshot
        && shown.fetched_at.as_str() > snapshot.fetched_at.as_str()
    {
        return;
    }
    present(s, snapshot);
}

/// Shows `snapshot`, asking for its live preview image.
fn present(s: &mut State, snapshot: TwitchStreamSnapshot) {
    if let Broadcast::Ready {
        value: TwitchStreamBroadcast::Live { thumbnail_url, .. },
    } = &snapshot.broadcast
    {
        images::request(s, thumbnail_url.clone());
    }
    home::show(s, snapshot);
    panel_preview::refresh(s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::TextEdit;

    const SNAPSHOT: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");

    fn snapshot(fetched_at: &str, title: &str) -> TwitchStreamSnapshot {
        let mut value: serde_json::Value = serde_json::from_str(SNAPSHOT).expect("fixture");
        value["fetchedAt"] = fetched_at.into();
        value["info"]["title"] = title.into();
        serde_json::from_value(value).expect("snapshot")
    }

    fn title(s: &State) -> Option<String> {
        match &s.home.snapshot {
            Some(Ok(snapshot)) => Some(snapshot.info.title.to_string()),
            _ => None,
        }
    }

    #[test]
    fn live_snapshots_replace_the_shown_one_and_keep_typed_edits() {
        let mut s = State::default();
        apply(
            &mut s,
            StreamManagerEvent::Snapshot(Box::new(snapshot(
                "2026-11-10T12:00:00.000Z",
                "Saturday bonus hunt",
            ))),
        );
        assert_eq!(s.home.info.title.text, "Saturday bonus hunt");
        s.home.info.title = TextEdit::new("My own title");
        apply(
            &mut s,
            StreamManagerEvent::Snapshot(Box::new(snapshot(
                "2026-11-10T12:00:05.000Z",
                "Changed on Twitch",
            ))),
        );
        assert_eq!(title(&s).as_deref(), Some("Changed on Twitch"));
        assert_eq!(s.home.info.title.text, "My own title", "the edit survives");
    }

    #[test]
    fn an_interruption_keeps_the_last_snapshot_and_an_older_read_does_not_replace_a_newer_one() {
        let mut s = State::default();
        apply(
            &mut s,
            StreamManagerEvent::Interrupted("Sign in first.".into()),
        );
        assert!(matches!(&s.home.snapshot, Some(Err(reason)) if reason == "Sign in first."));
        apply(
            &mut s,
            StreamManagerEvent::Snapshot(Box::new(snapshot("2026-11-10T12:00:05.000Z", "Live"))),
        );
        apply(&mut s, StreamManagerEvent::Interrupted("dropped".into()));
        assert_eq!(title(&s).as_deref(), Some("Live"));
        assert_eq!(s.home.interrupted.as_deref(), Some("dropped"));
        present_read(&mut s, snapshot("2026-11-10T12:00:01.000Z", "Older read"));
        assert_eq!(title(&s).as_deref(), Some("Live"));
        present_read(&mut s, snapshot("2026-11-10T12:00:09.000Z", "Newer read"));
        assert_eq!(title(&s).as_deref(), Some("Newer read"));
        apply(
            &mut s,
            StreamManagerEvent::Snapshot(Box::new(snapshot("2026-11-10T12:00:10.000Z", "Back"))),
        );
        assert_eq!(s.home.interrupted, None);
    }
}
