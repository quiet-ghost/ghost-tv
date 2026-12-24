//! The player session: what's playing, where it shows, and how it's getting into mpv.

use crate::{Opened, PlayError, Playback, Source, Stream};
use media_core::Video;
use mpv_surface::{Buffered, Phase, Status};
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
#[derive(Clone, Debug, PartialEq, Default)]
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

impl PlayerView {
    /// What shows of `status` with its clock at `time_tenths`, beside a progress bar `bar` points
    /// wide (`None`: the page's). `behind` is how far behind its edge a live stream plays, `None`
    /// for a video. A live stream's clock and length show nowhere, and mpv lengthens a relayed
    /// one with every packet, so they're left out.
    pub fn of(status: Status, time_tenths: i64, bar: Option<f32>, behind: Option<f64>) -> Self {
        let live = behind.is_some();
        Self {
            phase: Some(status.phase),
            time_tenths: if live { 0 } else { time_tenths },
            duration: status.duration.filter(|_| !live),
            video_height: status.video_size.map(|[_, h]| h),
            live_behind_s: behind.unwrap_or_default() as i64,
            buffered: buffered_bar(&status.buffered, status.duration, bar, live),
        }
    }
}

/// How soon the player's state needs another look by itself, on the watch `page` or in the corner.
/// `None`: whatever changes next wakes the window.
pub fn look_again(phase: &Phase, live: bool, page: bool) -> Option<Duration> {
    let ms = match phase {
        // Playing, it shows no clock.
        Phase::Playing if live => 1000,
        // A live stream falls further behind its edge, and a seek moves a video's clock.
        Phase::Paused => 1000,
        Phase::Playing | Phase::Loading | Phase::Buffering if page => 100,
        Phase::Playing | Phase::Loading | Phase::Buffering => 250,
        _ => return None,
    };
    Some(Duration::from_millis(ms))
}
/// The player's repeating timer. Rune keeps every `Tx::wake_after` as a timer of its own, so asking
/// at each poll would leave one behind per frame, each polling (and asking) again when it's due.
#[derive(Debug, Default)]
pub struct Tick {
    due: f64,
}

impl Tick {
    /// At a poll at `clock` (seconds), for a next one within `every`: how long to ask for, or
    /// `None` when the timer on its way comes soon enough.
    pub fn next(&mut self, clock: f64, every: Duration) -> Option<Duration> {
        let due = clock + every.as_secs_f64();
        if self.due > clock && self.due <= due {
            return None;
        }
        self.due = due;
        Some(every)
    }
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
    fn a_live_streams_growing_length_and_clock_dont_change_what_shows() {
        let at = |time: f64| Status { phase: Phase::Playing, time, duration: Some(time + 9.7), buffered: Buffered::new([[0.0, time + 9.7]]), ..Status::default() };
        let shows = |time: f64, behind| PlayerView::of(at(time), (time * 10.0) as i64, None, behind);
        assert_eq!(shows(20.0, Some(0.0)), shows(21.4, Some(0.4)), "live: nothing on the page moves");
        assert_ne!(shows(20.0, Some(0.0)), shows(21.4, Some(1.4)), "a second further behind the edge does");
        assert_ne!(shows(20.0, None), shows(21.4, None), "a video's clock and length do");
        assert_eq!((shows(20.0, None).time_tenths, shows(20.0, None).duration), (200, Some(29.7)));
    }

    #[test]
    fn a_live_stream_paused_as_its_timer_comes_due_keeps_a_timer() {
        let mut tick = Tick::default();
        let mut poll = |clock, phase: Phase| look_again(&phase, true, true).and_then(|every| tick.next(clock, every));
        assert_eq!(poll(0.0, Phase::Playing), Some(Duration::from_secs(1)));
        assert_eq!(poll(1.0, Phase::Paused), Some(Duration::from_secs(1)), "the pause and the timer in one poll");
        assert_eq!(poll(1.5, Phase::Paused), None, "one is on its way");
        assert_eq!(poll(2.0, Phase::Paused), Some(Duration::from_secs(1)), "still falling behind");
    }

    #[test]
    fn the_player_is_looked_at_only_as_often_as_something_shows() {
        let ms = |phase, live, page| look_again(&phase, live, page).map(|every| every.as_millis());
        assert_eq!((ms(Phase::Playing, false, true), ms(Phase::Playing, false, false)), (Some(100), Some(250)), "a video's clock and bar");
        assert_eq!((ms(Phase::Loading, true, true), ms(Phase::Buffering, true, true)), (Some(100), Some(100)));
        assert_eq!((ms(Phase::Paused, true, true), ms(Phase::Paused, false, false)), (Some(1000), Some(1000)));
        assert_eq!((ms(Phase::Ended, true, true), ms(Phase::Idle, false, true)), (None, None));
    }
    #[test]
    fn polling_every_frame_keeps_one_timer() {
        let tenth = Duration::from_millis(100);
        let mut tick = Tick::default();
        // Ten seconds of 60 fps polls.
        let asked = (0..600).filter(|n| tick.next(f64::from(*n) / 60.0, tenth).is_some()).count();
        assert!((80..=100).contains(&asked), "about ten a second, not sixty: {asked}");
        assert_eq!(tick.next(100.0, Duration::from_secs(1)), Some(Duration::from_secs(1)));
        assert_eq!(tick.next(100.5, Duration::from_secs(1)), None, "one is on its way");
        assert_eq!(tick.next(100.5, tenth), Some(tenth), "sooner than the one on its way");
        assert_eq!(tick.next(100.7, tenth), Some(tenth), "it came: the next one");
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
