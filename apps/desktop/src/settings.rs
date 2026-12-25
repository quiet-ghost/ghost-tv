//! What the app remembers between launches: settings (`settings.json` in the config folder),
//! the play queue (`queue.json` in the state folder), recent searches (`searches.json`
//! beside it) and what was opened recently (`recent.json`, the command palette's Recent). All are small files read once at launch and written behind changes, on a thread,
//! atomically. No secrets: the session lives in
//! the keyring.

use media_core::{Quality, Queue, Visit};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// The window corner the mini-player sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    pub fn left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }

    pub fn top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }

    /// The corner nearest a point, by which half of the area it's in on each axis.
    pub fn nearest(left: bool, top: bool) -> Corner {
        match (left, top) {
            (true, true) => Corner::TopLeft,
            (false, true) => Corner::TopRight,
            (true, false) => Corner::BottomLeft,
            (false, false) => Corner::BottomRight,
        }
    }
}

/// How often the mini-player's video draws: every frame, or at most 30 a second (less work for
/// the GPU and the window, which redraws with each frame). The watch page always draws every
/// frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MiniFps {
    #[default]
    #[serde(rename = "60")]
    Sixty,
    #[serde(rename = "30")]
    Thirty,
}

impl MiniFps {
    pub const ALL: [MiniFps; 2] = [MiniFps::Sixty, MiniFps::Thirty];

    pub fn label(self) -> &'static str {
        match self {
            MiniFps::Sixty => "60 fps",
            MiniFps::Thirty => "30 fps",
        }
    }

    /// The cap the player draws at while the mini-player shows; `None`: every frame.
    pub fn cap(self) -> Option<u32> {
        match self {
            MiniFps::Sixty => None,
            MiniFps::Thirty => Some(30),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    /// The accent picked per theme (theme id to a `theme::Hue` id); a theme not here, or an id
    /// that isn't a hue, keeps its own.
    pub accents: std::collections::BTreeMap<String, String>,
    pub appearance: Appearance,
    /// 0–100, mpv's scale.
    pub volume: f64,
    pub muted: bool,
    pub quality: Quality,
    pub theater: bool,
    /// The guide shown beside the page, or hidden entirely (the sidebar toggle, Ctrl+B). Named
    /// for what it meant before the rail, so older settings files read the same.
    pub sidebar_open: bool,
    /// The guide folded to its rail of icons rather than expanded with labels (the menu button).
    /// Kept while the guide is hidden, so showing it brings back whichever was last chosen.
    pub sidebar_rail: bool,
    /// When YouTube's bot check stops a clicked video, retry it with the signed-in session.
    pub account_on_bot_check: bool,
    /// The service the window browses (YouTube or Twitch), as last left.
    pub mode: crate::platform::Mode,
    /// Send crash and error reports (`telemetry`). Off until chosen; development builds send them
    /// regardless.
    pub error_reports: bool,
    /// Where the mini-player sits, as last dragged.
    pub mini_corner: Corner,
    /// The mini-player's frame rate (Settings › Playback).
    pub mini_fps: MiniFps,
    /// Direct video (Settings › Playback), once the person has chosen. Left out of the file until then, so a new
    /// default reaches everyone who never touched the switch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_video: Option<bool>,
    /// Streamer tools (Settings › General): the Stream mode, its service, the tray. Off on a
    /// fresh install, which stays viewer-only until it's turned on.
    pub streamer_tools: bool,
    /// Timed checks only; a check asked for runs either way.
    pub check_updates: bool,
    /// Off: ghost-tv says an update is available and asks first.
    pub auto_update: bool,
    /// `auto_update` for dev builds, apart so trying them leaves the stable choice alone. On by
    /// default: they're there to be tried as they land.
    pub auto_update_dev: bool,
    /// Keep yt-dlp and Streamlink current from the signed tools list, apart from the app's own
    /// updates. Off stops updating; versions already downloaded stay in use.
    pub update_tools: bool,
}

/// The theme, accents and colour scheme are how ghost-ui picks the kit.
impl ghost_ui::theme::Look for Settings {
    fn theme(&self) -> &str {
        &self.theme
    }

    fn accent(&self, theme: &str) -> Option<&str> {
        self.accents.get(theme).map(String::as_str)
    }

    fn dark(&self, system_dark: bool) -> bool {
        self.appearance.dark(system_dark)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ghost_ui::theme::INITIAL.to_owned(),
            accents: Default::default(),
            appearance: Appearance::System,
            volume: 100.0,
            muted: false,
            quality: Quality::Auto,
            theater: false,
            sidebar_open: true,
            sidebar_rail: false,
            account_on_bot_check: true,
            mode: crate::platform::Mode::YouTube,
            error_reports: false,
            mini_corner: Corner::BottomRight,
            mini_fps: MiniFps::Sixty,
            direct_video: None,
            streamer_tools: false,
            check_updates: true,
            auto_update: false,
            auto_update_dev: true,
            update_tools: true,
        }
    }
}

