//! The demo scenes' backend: a stand-in for YouTube, Twitch and the player, so a headless run can
//! go anywhere in the app on sample data. The `demo` scenes (`demo`, `demo-signed-out`,
//! `demo-queued`) are for headless snapshots, tests and screen recordings: a `--script` drives the
//! app, and its pages, suggestions, browser import and playback answer from `demo_data` on the
//! run's virtual clock after a real session's waits (docs/development.md), so a capture shows the
//! app's own loading states and motion.
//!
//! Only a debug build's headless run with `GHOST_TV_SCENE_IMAGES` and `GHOST_TV_SCENE_DEMO` set
//! uses it; everywhere else every hook is a no-op. `GHOST_TV_SCENE_DEMO=bbb-meadow=900@62,live=600`
//! names the reels (`reel-<name>-0000.jpg` on, in the images folder), their frame counts and the
//! second each starts at. Every frame waits for its images, so a capture is the same every time.
//! Nothing here touches the network.

use super::{demo_data, scene_images};
use crate::app::{App, Start};
use crate::feed::{Feed, Source};
use ghost_images::ShowWhen;
use ghost_module_twitch::Page as TwitchPage;
use ghost_module_youtube::protocol::Section;
use ghost_module_youtube::{Account, ChannelPage, Page, Remote, WatchDetails, YouTube};
use media_core::Video;
use mpv_surface::Phase;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const VAR: &str = "GHOST_TV_SCENE_DEMO";
/// The reels' frame rate.
const FPS: f64 = 30.0;
/// The reel every Twitch stream plays.
const LIVE: &str = "live";
/// Click to playing (docs/development.md): after a hover long enough to resolve ahead, without
/// one, and a live stream.
const START_HOVERED: f64 = 1.1;
const START_COLD: f64 = 2.3;
const START_LIVE: f64 = 1.8;
const HOVER_RESOLVES: f64 = 0.8;
/// A page answers this long after it's opened; a search, the suggestions after typing rests
/// (`suggest::DEBOUNCE` and the request) and a browser import a little later.
const PAGE_WAIT: f64 = 0.35;
const SEARCH_WAIT: f64 = 0.45;
const SUGGEST_WAIT: f64 = 0.3;
const IMPORT_WAIT: f64 = 1.2;
/// A YouTube live stream's rewind window (about an hour) and its segments, and how long a jump in
/// it takes to reopen the stream.
const DVR: ghost_player::Dvr = ghost_player::Dvr { segment: 5.0, window: 3600.0 };
const LIVE_REOPEN: f64 = 1.2;
/// An image shows between these, after the view first asks for it.
const IMAGE_WAIT: (f64, f64) = (0.06, 0.28);
/// The longest a frame waits (real time) for the images it asked for.
const SETTLE: Duration = Duration::from_secs(5);
/// A reel: how many frames it has, and how far into its film it starts (seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reel {
    frames: u32,
    from: f64,
}

/// `<name>=<frames>[@<from>],…`: each reel's name (`a-z0-9-`), frame count and start.
fn parse(var: &str) -> Option<HashMap<String, Reel>> {
    let reels = var
        .split(',')
        .map(|r| {
            let (name, rest) = r.trim().split_once('=')?;
            let ok = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            let (frames, from) = rest.split_once('@').unwrap_or((rest, "0"));
            let frames = frames.parse::<u32>().ok().filter(|n| ok && *n > 0)?;
            let from = from.parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 0.0)?;
            Some((name.to_owned(), Reel { frames, from }))
        })
        .collect::<Option<HashMap<_, _>>>()?;
    (!reels.is_empty()).then_some(reels)
}

/// The reels, when the demo is on.
fn reels() -> Option<&'static HashMap<String, Reel>> {
    static REELS: OnceLock<Option<HashMap<String, Reel>>> = OnceLock::new();
    REELS
        .get_or_init(|| {
            if !cfg!(debug_assertions) || !scene_images::on() {
                return None;
            }
            std::env::var(VAR).ok().and_then(|v| parse(&v))
        })
        .as_ref()
}

