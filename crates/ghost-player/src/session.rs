//! The player session: what's playing, where it shows, and how it's getting into mpv.

use crate::{Opened, PlayError, Playback, Source, Stream};
use media_core::Video;
use mpv_surface::{Buffered, Phase};
use std::convert::Infallible;
use std::time::{Duration, Instant, SystemTime};

/// Where what's playing shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    /// The watch page.
    Page,
    /// The mini-player in a corner, over whatever page is browsed.
    Mini,
}

/// What's playing: the video or stream, how it's getting into mpv, and where it shows. It
/// outlives navigation: leaving the watch page docks it in the mini-player; only a stop (the
/// mini-player's ×, "Stop playback") or another video ends it. `L` is a relayed stream's state
/// (Twitch's Streamlink run).
pub struct NowPlaying<L> {
    pub video: Video,
    pub start: Start<L>,
    pub dock: Dock,
}

/// Getting the watched video into mpv, as one explicit state. `resume` is where to start from
/// (a quality change keeps the position).
pub enum Start<L> {
    /// Its source is resolving its streams (yt-dlp).
    Resolving { video_id: String, resume: Option<f64> },
    /// Resolved; the source accepts the URLs from `until`.
    Waiting { stream: Stream, until: SystemTime, resume: Option<f64> },
    /// Handed to mpv, which plays `stream`; mpv's status takes over.
    Started { stream: Stream },
    Failed(String),
    /// A relayed live stream (Twitch's Streamlink into a pipe): the relay's own state drives it.
    Relayed(L),
}

/// What [`Start::advance`] did.
#[derive(Debug, Default, PartialEq)]
pub struct Advanced {
    /// What the page shows changed.
    pub changed: bool,
    /// It failed just now, saying this (for the error report).
    pub failed: Option<String>,
    /// Wake the window then: the source's URLs are accepted from then.
    pub wake: Option<Duration>,
}

impl<L> Start<L> {
    /// Waiting for `stream`'s URLs to be accepted, then playing from `resume`.
    pub fn waiting(stream: Stream, resume: Option<f64>) -> Self {
        Start::Waiting { until: stream.ready_at(), stream, resume }
    }

    /// One step: a resolving start asks `source` again (ready: wait for its URLs; failed: show
    /// why); a waiting one hands the URLs to `playback` once they're accepted.
    pub fn advance<S: Source<Relay = Infallible>>(self, source: Option<&S>, item: &Video, cap: Option<u32>, playback: Option<&mut Playback>) -> (Self, Advanced) {
        let mut done = Advanced::default();
        let next = match self {
            Start::Resolving { video_id, resume } => match source.map(|s| s.open(item, cap)) {
                Some(Ok(Opened::Url(stream))) => {
                    done.changed = true;
                    Start::waiting(stream, resume)
                }
                Some(Ok(Opened::Pipe(_, never))) => match never {},
                Some(Err(PlayError::Failed(message))) => {
                    done.changed = true;
                    done.failed = Some(message.clone());
                    Start::Failed(message)
                }
                Some(Err(PlayError::Pending)) | None => Start::Resolving { video_id, resume },
            },
            other => other,
        };
        let next = match next {
            Start::Waiting { stream, until, resume } => match until.duration_since(SystemTime::now()) {
                Ok(wait) if !wait.is_zero() => {
                    done.wake = Some(wait);
                    Start::Waiting { stream, until, resume }
                }
                _ => {
                    if let Some(p) = playback {
                        p.play(&stream, resume);
                    }
                    done.changed = true;
                    Start::Started { stream }
                }
            },
            other => other,
        };
        (next, done)
    }
}

/// Full-screen controls: shown until the pointer rests, then hidden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Controls {
    Shown { until: Instant },
    Hidden,
}

/// What the watch page last showed, to redraw only when it changes.
#[derive(Clone, PartialEq, Default)]
pub struct PlayerView {
    pub phase: Option<Phase>,
    pub time_tenths: i64,
    pub duration: Option<f64>,
    pub video_height: Option<u32>,
    pub live_behind_s: i64,
    /// What's loaded, as `[from, to]` fractions of the seek bar, rounded to what the bar shows;
    /// empty for a live stream.
    pub buffered: Vec<[f32; 2]>,
}

