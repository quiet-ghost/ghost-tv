//! The engine: libmpv drawing into the watch page (`mpv-surface`), started off the UI thread at
//! launch so the first click plays at once. If the embedded renderer can't start (no EGL/GL),
//! videos open in mpv's own window instead. Either way mpv gets what a [`crate::Source`] opened: a
//! resolved [`Stream`] or a relayed pipe; mpv's own yt-dlp hook is off.

use crate::{Pipe, Stream};
use mpv_surface::{Native, Options, Player};
use rune::{NativeSurface, Waker};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};

/// What to play once the player has started.
enum Queued {
    Stream(Stream, Option<f64>),
    /// A live stream relayed into a pipe (Twitch through Streamlink).
    Pipe(Pipe),
}

/// Per-file options for a relayed live stream: keep what's been received (the demuxer's back
/// buffer) so pausing and ←/j seek within it, as streamlink-twitch-gui's mpv does
/// (`--force-seekable=yes --hr-seek=yes`).
const PIPE_OPTIONS: &str = "cache=yes,force-seekable=yes,hr-seek=yes,hr-seek-framedrop=yes";

/// How mpv fetches a stream's URLs, as (property, value): in ranges of the stream's
/// `request_size` through FFmpeg's http (the bundled libmpv) or mpv's libcurl backend (a system
/// libmpv built with it), or open-ended for `None` and anything else. Both are set on every load,
/// since they outlast it.
fn fetch_options(stream: Option<&Stream>) -> [(&'static str, String); 2] {
    let size = stream.and_then(|s| s.request_size);
    [("stream-lavf-o", stream.map_or_else(String::new, Stream::lavf_options)), ("curl-max-request-size", size.unwrap_or(0).to_string())]
}

fn set_fetch_options(player: &Player, stream: Option<&Stream>) {
    for (name, value) in fetch_options(stream) {
        // A libmpv without libcurl has no `curl-*` options; FFmpeg's http then does the fetching.
        if let Err(e) = player.set_property(name, &value)
            && name == "stream-lavf-o"
        {
            eprintln!("ghost-tv: {e}");
        }
    }
}

/// True for an FFmpeg release older than 8.1, whose http has no `request_size` (it ignores the
/// option). Development builds' versions (`N-…`, `git-…`) count as new enough.
fn lacks_request_size(ffmpeg_version: &str) -> bool {
    let mut parts = ffmpeg_version.trim_start_matches('n').split(['.', '-']).map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) < (8, 1),
        (Some(Ok(major)), _) => major < 8,
        _ => false,
    }
}

/// The version of `mpv --version`'s first line (`mpv v0.42.0 …`, `mpv 0.38.0-…`) as
/// (major, minor); `None` when it can't be read.
fn parse_mpv_version(output: &str) -> Option<(u32, u32)> {
    let word = output.lines().next()?.split_whitespace().nth(1)?;
    let mut parts = word.trim_start_matches('v').split('.');
    let number = |s: &str| s.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok();
    Some((number(parts.next()?)?, number(parts.next()?)?))
}

/// Whether the `mpv` on PATH has `--curl-max-request-size` (0.42+). Asked once; an mpv that
/// doesn't know an option refuses to start, so anything unreadable counts as no.
fn external_mpv_has_curl_options() -> bool {
    static ANSWER: OnceLock<bool> = OnceLock::new();
    *ANSWER.get_or_init(|| {
        let output = Command::new("mpv").arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output();
        output.ok().and_then(|o| parse_mpv_version(&String::from_utf8_lossy(&o.stdout))).is_some_and(|v| v >= (0, 42))
    })
}

enum Engine {
    Starting { rx: mpsc::Receiver<Result<Player, String>>, queued: Option<Queued> },
    Embedded(Player),
    /// The embedded renderer failed; videos open in mpv's own window.
    External { reason: String },
}

pub struct Playback {
    pub surface: NativeSurface,
    engine: Engine,
    options: Options,
    native: Option<Native>,
    shader_cache: Option<PathBuf>,
    volume: f64,
    muted: bool,
    size: [u32; 2],
}

