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
    /// Fetch each URL in ranges of this many bytes (yt-dlp's `http_chunk_size`). YouTube sends a
    /// request for the rest of a file at about playback speed, so the buffer can't get ahead;
    /// ranges come at full speed. `None`: one request per URL.
    pub request_size: Option<u64>,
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

    /// FFmpeg's http options for mpv's `stream-lavf-o`: empty when there are none.
    pub fn lavf_options(&self) -> String {
        self.request_size.map_or_else(String::new, |n| format!("request_size={n}"))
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
        let past = Stream { video: "v".into(), audio: None, user_agent: None, headers: vec![], available_at: Some(105.0), height: 0, request_size: None };
        assert_eq!(past.ready_at(), UNIX_EPOCH);
        let later = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() + 5.0;
        let ahead = Stream { available_at: Some(later), ..past.clone() };
        assert_eq!(ahead.ready_at(), UNIX_EPOCH + Duration::from_secs_f64(later) + AVAILABLE_MARGIN);
        assert_eq!(Stream { available_at: None, ..past }.ready_at(), UNIX_EPOCH);
    }

    #[test]
    fn edl_joins_separate_video_and_audio() {
        let s = Stream { video: "https://vp1080".into(), audio: Some("https://opus".into()), user_agent: None, headers: vec![], available_at: None, height: 1080, request_size: None };
        assert_eq!(s.mpv_url(), "edl://!new_stream;!no_clip;!no_chapters;%14%https://vp1080;!new_stream;!no_clip;!no_chapters;%12%https://opus");
        assert_eq!(Stream { audio: None, ..s }.mpv_url(), "https://vp1080");
    }

    #[test]
    fn lavf_options_ask_for_ranges_only_when_the_stream_has_a_size() {
        let s = Stream { video: "https://v".into(), audio: None, user_agent: None, headers: vec![], available_at: None, height: 720, request_size: Some(10 << 20) };
        assert_eq!(s.lavf_options(), "request_size=10485760");
        assert_eq!(Stream { request_size: None, ..s }.lavf_options(), "");
    }
}