pub fn on() -> bool {
    reels().is_some()
}

/// Whether the demo answers for `source` (the pages it has sample data for).
pub fn answers(source: &Source) -> bool {
    on() && match source {
        Source::YouTube(Page::Section(_) | Page::Search(_) | Page::Playlist { .. }) => true,
        Source::YouTube(Page::Channel { channel_id, .. }) => demo_data::channel(channel_id).is_some(),
        Source::Twitch(page) => matches!(page, TwitchPage::Following | TwitchPage::Browse | TwitchPage::Category { .. } | TwitchPage::Streams { .. } | TwitchPage::Channels),
    }
}

/// When each image may show, on the run's clock.
#[derive(Default)]
struct Gate {
    now: f64,
    due: HashMap<String, f64>,
}

/// A video playing (or about to): its reel, from when, how far it was sought (asked, and shown),
/// and the frame it's on.
struct Playing {
    reel: Option<(String, Reel)>,
    /// The video's length (its card's), for the seek bar.
    length: Option<f64>,
    from: f64,
    sought: Cell<f64>,
    jumped: f64,
    live: bool,
    shown: Option<u32>,
    /// The frame a jump lands on, asked for a frame before it shows.
    landing: Option<u32>,
    /// Paused: since when, on the run's clock.
    paused: Cell<Option<f64>>,
    /// Just played on after a pause: the next frame shows at once, as a player resuming shows it.
    resumed: Cell<bool>,
}

#[derive(Default)]
pub struct Demo {
    now: f64,
    gate: Arc<Mutex<Gate>>,
    /// The page on its way, when it arrives, and whether it's the feed's next page.
    page: Option<(f64, Source, bool)>,
    playing: Option<Playing>,
    /// The card the pointer rests on, and since when.
    hovered: Option<(String, f64)>,
    /// The queue's next video while something plays (the app resolves it ahead), and since when.
    ahead: Option<(String, f64)>,
    /// YouTube's suggestions on their way: the query, and when.
    suggest: Option<(String, f64)>,
    /// A browser import on its way: when it finishes.
    import: Option<f64>,
    /// The toast on screen: its expiry as the app set it, and when it showed on the run's clock.
    toast: Option<(Instant, f64)>,
}

/// What the player draws in a demo.
pub enum Still {
    /// Nothing yet: the video is starting. `warm` is its first frame, to have it ready.
    Starting { warm: String },
    /// The reel's frame now, and the one after (asked for a frame early).
    Frame { now: String, next: String },
}

fn frame_url(reel: &str, frame: u32) -> String {
    scene_images::url(&format!("reel-{reel}-{frame:04}"))
}

impl Demo {
    /// `source`'s page, loading: it (and a channel's header) arrives after a short wait.
    pub fn open(&mut self, youtube: &mut YouTube, source: Source) -> Feed {
        let wait = if matches!(source, Source::YouTube(Page::Search(_))) { SEARCH_WAIT } else { PAGE_WAIT };
        match &source {
            // Another tab of the channel on screen keeps its header.
            Source::YouTube(Page::Channel { channel_id, .. }) if youtube.channel.as_ref().is_some_and(|c| c.channel_id == *channel_id) => {}
            Source::YouTube(Page::Channel { channel_id, .. }) => youtube.channel = Some(ChannelPage { channel_id: channel_id.clone(), info: Remote::Loading { request: 0 } }),
            _ => youtube.channel = None,
        }
        self.page = Some((self.now + wait, source.clone(), false));
        Feed::new(source, 0)
    }

    /// The pointer entered or left a card.
    pub fn hover(&mut self, video_id: &str, inside: bool) {
        self.hovered = inside.then(|| (video_id.to_owned(), self.now));
    }

