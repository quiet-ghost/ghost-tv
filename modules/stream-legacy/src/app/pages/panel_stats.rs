//! Home's Stream stats panel: this broadcast as the service counted it — a viewer graph from its 30-second reads,
//! current, peak and average viewers, the follows, subs, gifts, bits and raids since going live, and chat activity.
//! Every figure arrives already in words; the graph only scales the service's viewer counts to its box.

use rune::{El, Shape, canvas, col, row, text};
use rune_kit::Kit;
use stream_contract::{TwitchStreamSession, TwitchStreamSessionState, TwitchStreamSnapshot};

use crate::app::{theme, ui};

const GRAPH_WIDTH: f32 = 600.0;
const GRAPH_HEIGHT: f32 = 96.0;

/// The viewer counts as points in a `GRAPH_WIDTH` × `GRAPH_HEIGHT` box: evenly spaced, the highest reading a little
/// below the top, zero at the bottom. Fewer than two readings make no line.
pub fn graph_points(viewers: &[f64], peak: f64) -> Vec<[f32; 2]> {
    if viewers.len() < 2 {
        return Vec::new();
    }
    let top = peak.max(1.0) * 1.1;
    let step = GRAPH_WIDTH / (viewers.len() - 1) as f32;
    viewers
        .iter()
        .enumerate()
        .map(|(index, count)| {
            let y = GRAPH_HEIGHT - 2.0 - (count / top) as f32 * (GRAPH_HEIGHT - 4.0);
            [index as f32 * step, y]
        })
        .collect()
}

fn graph(k: &Kit, session: &TwitchStreamSession) -> El {
    let color = theme::rose().iris;
    let points = graph_points(&session.viewer_graph, session.graph_peak);
    if points.is_empty() {
        return ui::note(
            k,
            "The graph fills in as viewers are read every 30 seconds.",
        );
    }
    let mut area = points.clone();
    area.push([GRAPH_WIDTH, GRAPH_HEIGHT]);
    area.push([0.0, GRAPH_HEIGHT]);
    let shape = Shape::new()
        .view_box(GRAPH_WIDTH, GRAPH_HEIGHT)
        .stroke(
            vec![[0.0, GRAPH_HEIGHT - 1.0], [GRAPH_WIDTH, GRAPH_HEIGHT - 1.0]],
            1.0,
            k.c.border_weak,
        )
        .fill(area, k.alpha(color, 0.14))
        .stroke(points, 1.5, color);
    canvas(shape).key("stats-graph").w_full().h(GRAPH_HEIGHT)
}

/// A figure: label over value, sharing its row's width evenly.
fn figure(k: &Kit, key: &'static str, label: &str, value: &str) -> El {
    col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(ui::caption(k, label).truncate())
        .child(
            text(value)
                .key(key)
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .truncate(),
        )
}

fn figures(k: &Kit, cells: [(&'static str, &str, &str); 3]) -> El {
    cells
        .into_iter()
        .fold(row().w_full().gap(12.0), |line, (key, label, value)| {
            line.child(figure(k, key, label, value))
        })
}

pub fn body(k: &Kit, snapshot: Option<&TwitchStreamSnapshot>) -> El {
    let Some(snapshot) = snapshot else {
        return ui::note(k, "Reading your channel from Twitch…");
    };
    let Some(session) = &snapshot.session else {
        return col().w_full().key("stats").child(ui::note(
            k,
            "Stream stats start when you go live: viewers, follows, subs, bits, raids and chat for that stream.",
        ));
    };
    let r = theme::rose();
    let (state, tone) = match session.state {
        TwitchStreamSessionState::Live => ("This stream", r.love),
        TwitchStreamSessionState::Ended => ("Last stream · ended", k.c.text_muted),
    };
    let mut body = col()
        .w_full()
        .gap(12.0)
        .key("stats")
        .child(row().child(ui::badge(k, state, tone).key("stats-state")));
    if session.partial {
        body = body.child(ui::note(
            k,
            "Counted since ghost-stream started; the earlier part of this stream is missing.",
        ));
    }
    body.child(graph(k, session))
        .child(figures(
            k,
            [
                ("stats-viewers", "Viewers", session.current_viewers.as_str()),
                ("stats-peak", "Peak", session.peak_viewers.as_str()),
                ("stats-average", "Average", session.average_viewers.as_str()),
            ],
        ))
        .child(figures(
            k,
            [
                ("stats-follows", "Follows", session.follows.as_str()),
                ("stats-subs", "Subs", session.subscriptions.as_str()),
                ("stats-gifts", "Gift subs", session.gift_subs.as_str()),
            ],
        ))
        .child(figures(
            k,
            [
                ("stats-bits", "Bits", session.bits.as_str()),
                ("stats-raids", "Raids", session.raids.as_str()),
                ("stats-chatters", "Chatters", session.chatters.as_str()),
            ],
        ))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(ui::caption(k, "Chat messages per minute").grow(1.0))
                .child(
                    text(session.messages_per_minute.as_str())
                        .key("stats-chat-rate")
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");

    #[test]
    fn the_graph_spans_the_box_with_the_peak_near_the_top() {
        let points = graph_points(&[0.0, 50.0, 100.0], 100.0);
        assert_eq!(points.len(), 3);
        assert_eq!(points[0], [0.0, GRAPH_HEIGHT - 2.0]);
        assert_eq!(points[2][0], GRAPH_WIDTH);
        assert!(points[2][1] > 2.0 && points[2][1] < points[1][1]);
        assert!(graph_points(&[12.0], 12.0).is_empty());
        // A broadcast with no viewers still draws inside the box.
        assert!(
            graph_points(&[0.0, 0.0], 0.0)
                .iter()
                .all(|point| point[1] <= GRAPH_HEIGHT)
        );
    }

    #[test]
    fn the_fixture_has_a_live_session_with_a_graph() {
        let snapshot: TwitchStreamSnapshot = serde_json::from_str(SNAPSHOT).expect("snapshot");
        let session = snapshot.session.expect("a session");
        assert_eq!(session.state, TwitchStreamSessionState::Live);
        assert!(session.viewer_graph.len() > 2);
        assert!(
            session
                .viewer_graph
                .iter()
                .all(|count| *count <= session.graph_peak)
        );
        assert_eq!(session.current_viewers.as_str(), "128");
    }
}
