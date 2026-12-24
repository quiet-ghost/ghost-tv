//! App state and everything that changes it: navigation, the account, worker replies, playback,
//! the queue and settings.

use ghost_module_youtube::Page;
use crate::feed::{Feed, Source};
use crate::platform::Mode;
use ghost_module_youtube::{Account, ChannelPage, Remote, WatchDetails, YouTube};
use crate::settings::{Appearance, Settings, Store};
use browser_signin::{Check, Due, ReadFrom, ReadSession, SessionAnswer, SessionRead, SignIn};
use ghost_images::Images;
use ghost_player::{Controls, Dock, LiveClock, Playback, PlayerView, Tick};
use media_core::{Paging, Platform, Quality, Queue};
use crate::shell::vault;
use ghost_module_youtube::worker::{Reply, Worker};
use ghost_module_youtube::protocol::{ChannelInfo, Request, Section, WorkerResult};
use media_core::Video;
use mpv_surface::Phase;
use rune::{Key, KeyEvent, MediaKey, TextEdit, Tx, Waker};
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod live;
mod mode;
mod scenes;
mod start;
mod twitch;
pub use scenes::*;
pub use start::{headless, init, setup};
pub use twitch::{deliver_reads, poll_twitch};

/// Full-screen controls hide after the pointer rests this long.
const CONTROLS_IDLE: Duration = Duration::from_millis(2500);
pub(crate) const TOAST_FOR: Duration = Duration::from_millis(2200);
const VOLUME_STEP: f64 = 5.0;

/// The page on screen, as `App::route` reads it off what's playing: the watch page exists only
/// while something plays there.
pub enum Route<'a> {
    Browse,
    Watch(&'a Video),
}

/// What's playing (`ghost_player`'s session), with a Twitch stream's Streamlink run as its relay.
pub type NowPlaying = ghost_player::NowPlaying<ghost_module_twitch::relay::Live>;
/// Getting the watched video into mpv (`ghost_player::Start`), a Twitch stream relayed.
pub type Start = ghost_player::Start<ghost_module_twitch::relay::Live>;

/// The one overlay open at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    None,
    /// The command palette (`crate::shell::palette`).
    Palette,
    QualityMenu,
    /// The guide as a drawer over the watch page, where it has no column.
    Guide,
    /// The top bar's account menu, and which of its submenus is open.
    AccountMenu(AccountSubmenu),
    /// The Connect dialog (`crate::connect`; its state is `App::connect`).
    Connect,
}

/// What the Connect dialog offers: the browser profiles found to import from, and the browser
/// a sign-in window would open (`None`: no Chromium-family browser is installed).
#[derive(Default)]
pub struct Browsers {
    pub profiles: Vec<browser_signin::Profile>,
    pub window: Option<String>,
    scan: Option<mpsc::Receiver<(Vec<browser_signin::Profile>, Option<String>)>>,
}

impl Browsers {
    /// Looks for browsers again, on a thread (the dialog shows what it found last meanwhile).
    fn rescan(&mut self, waker: Waker) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let window = browser_signin::find_browser().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            tx.send((browser_signin::detect(), window)).ok();
            waker();
        });
        self.scan = Some(rx);
    }

    fn poll(&mut self) -> bool {
        let Some(found) = self.scan.as_ref().and_then(|rx| rx.try_recv().ok()) else { return false };
        (self.profiles, self.window) = found;
        self.scan = None;
        true
    }
}

/// What a browser read answered, for YouTube's sign-ins (other services' come back as
/// `browser_signin::SessionAnswer`s, `app/twitch.rs`).
enum Read {
    Found(String),
    /// Not signed in there (yet).
    Nothing,
    Failed(String),
}

fn read_of(outcome: Result<WorkerResult, ghost_module_youtube::protocol::WorkerError>) -> Read {
    match outcome {
        Ok(WorkerResult::BrowserSession { cookie: Some(c) }) => Read::Found(c),
        Ok(_) => Read::Nothing,
        Err(e) => Read::Failed(e.message),
    }
}

/// The account menu's submenus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSubmenu {
    None,
    Theme,
    Appearance,
}

pub struct App {
    /// YouTube's state (the YouTube module's): its worker, resolver, account and pages' details.
    pub youtube: YouTube,
    pub thumbs: Option<Images>,
    pub playback: Option<Playback>,
    pub feed: Option<Feed>,
    /// What's playing, on the watch page or in the mini-player.
    pub now: Option<NowPlaying>,
    /// The mini-player being dragged: how far from its corner, in points.
    pub mini_drag: Option<[f32; 2]>,
    /// Pages to go back to (Alt+←, the back button).
    pub back: Vec<Source>,
    pub search: TextEdit,
    /// The window is too narrow to dock the guide beside the watch page, so the menu opens it as a
    /// drawer there. The view sets it.
    pub narrow: std::cell::Cell<bool>,
    pub fullscreen: bool,
    pub controls: Controls,
    pub overlay: Overlay,
    /// The settings page while it's open (`Ctrl+P`): over the page, whatever the route.
    pub settings_page: Option<crate::shell::settings::SettingsPage>,
    /// The command palette's state (open while `overlay` is `Palette`).
    pub palette: crate::shell::palette::Palette,
    /// What was opened recently, newest first: the palette's Recent.
    pub visits: Vec<media_core::Visit>,
    /// The search field's suggestions list and recent searches.
    pub suggest: crate::suggest::Suggest,
    pub player_view: PlayerView,
    pub live: LiveClock,
    tick: Tick,
    /// The player's height in device pixels, for Auto quality.
    pub player_px: Option<u32>,
    pub settings: Settings,
    pub queue: Queue,
    pub(crate) store: Store,
    pub toast: Option<(String, Instant)>,
    pub notice: Option<String>,
    /// The grid's "more" row is on screen: keep paging while it stays visible.
    pub more_visible: bool,
    pub smoke: Option<crate::smoke::Smoke>,
    pub(crate) waker: Option<Waker>,
    /// Twitch's state (the Twitch module's): its API client, account, web session and requests.
    pub twitch: ghost_module_twitch::Twitch,
    /// The Twitch stream's notice as last shown (ad-break countdown), to redraw when it changes.
    live_notice: Option<String>,
    /// Browser profiles to import a session from, for the Connect dialog.
    pub browsers: Browsers,
    /// The Connect dialog while open (`Overlay::Connect`), and its inputs.
    pub connect: crate::connect::Connect,
    /// Browser reads other services asked for (`browser_signin::ReadSession`): the worker's
    /// request id, and the asker's ticket.
    reads: HashMap<u64, u64>,
    /// Their answers, for `deliver_reads` to hand back.
    answers: Vec<SessionRead>,
    /// The Stream mode (the streamer tools, `ghost_module_stream_legacy`) is on screen instead of
    /// the browse and watch pages.
    pub stream: bool,
    /// A scripted demo's sample backend (`scenes::demo`); idle in every other run.
    pub demo: demo::Demo,
}

impl App {
    /// Defaults only: no files, threads or processes (scenes and tests build this).
    pub fn new() -> Self {
        Self {
            youtube: YouTube::new(crate::telemetry::REPORTS),
            thumbs: None,
            playback: None,
            feed: None,
            now: None,
            mini_drag: None,
            back: Vec::new(),
            search: TextEdit::default(),
            narrow: std::cell::Cell::new(false),
            fullscreen: false,
            controls: Controls::Hidden,
            overlay: Overlay::None,
            settings_page: None,
            palette: crate::shell::palette::Palette::default(),
            visits: Vec::new(),
            suggest: crate::suggest::Suggest::default(),
            player_view: PlayerView::default(),
            live: LiveClock::default(),
            tick: Tick::default(),
            player_px: None,
            settings: Settings::default(),
            queue: Queue::default(),
            store: Store::default(),
            toast: None,
            notice: None,
            more_visible: false,
            smoke: None,
            waker: None,
            twitch: ghost_module_twitch::Twitch::idle(),
            live_notice: None,
            browsers: Browsers::default(),
            connect: crate::connect::Connect::default(),
            reads: HashMap::new(),
            answers: Vec::new(),
            stream: false,
            demo: demo::Demo::default(),
        }
    }

    pub(crate) fn send(&mut self, request: Request<'_>) -> Option<u64> {
        self.youtube.send(request).map_err(|e| self.notice = Some(e)).ok()
    }

    pub fn signed_in(&self) -> bool {
        self.youtube.signed_in()
    }

