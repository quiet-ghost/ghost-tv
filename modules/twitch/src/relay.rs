//! Twitch live playback: the system `streamlink` relays the stream into a pipe, and libmpv (in this
//! process) reads the pipe's other end (`fdclose://N`). Streamlink's Twitch plugin drops the ad
//! segments Twitch stitches into the playlist and prefetches low-latency segments; handing mpv the
//! HLS URL instead would skip both. Streamlink's log on stderr says what it's doing (ad breaks,
//! qualities, waiting for the channel to go live), which the watch page shows.

use ghost_player::{Opened, Pipe, PlayError, Source};
use ghost_sys::tools::Tool;
use media_core::{Platform, Video};
use rune::Waker;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Streamlink's log lines, as `--logformat` writes them: `[module][level] message`.
const LOG_FORMAT: &str = "[{name}][{levelname}] {message}";
/// How often a stream that stops on its own is started again before the page gives up.
const RESTARTS: u32 = 3;
const RESTART_AFTER: Duration = Duration::from_secs(2);

/// The flags the owner's streamlink-twitch-gui runs Twitch with (observed from its process,
/// Streamlink 8.6.2), minus `--twitch-disable-ads`: since Streamlink 7.5.0 ads are always filtered
/// and that flag only prints a deprecation warning (it will stop being accepted).
const FLAGS: &[&str] = &[
    "--twitch-supported-codecs=h264,h265,av1",
    "--twitch-low-latency",
    // Twitch sometimes wants a client-integrity token; Streamlink computes it in a headless
    // Chromium. Without this, those channels fail to open.
    "--webbrowser",
    "true",
    "--webbrowser-headless",
    "true",
    "--hls-live-edge",
    "2",
    "--stream-segment-threads",
    "8",
    "--retry-open",
    "1",
    // An offline channel: keep asking every second until it goes live (the page says so).
    "--retry-streams",
    "1",
];

/// Streamlink: `GHOST_TV_STREAMLINK`, then the managed and shipped copies, then PATH
/// (`ghost_sys::tools`).
pub fn streamlink() -> Option<PathBuf> {
    Tool::Streamlink.find()
}

/// What to say when [`streamlink`] finds none.
pub fn missing() -> String {
    format!("Streamlink isn't installed, so Twitch streams can't play. {}", Tool::Streamlink.how_to_get())
}

/// Streamlink's arguments for `login`'s live stream. `cap` limits the height (`best` among the
/// streams at or under it); `config` is this run's private config file and `options` the run's
/// options that go on the command line instead (see [`Options`]); `browser` is the Chromium
/// Streamlink computes integrity tokens in, when one was found.
pub fn args(login: &str, cap: Option<u32>, config: &Path, options: &[String], browser: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = vec!["--config".into(), config.display().to_string()];
    args.extend(["--loglevel", "info", "--logformat", LOG_FORMAT].map(String::from));
    args.extend(FLAGS.iter().map(|f| (*f).to_owned()));
    args.extend(options.iter().cloned());
    if let Some(browser) = browser {
        args.extend(["--webbrowser-executable".to_owned(), browser.display().to_string()]);
    }
    if let Some(cap) = cap {
        // Stream weights: 720p60 is 780, 1080p is 1080; `>720p60` leaves 720p60 and under.
        args.extend(["--stream-sorting-excludes".to_owned(), format!(">{cap}p60")]);
    }
    args.extend(["--stdout".to_owned(), "--".to_owned(), format!("twitch.tv/{login}"), "best".to_owned()]);
    args
}

/// What Streamlink's log says happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The stream names it offers, best last (`160p30`, …, `1080p60`), without `audio_only`.
    Qualities(Vec<String>),
    /// The stream it opened (`1080p60`).
    Opened(String),
    /// The channel isn't live; Streamlink asks again every second.
    WaitingForLive,
    /// The stream starts with ads; Streamlink holds the output until they're over.
    Preroll,
    /// Twitch announced an ad break of this length; its segments are being dropped.
    AdBreak { seconds: u32 },
    /// Output paused while ad segments are dropped.
    Paused,
    /// Real content again after an ad break.
    Resumed,
    /// An error Streamlink reported (its own words).
    Error(String),
}

