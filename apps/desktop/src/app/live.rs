//! A live stream's rewind window: how far behind its edge it plays, and the jumps in it.

use super::{App, Start, demo};
use ghost_player::{Dvr, LIVE_SLACK, LiveClock};

impl App {
    /// The watched live stream's rewind window, once resolved.
    pub fn dvr(&self) -> Option<Dvr> {
        let v = self.playing()?;
        demo::dvr(self).or_else(|| self.youtube.dvr(&v.video_id))
    }

    /// Back to the live edge of a live stream: reopen it there (FFmpeg can't seek a live playlist).
    pub fn go_live(&mut self) {
        // A relayed Twitch stream can't jump ahead in its pipe: Streamlink starts again at the edge.
        if let Some(Start::Relayed(live)) = self.start_mut() {
            let cap = live.cap;
            live.restart_at(cap);
            self.live = LiveClock::default();
            return;
        }
        self.seek_live(0.0);
    }

    /// Seconds behind the live edge, as the app keeps them: set by each jump, growing while
    /// paused. mpv's own timeline restarts wherever a live playlist is opened, so it can't say.
    pub fn live_behind(&self) -> f64 {
        self.live.behind()
    }

    /// Reopens a live stream `behind` seconds before its edge (whole segments; the edge itself
    /// opens three segments back, FFmpeg's default).
    pub fn seek_live(&mut self, behind: f64) {
        if let Some(d) = demo::dvr(self) {
            self.demo.reopen();
            self.live = LiveClock { behind: (behind / d.segment).round() * d.segment, paused_since: None };
            return;
        }
        let Some(Start::Started { stream }) = self.start() else { return };
        let stream = stream.clone();
        let dvr = self.dvr();
        let (index, behind) = match dvr {
            Some(d) if behind >= LIVE_SLACK => {
                let i = d.start_index(behind);
                (Some(i), -i as f64 * d.segment)
            }
            _ => (None, dvr.map_or(0.0, |d| 3.0 * d.segment)),
        };
        if let Some(p) = &mut self.playback {
            p.play_live_from(&stream, None, index);
        }
        self.live = LiveClock { behind, paused_since: None };
    }
}