    /// The page on screen: the watch page while what's playing is docked there.
    pub fn route(&self) -> Route<'_> {
        match &self.now {
            Some(ghost_player::NowPlaying { video, dock: Dock::Page, .. }) => Route::Watch(video),
            _ => Route::Browse,
        }
    }

    /// The video on the watch page.
    pub fn watching(&self) -> Option<&Video> {
        match self.route() {
            Route::Watch(v) => Some(v),
            Route::Browse => None,
        }
    }

    /// What's playing, wherever it shows.
    pub fn playing(&self) -> Option<&Video> {
        self.now.as_ref().map(|n| &n.video)
    }

    pub fn start(&self) -> Option<&Start> {
        self.now.as_ref().map(|n| &n.start)
    }

    fn start_mut(&mut self) -> Option<&mut Start> {
        self.now.as_mut().map(|n| &mut n.start)
    }

    /// The mini-player is on screen: something plays docked in it, or under the settings page
    /// (which covers the watch page).
    pub fn mini_shown(&self) -> bool {
        !self.fullscreen && self.now.as_ref().is_some_and(|n| n.dock == Dock::Mini || self.settings_page.is_some())
    }

    // ── Browsing ────────────────────────────────────────────────────────────────────────────

    /// Opens a page, remembering the current one for Back.
    pub fn open(&mut self, source: Source) {
        if let Some(current) = self.feed.as_ref().map(|f| f.source.clone())
            && current != source
            && !matches!(self.feed.as_ref().map(|f| &f.paging), Some(Paging::Failed(_)))
        {
            // A channel's tabs (a page's languages) replace one another; leaving the page is a step
            // back can undo.
            if !current.same_page(&source) {
                self.back.push(current);
                if self.back.len() > 50 {
                    self.back.remove(0);
                }
            }
        }
        self.show(source);
    }

    /// Opens a page without touching the back stack.
    fn show(&mut self, source: Source) {
        self.settings_page = None;
        self.leave_watch();
        // Back to another service's page switches to its mode.
        self.set_mode_only(source.mode());
        if let Some(f) = &self.feed
            && f.source == source
            && !matches!(f.paging, Paging::Failed(_))
        {
            return;
        }
        self.load(source);
    }

    /// Asks the worker for `source`'s first page; the feed shows its loading state until it comes.
    fn load(&mut self, source: Source) {
        if demo::answers(&source) {
            self.feed = Some(self.demo.open(&mut self.youtube, source));
            return;
        }
        match &source {
            Source::YouTube(Page::Channel { channel_id, .. }) => {
                if self.youtube.channel.as_ref().is_none_or(|c| &c.channel_id != channel_id || matches!(c.info, Remote::Failed(_))) {
                    let info = match self.send(Request::ChannelInfo { channel_id }) {
                        Some(request) => Remote::Loading { request },
                        None => Remote::Failed("The YouTube worker isn't running.".into()),
                    };
                    self.youtube.channel = Some(ChannelPage { channel_id: channel_id.clone(), info });
                }
            }
            _ => self.youtube.channel = None,
        }
        if let Source::Twitch(page) = &source {
            self.feed = Some(match self.twitch.page(page, None) {
                Ok(request) => Feed::new(source, request),
                Err(message) => {
                    let mut feed = Feed::new(source, 0);
                    feed.fail(message);
                    feed
                }
            });
            return;
        }
        if matches!(source, Source::YouTube(Page::Section(_))) && !self.signed_in() {
            let mut feed = Feed::new(source, 0);
            feed.fail("Sign in to see your feeds. Search works without an account.".into());
            self.feed = Some(feed);
            return;
        }
        let request = match &source {
            Source::YouTube(Page::Section(section)) => self.send(Request::Section(*section)),
            Source::YouTube(Page::Search(query)) => self.send(Request::Search { query }),
            Source::YouTube(Page::Channel { channel_id, tab, sort }) => self.send(Request::Channel { channel_id, tab: *tab, sort: *sort }),
            Source::YouTube(Page::Playlist { playlist_id, .. }) => self.send(Request::Playlist { playlist_id }),
            // Asked of Twitch above.
            Source::Twitch(_) => None,
        };
        if let Some(request) = request {
            self.feed = Some(Feed::new(source, request));
        }
    }

    /// Back: out of the video (into the mini-player while it plays), else to the previous page.
    pub fn go_back(&mut self) -> bool {
        if matches!(self.route(), Route::Watch(_)) {
            self.leave_watch();
            return true;
        }
        match self.back.pop() {
            Some(source) => {
                self.show(source);
                true
            }
            None => false,
        }
    }

    pub fn open_channel(&mut self, channel_id: &str) {
        self.open(Source::YouTube(Page::channel(channel_id)));
    }

    pub fn submit_search(&mut self) {
        let query = self.search.text.trim().to_owned();
        // A twitch.tv link plays that channel in either mode; in Twitch mode a bare name does.
        let twitch = self.settings.mode == Mode::Twitch;
        if let Some(login) = ghost_module_twitch::channel_in(&query, false) {
            self.set_mode_only(Mode::Twitch);
            self.watch(ghost_module_twitch::channel_video(&login));
            return;
        }
        // In Twitch mode the rest searches Twitch's channels and categories. Signed out (or
        // without a client id), a bare name still plays the channel, as before search existed.
        if twitch && !query.is_empty() {
            if self.twitch.account.access().is_none()
                && let Some(login) = ghost_module_twitch::channel_in(&query, true)
            {
                self.watch(ghost_module_twitch::channel_video(&login));
                return;
            }
            self.suggest.remember(&query);
            self.store.searches_changed();
            self.open(Source::Twitch(ghost_module_twitch::Page::Search(query)));
            return;
        }
        if !query.is_empty() {
            self.suggest.remember(&query);
            self.store.searches_changed();
            self.visited(media_core::Visited::Search { query: query.clone() });
            self.open(Source::YouTube(Page::Search(query)));
        }
    }

    /// Puts `what` first among the recent visits (the palette's Recent).
    pub fn visited(&mut self, what: media_core::Visited) {
        media_core::remember(&mut self.visits, what, media_core::now_ms());
        self.store.visits_changed();
    }

    pub fn clear_visits(&mut self) {
        self.visits.clear();
        self.store.visits_changed();
    }

    /// Takes a search out of the recent ones the search field suggests.
    pub fn forget_search(&mut self, query: &str) {
        self.suggest.forget(query);
        self.store.searches_changed();
    }

    pub fn load_more(&mut self) {
        if demo::more(self) {
            return;
        }
        let Some(cursor) = self.feed.as_ref().and_then(|f| f.next_cursor()).map(str::to_owned) else { return };
        if let Some(page) = self.feed.as_ref().and_then(|f| f.source.twitch().cloned()) {
            match self.twitch.page(&page, Some(&cursor)) {
                Ok(request) => {
                    if let Some(f) = &mut self.feed {
                        f.loading_more(request);
                    }
                }
                Err(message) => self.notice = Some(message),
            }
            return;
        }
        if let Some(request) = self.send(Request::NextPage { cursor: &cursor })
            && let Some(f) = &mut self.feed
        {
            f.loading_more(request);
        }
    }

    /// Refresh (F5, Ctrl+R, the button): the page on screen again from its first page. The worker
    /// keeps no feed cache, so YouTube is asked anew. The loading state replaces the grid, which
    /// unmounts its scroll position, so the fresh page starts at the top.
    pub fn refresh(&mut self) -> bool {
        if !matches!(self.route(), Route::Browse) {
            return false;
        }
        let Some(source) = self.feed.as_ref().map(|f| f.source.clone()) else { return false };
        self.more_visible = false;
        self.load(source);
        true
    }

    /// The pointer entered or left a card. Runs without a view commit (`live_only`).
    pub fn hover_card(&mut self, video_id: &str, inside: bool, tx: &mut Tx) {
        self.demo.hover(video_id, inside);
        // Resolving ahead is yt-dlp's (YouTube); a Twitch stream starts on the click.
        if inside && self.settings.mode == Mode::Twitch {
            tx.live_only();
            return;
        }
        self.youtube.hover(video_id, inside, tx);
    }

    // ── Watching ────────────────────────────────────────────────────────────────────────────

    /// Plays `video` on the watch page, in place of whatever played.
    pub fn watch(&mut self, video: Video) {
        self.play(video, Dock::Page);
    }

    /// Plays `video` in place of whatever played, shown at `dock`.
    fn play(&mut self, video: Video, dock: Dock) {
        if let Some(p) = &mut self.playback {
            p.stop();
        }
        self.youtube.forget_hover();
        if dock == Dock::Page {
            self.overlay = Overlay::None;
            self.settings_page = None;
        }
        self.player_view = PlayerView::default();
        self.live = LiveClock::default();
        self.live_notice = None;
        self.visited(media_core::Visited::Video { video: video.clone() });
        if let Platform::TwitchLive { login } = &video.platform {
            self.twitch.want_avatar(login);
        }
        // The one before goes first: a Twitch stream's Streamlink run stops with it.
        self.now = None;
        let start = match &video.platform {
            _ if demo::on() => self.demo.play(&video, &mut self.youtube),
            Platform::TwitchLive { login } => Start::Relayed(ghost_module_twitch::relay::Live::new(login.clone(), Some(self.twitch_cap()))),
            Platform::YouTube => self.start_for(&video.video_id, None),
        };
        if video.platform.is_youtube() && !demo::on() && self.youtube.details.as_ref().is_none_or(|d| d.video_id != video.video_id) {
            let info = match self.send(Request::VideoDetails { video_id: &video.video_id }) {
                Some(request) => Remote::Loading { request },
                None => Remote::Failed("The YouTube worker isn't running.".into()),
            };
            self.youtube.details = Some(WatchDetails { video_id: video.video_id.clone(), info, expanded: false });
        }
        self.now = Some(NowPlaying { video, start, dock });
    }

    /// `watch` from a click: focus leaves search, so the player's keys work at once.
    pub fn watch_from(&mut self, video: Video, tx: &mut Tx) {
        tx.blur();
        self.watch(video);
    }

    /// Where `video_id` starts from: its streams if resolved, or a resolution started now.
    fn start_for(&mut self, video_id: &str, resume: Option<f64>) -> Start {
        let cap = self.settings.quality.cap(self.player_px);
        let Some(r) = &mut self.youtube.resolver else { return Start::Failed("Playback is still starting. Try again in a moment.".into()) };
        match r.stream(video_id, cap) {
            Some(stream) => Start::waiting(stream, resume),
            None => {
                r.want_now(video_id);
                Start::Resolving { video_id: video_id.to_owned(), resume }
            }
        }
    }

    /// Leaves the watch page: what plays goes on in the mini-player; one that failed or ended
    /// stops (there's nothing left to watch in a corner).
    pub fn leave_watch(&mut self) {
        if !matches!(self.route(), Route::Watch(_)) {
            return;
        }
        if self.still_playing() {
            self.minimize();
        } else {
            self.stop_playback();
        }
    }

    /// Whether what's playing is worth keeping on in the mini-player: it hasn't failed or ended.
    fn still_playing(&self) -> bool {
        let over = match self.start() {
            None | Some(Start::Failed(_)) => true,
            Some(Start::Relayed(live)) => matches!(live.phase, ghost_module_twitch::relay::Phase::Failed(_) | ghost_module_twitch::relay::Phase::Ended),
            Some(_) => false,
        };
        !over && !matches!(self.player_view.phase, Some(Phase::Failed(_) | Phase::Ended))
    }

    /// The watch page's video into the mini-player (`i`, Escape, Back, any navigation): it keeps
    /// playing where it was.
    pub fn minimize(&mut self) {
        let Some(now) = &mut self.now else { return };
        now.dock = Dock::Mini;
        self.mini_drag = None;
        self.fullscreen = false;
        self.controls = Controls::Hidden;
        if matches!(self.overlay, Overlay::QualityMenu | Overlay::Guide) {
            self.overlay = Overlay::None;
        }
        // A stream opened from a link before any page: Following goes under it.
        if self.feed.is_none() && self.settings.mode == Mode::Twitch {
            self.load(Source::Twitch(ghost_module_twitch::Page::Following));
        }
    }

    /// The mini-player's video back onto the watch page, where it was (the live edge stays
    /// where it was too: nothing reopens).
    pub fn expand(&mut self) {
        let Some(now) = &mut self.now else { return };
        now.dock = Dock::Page;
        self.mini_drag = None;
        self.settings_page = None;
        self.youtube.forget_hover();
        if self.overlay != Overlay::Connect {
            self.overlay = Overlay::None;
        }
    }

    /// `i`: the watch page's video into the corner, or the corner's back onto the page.
    pub fn toggle_mini(&mut self) {
        match self.now.as_ref().map(|n| n.dock) {
            Some(Dock::Page) if self.settings_page.is_none() => self.minimize(),
            Some(_) => self.expand(),
            None => {}
        }
    }

    /// Stops what's playing (the mini-player's ×, "Stop playback"): mpv stops, and a Twitch
    /// stream's Streamlink run ends with it. From the watch page, back to browsing.
    pub fn stop_playback(&mut self) {
        if let Some(p) = &mut self.playback {
            p.stop();
        }
        self.now = None;
        self.mini_drag = None;
        self.player_view = PlayerView::default();
        self.live = LiveClock::default();
        self.live_notice = None;
        self.fullscreen = false;
        self.controls = Controls::Hidden;
        if self.overlay == Overlay::QualityMenu {
            self.overlay = Overlay::None;
        }
    }

    /// Puts the mini-player in `corner` (a drag let go), kept for next time.
    pub fn set_mini_corner(&mut self, corner: crate::settings::Corner) {
        self.mini_drag = None;
        if self.settings.mini_corner != corner {
            self.settings.mini_corner = corner;
            self.store.settings_changed();
        }
    }

    /// The mini-player's frame rate (Settings › Playback), from the next frame.
    pub fn set_mini_fps(&mut self, fps: crate::settings::MiniFps) {
        if self.settings.mini_fps != fps {
            self.settings.mini_fps = fps;
            self.store.settings_changed();
        }
        self.pace_player();
    }

    /// The frame rate the player draws at: the mini-player's setting while it shows, every frame
    /// on the watch page (and full screen).
    pub fn frame_cap(&self) -> Option<u32> {
        self.mini_shown().then(|| self.settings.mini_fps.cap()).flatten()
    }

    /// Hands [`App::frame_cap`] to the player (a lock and a store on its side).
    fn pace_player(&self) {
        if let Some(p) = self.playback.as_ref().and_then(Playback::player) {
            p.set_max_fps(self.frame_cap());
        }
    }

    /// Advances the watched video's start (`ghost_player::Start::advance`, yt-dlp the source). True
    /// when what the page shows changed.
    fn poll_start(&mut self, tx: &mut Tx) -> bool {
        let cap = self.settings.quality.cap(self.player_px);
        let Some(now) = &mut self.now else { return false };
        let start = std::mem::replace(&mut now.start, Start::Failed(String::new()));
        let (next, done) = start.advance(self.youtube.resolver.as_ref(), &now.video, Some(cap), self.playback.as_mut());
        now.start = next;
        if let Some(message) = &done.failed {
            crate::telemetry::error("resolve", "A clicked video couldn't start", Some(message));
        }
        if let Some(wait) = done.wake {
            tx.wake_after(wait);
        }
        done.changed
    }

    pub fn toggle_pause(&self) {
        self.demo.toggle_pause();
        if let Some(p) = self.playback.as_ref().and_then(Playback::player) {
            p.command(&["cycle", "pause"]).ok();
        }
    }

    pub fn seek_relative(&self, seconds: f64) {
        self.demo.seek(seconds);
        if let Some(p) = self.playback.as_ref().and_then(Playback::player) {
            p.command(&["seek", &seconds.to_string(), "relative"]).ok();
        }
    }

    fn position(&self) -> Option<f64> {
        let player = self.playback.as_ref().and_then(Playback::player)?;
        Some(player.status().time).filter(|t| *t > 0.0)
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.settings.volume = volume.clamp(0.0, 100.0);
        // Moving the slider up from silence unmutes, as YouTube's does.
        if self.settings.volume > 0.0 {
            self.settings.muted = false;
        }
        self.apply_volume();
    }

    pub fn toggle_mute(&mut self) {
        self.settings.muted = !self.settings.muted;
        if !self.settings.muted && self.settings.volume == 0.0 {
            self.settings.volume = 50.0;
        }
        self.apply_volume();
    }

    fn apply_volume(&mut self) {
        if let Some(p) = &mut self.playback {
            p.set_volume(self.settings.volume, self.settings.muted);
        }
        self.store.settings_changed();
    }

    /// The volume as heard: 0 while muted.
    pub fn audible_volume(&self) -> f64 {
        if self.settings.muted { 0.0 } else { self.settings.volume }
    }

    /// Picks the quality for this and later videos. While watching, switches at the current
    /// position from the formats already resolved (or resolves again when they've gone stale).
    pub fn set_quality(&mut self, quality: Quality) {
        self.overlay = Overlay::None;
        self.settings.quality = quality;
        self.store.settings_changed();
        // Twitch: Streamlink starts again on the best stream under the new height.
        let twitch_cap = self.twitch_cap();
        if let Some(Start::Relayed(live)) = self.start_mut() {
            if live.cap != Some(twitch_cap) {
                live.restart_at(Some(twitch_cap));
            }
            return;
        }
        let Some(video_id) = self.playing().map(|v| v.video_id.clone()) else { return };
        let Some(Start::Started { stream: playing }) = self.start() else { return };
        let cap = quality.cap(self.player_px);
        let live = self.youtube.is_live(&video_id);
        let next = self.youtube.resolver.as_ref().and_then(|r| r.stream(&video_id, cap));
        if next.as_ref().is_some_and(|n| n.video == playing.video) {
            return;
        }
        let resume = if live { None } else { self.position() };
        let start = match next {
            Some(stream) => Start::waiting(stream, resume),
            None => self.start_for(&video_id, resume),
        };
        if let Some(now) = &mut self.now {
            now.start = start;
        }
    }

    /// Heights the watched video offers, highest first (empty until resolved).
    pub fn qualities(&self) -> Vec<u32> {
        if demo::on() {
            return demo::qualities(self);
        }
        if let Some(Start::Relayed(live)) = self.start() {
            return ghost_module_twitch::relay::heights(&live.qualities);
        }
        let Some(v) = self.playing() else { return Vec::new() };
        self.youtube.qualities(&v.video_id)
    }

    // ── Twitch ──────────────────────────────────────────────────────────────────────────────

    /// The height Streamlink picks the best stream under: the quality setting, Auto by the
    /// player's size, as for YouTube.
    fn twitch_cap(&self) -> u32 {
        self.settings.quality.cap(self.player_px)
    }

    pub fn toggle_theater(&mut self) {
        self.settings.theater = !self.settings.theater;
        self.store.settings_changed();
    }

    pub fn set_fullscreen(&mut self, on: bool, tx: &mut Tx) {
        self.fullscreen = on;
        self.overlay = Overlay::None;
        self.controls = if on { Controls::Shown { until: Instant::now() + CONTROLS_IDLE } } else { Controls::Hidden };
        if on {
            tx.wake_after(CONTROLS_IDLE);
        }
        tx.set_full_screen(on);
    }

    /// The pointer moved over the full-screen player: show the controls for a while. Commits the
    /// view only when they were hidden.
    pub fn nudge_controls(&mut self, tx: &mut Tx) {
        let was_hidden = self.controls == Controls::Hidden;
        self.controls = Controls::Shown { until: Instant::now() + CONTROLS_IDLE };
        tx.wake_after(CONTROLS_IDLE);
        if !was_hidden {
            tx.live_only();
        }
    }

    pub fn controls_visible(&self) -> bool {
        !self.fullscreen || matches!(self.controls, Controls::Shown { .. })
    }

    // ── Queue ───────────────────────────────────────────────────────────────────────────────

    /// Adds a video to the end of the queue, once.
    pub fn enqueue(&mut self, video: Video) {
        match self.queue.add(video) {
            Ok(n) => {
                self.store.queue_changed();
                self.show_toast(format!("Added to queue · {n}"));
            }
            Err(media_core::AlreadyQueued) => self.show_toast("Already in the queue"),
        }
    }

    /// Plays the first queued video, if any: where the one playing shows (the mini-player stays
    /// the mini-player), else on the watch page.
    pub fn play_next(&mut self) -> bool {
        let Some(next) = self.queue.pop_front() else { return false };
        self.store.queue_changed();
        let dock = self.now.as_ref().map_or(Dock::Page, |n| n.dock);
        self.play(next, dock);
        true
    }

    /// Plays a queued video now, taking it out of the queue.
    pub fn play_queued(&mut self, video_id: &str) {
        if let Some(video) = self.queue.take(video_id) {
            self.store.queue_changed();
            self.watch(video);
        }
    }

    pub fn remove_queued(&mut self, video_id: &str) {
        self.queue.remove(video_id);
        self.store.queue_changed();
    }

    pub fn clear_queue(&mut self) {
        self.queue.clear();
        self.store.queue_changed();
    }

    pub fn show_toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now() + TOAST_FOR));
    }

    // ── Settings ────────────────────────────────────────────────────────────────────────────

    /// The sidebar toggle and Ctrl+B: shows the guide beside the page (expanded or as its rail,
    /// whichever was last chosen) or hides it entirely, kept in the settings, the page gliding
    /// over on `ui::SIDEBAR_MOTION`. An open drawer closes with it.
    pub fn toggle_guide(&mut self, tx: &mut Tx) {
        if self.overlay == Overlay::Guide {
            self.overlay = Overlay::None;
        }
        self.settings.sidebar_open = !self.settings.sidebar_open;
        self.store.settings_changed();
        tx.motion_curve(crate::ui::SIDEBAR_MOTION);
    }

    /// Whether the menu button opens the guide as a drawer: on the watch page of a window too
    /// narrow to share.
    pub fn guide_is_drawer(&self) -> bool {
        self.narrow.get() && matches!(self.route(), Route::Watch(_)) && self.settings_page.is_none()
    }

    /// The menu button: expands the guide (icons and labels) or folds it to its rail of icons,
    /// kept in the settings, the page's edge springing between the two. A hidden guide comes back
    /// expanded. In drawer mode ([`App::guide_is_drawer`]) it opens and closes the drawer instead.
    pub fn fold_guide(&mut self, tx: &mut Tx) {
        if self.guide_is_drawer() {
            self.overlay = if self.overlay == Overlay::Guide { Overlay::None } else { Overlay::Guide };
            return;
        }
        if self.overlay == Overlay::Guide {
            self.overlay = Overlay::None;
        }
        if self.settings.sidebar_open {
            self.settings.sidebar_rail = !self.settings.sidebar_rail;
        } else {
            self.settings.sidebar_open = true;
            self.settings.sidebar_rail = false;
        }
        self.store.settings_changed();
        tx.motion_curve(crate::ui::SIDEBAR_MOTION);
    }

    pub fn set_theme(&mut self, id: &str) {
        self.settings.theme = id.to_owned();
        self.store.settings_changed();
    }

    /// The current theme's accent: a hue from its palette, or `None` for its own.
    pub fn set_accent(&mut self, hue: Option<ghost_ui::theme::Hue>) {
        let theme = self.settings.theme.clone();
        match hue {
            Some(h) => self.settings.accents.insert(theme, h.id().to_owned()),
            None => self.settings.accents.remove(&theme),
        };
        self.store.settings_changed();
    }

    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.settings.appearance = appearance;
        self.store.settings_changed();
    }

    pub fn toggle_account_on_bot_check(&mut self) {
        self.settings.account_on_bot_check = !self.settings.account_on_bot_check;
        self.store.settings_changed();
        self.share_session();
    }

    /// Crash and error reports: on or off from now (the YouTube worker follows when it next starts).
    pub fn toggle_error_reports(&mut self) {
        self.settings.error_reports = !self.settings.error_reports;
        self.store.settings_changed();
        crate::telemetry::set_consent(self.settings.error_reports);
    }

    /// Gives the resolver the session it may retry a bot-checked click with, or takes it back.
    fn share_session(&mut self) {
        self.youtube.share_session(self.settings.account_on_bot_check);
    }

    // ── Account ─────────────────────────────────────────────────────────────────────────────

    /// Opens the Connect dialog: on the list, or on `service` (its accounts when connected, else
    /// its sign-in).
    pub fn open_connect(&mut self, service: Option<crate::connect::Service>) {
        let (dialog, effects) = crate::connect::open(service, &crate::connect::Snapshot::of(self));
        self.show_connect(dialog, effects);
    }

    /// Opens the Connect dialog on Twitch's perks (its web session for Streamlink).
    pub fn open_twitch_perks(&mut self) {
        let (dialog, effects) = crate::connect::open_perks(&crate::connect::Snapshot::of(self));
        self.show_connect(dialog, effects);
    }

    fn show_connect(&mut self, dialog: crate::connect::Dialog, effects: Vec<crate::connect::Effect>) {
        // Opened again from elsewhere: a sign-in the dialog had going stops first.
        self.connect_event(crate::connect::Event::Disposed);
        self.connect = crate::connect::Connect { dialog: Some(dialog), ..crate::connect::Connect::default() };
        self.overlay = Overlay::Connect;
        self.run_connect(effects);
    }

    /// Runs one event through the Connect dialog, then its effects.
    pub fn connect_event(&mut self, event: crate::connect::Event) {
        let Some(d) = &self.connect.dialog else { return };
        let (next, effects) = crate::connect::transition(d, &crate::connect::Snapshot::of(self), event);
        if next.step != d.step {
            self.connect.copied = false;
        }
        self.connect.dialog = Some(next);
        self.run_connect(effects);
    }

    fn run_connect(&mut self, effects: Vec<crate::connect::Effect>) {
        use crate::connect::{Effect, Event, Goal, Service};
        for effect in effects {
            match effect {
                Effect::Start { service, goal, method } => {
                    if let Err(e) = self.start_connect(service, goal, &method) {
                        self.connect_event(Event::StartFailed(e));
                    }
                }
                Effect::Cancel { service: Service::YouTube, .. } => self.cancel_sign_in(),
                Effect::Cancel { service: Service::Twitch, goal: Goal::Account } => self.twitch.cancel_sign_in(),
                Effect::Cancel { service: Service::Twitch, goal: Goal::Perks } => self.cancel_twitch_web(),
                Effect::SignOut(Service::YouTube) => self.sign_out(),
                Effect::SignOut(Service::Twitch) => self.twitch_sign_out(),
                Effect::PerksOff => self.twitch_perks_off(),
                Effect::Rescan => {
                    if let Some(waker) = &self.waker {
                        self.browsers.rescan(waker.clone());
                    }
                }
                Effect::Connected { service, goal } => {
                    let message = match (service, goal) {
                        (Service::YouTube, _) => match &self.youtube.account {
                            Account::SignedIn { name, .. } => format!("Signed in to YouTube as {name}"),
                            _ => "Signed in to YouTube".to_owned(),
                        },
                        (Service::Twitch, Goal::Account) => {
                            self.twitch.account.user().map_or_else(|| "Signed in to Twitch".to_owned(), |u| format!("Signed in to Twitch as {}", u.login))
                        }
                        (Service::Twitch, Goal::Perks) => "Twitch perks are on".to_owned(),
                    };
                    self.show_toast(message);
                }
                Effect::Close => {
                    self.connect.dialog = None;
                    if self.overlay == Overlay::Connect {
                        self.overlay = Overlay::None;
                    }
                }
            }
        }
    }

    /// Starts a sign-in the dialog picked, with the mechanisms there are: the sign-in window, a
    /// browser import, Twitch's device code. `Err`: why it couldn't start, for the dialog.
    fn start_connect(&mut self, service: crate::connect::Service, goal: crate::connect::Goal, method: &crate::connect::Method) -> Result<(), String> {
        use crate::connect::{Goal, Method, Service};
        use ghost_module_twitch::web::Web;
        match (service, goal, method) {
            (Service::Twitch, Goal::Account, _) => {
                if !self.twitch.configured() {
                    return Err(ghost_module_twitch::UNCONFIGURED.into());
                }
                self.twitch.sign_in();
                Ok(())
            }
            (Service::YouTube, _, Method::Import { from, .. }) if demo::on() => {
                self.demo.import(&mut self.youtube, from.clone());
                Ok(())
            }
            (_, _, Method::Import { profile, from }) => self.import_session(service.mode(), *profile, from),
            (Service::YouTube, _, _) => {
                self.cancel_sign_in();
                self.youtube.account = Account::SigningIn { browser: SignIn::start(browser_signin::Site::YouTube, crate::APP_ID)?, check: Check::soon() };
                Ok(())
            }
            (Service::Twitch, Goal::Perks, _) => {
                self.cancel_twitch_web();
                self.twitch.web = Web::Window { browser: SignIn::start(browser_signin::Site::Twitch, crate::APP_ID)?, check: Check::soon() };
                Ok(())
            }
        }
    }

    /// Reads `mode`'s session from the browser profile `index` (labelled `from`), once.
    fn import_session(&mut self, mode: Mode, index: usize, from: &str) -> Result<(), String> {
        let profile = self
            .browsers
            .profiles
            .get(index)
            .filter(|p| p.label() == from)
            .cloned()
            .ok_or_else(|| format!("{from} isn't among the browsers found any more. Go back and pick it again."))?;
        // One sign-in per service: one already under way (an import, a window) stops first.
        match mode {
            Mode::YouTube => self.cancel_sign_in(),
            Mode::Twitch => self.cancel_twitch_web(),
        }
        const NO_WORKER: &str = "The YouTube worker isn't running, so the browser can't be read. Restart ghost-tv and try again.";
        let (from, wait) = (from.to_owned(), browser_signin::ImportWait::Reading);
        match mode {
            Mode::YouTube => {
                let request = self.youtube.import(&profile, mode.site()).map_err(|e| self.notice = Some(e)).ok().ok_or(NO_WORKER)?;
                self.youtube.account = Account::Importing { request, from, wait };
            }
            // Twitch's perks are read as any other service's session would be: by ticket.
            Mode::Twitch => {
                let ticket = browser_signin::ticket();
                if !self.read_session(&ReadSession { ticket, site: mode.site(), from: ReadFrom::Profile(profile) }) {
                    return Err(NO_WORKER.into());
                }
                self.twitch.web = ghost_module_twitch::web::Web::Importing { ticket, from, wait };
            }
        }
        Ok(())
    }

    /// Follows the accounts while the dialog is open; closes it (stopping its sign-in) once
    /// something else took the overlay. True when what it shows changed.
    fn poll_connect(&mut self) -> bool {
        let Some(before) = self.connect.dialog.clone() else { return false };
        if self.overlay != Overlay::Connect {
            self.connect_event(crate::connect::Event::Disposed);
            return true;
        }
        self.connect_event(crate::connect::Event::Observed);
        self.connect.dialog.as_ref() != Some(&before)
    }

    pub fn cancel_sign_in(&mut self) {
        self.youtube.cancel_sign_in();
    }

    pub fn sign_out(&mut self) {
        self.send(Request::Disconnect);
        vault::clear();
        self.youtube.account = Account::SignedOut { notice: None };
        self.share_session();
        self.feed = None;
        self.leave_watch();
    }

    fn connect(&mut self, cookie: String, fresh: bool) {
        self.youtube.account = match self.send(Request::Connect { cookie: &cookie }) {
            Some(request) => Account::Connecting { request, cookie, fresh },
            None => Account::SignedOut { notice: Some("The YouTube worker isn't running, so signing in can't finish.".into()) },
        };
        self.share_session();
    }

    pub(crate) fn on_reply(&mut self, reply: Reply) {
        let renewed = self.renewed(reply.id, reply.session_update);
        let Some(id) = reply.id else {
            if let Err(e) = reply.outcome {
                self.notice = Some(e.message);
            }
            return;
        };
        if self.suggest.awaits(id) {
            self.suggest.receive(reply.outcome);
            return;
        }
        match &mut self.youtube.account {
            Account::Connecting { request, .. } if *request == id => {
                let Account::Connecting { cookie, fresh, .. } =
                    std::mem::replace(&mut self.youtube.account, Account::SignedOut { notice: None })
                else {
                    return;
                };
                match reply.outcome {
                    Ok(WorkerResult::Status { account, account_name, account_handle, account_avatar }) if account == "connected" => {
                        let cookie = start::signed_in(cookie, fresh, renewed);
                        self.youtube.account =
                            Account::SignedIn { name: account_name.unwrap_or_default(), handle: account_handle, avatar: account_avatar, cookie };
                        self.share_session();
                        // Show Home unless the person is already somewhere: a restore that
                        // finishes after a search or a click must not navigate away.
                        let elsewhere = matches!(self.route(), Route::Watch(_))
                            || self.feed.as_ref().is_some_and(|f| !matches!(f.paging, Paging::Failed(_)))
                            || self.settings.mode == Mode::Twitch;
                        if !elsewhere {
                            self.feed = None;
                            self.open(Source::YouTube(Page::Section(Section::Home)));
                        }
                    }
                    Ok(_) => {
                        self.youtube.account = Account::SignedOut { notice: Some("YouTube didn't confirm the account. Sign in again.".into()) };
                    }
                    Err(e) => {
                        // Only YouTube rejecting the session clears it; a network failure keeps
                        // it for the next launch.
                        if !fresh && matches!(e.code.as_str(), "session_expired" | "account_required") {
                            vault::clear();
                        }
                        self.youtube.account = Account::SignedOut { notice: Some(e.message) };
                    }
                }
                return;
            }
            Account::SigningIn { check: Check::Asking { request, last }, .. } if *request == id => {
                let last = *last;
                match read_of(reply.outcome) {
                    Read::Found(cookie) => {
                        if let Account::SigningIn { browser, .. } =
                            std::mem::replace(&mut self.youtube.account, Account::SignedOut { notice: None })
                        {
                            browser.finish();
                        }
                        self.connect(cookie, true);
                    }
                    Read::Nothing if last => {
                        self.cancel_sign_in();
                        self.youtube.account = Account::SignedOut {
                            notice: Some("The sign-in window closed before YouTube finished signing in.".into()),
                        };
                    }
                    Read::Nothing => {
                        if let Account::SigningIn { check, .. } = &mut self.youtube.account {
                            *check = Check::soon();
                        }
                    }
                    Read::Failed(message) => {
                        self.cancel_sign_in();
                        self.youtube.account = Account::SignedOut { notice: Some(message) };
                    }
                }
                return;
            }
            Account::Importing { request, from, wait } if *request == id => {
                // More to come: the keyring's prompt is up.
                if let Ok(WorkerResult::KeyringPrompt) = reply.outcome {
                    *wait = browser_signin::ImportWait::Keyring;
                    return;
                }
                let from = std::mem::take(from);
                match read_of(reply.outcome) {
                    // Checked with YouTube before it's kept, as a window's session is.
                    Read::Found(cookie) => self.connect(cookie, true),
                    Read::Nothing => {
                        self.youtube.account = Account::SignedOut {
                            notice: Some(format!("{from} isn't signed in to YouTube. Sign in to YouTube there and import again, or sign in in a new window.")),
                        };
                    }
                    Read::Failed(message) => self.youtube.account = Account::SignedOut { notice: Some(message) },
                }
                return;
            }
            _ => {}
        }
        // A browser read another service asked for (`browser_signin::ReadSession`): its answer
        // goes back as a `SessionRead` with the asker's ticket (`deliver_reads`).
        if let Some(&ticket) = self.reads.get(&id) {
            let answer = match reply.outcome {
                Ok(WorkerResult::KeyringPrompt) => SessionAnswer::KeyringPrompt,
                Ok(WorkerResult::BrowserSession { cookie: Some(c) }) => SessionAnswer::Found(c),
                Ok(_) => SessionAnswer::Nothing,
                Err(e) => SessionAnswer::Failed(e.message),
            };
            // More comes after the keyring's prompt; anything else is the last word.
            if answer != SessionAnswer::KeyringPrompt {
                self.reads.remove(&id);
            }
            self.answers.push(SessionRead { ticket, answer });
            return;
        }
        if let Some(c) = &mut self.youtube.channel
            && c.info.awaits(id)
        {
            c.info = match reply.outcome {
                Ok(WorkerResult::ChannelInfo(info)) => {
                    let what = media_core::Visited::Channel { channel_id: info.channel_id.clone(), title: info.title.clone() };
                    media_core::remember(&mut self.visits, what, media_core::now_ms());
                    self.store.visits_changed();
                    Remote::Ready(info)
                }
                Ok(_) => Remote::Failed("YouTube returned something other than a channel.".into()),
                Err(e) => Remote::Failed(e.message),
            };
            return;
        }
        if let Some(d) = &mut self.youtube.details
            && d.info.awaits(id)
        {
            d.info = match reply.outcome {
                Ok(WorkerResult::VideoDetails(details)) => Remote::Ready(details),
                Ok(_) => Remote::Failed("YouTube returned something other than video details.".into()),
                Err(e) => Remote::Failed(e.message),
            };
            return;
        }
        if let Some(feed) = &mut self.feed
            && feed.awaits(id)
        {
            match reply.outcome {
                Ok(WorkerResult::VideoPage { videos, continuation, sorting }) => {
                    if sorting.is_some() {
                        feed.sorting = sorting;
                    }
                    feed.receive(videos, continuation);
                }
                Ok(WorkerResult::PlaylistPage { playlists, continuation }) => feed.receive_playlists(playlists, continuation),
                Ok(_) => feed.fail("YouTube returned something unexpected for this page.".into()),
                Err(e) => feed.fail(e.message),
            }
        }
    }

    /// Advances YouTube's sign-in window's check (Twitch's perks window is the Twitch module's).
    /// True when the account's state changed.
    fn poll_sign_in(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Account::SigningIn { browser, check } = &mut self.youtube.account {
            tx.wake_after(Duration::from_millis(500));
            match browser.due(check) {
                Due::Wait => {}
                Due::TimedOut => {
                    self.cancel_sign_in();
                    self.youtube.account = Account::SignedOut { notice: Some(ghost_module_youtube::timed_out(browser_signin::Finish::HOST).into()) };
                    changed = true;
                }
                Due::Ask { profile, last, cookie_key: key } => match self.send(Request::BrowserSession { profile_dir: &profile, site: browser_signin::Site::YouTube, cookie_key: key.as_ref() }) {
                    Some(request) => {
                        if let Account::SigningIn { check, .. } = &mut self.youtube.account {
                            *check = Check::Asking { request, last };
                        }
                    }
                    None => {
                        self.cancel_sign_in();
                        changed = true;
                    }
                },
            }
        }
        changed
    }

    /// Compares the player's state with what the watch page (or the mini-player) shows, and
    /// moves to the next queued video when one ends, where it was showing. True when the window
    /// should redraw.
    fn poll_player(&mut self, tx: &mut Tx) -> bool {
        let Some(dock) = self.now.as_ref().map(|n| n.dock) else { return false };
        let Some(player) = self.playback.as_ref().and_then(Playback::player) else { return false };
        let st = player.status();
        // In the corner only the thin progress bar shows time: the page under it redraws when
        // that moves a point, not ten times a second.
        let page = dock == Dock::Page && self.settings_page.is_none();
        // A paused live stream falls behind the edge.
        let falls_behind = self.live.follow(st.phase == Phase::Paused);
        let live = self.now.as_ref().is_some_and(|n| n.video.is_live());
        let every = match st.phase {
            // Its clock isn't shown, and whatever else changes wakes the window itself.
            Phase::Playing if live => Some(1000),
            Phase::Playing | Phase::Loading | Phase::Buffering => Some(if page { 100 } else { 250 }),
            _ => falls_behind.then_some(1000),
        };
        if let Some(wait) = every.and_then(|ms| self.tick.next(tx.clock(), Duration::from_millis(ms))) {
            tx.wake_after(wait);
        }
        let ended_now = st.phase == Phase::Ended
            && self.player_view.phase != Some(Phase::Ended)
            && matches!(self.start(), Some(Start::Started { .. }));
        if let Phase::Failed(why) = &st.phase
            && !matches!(self.player_view.phase, Some(Phase::Failed(_)))
        {
            crate::telemetry::error("player", "Playback failed", Some(why));
        }
        let tenths = (st.time * 10.0) as i64;
        let step = if page { crate::shell::native_video::page_step(st.duration, self.player_px) } else { mini_time_step(st.duration) };
        let next = PlayerView::of(st, tenths - tenths.rem_euclid(step), (!page).then_some(crate::ui::MINI_W), live.then(|| self.live_behind()));
        let old = std::mem::replace(&mut self.player_view, next);
        let changed = old != self.player_view;
        if ended_now && self.play_next() {
            return true;
        }
        changed
    }

}