    /// `video` starts after the wait a real click has; its details arrive with it.
    pub fn play(&mut self, video: &Video, youtube: &mut YouTube) -> Start {
        let live = !video.platform.is_youtube() || video.is_live();
        let resolved = |r: &Option<(String, f64)>| r.as_ref().is_some_and(|(id, since)| *id == video.video_id && self.now - since >= HOVER_RESOLVES);
        let rested = resolved(&self.hovered) || resolved(&self.ahead);
        let wait = if live { START_LIVE } else if rested { START_HOVERED } else { START_COLD };
        let name = if live { LIVE } else { video.video_id.strip_prefix("scene-").unwrap_or(&video.video_id) };
        let reel = reels().and_then(|r| r.get(name)).map(|r| (name.to_owned(), *r));
        self.playing = Some(Playing { reel, length: seconds(&video.duration), from: self.now + wait, sought: Cell::new(0.0), jumped: 0.0, live, shown: None, landing: None, paused: Cell::new(None), resumed: Cell::new(false) });
        if video.platform.is_youtube() {
            youtube.details = Some(WatchDetails { video_id: video.video_id.clone(), info: Remote::Ready(demo_data::details(video)), expanded: false });
        }
        Start::Resolving { video_id: video.video_id.clone(), resume: None }
    }

    /// `j`/`l`/arrows: the reel jumps, as far as it has frames.
    pub fn seek(&self, seconds: f64) {
        if let Some(p) = &self.playing
            && !p.live
        {
            p.sought.set(p.sought.get() + seconds);
        }
    }

    /// Space or `k`: the video pauses where it is, or plays on from there.
    pub fn toggle_pause(&self) {
        if let Some(p) = &self.playing {
            let paused = p.paused.get();
            p.paused.set(if paused.is_some() { None } else { Some(self.now) });
            p.resumed.set(paused.is_some());
        }
    }

    /// A jump in a live stream's rewind window: the frame holds while the stream reopens there.
    pub fn reopen(&mut self) {
        if let Some(p) = &mut self.playing {
            p.from = self.now + LIVE_REOPEN;
        }
    }

    /// A browser import (the Connect dialog) starts: YouTube's account is being read.
    pub fn import(&mut self, youtube: &mut YouTube, from: String) {
        youtube.account = Account::Importing { request: 0, from, wait: browser_signin::ImportWait::Reading };
        self.import = Some(self.now + IMPORT_WAIT);
    }

    /// Holds each image back until its time (`Images::show_when`): the reels' frames none.
    pub fn gate(&self) -> ShowWhen {
        let gate = self.gate.clone();
        let reel = scene_images::url("reel-");
        Box::new(move |id, url| {
            let mut gate = gate.lock().unwrap_or_else(|e| e.into_inner());
            let now = gate.now;
            let due = *gate.due.entry(id.to_owned()).or_insert_with(|| {
                if url.is_some_and(|u| u.starts_with(&reel)) {
                    return now;
                }
                // Spread by the id, the same every run.
                let spread = id.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)) % 1000;
                now + IMAGE_WAIT.0 + (IMAGE_WAIT.1 - IMAGE_WAIT.0) * f64::from(spread) / 1000.0
            });
            due <= now
        })
    }
}

/// The rewind window of the YouTube live stream playing.
pub fn dvr(s: &App) -> Option<ghost_player::Dvr> {
    let p = s.demo.playing.as_ref().filter(|p| p.live)?;
    s.playing().filter(|v| v.platform.is_youtube()).and(p.reel.as_ref()).map(|_| DVR)
}

/// The feed's next page, when the demo answers it and it has one (a search's), after a page's
/// wait. False when it's not the demo's.
pub fn more(s: &mut App) -> bool {
    let now = s.demo.now;
    let Some(feed) = s.feed.as_mut().filter(|f| answers(&f.source)) else { return false };
    if feed.next_cursor().is_some() {
        feed.loading_more(0);
        s.demo.page = Some((now + PAGE_WAIT, feed.source.clone(), true));
    }
    true
}

