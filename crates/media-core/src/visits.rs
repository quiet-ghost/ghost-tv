//! What was opened recently: the command palette's Recent.

use crate::Video;
use serde::{Deserialize, Serialize};

/// How many visits are kept.
pub const VISITS: usize = 20;

/// Something opened, and when. Newest first, one per thing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    /// Unix milliseconds.
    pub at: i64,
    pub what: Visited,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Visited {
    /// A YouTube search.
    Search { query: String },
    /// A video, or a Twitch channel's live stream.
    Video { video: Video },
    Channel { channel_id: String, title: String },
}

impl Visited {
    /// Whether `self` and `other` are the same thing (a search in any case).
    fn same(&self, other: &Visited) -> bool {
        match (self, other) {
            (Visited::Search { query: a }, Visited::Search { query: b }) => a.trim().eq_ignore_ascii_case(b.trim()),
            (Visited::Video { video: a }, Visited::Video { video: b }) => a.video_id == b.video_id,
            (Visited::Channel { channel_id: a, .. }, Visited::Channel { channel_id: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// Puts `what` first in `visits` at `at` (moving it there if it was further down), keeping
/// at most [`VISITS`].
pub fn remember(visits: &mut Vec<Visit>, what: Visited, at: i64) {
    visits.retain(|v| !v.what.same(&what));
    visits.insert(0, Visit { at, what });
    visits.truncate(VISITS);
}

/// Now, in Unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visits_keep_one_of_each_newest_first_and_at_most_twenty() {
        let mut v = Vec::new();
        let search = |q: &str| Visited::Search { query: q.into() };
        remember(&mut v, search("lofi"), 1);
        remember(&mut v, Visited::Channel { channel_id: "UC1".into(), title: "One".into() }, 2);
        remember(&mut v, search("LOFI "), 3);
        assert_eq!(v.len(), 2, "the same search moves up");
        assert_eq!((v[0].at, &v[0].what), (3, &search("LOFI ")));
        for i in 0..30 {
            remember(&mut v, search(&format!("q{i}")), 10 + i);
        }
        assert_eq!(v.len(), VISITS);
        assert_eq!(v[0].what, search("q29"));
        let json = serde_json::to_string(&v).unwrap_or_default();
        assert_eq!(serde_json::from_str::<Vec<Visit>>(&json).ok(), Some(v), "round-trips");
    }
}