/// How far (tenths of a second) a video in the mini-player moves before it redraws: a point of
/// its progress bar, at least a second; a live stream's (no length) not at all.
pub(crate) fn mini_time_step(duration: Option<f64>) -> i64 {
    match duration {
        Some(d) if d > 0.0 => ((d * 10.0 / f64::from(crate::ui::MINI_W)) as i64).max(10),
        _ => i64::MAX,
    }
}

// ── The frame's systems ─────────────────────────────────────────────────────────────────────
// Each runs once a frame, in the order the modules register them (`crate::modules`); true when
// something on screen changed.

/// The worker's replies, the saved session, and the thumbnail cache once the window's scale is
/// known; then more of the grid while its "more" row stays on screen.
pub fn poll_catalog(s: &mut App, tx: &mut Tx) -> bool {
    let mut changed = false;
    // Thumbnails decode at the window's scale, known once a frame runs.
    // shortcut: a window moved to a denser display keeps the first scale until restart.
    if s.thumbs.is_none()
        && let Some(waker) = &s.waker
    {
        let hosts = ghost_images::Hosts::default().allow(ghost_module_youtube::protocol::IMAGE_HOSTS).allow(ghost_module_twitch::IMAGE_HOSTS);
        s.thumbs = Some(Images::new(waker.clone(), tx.scale(), ghost_images::Config { cache: Some(crate::settings::thumbs_dir()), hosts }));
        changed = true;
    }
    if let Account::Restoring { vault } = &s.youtube.account
        && let Ok(result) = vault.try_recv()
    {
        changed = true;
        match result {
            Ok(Some(cookie)) => s.connect(cookie, false),
            Ok(None) => s.youtube.account = Account::SignedOut { notice: None },
            Err(e) => s.youtube.account = Account::SignedOut { notice: Some(e) },
        }
    }
    let replies = [s.youtube.send_keyed(), s.youtube.worker.as_ref().map(Worker::drain).unwrap_or_default()];
    for reply in replies.into_iter().flatten() {
        s.on_reply(reply);
        changed = true;
    }
    if changed && s.more_visible && matches!(s.route(), Route::Browse) {
        s.load_more();
    }
    changed
}