/// Reads one line of Streamlink's log. Unknown lines are `None`: the log isn't an API, and a line
/// this doesn't know only costs a notice, never playback.
pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim_end();
    // Errors before logging starts (bad arguments, no streams) come as `error: …`.
    if let Some(m) = line.strip_prefix("error: ") {
        return Some(Event::Error(m.trim().to_owned()));
    }
    let rest = line.strip_prefix('[')?;
    let (_module, rest) = rest.split_once("][")?;
    let (level, message) = rest.split_once("] ")?;
    let message = message.trim();
    if level == "error" {
        return Some(Event::Error(message.to_owned()));
    }
    if let Some(list) = message.strip_prefix("Available streams: ") {
        let names = list
            .split(',')
            .map(|n| n.trim().trim_end_matches(" (best)").trim_end_matches(" (worst)").trim().to_owned())
            .filter(|n| !n.is_empty() && n != "audio_only" && n != "best" && n != "worst")
            .collect();
        return Some(Event::Qualities(names));
    }
    if let Some(rest) = message.strip_prefix("Opening stream: ") {
        return Some(Event::Opened(rest.split(' ').next().unwrap_or(rest).to_owned()));
    }
    if let Some(rest) = message.strip_prefix("Detected advertisement break of ") {
        let seconds = rest.split(' ').next()?.parse().ok()?;
        return Some(Event::AdBreak { seconds });
    }
    match message {
        m if m.starts_with("Waiting for streams, retrying every") => Some(Event::WaitingForLive),
        m if m.starts_with("Waiting for pre-roll ads to finish") => Some(Event::Preroll),
        m if m.starts_with("Filtering out segments and pausing stream output") => Some(Event::Paused),
        m if m.starts_with("Resuming stream output") => Some(Event::Resumed),
        _ => None,
    }
}

/// The heights of Streamlink's stream names (`720p60` → 720), highest first, without repeats.
pub fn heights(names: &[String]) -> Vec<u32> {
    let mut hs: Vec<u32> = names.iter().filter_map(|n| n.split('p').next()?.parse().ok()).collect();
    hs.sort_unstable_by(|a, b| b.cmp(a));
    hs.dedup();
    hs
}

/// The config line that carries the signed-in account (`twitch-api-header=Authorization=OAuth …`).
const ACCOUNT_HEADER: &str = "twitch-api-header=";

/// Where this run's options go: Streamlink loads the `--config` file first, then the person's
/// `config.twitch`, then its command line, and for a repeated header the last one wins. So a
/// person's own `Authorization` header in `config.twitch` would replace ghost-tv's.
///
/// - Linux: everything in the private file, and Streamlink is pointed at an empty config folder
///   so no `config.twitch` loads. The header can't go on the command line: anyone can read a
///   process's arguments there (`/proc`).
/// - Windows: the account header goes on the command line, read last, so it wins, and no token
///   file is written. A standard user can't read another user's process arguments there, the
///   same people who can't read the run folder. Pointing Streamlink at another config folder
///   would mean changing `APPDATA`, which also hides a Python user install from it.
#[derive(Debug, PartialEq)]
struct Options {
    /// Lines for the private config file.
    file: Vec<String>,
    /// Arguments after the fixed flags.
    args: Vec<String>,
    /// Whether the account header is in `file`, so `config.twitch` must not load.
    isolate: bool,
}

impl Options {
    fn split(lines: &[String], windows: bool) -> Self {
        let (header, rest): (Vec<&String>, Vec<&String>) = lines.iter().partition(|l| l.starts_with(ACCOUNT_HEADER));
        if windows {
            Options { file: rest.into_iter().cloned().collect(), args: header.into_iter().map(|l| format!("--{l}")).collect(), isolate: false }
        } else {
            Options { file: lines.to_vec(), args: Vec::new(), isolate: !header.is_empty() }
        }
    }
}

/// The secret parts of the account header lines (the header's value, and the token at its end),
/// to keep out of anything shown or logged: Streamlink echoes an option it rejects.
fn secrets(lines: &[String]) -> Vec<String> {
    let mut secrets = Vec::new();
    for line in lines {
        let Some(value) = line.strip_prefix(ACCOUNT_HEADER).and_then(|h| h.split_once('=')).map(|(_, v)| v.trim()) else { continue };
        secrets.extend([value, value.rsplit(' ').next().unwrap_or(value)].into_iter().filter(|s| !s.is_empty()).map(str::to_owned));
    }
    // Longest first, so a token inside its header's value doesn't leave the rest behind.
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.dedup();
    secrets
}

