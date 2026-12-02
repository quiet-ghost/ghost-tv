//! A resolved choice of formats, as mpv plays it.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Margin after `available_at` before the first request.
const AVAILABLE_MARGIN: Duration = Duration::from_millis(500);

/// What mpv needs to play one resolved choice of formats.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub video: String,
    /// Separate audio for adaptive formats; `None` for muxed streams.
    pub audio: Option<String>,
    pub user_agent: Option<String>,
    pub headers: Vec<String>,
    /// When YouTube starts accepting the URLs (Unix seconds), if it said.
    pub available_at: Option<f64>,
    /// The picked video's height, for the quality label.
    pub height: u32,
}

impl Stream {
    /// mpv's EDL joins separate video and audio into one file, as its yt-dlp hook does.
    pub fn mpv_url(&self) -> String {
        match &self.audio {
            None => self.video.clone(),
            Some(audio) => format!(
                "edl://!new_stream;!no_clip;!no_chapters;%{}%{};!new_stream;!no_clip;!no_chapters;%{}%{}",
                self.video.len(),
                self.video,
                audio.len(),
                audio
            ),
        }
    }

    /// The earliest moment the URLs can be fetched: now, unless YouTube named a later time.
    pub fn ready_at(&self) -> SystemTime {
        match self.available_at {
            Some(at) if at.is_finite() && at > 0.0 => {
                let at = UNIX_EPOCH + Duration::from_secs_f64(at);
                if at <= SystemTime::now() { UNIX_EPOCH } else { at + AVAILABLE_MARGIN }
            }
            _ => UNIX_EPOCH,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn available_at_waits_only_for_a_time_still_ahead() {
        let past = Stream { video: "v".into(), audio: None, user_agent: None, headers: vec![], available_at: Some(105.0), height: 0 };
        assert_eq!(past.ready_at(), UNIX_EPOCH);
        let later = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() + 5.0;
        let ahead = Stream { available_at: Some(later), ..past.clone() };
        assert_eq!(ahead.ready_at(), UNIX_EPOCH + Duration::from_secs_f64(later) + AVAILABLE_MARGIN);
        assert_eq!(Stream { available_at: None, ..past }.ready_at(), UNIX_EPOCH);
    }

    #[test]
    fn edl_joins_separate_video_and_audio() {
        let s = Stream { video: "https://vp1080".into(), audio: Some("https://opus".into()), user_agent: None, headers: vec![], available_at: None, height: 1080 };
        assert_eq!(s.mpv_url(), "edl://!new_stream;!no_clip;!no_chapters;%14%https://vp1080;!new_stream;!no_clip;!no_chapters;%12%https://opus");
        assert_eq!(Stream { audio: None, ..s }.mpv_url(), "https://vp1080");
    }
}