/// The search field's suggestions, then the YouTube sign-in window.
pub fn poll_sign_in(s: &mut App, tx: &mut Tx) -> bool {
    crate::suggest::poll(s, tx);
    s.poll_sign_in(tx)
}

/// Browsers found for the Connect dialog, and thumbnails fetched.
pub fn poll_images(s: &mut App) -> bool {
    let mut changed = s.browsers.poll();
    if let Some(t) = &mut s.thumbs {
        changed |= t.poll();
    }
    changed
}

/// mpv's status and the player's view, then the pace it draws at where it shows.
pub fn poll_playback(s: &mut App, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(p) = &mut s.playback {
        changed |= p.poll() && { crate::shell::native_guard::started(); true };
    }
    changed |= s.poll_player(tx);
    // Wherever it went (the corner, the page, full screen), the player draws at its rate there.
    s.pace_player();
    changed
}

/// Resolving streams: a card rested on, what's next, and what's being watched.
pub fn poll_streams(s: &mut App, tx: &mut Tx) -> bool {
    // What's likely to play next resolves in the background, while something plays.
    let next = s.now.as_ref().and(s.queue.first()).filter(|v| v.platform.is_youtube()).map(|v| v.video_id.clone());
    s.youtube.poll_streams(next.as_deref());
    s.poll_start(tx)
}