/// The buffered ranges as fractions of a seek bar `width` points wide (`None`: as fine as
/// [`Buffered::STEPS`]), each end rounded to a point, so they change only when the bar would.
/// Empty for a live stream: its bar spans the rewind window, not what's loaded.
pub fn buffered_bar(buffered: &Buffered, duration: Option<f64>, width: Option<f32>, live: bool) -> Vec<[f32; 2]> {
    if live {
        return Vec::new();
    }
    let steps = width.map_or(Buffered::STEPS, |w| w.round().clamp(1.0, Buffered::STEPS as f32) as u32);
    let n = steps as f32;
    buffered.steps(duration, steps).into_iter().map(|[from, to]| [from as f32 / n, to as f32 / n]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    struct Fixed(Result<Stream, PlayError>);

    impl Source for Fixed {
        type Relay = Infallible;
        fn open(&self, _: &Video, _: Option<u32>) -> Result<Opened<Infallible>, PlayError> {
            self.0.clone().map(Opened::Url)
        }
    }

    fn video() -> Video {
        Video {
            video_id: "abcdefghijk".into(),
            title: String::new(),
            author: String::new(),
            duration: String::new(),
            thumbnail_url: None,
            metadata: String::new(),
            channel_id: None,
            channel_avatar: None,
            platform: Default::default(),
        }
    }

    fn stream(available_at: Option<f64>) -> Stream {
        Stream { video: "https://v".into(), audio: None, user_agent: None, headers: vec![], available_at, height: 720, request_size: None }
    }

    type S = Start<()>;

    #[test]
    fn a_resolving_start_waits_for_its_source_then_for_the_urls_then_plays() {
        let resolving = || S::Resolving { video_id: "abcdefghijk".into(), resume: Some(3.0) };
        let (next, done) = resolving().advance(Some(&Fixed(Err(PlayError::Pending))), &video(), Some(720), None);
        assert!(matches!(next, Start::Resolving { .. }) && done == Advanced::default());
        let (next, done) = resolving().advance(None::<&Fixed>, &video(), Some(720), None);
        assert!(matches!(next, Start::Resolving { .. }) && !done.changed, "no source yet: still resolving");
        let later = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() + 60.0;
        let (next, done) = resolving().advance(Some(&Fixed(Ok(stream(Some(later))))), &video(), Some(720), None);
        assert!(matches!(next, Start::Waiting { resume: Some(_), .. }) && done.changed && done.wake.is_some(), "accepted in a minute: wake then");
        let (next, done) = resolving().advance(Some(&Fixed(Ok(stream(None)))), &video(), Some(720), None);
        assert!(matches!(next, Start::Started { .. }) && done.changed && done.wake.is_none(), "accepted now: plays at once");
    }

    #[test]
    fn the_bar_shows_buffered_ranges_to_a_point_and_none_for_a_live_stream() {
        let b = Buffered::new([[0.0, 45.2], [90.0, 200.0]]);
        assert_eq!(buffered_bar(&b, Some(180.0), Some(360.0), false), vec![[0.0, 0.25], [0.5, 1.0]], "a point of a 360 pt bar, clipped at its end");
        assert_eq!(buffered_bar(&b, Some(180.0), Some(360.0), true), Vec::<[f32; 2]>::new(), "live");
        assert_eq!(buffered_bar(&b, None, None, false), Vec::<[f32; 2]>::new(), "no length yet");
        assert_eq!(buffered_bar(&Buffered::new([[0.0, 180.0]]), Some(180.0), None, false), vec![[0.0, 1.0]], "the whole bar, page steps");
        assert_eq!(
            buffered_bar(&Buffered::new([[0.0, 45.2]]), Some(180.0), Some(360.0), false),
            buffered_bar(&Buffered::new([[0.0, 45.1]]), Some(180.0), Some(360.0), false),
            "under a point: unchanged, so no redraw"
        );
    }

    #[test]
    fn a_failed_source_says_why_once() {
        let (next, done) = S::Resolving { video_id: "x".into(), resume: None }.advance(Some(&Fixed(Err(PlayError::Failed("no".into())))), &video(), None, None);
        assert!(matches!(next, Start::Failed(ref m) if m == "no"));
        assert_eq!(done.failed.as_deref(), Some("no"));
        let (_, again) = next.advance(Some(&Fixed(Err(PlayError::Failed("no".into())))), &video(), None, None);
        assert_eq!(again, Advanced::default(), "a failed start stays failed, quietly");
    }
}