/// The mpv options ghost-tv plays with, after mpv-surface's defaults. Public so the packaged
/// builds' checks start the player exactly as the app does (`examples/headless_player.rs`).
pub fn mpv_options() -> Options {
    let mut options = vec![
        ("ytdl".to_owned(), "no".to_owned()),
        ("demuxer-max-bytes".to_owned(), "96MiB".to_owned()),
        ("demuxer-max-back-bytes".to_owned(), "32MiB".to_owned()),
    ];
    // Debugging aid: `GHOST_TV_MPV_LOG=all=info` prints mpv's log on stderr.
    if let Ok(levels) = std::env::var("GHOST_TV_MPV_LOG") {
        options.push(("terminal".to_owned(), "yes".to_owned()));
        options.push(("msg-level".to_owned(), levels));
    }
    Options { options }
}

/// The mpv option that keeps compiled shaders in `dir`, once the folder is there. With `config=no` mpv has no
/// folder of its own, so its Direct3D renderer would compile them again at every start.
fn shader_cache_option(dir: &Path) -> Option<(&'static str, String)> {
    // mpv makes only the last folder of a path with backslashes.
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("ghost-tv: couldn't make {} for the video renderer's shaders ({e}); playback works, starting it takes longer.", dir.display());
        return None;
    }
    Some(("gpu-shader-cache-dir", dir.to_str()?.to_owned()))
}

impl Playback {
    /// `native`: the window's video surface to present on; one that's turned off waits for
    /// [`Playback::turn_native`]. `shader_cache`: a folder for native's compiled shaders, where compiling them
    /// is slow.
    pub fn start(waker: Waker, volume: f64, muted: bool, native: Option<Native>, shader_cache: Option<PathBuf>) -> Self {
        let surface = NativeSurface::new();
        surface.set_waker(waker.clone());
        let options = mpv_options();
        let (tx, rx) = mpsc::channel();
        let (thread_surface, mut thread_options, thread_native) = (surface.clone(), options.clone(), native.clone());
        let cache = shader_cache.clone().filter(|_| native.as_ref().is_some_and(Native::is_on));
        std::thread::spawn(move || {
            if let Some((name, value)) = cache.and_then(|dir| shader_cache_option(&dir)) {
                thread_options.options.push((name.to_owned(), value));
            }
            let player = Player::with_native(thread_surface, &thread_options, waker.clone(), thread_native);
            tx.send(player).ok();
            waker();
        });
        Self { surface, engine: Engine::Starting { rx, queued: None }, options, native, shader_cache, volume, muted, size: [0, 0] }
    }

    /// Turns native video on or off at once, without restarting what plays. False when there's nothing to turn: the
    /// player is still starting or didn't start, or it was given no native.
    pub fn turn_native(&self, on: bool) -> bool {
        let (Engine::Embedded(player), Some(_)) = (&self.engine, &self.native) else { return false };
        // Read when the renderer starts, so it goes first.
        if on
            && let Some((name, value)) = self.shader_cache.as_deref().and_then(shader_cache_option)
            && let Err(e) = player.set_property(name, &value)
        {
            eprintln!("ghost-tv: {e}");
        }
        player.turn_native(on);
        true
    }

    /// Moves a finished start into place. True when that changed what's shown.
    pub fn poll(&mut self) -> bool {
        let Engine::Starting { rx, queued } = &mut self.engine else { return false };
        let Ok(result) = rx.try_recv() else { return false };
        let queued = queued.take();
        self.engine = match result {
            Ok(player) => {
                let curl = player.property("curl-enabled").as_deref() == Some("yes");
                if let Some(version) = player.property("ffmpeg-version").filter(|v| !curl && lacks_request_size(v)) {
                    eprintln!("ghost-tv: FFmpeg {version} fetches each video in one request (ranges need 8.1); YouTube videos may pause to buffer.");
                }
                Engine::Embedded(player)
            }
            Err(reason) => {
                eprintln!("ghost-tv: embedded playback is unavailable ({reason}); videos open in mpv's window.");
                Engine::External { reason }
            }
        };
        self.set_volume(self.volume, self.muted);
        // Layout may not change again to ask for it.
        self.set_size(self.size);
        match queued {
            Some(Queued::Stream(stream, start)) => self.play(&stream, start),
            Some(Queued::Pipe(pipe)) => self.play_pipe(pipe),
            None => {}
        }
        true
    }