/// The Connect dialog's imports, and the smoke runs' account steps.
pub fn poll_connect(s: &mut App, tx: &mut Tx) -> bool {
    let changed = s.poll_connect();
    crate::smoke::twitch_sign_in(s);
    crate::smoke::accounts(s, tx);
    changed
}

/// Full-screen controls hide once the pointer rests.
pub fn hide_controls(s: &mut App, tx: &mut Tx) -> bool {
    if let Controls::Shown { until } = s.controls
        && s.fullscreen
    {
        match until.checked_duration_since(Instant::now()) {
            Some(left) if !left.is_zero() => tx.wake_after(left),
            _ => {
                s.controls = Controls::Hidden;
                return true;
            }
        }
    }
    false
}

/// The toast goes once its time is up.
pub fn expire_toast(s: &mut App, tx: &mut Tx) -> bool {
    if let Some((_, until)) = &s.toast {
        match until.checked_duration_since(Instant::now()) {
            Some(left) if !left.is_zero() => tx.wake_after(left),
            _ => {
                s.toast = None;
                return true;
            }
        }
    }
    false
}

/// Writes settings, the queue and the recent lists once they've been quiet a moment.
pub fn save(s: &mut App, tx: &mut Tx) -> bool {
    // A headless run's state is a scene's sample data: never written over the saved files.
    if headless() {
        return false;
    }
    if let Some(next) = s.store.flush(&s.settings, &s.queue, &s.suggest.recent, &s.visits, false) {
        tx.wake_after(next);
    }
    false
}