fn redact(line: &str, secrets: &[String]) -> String {
    secrets.iter().fold(line.to_owned(), |line, secret| line.replace(secret.as_str(), "********"))
}

/// This run's Streamlink config: an owner-only file in `ghost_sys::dirs::run`, deleted once
/// Streamlink has read it (its first log line) or when the run ends. Passing `--config` keeps the
/// person's general Streamlink config (player options) out of this app's runs; their Twitch
/// plugin config (`config.twitch`) still loads, unless [`Options`] isolates the run.
struct RunConfig {
    path: PathBuf,
}

/// Run configs are `<prefix><pid>-<n><suffix>`, which is what the leftover sweep matches.
const CONFIG_PREFIX: &str = "ghost-tv-streamlink-";
const CONFIG_SUFFIX: &str = ".conf";

impl RunConfig {
    fn write(lines: &[String]) -> std::io::Result<Self> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        static SWEEP: std::sync::Once = std::sync::Once::new();
        let dir = ghost_sys::dirs::run();
        // On Windows the run folder is ordinary disk, so a crash's config would stay for good.
        SWEEP.call_once(|| {
            for (path, e) in ghost_sys::remove_leftovers(&dir, CONFIG_PREFIX, CONFIG_SUFFIX) {
                eprintln!("ghost-tv: couldn't delete a Streamlink config an earlier run left ({}: {e}); it may hold the Twitch session, so delete it yourself. Playback is unaffected.", path.display());
            }
        });
        let path = dir.join(format!("{CONFIG_PREFIX}{}-{}{CONFIG_SUFFIX}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut file = ghost_sys::create_private_file(&path)?;
        let config = Self { path };
        file.write_all(b"# ghost-tv: this run's options\n")?;
        for line in lines {
            file.write_all(line.as_bytes())?;
            file.write_all(b"\n")?;
        }
        Ok(config)
    }
}

/// An empty, owner-only folder for Streamlink's `XDG_CONFIG_HOME`, so it loads no plugin config.
fn empty_config_home() -> std::io::Result<PathBuf> {
    let dir = ghost_sys::dirs::run().join("ghost-tv-streamlink-home");
    match ghost_sys::create_private_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(dir),
        Err(e) => Err(e),
    }
}

impl Drop for RunConfig {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("ghost-tv: couldn't delete Streamlink's config {} ({e}); it may hold the Twitch session. The next launch tries again, or delete it yourself.", self.path.display());
        }
    }
}

/// One Streamlink run. Dropping it stops the process (SIGTERM, then SIGKILL) and reaps it on a
/// thread, so nothing is left running or as a zombie.
pub struct Relay {
    child: Option<Child>,
    events: mpsc::Receiver<Event>,
}