    /// Plays a live stream from the read end of a pipe (a relay's, as Twitch's Streamlink). The player owns the
    /// pipe from here and closes it when the file ends or another one loads.
    pub fn play_pipe(&mut self, pipe: Pipe) {
        match &mut self.engine {
            Engine::Starting { queued, .. } => *queued = Some(Queued::Pipe(pipe)),
            Engine::Embedded(player) => {
                player.set_property("demuxer-lavf-o", "").ok();
                set_fetch_options(player, None);
                player.command(&["change-list", "http-header-fields", "clr", ""]).ok();
                player.set_property("pause", "no").ok();
                if let Err(e) = player.load_pipe(pipe, PIPE_OPTIONS) {
                    eprintln!("ghost-tv: {e}");
                }
            }
            Engine::External { .. } => self.open_external_pipe(pipe),
        }
    }

    /// mpv's own window reading the stream on its stdin.
    fn open_external_pipe(&self, pipe: Pipe) {
        let mut cmd = Command::new("mpv");
        for (k, v) in &self.options.options {
            cmd.arg(format!("--{k}={v}"));
        }
        for option in PIPE_OPTIONS.split(',') {
            cmd.arg(format!("--{option}"));
        }
        cmd.arg(format!("--volume={:.0}", self.volume)).arg(format!("--mute={}", if self.muted { "yes" } else { "no" }));
        let spawned = cmd.arg("--force-window=immediate").arg("--").arg("-").stdin(pipe).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Err(e) = spawned {
            eprintln!("ghost-tv: couldn't open mpv ({e}). Install mpv to play streams.");
        }
    }

    /// Plays resolved streams, from `start` seconds when given. Call once `Stream::ready_at` has
    /// passed.
    pub fn play(&mut self, stream: &Stream, start: Option<f64>) {
        self.play_live_from(stream, start, None);
    }

    /// `play`, starting a live stream `live_index` segments before its edge (FFmpeg's HLS
    /// `live_start_index`; `None` is its default, three back).
    pub fn play_live_from(&mut self, stream: &Stream, start: Option<f64>, live_index: Option<i64>) {
        if let Engine::Embedded(player) = &self.engine {
            let opt = live_index.map_or(String::new(), |i| format!("live_start_index={i}"));
            player.set_property("demuxer-lavf-o", &opt).ok();
            set_fetch_options(player, Some(stream));
        }
        match &mut self.engine {
            Engine::Starting { queued, .. } => *queued = Some(Queued::Stream(stream.clone(), start)),
            Engine::Embedded(player) => {
                player.command(&["change-list", "http-header-fields", "clr", ""]).ok();
                for header in &stream.headers {
                    player.command(&["change-list", "http-header-fields", "append", header]).ok();
                }
                if let Some(ua) = &stream.user_agent {
                    player.set_property("user-agent", ua).ok();
                }
                player.set_property("pause", "no").ok();
                let url = stream.mpv_url();
                let loaded = match start {
                    // `loadfile <url> <flags> <index> <options>` (mpv 0.38+): -1 is no index.
                    Some(t) if t > 0.0 => player.command(&["loadfile", &url, "replace", "-1", &format!("start={t:.2}")]),
                    _ => player.load(&url),
                };
                if let Err(e) = loaded {
                    eprintln!("ghost-tv: {e}");
                }
            }
            Engine::External { .. } => self.open_external(stream, start),
        }
    }

    /// Volume 0–100 and mute, for this and later videos.
    pub fn set_volume(&mut self, volume: f64, muted: bool) {
        self.volume = volume.clamp(0.0, 100.0);
        self.muted = muted;
        if let Engine::Embedded(player) = &self.engine {
            player.set_property("volume", &format!("{:.0}", self.volume)).ok();
            player.set_property("mute", if muted { "yes" } else { "no" }).ok();
        }
    }

    /// The size in device pixels to render at, for this player or the one still starting.
    pub fn set_size(&mut self, size: [u32; 2]) {
        self.size = size;
        if let Engine::Embedded(player) = &self.engine {
            player.set_size(size);
        }
    }

    pub fn stop(&mut self) {
        match &mut self.engine {
            Engine::Starting { queued, .. } => *queued = None,
            Engine::Embedded(player) => {
                player.command(&["stop"]).ok();
                self.surface.clear();
            }
            Engine::External { .. } => {}
        }
    }

    pub fn player(&self) -> Option<&Player> {
        match &self.engine {
            Engine::Embedded(p) => Some(p),
            _ => None,
        }
    }

    pub fn external_reason(&self) -> Option<&str> {
        match &self.engine {
            Engine::External { reason } => Some(reason),
            _ => None,
        }
    }