/// A smoke run's next step (`GHOST_TV_SMOKE`).
pub fn smoke(s: &mut App, tx: &mut Tx) -> bool {
    if s.smoke.is_some() {
        crate::smoke::step(s, tx);
    }
    false
}

/// Who's signed in, as reports must not name them.
pub fn account_names(s: &App) -> Vec<String> {
    let mut names = Vec::new();
    names.extend(s.youtube.account_names());
    names.extend(s.twitch.account_names());
    names
}

/// Saves what's pending before the window goes.
pub fn on_close(s: &mut App) {
    // A theme only previewed in the palette isn't kept.
    crate::shell::palette::close(s);
    if !headless() {
        s.store.flush(&s.settings, &s.queue, &s.suggest.recent, &s.visits, true);
    }
    crate::telemetry::flush();
}

/// The page's keys (the shell's `page` band): the settings page, the player, navigation. The
/// palette, settings and overlays take theirs first (`shell::core`).
pub fn on_key(s: &mut App, e: &KeyEvent, tx: &mut Tx) -> bool {
    let on_watch = matches!(s.route(), Route::Watch(_));
    let on_settings = s.settings_page.is_some();
    // The settings page covers the player: its keys wait until it closes.
    let watching = on_watch && !on_settings;
    // What plays in the mini-player over a browse page takes the player's own keys.
    let mini = !on_watch && !on_settings && s.now.is_some();
    // Player keys work unless the person is typing (search) or a menu/dialog has the keys.
    let free = !tx.focus_within("search") && s.overlay == Overlay::None;
    match &e.key {
        Key::Escape | Key::Left if on_settings && (e.key == Key::Escape || e.mods.alt) => s.settings_page = None,
        Key::Left if e.mods.alt => return s.go_back(),
        Key::Escape if s.fullscreen => s.set_fullscreen(false, tx),
        // Out of the watch page: into the mini-player while it plays (as Back), else stopped.
        Key::Escape if watching => s.leave_watch(),
        Key::Media(MediaKey::PlayPause) if s.now.is_some() => s.toggle_pause(),
        Key::Media(MediaKey::Next) => return s.play_next(),
        Key::Text(t) if watching && free => match t.as_str() {
            " " | "k" => s.toggle_pause(),
            "j" => s.seek_relative(-10.0),
            "l" => s.seek_relative(10.0),
            "m" => s.toggle_mute(),
            "f" => s.set_fullscreen(!s.fullscreen, tx),
            "t" if !s.fullscreen => s.toggle_theater(),
            "i" => s.toggle_mini(),
            "N" => return s.play_next(),
            _ => return false,
        },
        Key::Text(t) if mini && free => match t.as_str() {
            " " | "k" => s.toggle_pause(),
            "j" => s.seek_relative(-10.0),
            "l" => s.seek_relative(10.0),
            "m" => s.toggle_mute(),
            "i" => s.toggle_mini(),
            "N" => return s.play_next(),
            // "/" focuses search, below.
            _ if t == "/" => {
                tx.focus("search", true);
            }
            _ => return false,
        },
        Key::Left if watching && free => s.seek_relative(-5.0),
        Key::Right if watching && free => s.seek_relative(5.0),
        Key::Up if watching && free => s.set_volume(s.audible_volume() + VOLUME_STEP),
        Key::Down if watching && free => s.set_volume(s.audible_volume() - VOLUME_STEP),
        Key::Text(t) if t == "/" && free => tx.focus("search", true),
        // The guide: Ctrl+B (Cmd+B on macOS), as an editor's sidebar; again closes its drawer.
        Key::Command(_) if e.is_command('b') && !e.mods.shift && !s.fullscreen && !tx.focus_within("search") && matches!(s.overlay, Overlay::None | Overlay::Guide) => {
            s.toggle_guide(tx)
        }
        // Refresh: F5 or Ctrl+R (Cmd+R on macOS) on a browse page, as a browser's.
        Key::Function(5) | Key::Command('r') if free && !on_watch && !on_settings => return s.refresh(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use super::*;

    fn app_with_videos() -> (App, Vec<Video>) {
        let mut s = App::new();
        scene_grid(&mut s);
        let videos = sample_videos();
        (s, videos)
    }

    fn reply(id: u64, outcome: Result<WorkerResult, ghost_module_youtube::protocol::WorkerError>) -> Reply {
        Reply { id: Some(id), outcome, session_update: None }
    }

    #[test]
    fn an_import_that_finds_no_session_says_which_browser_and_how_to_go_on() {
        let mut s = App::new();
        s.youtube.account = Account::Importing { request: 7, from: "Helium".into(), wait: browser_signin::ImportWait::Reading };
        s.on_reply(reply(7, Ok(WorkerResult::BrowserSession { cookie: None })));
        assert!(matches!(&s.youtube.account, Account::SignedOut { notice: Some(n) } if n.starts_with("Helium isn't signed in to YouTube")));
    }

    #[test]
    fn another_services_browser_reads_go_back_by_ticket_and_the_keyring_prompt_keeps_one_open() {
        let mut s = App::new();
        let last = |s: &App| s.answers.last().cloned();
        s.reads.insert(8, 42);
        s.on_reply(reply(8, Ok(WorkerResult::KeyringPrompt)));
        assert_eq!(last(&s), Some(SessionRead { ticket: 42, answer: SessionAnswer::KeyringPrompt }));
        assert!(s.reads.contains_key(&8), "more comes after the keyring's prompt");
        s.on_reply(reply(8, Ok(WorkerResult::BrowserSession { cookie: None })));
        assert_eq!(last(&s), Some(SessionRead { ticket: 42, answer: SessionAnswer::Nothing }));
        assert!(s.reads.is_empty());
        s.reads.insert(3, 43);
        let error = ghost_module_youtube::protocol::WorkerError { code: "browser_unreadable".into(), message: "keyring locked".into() };
        s.on_reply(reply(3, Err(error)));
        assert_eq!(last(&s), Some(SessionRead { ticket: 43, answer: SessionAnswer::Failed("keyring locked".into()) }));
        s.reads.insert(4, 44);
        s.on_reply(reply(4, Ok(WorkerResult::BrowserSession { cookie: Some("sampletokensampletokensample00".into()) })));
        assert_eq!(last(&s), Some(SessionRead { ticket: 44, answer: SessionAnswer::Found("sampletokensampletokensample00".into()) }));
        // Replies for other requests leave them alone.
        let answered = s.answers.len();
        s.on_reply(reply(6, Ok(WorkerResult::BrowserSession { cookie: None })));
        assert_eq!(s.answers.len(), answered);
    }

    #[test]
    fn a_twitch_import_answered_through_the_shell_waits_on_the_keyring_and_cancel_stops_it() {
        use browser_signin::ImportWait;
        use ghost_module_twitch::web::Web;
        let mut app = App::new();
        app.twitch.web = Web::Importing { ticket: 9, from: "Brave".into(), wait: ImportWait::Reading };
        app.reads.insert(5, 9);
        let mut rt = rune::Runtime::new(crate::shell::build(app, true), crate::ui::view, (1440.0, 900.0), rune::Env::new(true, 1.0));
        let answer = |rt: &mut rune::Runtime<Shell>, outcome| {
            rt.update(|s, tx| {
                s.app_mut().on_reply(reply(5, outcome));
                deliver_reads(s, tx);
            });
        };
        answer(&mut rt, Ok(WorkerResult::KeyringPrompt));
        assert!(matches!(rt.state.app().twitch.web, Web::Importing { wait: ImportWait::Keyring, .. }), "not taken for the answer");
        rt.update(|s, _| s.app_mut().cancel_twitch_web());
        assert!(matches!(rt.state.app().twitch.web, Web::Off { notice: None }));
        assert!(rt.state.app().notice.is_none(), "no worker in tests: nothing to stop, nothing to say");
        answer(&mut rt, Ok(WorkerResult::BrowserSession { cookie: None }));
        assert!(matches!(rt.state.app().twitch.web, Web::Off { notice: None }), "the cancelled read's late answer goes nowhere");
    }

    #[test]
    fn connect_opens_on_the_service_and_another_overlay_closes_it() {
        use crate::connect::{Goal, Phase, Service, Step};
        let mut s = App::new();
        s.open_connect(Some(Service::YouTube));
        assert_eq!(s.overlay, Overlay::Connect);
        let step = s.connect.dialog.as_ref().map(|d| d.step.clone());
        assert_eq!(step, Some(Step::SignIn { service: Service::YouTube, goal: Goal::Account, phase: Phase::Choosing, followup: false }));
        // Twitch opens on its account's device code; with no client (as in tests) it fails, saying why.
        s.open_connect(Some(Service::Twitch));
        assert!(matches!(s.connect.dialog.as_ref().map(|d| &d.step), Some(Step::SignIn { goal: Goal::Account, phase: Phase::Failed { error, .. }, .. }) if error == ghost_module_twitch::UNCONFIGURED));
        crate::shell::palette::toggle(&mut s);
        assert!(s.poll_connect(), "the palette took the overlay");
        assert!(s.connect.dialog.is_none());
    }

    #[test]
    fn the_queue_takes_each_video_once_and_plays_in_order() {
        let (mut s, v) = app_with_videos();
        s.enqueue(v[1].clone());
        s.enqueue(v[2].clone());
        s.enqueue(v[1].clone());
        assert_eq!(s.queue.len(), 2);
        assert!(s.play_next());
        assert_eq!(s.watching().map(|w| w.video_id.as_str()), Some(v[1].video_id.as_str()));
        assert_eq!(s.queue.len(), 1);
        s.play_queued(&v[2].video_id);
        assert!(s.queue.is_empty());
        assert!(!s.play_next(), "nothing left");
    }

    #[test]
    fn volume_and_mute_follow_youtube() {
        let mut s = App::new();
        s.set_volume(140.0);
        assert_eq!(s.settings.volume, 100.0);
        s.toggle_mute();
        assert_eq!(s.audible_volume(), 0.0);
        s.set_volume(30.0);
        assert!(!s.settings.muted, "raising the volume unmutes");
        s.set_volume(0.0);
        s.toggle_mute();
        s.toggle_mute();
        assert_eq!(s.settings.volume, 50.0, "unmuting from silence comes back audible");
    }

    #[test]
    fn one_overlay_at_a_time() {
        let mut s = App::new();
        crate::shell::palette::toggle(&mut s);
        assert_eq!(s.overlay, Overlay::Palette);
        s.overlay = Overlay::QualityMenu;
        crate::shell::palette::toggle(&mut s);
        assert_eq!(s.overlay, Overlay::Palette);
        crate::shell::palette::toggle(&mut s);
        assert_eq!(s.overlay, Overlay::None);
        crate::shell::palette::toggle(&mut s);
        crate::shell::settings::open(&mut s);
        assert_eq!(s.overlay, Overlay::None, "settings close the palette");
        assert!(s.settings_page.is_some());
    }

    #[test]
    fn searches_and_videos_opened_become_recent_visits() {
        let (mut s, v) = app_with_videos();
        s.search = TextEdit::new("lofi");
        s.submit_search();
        s.watch(v[1].clone());
        let what: Vec<_> = s.visits.iter().map(|x| x.what.clone()).collect();
        assert_eq!(what, [media_core::Visited::Video { video: v[1].clone() }, media_core::Visited::Search { query: "lofi".into() }]);
    }

    fn shorts_runtime() -> rune::Runtime<Shell> {
        let mut s = App::new();
        scene_shorts(&mut s);
        let mut rt = rune::Runtime::new(crate::shell::build(s, true), crate::ui::view, (1440.0, 900.0), rune::Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn press(rt: &mut rune::Runtime<Shell>, key: Key) {
        let mods = rune::Mods { cmd: matches!(key, Key::Command(_)), ctrl: matches!(key, Key::Command(_)), ..rune::Mods::default() };
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn click(rt: &mut rune::Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    /// Signed out, a section's refresh can't reach YouTube: its feed turns into the sign-in
    /// message, which shows the refresh ran without a worker.
    fn refreshed(rt: &rune::Runtime<Shell>) -> bool {
        matches!(rt.state.app().feed.as_ref().map(|f| &f.paging), Some(Paging::Failed(_)))
    }

    #[test]
    fn f5_and_ctrl_r_refresh_the_page_but_not_while_typing_in_search() {
        for key in [Key::Function(5), Key::Command('r')] {
            let mut rt = shorts_runtime();
            rt.update(|s, tx| {
                let s = s.app_mut();
                s.youtube.account = Account::SignedOut { notice: None };
                tx.focus("search", true);
            });
            rt.frame(1.0 / 60.0);
            press(&mut rt, key.clone());
            assert!(!refreshed(&rt), "{key:?} while typing in search leaves the feed alone");
            rt.update(|_, tx| tx.blur());
            rt.frame(1.0 / 60.0);
            press(&mut rt, key.clone());
            assert!(refreshed(&rt), "{key:?} refreshes");
            assert_eq!(rt.state.app().feed.as_ref().map(|f| f.source.clone()), Some(Source::YouTube(Page::Section(Section::Shorts))));
        }
    }

    #[test]
    fn the_refresh_button_reloads_the_section_on_screen() {
        let mut rt = shorts_runtime();
        rt.update(|s, _| { let s = s.app_mut(); s.youtube.account = Account::SignedOut { notice: None } });
        // Signing out swaps the avatar for Settings and Sign in, and the top bar slides to fit.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "refresh");
        assert!(refreshed(&rt));
    }

    #[test]
    fn the_guide_opens_shorts_and_a_short_plays_on_the_watch_page() {
        let mut rt = shorts_runtime();
        click(&mut rt, "short000001");
        assert_eq!(rt.state.app().watching().map(|v| v.video_id.as_str()), Some("short000001"));
        let mut rt = rune::Runtime::new(crate::shell::build(App::new(), true), crate::ui::view, (1440.0, 900.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        click(&mut rt, "nav-Shorts");
        assert_eq!(rt.state.app().feed.as_ref().map(|f| f.source.clone()), Some(Source::YouTube(Page::Section(Section::Shorts))));
    }
}