impl Relay {
    /// Starts Streamlink for `login` and returns the pipe end mpv reads. `config_lines` are the
    /// run's options (`twitch-api-header=…` for the signed-in account), placed by [`Options`].
    pub fn spawn(
        streamlink: &Path,
        login: &str,
        cap: Option<u32>,
        config_lines: &[String],
        waker: Waker,
    ) -> Result<(Relay, Pipe), String> {
        let options = Options::split(config_lines, cfg!(windows));
        let secrets = secrets(config_lines);
        let config = RunConfig::write(&options.file).map_err(|e| format!("Couldn't write Streamlink's options ({e})."))?;
        let browser = browser_signin::find_browser();
        let (reader, writer) = std::io::pipe().map_err(|e| format!("Couldn't open a pipe for the stream ({e})."))?;
        let mut cmd = Command::new(streamlink);
        // If ghost-tv dies without dropping the relay (a crash, SIGKILL), the kernel kills
        // Streamlink too (SIGKILL: it catches SIGTERM and has been seen hanging in its shutdown;
        // on Windows `spawn_helper`'s job does it).
        // One waiting for an offline channel never writes, so it never gets EPIPE and would
        // otherwise run forever.
        ghost_sys::end_with_parent(&mut cmd);
        // Streamlink finds plugin configs under `$XDG_CONFIG_HOME/streamlink/`, so an isolated run
        // looks in an empty folder instead (see `Options`).
        if options.isolate {
            let empty = empty_config_home().map_err(|e| format!("Couldn't prepare Streamlink's options ({e})."))?;
            cmd.env("XDG_CONFIG_HOME", empty);
        }
        cmd.args(args(login, cap, &config.path, &options.args, browser.as_deref())).stdin(Stdio::null()).stdout(writer).stderr(Stdio::piped());
        let mut child = ghost_sys::spawn_helper(&mut cmd)
            .map_err(|e| format!("Couldn't run Streamlink ({}): {e}", streamlink.display()))?;
        let stderr = child.stderr.take();
        let (tx, events) = mpsc::channel();
        std::thread::Builder::new().name("streamlink-log".into()).spawn(move || {
            let mut config = Some(config);
            let Some(stderr) = stderr else { return };
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                let line = redact(&line, &secrets);
                // Streamlink has read its config once it logs anything.
                config.take();
                if std::env::var_os("GHOST_TV_STREAMLINK_LOG").is_some() {
                    eprintln!("streamlink: {line}");
                }
                if let Some(event) = parse_line(&line)
                    && tx.send(event).is_ok()
                {
                    waker();
                }
            }
            drop(config);
            // The log closes when the process ends: wake the app to notice.
            waker();
        }).ok();
        Ok((Relay { child: Some(child), events }, reader.into()))
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Whether the process has ended (on its own: the stream ended, the pipe closed, an error).
    pub fn exited(&mut self) -> Option<bool> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => Some(status.success()),
            Ok(None) => None,
            Err(_) => Some(false),
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        // SIGTERM now, not on the thread: at quit the process ends before a new thread runs.
        // Streamlink then closes the headless browser it may have started.
        if matches!(child.try_wait(), Ok(None)) {
            // Best effort: the thread below ends it either way.
            ghost_sys::terminate(&mut child).ok();
        }
        std::thread::spawn(move || {
            if matches!(child.try_wait(), Ok(None)) {
                let deadline = Instant::now() + Duration::from_secs(3);
                while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                    // Its own thread, never the UI's.
                    #[allow(clippy::disallowed_methods)]
                    std::thread::sleep(Duration::from_millis(50));
                }
                child.kill().ok();
            }
            child.wait().ok();
        });
    }
}

/// Streamlink as the player's source: a Twitch channel's live stream, relayed into a pipe mpv reads.
/// `config` goes into the run's private config (the web session's account header, when there is one).
pub struct Streamlink<'a> {
    pub exe: &'a Path,
    pub config: &'a [String],
    pub waker: Waker,
}

impl Source for Streamlink<'_> {
    type Relay = Relay;

    fn open(&self, item: &Video, cap: Option<u32>) -> Result<Opened<Relay>, PlayError> {
        let Platform::TwitchLive { login } = &item.platform else {
            return Err(PlayError::Failed("Streamlink plays Twitch streams; this isn't one.".into()));
        };
        let (relay, pipe) = Relay::spawn(self.exe, login, cap, self.config, self.waker.clone()).map_err(PlayError::Failed)?;
        Ok(Opened::Pipe(pipe, relay))
    }
}

/// Where a Twitch live stream's start stands, for the watch page.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Streamlink is finding the stream.
    Starting,
    WaitingForLive,
    Preroll,
    Playing,
    /// Ad segments are being dropped; `seconds` is Twitch's announced length, when it said.
    AdBreak { seconds: Option<u32>, since: Instant },
    /// Waiting to start Streamlink again after it stopped.
    Restarting,
    Ended,
    Failed(String),
}

/// The watched Twitch stream: its Streamlink run and what the log has said.
pub struct Live {
    pub login: String,
    pub cap: Option<u32>,
    pub relay: Option<Relay>,
    pub phase: Phase,
    /// Stream names Streamlink offers (for the quality menu).
    pub qualities: Vec<String>,
    pub opened: Option<String>,
    restarts: u32,
    /// When to start (again); `None` while a run is going or the page is done.
    start_at: Option<Instant>,
    last_error: Option<String>,
    /// Content has played in this run (so an exit is a stop, not a failure to open).
    played: bool,
}