/// One of this app's folders. A folder from before the rename (`streamlink-yt`, beside it) moves
/// over the first time.
fn migrated(new: PathBuf) -> PathBuf {
    let old = new.with_file_name("streamlink-yt");
    if !new.exists() && old.is_dir() {
        std::fs::rename(&old, &new).ok();
    }
    new
}

fn config_dir() -> PathBuf {
    migrated(ghost_sys::dirs::config())
}

fn state_dir() -> PathBuf {
    migrated(ghost_sys::dirs::state())
}

/// The folders settings and state are kept in, for Settings › About.
pub fn folders() -> &'static (PathBuf, PathBuf) {
    static FOLDERS: std::sync::OnceLock<(PathBuf, PathBuf)> = std::sync::OnceLock::new();
    FOLDERS.get_or_init(|| (ghost_sys::dirs::config(), ghost_sys::dirs::state()))
}

fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

fn queue_path() -> PathBuf {
    state_dir().join("queue.json")
}

fn searches_path() -> PathBuf {
    state_dir().join("searches.json")
}

fn visits_path() -> PathBuf {
    state_dir().join("recent.json")
}

/// Where thumbnails and channel art are kept (`thumbs` in the cache folder).
pub fn thumbs_dir() -> PathBuf {
    ghost_sys::dirs::cache().join("thumbs")
}

/// Reads a JSON file. A file that can't be read as `T` is moved aside (`.unreadable`) rather than
/// overwritten later, and the default is used.
fn read<T: for<'de> Deserialize<'de> + Default>(path: &PathBuf) -> T {
    // Unit tests start from defaults and never read the files of the machine running them.
    if cfg!(test) {
        return T::default();
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            eprintln!("ghost-tv: couldn't read {} ({e}); using defaults.", path.display());
            return T::default();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        let aside = path.with_extension("json.unreadable");
        eprintln!(
            "ghost-tv: {} isn't valid ({e}); kept it as {} and started from defaults.",
            path.display(),
            aside.display()
        );
        std::fs::rename(path, aside).ok();
        T::default()
    })
}

fn write(path: PathBuf, bytes: Vec<u8>) {
    // Nor write them: a test that changes a setting must not change the person's.
    if cfg!(test) {
        return;
    }
    std::thread::spawn(move || write_now(&path, &bytes));
}

