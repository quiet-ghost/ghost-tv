//! The engine: libmpv drawing into the watch page (`mpv-surface`), started off the UI thread at
//! launch so the first click plays at once. If the embedded renderer can't start (no EGL/GL),
//! videos open in mpv's own window instead. Either way mpv gets what a [`crate::Source`] opened: a
//! resolved [`Stream`] or a relayed pipe; mpv's own yt-dlp hook is off.

use crate::Stream;
use mpv_surface::{Options, Player};
use rune::{NativeSurface, Waker};
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::mpsc;

/// What to play once the player has started.
enum Queued {
    Stream(Stream, Option<f64>),
    /// A live stream relayed into a pipe (Twitch through Streamlink).
    Pipe(OwnedFd),
}

/// Per-file options for a relayed live stream: keep what's been received (the demuxer's back
/// buffer) so pausing and ←/j seek within it, as streamlink-twitch-gui's mpv does
/// (`--force-seekable=yes --hr-seek=yes`).
const PIPE_OPTIONS: &str = "cache=yes,force-seekable=yes,hr-seek=yes,hr-seek-framedrop=yes";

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
    volume: f64,
    muted: bool,
}

fn options() -> Options {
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

impl Playback {
    pub fn start(waker: Waker, volume: f64, muted: bool) -> Self {
        let surface = NativeSurface::new();
        surface.set_waker(waker.clone());
        let options = options();
        let (tx, rx) = mpsc::channel();
        let (thread_surface, thread_options) = (surface.clone(), options.clone());
        std::thread::spawn(move || {
            let player = Player::new(thread_surface, &thread_options, waker.clone());
            tx.send(player).ok();
            waker();
        });
        Self { surface, engine: Engine::Starting { rx, queued: None }, options, volume, muted }
    }

    /// Moves a finished start into place. True when that changed what's shown.
    pub fn poll(&mut self) -> bool {
        let Engine::Starting { rx, queued } = &mut self.engine else { return false };
        let Ok(result) = rx.try_recv() else { return false };
        let queued = queued.take();
        self.engine = match result {
            Ok(player) => Engine::Embedded(player),
            Err(reason) => {
                eprintln!("ghost-tv: embedded playback is unavailable ({reason}); videos open in mpv's window.");
                Engine::External { reason }
            }
        };
        self.set_volume(self.volume, self.muted);
        match queued {
            Some(Queued::Stream(stream, start)) => self.play(&stream, start),
            Some(Queued::Pipe(fd)) => self.play_pipe(fd),
            None => {}
        }
        true
    }

    /// Plays a live stream from the read end of a pipe (a relay's, as Twitch's Streamlink). The player owns the
    /// descriptor from here and closes it when the file ends or another one loads.
    pub fn play_pipe(&mut self, fd: OwnedFd) {
        match &mut self.engine {
            Engine::Starting { queued, .. } => *queued = Some(Queued::Pipe(fd)),
            Engine::Embedded(player) => {
                player.set_property("demuxer-lavf-o", "").ok();
                player.command(&["change-list", "http-header-fields", "clr", ""]).ok();
                player.set_property("pause", "no").ok();
                // `fdclose://`: mpv closes it when done (in-process, the fd is ours to hand over).
                // It stays owned here until mpv accepts it, so a refused command closes it on drop.
                match player.command(&["loadfile", &format!("fdclose://{}", fd.as_raw_fd()), "replace", "-1", PIPE_OPTIONS]) {
                    Ok(()) => {
                        let _mpv_closes_it = fd.into_raw_fd();
                    }
                    Err(e) => eprintln!("ghost-tv: {e}"),
                }
            }
            Engine::External { .. } => self.open_external_pipe(fd),
        }
    }

    /// mpv's own window reading the stream on its stdin.
    fn open_external_pipe(&self, fd: OwnedFd) {
        let mut cmd = Command::new("mpv");
        for (k, v) in &self.options.options {
            cmd.arg(format!("--{k}={v}"));
        }
        for option in PIPE_OPTIONS.split(',') {
            cmd.arg(format!("--{option}"));
        }
        cmd.arg(format!("--volume={:.0}", self.volume)).arg(format!("--mute={}", if self.muted { "yes" } else { "no" }));
        let spawned = cmd.arg("--force-window=immediate").arg("--").arg("-").stdin(fd).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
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
