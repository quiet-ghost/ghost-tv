//! Live streams: how far back a live playlist reaches, and how far behind its edge the player is.

use std::time::Instant;

/// How far behind the live edge still counts as live (mpv buffers ~15 s of a live stream).
pub const LIVE_SLACK: f64 = 30.0;

/// How far behind the live edge a live stream plays.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LiveClock {
    pub behind: f64,
    pub paused_since: Option<Instant>,
}

impl LiveClock {
    /// Seconds behind the live edge, as the app keeps them: set by each jump, growing while
    /// paused. mpv's own timeline restarts wherever a live playlist is opened, so it can't say.
    pub fn behind(&self) -> f64 {
        self.behind + self.paused_since.map_or(0.0, |at| at.elapsed().as_secs_f64())
    }

    /// Follows mpv pausing and resuming. `true` while paused (the clock moves on its own: check
    /// again in a second).
    pub fn follow(&mut self, paused: bool) -> bool {
        match (paused, self.paused_since) {
            (true, None) => {
                self.paused_since = Some(Instant::now());
                false
            }
            (true, Some(_)) => true,
            (false, Some(at)) => {
                self.behind += at.elapsed().as_secs_f64();
                self.paused_since = None;
                false
            }
            (false, None) => false,
        }
    }
}

/// A live HLS playlist's shape: segment length and how far back it reaches. FFmpeg can't seek
/// inside a live playlist, but it can start N segments back (`live_start_index`), which is how
/// the app rewinds a live stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dvr {
    pub segment: f64,
    pub window: f64,
}

impl Dvr {
    /// Reads `#EXT-X-TARGETDURATION` and the segments' total length.
    pub fn parse(m3u8: &str) -> Option<Dvr> {
        let segment: f64 = m3u8.lines().find_map(|l| l.strip_prefix("#EXT-X-TARGETDURATION:"))?.trim().parse().ok()?;
        let window: f64 = m3u8
            .lines()
            .filter_map(|l| l.strip_prefix("#EXTINF:"))
            .filter_map(|l| l.split(',').next()?.trim().parse::<f64>().ok())
            .sum();
        (segment > 0.0 && window > segment).then_some(Dvr { segment, window })
    }

    /// The `live_start_index` that starts `behind` seconds before the live edge.
    pub fn start_index(&self, behind: f64) -> i64 {
        let segments = (self.window / self.segment).floor().max(1.0);
        -((behind / self.segment).ceil().clamp(1.0, segments) as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_playlist_gives_its_rewind_window() {
        let m3u8 = "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:1758793\n#EXTINF:5.0,\na.ts\n#EXTINF:5.0,\nb.ts\n#EXTINF:4.9,\nc.ts\n";
        let dvr = Dvr::parse(m3u8).unwrap();
        assert_eq!(dvr.segment, 5.0);
        assert!((dvr.window - 14.9).abs() < 1e-9);
        assert_eq!(dvr.start_index(4.0), -1);
        assert_eq!(dvr.start_index(12.0), -2, "never past the playlist's start");
        let hour = Dvr { segment: 5.0, window: 3600.0 };
        assert_eq!(hour.start_index(120.0), -24);
        assert_eq!(hour.start_index(9999.0), -720);
        assert!(Dvr::parse("#EXTM3U\n").is_none());
    }

    #[test]
    fn a_paused_live_stream_falls_behind_its_edge() {
        let mut clock = LiveClock { behind: 12.0, paused_since: None };
        assert!(!clock.follow(true), "pausing starts the clock");
        assert!(clock.follow(true), "still paused: look again");
        assert!(clock.behind() >= 12.0);
        assert!(!clock.follow(false));
        assert!(clock.paused_since.is_none() && clock.behind >= 12.0);
    }
}