/// The heights a demo video offers (the quality menu), highest first.
pub fn qualities(s: &App) -> Vec<u32> {
    match s.demo.playing.as_ref() {
        Some(p) if p.live => vec![1080, 720, 480, 360, 160],
        Some(_) => vec![2160, 1440, 1080, 720, 480, 360],
        None => Vec::new(),
    }
}

/// `m:ss` or `h:mm:ss` in seconds.
fn seconds(clock: &str) -> Option<f64> {
    clock.split(':').try_fold(0.0, |total, part| part.parse::<u32>().ok().map(|n| total * 60.0 + f64::from(n)))
}

/// What the player draws, in a demo with a video open.
pub fn still(s: &App) -> Option<Still> {
    let p = s.demo.playing.as_ref()?;
    s.now.as_ref()?;
    let (reel, r) = p.reel.as_ref()?;
    let Some(frame) = p.shown else { return Some(Still::Starting { warm: frame_url(reel, 0) }) };
    let next = p.landing.unwrap_or((frame + 1) % r.frames);
    Some(Still::Frame { now: frame_url(reel, frame), next: frame_url(reel, next) })
}

/// The search field's text rested: YouTube's suggestions for it come after the request's wait.
pub fn suggest(s: &mut App) {
    if let Some(query) = s.suggest.take_due() {
        s.demo.suggest = Some((query, s.demo.now + SUGGEST_WAIT));
    }
}