    fn open_external(&self, stream: &Stream, start: Option<f64>) {
        let mut cmd = Command::new("mpv");
        for (k, v) in &self.options.options {
            cmd.arg(format!("--{k}={v}"));
        }
        cmd.arg(format!("--volume={:.0}", self.volume)).arg(format!("--mute={}", if self.muted { "yes" } else { "no" }));
        if let Some(t) = start {
            cmd.arg(format!("--start={t:.2}"));
        }
        for header in &stream.headers {
            cmd.arg(format!("--http-header-fields-append={header}"));
        }
        if let Some(size) = stream.request_size {
            cmd.arg(format!("--stream-lavf-o={}", stream.lavf_options()));
            if external_mpv_has_curl_options() {
                cmd.arg(format!("--curl-max-request-size={size}"));
            }
        }
        if let Some(ua) = &stream.user_agent {
            cmd.arg(format!("--user-agent={ua}"));
        }
        let spawned = cmd
            .arg("--force-window=immediate")
            .arg("--")
            .arg(stream.mpv_url())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Err(e) = spawned {
            eprintln!("ghost-tv: couldn't open mpv ({e}). Install mpv to play videos.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpv_surface::{MPV_ERROR_OPTION_NOT_FOUND, SCRIPT_ONLY, skipped_without_lua};

    fn stream(request_size: Option<u64>) -> Stream {
        Stream { video: "https://v".into(), audio: Some("https://a".into()), user_agent: None, headers: vec![], available_at: None, height: 1080, request_size }
    }

    #[test]
    fn fetch_options_ask_for_ranges_and_clear_them_for_everything_else() {
        assert_eq!(fetch_options(Some(&stream(Some(10 << 20)))), [("stream-lavf-o", "request_size=10485760".into()), ("curl-max-request-size", "10485760".into())]);
        let open_ended = [("stream-lavf-o", String::new()), ("curl-max-request-size", "0".into())];
        assert_eq!(fetch_options(Some(&stream(None))), open_ended, "HLS and live streams");
        assert_eq!(fetch_options(None), open_ended, "a relay's pipe");
    }

    #[test]
    fn ffmpeg_releases_before_8_1_lack_request_size() {
        for old in ["n8.0", "8.0.1", "7.1.2", "n6.1-3", "4.4"] {
            assert!(lacks_request_size(old), "{old}");
        }
        for new in ["n8.1", "8.1.1", "9.0.3", "n9.1", "10", "N-121234-gabcdef", "git-2026-11-01", ""] {
            assert!(!lacks_request_size(new), "{new}");
        }
    }

    #[test]
    fn mpv_versions_are_read_from_the_first_line_of_mpv_version() {
        assert_eq!(parse_mpv_version("mpv v0.42.0 Copyright © 2000-2026 mpv/MPlayer/mplayer2 projects\n built on …"), Some((0, 42)));
        assert_eq!(parse_mpv_version("mpv 0.38.0-dirty Copyright"), Some((0, 38)));
        assert_eq!(parse_mpv_version("mpv v0.40.0-512-gabcdef0 Copyright"), Some((0, 40)));
        assert_eq!(parse_mpv_version("mpv 0.43-dev"), Some((0, 43)));
        for unreadable in ["", "mpv", "mpv git-2026-11-01", "mpv vX.Y", "bash: mpv: command not found"] {
            assert_eq!(parse_mpv_version(unreadable), None, "{unreadable}");
        }
        assert!(parse_mpv_version("mpv v0.42.0").is_some_and(|v| v >= (0, 42)));
        assert!(!parse_mpv_version("mpv v0.41.0").is_some_and(|v| v >= (0, 42)));
    }

    /// The bundled libmpv has no Lua: an option that exists only with a script backend (ytdl,
    /// ytdl-format, osc, ...) that the app sets must be one the player may skip there, so adding
    /// one fails here rather than only in the packaged builds' checks.
    #[test]
    fn script_only_options_are_only_turned_off() {
        let options = super::mpv_options().options;
        for (k, v) in options.iter().filter(|(k, _)| SCRIPT_ONLY.contains(&k.as_str())) {
            assert!(skipped_without_lua(k, v, MPV_ERROR_OPTION_NOT_FOUND), "{k}={v} would stop the player on a libmpv without Lua");
        }
        assert!(options.iter().any(|(k, v)| k == "ytdl" && v == "no"), "ghost-tv resolves streams itself");
    }
}