/// What [`Live::advance`] wants done.
pub enum Step {
    Nothing,
    /// Start Streamlink now and give mpv the pipe.
    Start,
    /// Something the page shows changed.
    Changed,
}

impl Live {
    pub fn new(login: String, cap: Option<u32>) -> Self {
        Self {
            login,
            cap,
            relay: None,
            phase: Phase::Starting,
            qualities: Vec::new(),
            opened: None,
            restarts: 0,
            start_at: Some(Instant::now()),
            last_error: None,
            played: false,
        }
    }

    /// A run started: Streamlink is going and mpv reads its pipe.
    pub fn started(&mut self, relay: Relay) {
        self.relay = Some(relay);
        self.start_at = None;
        self.played = false;
        if self.phase != Phase::Restarting {
            self.phase = Phase::Starting;
        }
    }

    /// Starting failed before Streamlink ran.
    pub fn fail(&mut self, message: String) {
        self.relay = None;
        self.start_at = None;
        self.phase = Phase::Failed(message);
    }

    /// Another quality: stop this run and start again at once.
    pub fn restart_at(&mut self, cap: Option<u32>) {
        self.cap = cap;
        self.relay = None;
        self.restarts = 0;
        self.phase = Phase::Starting;
        self.start_at = Some(Instant::now());
    }

    /// Applies Streamlink's log and exit. `mpv_playing`: mpv is showing frames.
    pub fn advance(&mut self, mpv_playing: bool) -> Step {
        let mut changed = false;
        let events = self.relay.as_ref().map(Relay::events).unwrap_or_default();
        for event in events {
            changed |= self.apply(event);
        }
        if mpv_playing && matches!(self.phase, Phase::Starting | Phase::Restarting | Phase::Preroll) {
            self.phase = Phase::Playing;
            self.played = true;
            changed = true;
        }
        if let Some(ok) = self.relay.as_mut().and_then(Relay::exited) {
            // Lines still in the pipe say why.
            let events = self.relay.as_ref().map(Relay::events).unwrap_or_default();
            for event in events {
                self.apply(event);
            }
            self.relay = None;
            changed = true;
            if !self.played && !matches!(self.phase, Phase::Playing | Phase::AdBreak { .. }) {
                self.phase = Phase::Failed(self.last_error.take().unwrap_or_else(|| {
                    format!("Streamlink stopped before {} played. Try again in a moment.", self.login)
                }));
            } else if ok {
                self.phase = Phase::Ended;
            } else if self.restarts < RESTARTS {
                self.restarts += 1;
                self.phase = Phase::Restarting;
                self.start_at = Some(Instant::now() + RESTART_AFTER);
            } else {
                self.phase = Phase::Failed(
                    self.last_error.take().unwrap_or_else(|| "The stream kept stopping. Try again later.".to_owned()),
                );
            }
        }
        match self.start_at {
            Some(at) if Instant::now() >= at && self.relay.is_none() => Step::Start,
            _ if changed => Step::Changed,
            _ => Step::Nothing,
        }
    }

    /// When the page next needs a look without an event (an ad countdown, a restart).
    pub fn wake_in(&self) -> Option<Duration> {
        match (&self.phase, self.start_at) {
            (_, Some(at)) => Some(at.saturating_duration_since(Instant::now())),
            (Phase::AdBreak { .. }, _) => Some(Duration::from_secs(1)),
            _ => None,
        }
    }

    fn apply(&mut self, event: Event) -> bool {
        match event {
            Event::Qualities(names) => {
                self.qualities = names;
                false
            }
            Event::Opened(name) => {
                self.opened = Some(name);
                true
            }
            Event::WaitingForLive => {
                self.phase = Phase::WaitingForLive;
                true
            }
            Event::Preroll => {
                self.phase = Phase::Preroll;
                true
            }
            Event::AdBreak { seconds } => {
                self.phase = Phase::AdBreak { seconds: Some(seconds), since: Instant::now() };
                true
            }
            Event::Paused => {
                if !matches!(self.phase, Phase::AdBreak { .. } | Phase::Preroll) {
                    self.phase = if self.played { Phase::AdBreak { seconds: None, since: Instant::now() } } else { Phase::Preroll };
                }
                true
            }
            Event::Resumed => {
                self.phase = Phase::Playing;
                self.played = true;
                true
            }
            Event::Error(message) => {
                self.last_error = Some(message);
                false
            }
        }
    }