/// A frame of the run, at `now` seconds on its clock: the images asked for come in, what's on
/// its way arrives, the reel moves on. True when what's on screen changed.
pub fn tick(s: &mut App, now: f64) -> bool {
    if !on() {
        return false;
    }
    let before = std::mem::replace(&mut s.demo.now, now);
    let mut changed = false;
    if let Some(thumbs) = &mut s.thumbs {
        let deadline = Instant::now() + SETTLE;
        loop {
            changed |= thumbs.poll();
            if thumbs.settled() || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    {
        let mut gate = s.demo.gate.lock().unwrap_or_else(|e| e.into_inner());
        gate.now = now;
        changed |= gate.due.values().any(|due| *due > before && *due <= now);
    }
    if let Some((_, source, more)) = s.demo.page.take_if(|(due, _, _)| *due <= now) {
        changed |= arrive(s, &source, more);
    }
    if let Some((query, _)) = s.demo.suggest.take_if(|(_, due)| *due <= now) {
        s.suggest.store(&query, demo_data::suggestions(&query));
        changed = true;
    }
    if s.demo.import.take_if(|due| *due <= now).is_some() {
        s.youtube.account = Account::SignedIn { name: "Sample account".into(), handle: "@sampleaccount".into(), avatar: None, cookie: String::new() };
        changed = true;
    }
    let next = s.now.as_ref().and(s.queue.first()).map(|v| v.video_id.clone());
    if s.demo.ahead.as_ref().map(|(id, _)| id) != next.as_ref() {
        s.demo.ahead = next.map(|id| (id, now));
    }
    changed | keep_toast(s, now) | play(s, now)
}

/// The page on its way (or its next page) arrives, if it's still the one open.
fn arrive(s: &mut App, source: &Source, more: bool) -> bool {
    if s.feed.as_ref().is_none_or(|f| f.source != *source) {
        return false;
    }
    let streams = matches!(source, Source::Twitch(TwitchPage::Following | TwitchPage::Category { .. } | TwitchPage::Streams { .. })).then(|| scene_images::streams(s));
    if let (Source::YouTube(Page::Channel { channel_id, .. }), Some(page)) = (source, &mut s.youtube.channel)
        && let Some(info) = demo_data::channel(channel_id)
    {
        page.info = Remote::Ready(info);
    }
    let Some(feed) = &mut s.feed else { return false };
    match source {
        Source::YouTube(Page::Section(Section::Subscriptions)) => feed.receive(demo_data::subscriptions(), None),
        Source::YouTube(Page::Section(Section::Shorts)) => feed.receive(demo_data::shorts(), None),
        Source::YouTube(Page::Section(Section::History)) => feed.receive(demo_data::history(), None),
        Source::YouTube(Page::Section(Section::WatchLater)) => feed.receive(demo_data::watch_later(), None),
        Source::YouTube(Page::Section(Section::Liked)) => feed.receive(demo_data::liked(), None),
        Source::YouTube(Page::Section(_)) => feed.receive(demo_data::home(), None),
        Source::YouTube(Page::Search(query)) if more => feed.receive(demo_data::found_more(query), None),
        Source::YouTube(Page::Search(query)) => feed.receive(demo_data::found(query), Some("2".into())),
        Source::YouTube(Page::Channel { channel_id, tab, sort }) => match tab {
            ghost_module_youtube::protocol::ChannelTab::Playlists => feed.receive_playlists(demo_data::playlists(channel_id), None),
            ghost_module_youtube::protocol::ChannelTab::Shorts => feed.receive(demo_data::shorts(), None),
            _ => {
                use ghost_module_youtube::protocol::{ChannelSort, Sorting};
                feed.sorting = Some(Sorting { selected: *sort, options: vec![ChannelSort::Newest, ChannelSort::Popular, ChannelSort::Oldest] });
                feed.receive(demo_data::uploads(channel_id, *sort), None);
            }
        },
        Source::YouTube(Page::Playlist { .. }) => feed.receive(demo_data::playlist(), None),
        Source::Twitch(TwitchPage::Browse) => feed.receive_twitch(ghost_module_twitch::Batch { categories: demo_data::categories(), ..Default::default() }),
        Source::Twitch(TwitchPage::Channels) => feed.receive_twitch(ghost_module_twitch::Batch { channels: scene_images::channels(), ..Default::default() }),
        Source::Twitch(_) => feed.receive(streams.unwrap_or_default().iter().map(|st| ghost_module_twitch::helix::card(st, 0)).collect(), None),
    }
    true
}

/// Toasts last their time on the run's clock (`App::show_toast`), not the wall's: a headless
/// frame takes longer to draw than it lasts.
fn keep_toast(s: &mut App, now: f64) -> bool {
    let Some((_, until)) = &mut s.toast else {
        s.demo.toast = None;
        return false;
    };
    let shown = match s.demo.toast {
        Some((set, shown)) if set == *until => shown,
        _ => now,
    };
    let left = shown + crate::app::TOAST_FOR.as_secs_f64() - now;
    if left <= 0.0 {
        s.toast = None;
        s.demo.toast = None;
        return true;
    }
    *until = Instant::now() + Duration::from_secs_f64(left);
    s.demo.toast = Some((*until, shown));
    false
}

/// The video opened starts, then plays on the run's clock.
fn play(s: &mut App, now: f64) -> bool {
    if s.now.is_none() {
        s.demo.playing = None;
    }
    let Some(p) = &mut s.demo.playing else { return false };
    if let Some(since) = p.paused.get() {
        // Paused: the frame stays; playing on, the reel goes on from it.
        let changed = s.player_view.phase != Some(Phase::Paused);
        s.player_view.phase = Some(Phase::Paused);
        p.from += now - since;
        p.paused.set(Some(now));
        return changed;
    }
    if p.resumed.take()
        && let Some(shown) = p.shown
    {
        // On to the next frame now: the clock moves less than a frame ahead.
        p.from = now - ((f64::from(shown) + 1.0) / FPS - p.jumped) - 1e-6;
    }
    let at = now - p.from;
    if at < 0.0 {
        return false;
    }
    let (frames, start) = p.reel.as_ref().map_or((1, 0.0), |(_, r)| (r.frames, r.from));
    let length = f64::from(frames) / FPS;
    // Seeking moves within the reel's frames: a jump past either end stops there. The frame it
    // lands on is asked for first and shows a frame later, as mpv shows nothing until it has it.
    let sought = p.sought.get().clamp(-at, (length - 0.1 - at).max(-at));
    p.sought.set(sought);
    let frame_at = |offset: f64| (((at + offset) * FPS) as u32).min(frames - 1);
    if p.landing.take().is_some() {
        p.jumped = sought;
    } else if sought != p.jumped {
        p.landing = Some(frame_at(sought));
    }
    let frame = frame_at(p.jumped);
    let sought = p.jumped;
    let view = &mut s.player_view;
    let (duration, tenths) = if p.live { (None, 0) } else { (p.length, ((start + at + sought) * 10.0) as i64) };
    let changed = view.phase != Some(Phase::Playing) || view.time_tenths != tenths || p.shown != Some(frame);
    (view.phase, view.duration, view.time_tenths, view.video_height) = (Some(Phase::Playing), duration, tenths, Some(1080));
    p.shown = Some(frame);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scene_demo;

    #[test]
    fn reels_are_named_with_their_frame_counts_and_starts() {
        let reels = parse("bbb-meadow=900@62, live=600").unwrap_or_default();
        assert_eq!(reels.get("bbb-meadow"), Some(&Reel { frames: 900, from: 62.0 }));
        assert_eq!(reels.get("live"), Some(&Reel { frames: 600, from: 0.0 }));
        assert_eq!((seconds("10:34"), seconds("1:02:03"), seconds("LIVE")), (Some(634.0), Some(3723.0), None));
        for bad in ["", "900", "bbb=0", "bbb=", "=900", "Big=900", "a/b=9", "bbb=900,", "bbb=900@x", "bbb=900@-1"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn off_outside_a_scripted_headless_run() {
        // Tests aren't `--script` runs with sample images: nothing answers, nothing ticks.
        assert!(!on());
        assert!(!answers(&Source::YouTube(Page::Section(Section::Home))));
        let mut s = App::new();
        scene_demo(&mut s);
        assert!(!tick(&mut s, 1.0) && still(&s).is_none() && qualities(&s).is_empty());
        assert!(s.feed.as_ref().is_some_and(|f| !f.videos.is_empty()), "the scene is Home with its sample videos");
    }

    #[test]
    fn a_search_finds_what_has_every_word_first() {
        let found = demo_data::found("buck bunny");
        assert!(found.first().is_some_and(|v| v.title.contains("Big Buck Bunny")));
        assert_eq!(demo_data::suggestions("sin").first().map(String::as_str), Some("sintel"));
        assert!(demo_data::suggestions("zzz").is_empty());
    }

    #[test]
    fn every_sample_channel_has_a_page_and_uploads() {
        for v in demo_data::home() {
            let id = v.channel_id.unwrap_or_default();
            assert!(demo_data::channel(&id).is_some(), "{id}");
            assert!(!demo_data::uploads(&id, ghost_module_youtube::protocol::ChannelSort::Newest).is_empty(), "{id}");
        }
    }

    #[test]
    fn a_channels_sort_chips_reorder_its_uploads() {
        use ghost_module_youtube::protocol::ChannelSort;
        let id = demo_data::channel_id("Open Movie Studio");
        let titles = |sort| demo_data::uploads(&id, sort).into_iter().map(|v| v.title).collect::<Vec<_>>();
        let (newest, popular, oldest) = (titles(ChannelSort::Newest), titles(ChannelSort::Popular), titles(ChannelSort::Oldest));
        assert!(newest.len() > 2 && newest != popular, "Popular reorders");
        assert_eq!(oldest, newest.iter().rev().cloned().collect::<Vec<_>>(), "Oldest is Latest reversed");
        assert!(popular.first().is_some_and(|t| t.starts_with("Sintel")), "the most viewed (5.3M) first: {popular:?}");
    }
}