fn write_now(path: &Path, bytes: &[u8]) {
    let result = (|| {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        eprintln!("ghost-tv: couldn't save {} ({e}); the change lasts until the app closes.", path.display());
    }
}

/// Saves the settings before returning: a restarted app reads them before this one has quit.
pub fn save_before_restart(settings: &Settings) {
    if cfg!(test) || crate::app::headless() {
        return;
    }
    match serde_json::to_vec_pretty(settings) {
        Ok(bytes) => write_now(&settings_path(), &bytes),
        Err(e) => eprintln!("ghost-tv: couldn't encode {} ({e}).", settings_path().display()),
    }
}

/// The choice about direct video, which the window opens by, before the app's state is there.
pub fn load_direct_video() -> Option<bool> {
    read::<Settings>(&settings_path()).direct_video
}

/// Loads both files. Called from `init`: they're a few KB, so the first frame can show them.
pub fn load() -> (Settings, Queue) {
    (read(&settings_path()), read(&queue_path()))
}

/// The recent searches (`searches.json` in the state folder), newest first.
pub fn load_searches() -> Vec<String> {
    read(&searches_path())
}

/// What was opened recently (`recent.json` in the state folder), newest first.
pub fn load_visits() -> Vec<Visit> {
    read(&visits_path())
}

/// Coalesces saves: a change marks a file dirty, and it's written once changes stop for a moment
/// (a volume drag writes once, not per frame).
#[derive(Default)]
pub struct Store {
    settings: Option<Instant>,
    queue: Option<Instant>,
    searches: Option<Instant>,
    visits: Option<Instant>,
}

const QUIET: Duration = Duration::from_millis(400);

impl Store {
    pub fn settings_changed(&mut self) {
        self.settings = Some(Instant::now());
    }

    pub fn queue_changed(&mut self) {
        self.queue = Some(Instant::now());
    }

    pub fn searches_changed(&mut self) {
        self.searches = Some(Instant::now());
    }

    pub fn visits_changed(&mut self) {
        self.visits = Some(Instant::now());
    }

    /// Writes what has been quiet long enough; returns how long until the next write is due.
    pub fn flush(&mut self, settings: &Settings, queue: &Queue, searches: &[String], visits: &[Visit], force: bool) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        for (dirty, which) in [(&mut self.settings, 0), (&mut self.queue, 1), (&mut self.searches, 2), (&mut self.visits, 3)] {
            let Some(at) = *dirty else { continue };
            let elapsed = at.elapsed();
            if force || elapsed >= QUIET {
                *dirty = None;
                let (path, bytes) = match which {
                    0 => (settings_path(), serde_json::to_vec_pretty(settings)),
                    1 => (queue_path(), serde_json::to_vec_pretty(queue)),
                    2 => (searches_path(), serde_json::to_vec_pretty(searches)),
                    _ => (visits_path(), serde_json::to_vec_pretty(visits)),
                };
                match bytes {
                    Ok(bytes) => write(path, bytes),
                    Err(e) => eprintln!("ghost-tv: couldn't encode {} ({e}).", path.display()),
                }
            } else {
                let left = QUIET - elapsed;
                next = Some(next.map_or(left, |n| n.min(left)));
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_fill_missing_fields_with_defaults() {
        let s: Settings = serde_json::from_str(r#"{"theme":"nord","volume":40}"#).unwrap();
        assert_eq!(s.theme, "nord");
        assert_eq!(s.volume, 40.0);
        assert_eq!(s.quality, Quality::Auto);
        assert_eq!(s.appearance, Appearance::System);
        assert!(!s.error_reports, "crash reports stay off until chosen");
        assert!(!s.streamer_tools, "a fresh install is viewer-only");
        assert!(s.check_updates && !s.auto_update, "a file from before the updater: checks on, automatic updates off");
        assert!(s.auto_update_dev, "a file from before dev builds: they download by themselves");
        assert!(s.update_tools, "a file from before the tools updater: tools update");
        assert!(s.sidebar_open, "the guide starts docked");
        assert!(!s.sidebar_rail, "and expanded");
        assert!(s.accents.is_empty(), "every theme starts on its own accent");
        let picked = Settings { accents: [("rosepine".to_owned(), "purple".to_owned())].into(), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&picked).unwrap()).unwrap();
        assert_eq!(back.accents.get("rosepine").map(String::as_str), Some("purple"), "a picked accent is kept per theme");
        let closed = Settings { sidebar_open: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&closed).unwrap()).unwrap();
        assert!(!back.sidebar_open, "a hidden guide is kept between launches");
        let old: Settings = serde_json::from_str(r#"{"sidebar_open":false}"#).unwrap();
        assert!(!old.sidebar_open && !old.sidebar_rail, "a file from before the rail: hidden, expanded once shown");
        let railed = Settings { sidebar_rail: true, sidebar_open: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&railed).unwrap()).unwrap();
        assert!(back.sidebar_rail && !back.sidebar_open, "the rail is kept, hidden or not");
        assert_eq!(s.mini_fps, MiniFps::Sixty, "a file from before the setting: every frame");
        let thirty = Settings { mini_fps: MiniFps::Thirty, ..Settings::default() };
        let json = serde_json::to_string(&thirty).unwrap();
        assert!(json.contains(r#""mini_fps":"30""#), "{json}");
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap().mini_fps, MiniFps::Thirty);
    }

    #[test]
    fn direct_video_is_kept_as_on_off_or_not_chosen() {
        let old: Settings = serde_json::from_str(r#"{"theme":"nord"}"#).unwrap();
        assert_eq!(old.direct_video, None, "a file from before the setting: not chosen");
        assert!(!serde_json::to_string(&old).unwrap().contains("direct_video"), "and it stays that way when saved");
        assert_eq!(serde_json::from_str::<Settings>(r#"{"direct_video":null}"#).unwrap().direct_video, None);
        for on in [false, true] {
            let json = serde_json::to_string(&Settings { direct_video: Some(on), ..Settings::default() }).unwrap();
            assert!(json.contains(&format!(r#""direct_video":{on}"#)), "{json}");
            assert_eq!(serde_json::from_str::<Settings>(&json).unwrap().direct_video, Some(on), "chosen, whatever the default is");
        }
    }
}