    /// The line over the player, if the phase has one.
    pub fn notice(&self) -> Option<String> {
        match &self.phase {
            Phase::Starting | Phase::Playing => None,
            Phase::WaitingForLive => Some(format!("{} isn't live right now. Waiting for the stream to start…", self.login)),
            Phase::Preroll => Some("Skipping the ads at the start of the stream. It plays once they're over…".to_owned()),
            Phase::AdBreak { seconds: Some(n), since } => {
                let left = u64::from(*n).saturating_sub(since.elapsed().as_secs());
                Some(if left > 0 { format!("Ad break · about {left} s. The ads are skipped; the stream resumes on its own.") } else {
                    "Ad break. The ads are skipped; the stream resumes on its own.".to_owned()
                })
            }
            Phase::AdBreak { seconds: None, .. } => Some("Ad break. The ads are skipped; the stream resumes on its own.".to_owned()),
            Phase::Restarting => Some("The stream stopped. Reconnecting…".to_owned()),
            Phase::Ended => Some(format!("{}'s stream has ended.", self.login)),
            Phase::Failed(m) => Some(format!("This stream can't play: {m}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_are_the_owners_flags_with_a_private_config_and_a_height_cap() {
        let a = args("xqc", Some(720), Path::new("/run/user/1000/x.conf"), &[], Some(Path::new("/usr/bin/chromium")));
        let joined = a.join(" ");
        assert!(joined.starts_with("--config /run/user/1000/x.conf --loglevel info --logformat "));
        for flag in [
            "--twitch-supported-codecs=h264,h265,av1 --twitch-low-latency --webbrowser true --webbrowser-headless true",
            "--hls-live-edge 2 --stream-segment-threads 8 --retry-open 1 --retry-streams 1",
            "--webbrowser-executable /usr/bin/chromium",
            "--stream-sorting-excludes >720p60",
        ] {
            assert!(joined.contains(flag), "{flag} in {joined}");
        }
        assert!(joined.ends_with("--stdout -- twitch.tv/xqc best"));
        assert!(!joined.contains("disable-ads"), "deprecated: always on since Streamlink 7.5");
        let uncapped = args("xqc", None, Path::new("c"), &[], None).join(" ");
        assert!(!uncapped.contains("sorting-excludes") && !uncapped.contains("webbrowser-executable"));
    }

    const HEADER: &str = "twitch-api-header=Authorization=OAuth abcdef123456";

    #[test]
    fn linux_keeps_the_account_header_in_the_file_and_skips_the_persons_plugin_config() {
        let lines = [HEADER.to_owned()];
        assert_eq!(Options::split(&lines, false), Options { file: lines.to_vec(), args: vec![], isolate: true });
        assert_eq!(Options::split(&[], false), Options { file: vec![], args: vec![], isolate: false }, "signed out: the person's own config.twitch applies");
    }

    #[test]
    fn windows_passes_the_account_header_as_an_argument_and_writes_no_token() {
        let lines = [HEADER.to_owned(), "twitch-low-latency".to_owned()];
        let options = Options::split(&lines, true);
        assert_eq!(options, Options { file: vec!["twitch-low-latency".into()], args: vec![format!("--{HEADER}")], isolate: false });
        let a = args("xqc", None, Path::new("c"), &options.args, None);
        let at = a.iter().position(|x| *x == format!("--{HEADER}")).expect("the header is an argument");
        assert!(at < a.iter().position(|x| x == "--").expect("the URL follows --"), "an option, before the URL: {a:?}");
    }

    #[test]
    fn this_platform_places_the_header_as_documented() {
        let options = Options::split(&[HEADER.to_owned()], cfg!(windows));
        assert_eq!(options.args.is_empty(), cfg!(unix));
        assert_eq!(options.file.iter().any(|l| l.contains("OAuth")), cfg!(unix));
    }

    #[test]
    fn the_token_never_reaches_the_log() {
        let secrets = secrets(&[HEADER.to_owned(), "twitch-low-latency".to_owned()]);
        let echoed = "error: argument --twitch-api-header: invalid keyvalue value: 'Authorization=OAuth abcdef123456'";
        let shown = redact(echoed, &secrets);
        assert!(!shown.contains("abcdef123456"), "{shown}");
        assert_eq!(redact("token abcdef123456 alone", &secrets), "token ******** alone");
        assert_eq!(redact("[cli][info] Opening stream: 1080p60 (hls)", &secrets), "[cli][info] Opening stream: 1080p60 (hls)");
        assert!(super::secrets(&[]).is_empty());
    }

    #[test]
    fn log_lines_become_events() {
        let cases = [
            ("[cli][info] Available streams: audio_only, 160p30 (worst), 360p30, 480p30, 720p60, 1080p60 (best)",
             Some(Event::Qualities(vec!["160p30".into(), "360p30".into(), "480p30".into(), "720p60".into(), "1080p60".into()]))),
            ("[cli][info] Opening stream: 1080p60 (hls)", Some(Event::Opened("1080p60".into()))),
            ("[plugins.twitch][info] Detected advertisement break of 30 seconds", Some(Event::AdBreak { seconds: 30 })),
            ("[plugins.twitch][info] Detected advertisement break of 1 second", Some(Event::AdBreak { seconds: 1 })),
            ("[stream.hls][info] Filtering out segments and pausing stream output", Some(Event::Paused)),
            ("[stream.hls][info] Resuming stream output", Some(Event::Resumed)),
            ("[plugins.twitch][info] Waiting for pre-roll ads to finish, be patient", Some(Event::Preroll)),
            ("[cli][info] Waiting for streams, retrying every 1.0 second(s)", Some(Event::WaitingForLive)),
            ("[cli][error] Could not open stream: boom", Some(Event::Error("Could not open stream: boom".into()))),
            ("error: No playable streams found on this URL: twitch.tv/x", Some(Event::Error("No playable streams found on this URL: twitch.tv/x".into()))),
            ("[plugins.twitch][info] Will skip ad segments", None),
            ("[streamlinkdeprecation][warning] whatever", None),
            ("garbage", None),
        ];
        for (line, want) in cases {
            assert_eq!(parse_line(line), want, "{line}");
        }
    }

    #[test]
    fn stream_names_give_heights_for_the_quality_menu() {
        let names: Vec<String> = ["160p30", "360p30", "720p60", "720p30", "1080p60"].map(String::from).into();
        assert_eq!(heights(&names), [1080, 720, 360, 160]);
    }

    #[test]
    fn ad_breaks_preroll_and_offline_show_notices_and_resume_clears_them() {
        let mut live = Live::new("xqc".into(), None);
        assert!(live.notice().is_none());
        live.apply(Event::WaitingForLive);
        assert!(live.notice().unwrap().contains("isn't live"));
        live.apply(Event::Preroll);
        assert!(live.notice().unwrap().contains("ads at the start"));
        live.apply(Event::Paused);
        assert_eq!(live.phase, Phase::Preroll, "a pause during the pre-roll is the pre-roll");
        live.apply(Event::Resumed);
        assert_eq!(live.phase, Phase::Playing);
        live.apply(Event::AdBreak { seconds: 90 });
        assert!(live.notice().unwrap().starts_with("Ad break · about 9"), "{:?}", live.notice());
        live.apply(Event::Resumed);
        assert!(live.notice().is_none());
        live.apply(Event::Paused);
        assert!(matches!(live.phase, Phase::AdBreak { seconds: None, .. }), "a pause after content is an ad break");
    }

    #[test]
    fn a_new_page_starts_at_once_and_a_quality_change_starts_over() {
        let mut live = Live::new("xqc".into(), None);
        assert!(matches!(live.advance(false), Step::Start));
        live.fail("no".into());
        assert!(matches!(live.advance(false), Step::Nothing));
        live.restart_at(Some(480));
        assert_eq!((live.cap, &live.phase), (Some(480), &Phase::Starting));
        assert!(matches!(live.advance(false), Step::Start));
    }
}
