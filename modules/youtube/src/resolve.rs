//! Stream resolution: yt-dlp turns a video id into media URLs. The app does this itself rather
//! than through mpv's yt-dlp hook:
//!
//! - Speed. yt-dlp takes 1.5–3 s (process start, page fetch, JavaScript challenge). Resting the
//!   pointer on a card starts that work in the background, so a click can play at once.
//! - Quality. One run lists every format; picking per quality is then instant, so switching
//!   quality while watching needs no new run.
//! - YouTube's `available_at`. Some clients' URLs are only accepted a few seconds after they're
//!   issued (earlier requests get 403). mpv's hook doesn't wait for it; the app does.

use crate::Reports;
use crate::js_runtime::JsRuntime;
use ghost_player::{Dvr, Opened, PlayError, Source, Stream};
use ghost_sys::tools::Tool;
use media_core::Video;
use rune::Waker;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Signed media URLs last hours; re-resolve well before.
const FRESH_FOR: Duration = Duration::from_secs(20 * 60);
/// Resolutions kept; hovering many cards shouldn't grow this without bound.
const KEEP: usize = 64;
/// Background lookups (hovers, the queue) start at least this far apart, so skimming a grid
/// doesn't fire a burst of requests YouTube reads as a bot.
const BACKGROUND_GAP: Duration = Duration::from_secs(3);
/// After YouTube's bot check, background lookups stop for this long; clicks still resolve.
const BOT_COOLDOWN: Duration = Duration::from_secs(10 * 60);
/// Shown when YouTube's bot check stops a video and the account can't be used for it.
const BOT_CHECK: &str = "YouTube wants to confirm this isn't a bot, which usually happens for a while after many \
requests from one network. Try again later, or sign in and turn on \u{201c}Use my account if YouTube asks\u{201d} in \
Settings (Ctrl+K).";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    /// Progressive or adaptive HTTPS (VODs).
    Https,
    /// HLS (live streams, and some VOD formats).
    Hls,
}

#[derive(Clone, Debug)]
struct Format {
    url: String,
    protocol: Protocol,
    height: u32,
    fps: u32,
    vcodec: Option<String>,
    acodec: Option<String>,
    bitrate: f64,
    hdr: bool,
    language_preference: i64,
    available_at: Option<f64>,
    user_agent: Option<String>,
    headers: Vec<String>,
    /// yt-dlp's `downloader_options.http_chunk_size`: YouTube serves an HTTPS format at full speed
    /// only in ranges up to this size.
    chunk_size: Option<u64>,
}

/// Chunk sizes taken from yt-dlp (it gives 10 MiB): smaller would be a request every few frames,
/// larger is close to one request for the whole file.
const CHUNK_SIZES: std::ops::RangeInclusive<u64> = 64 << 10..=1 << 30;

impl Format {
    fn parse(v: &Value) -> Option<Format> {
        let str_of = |k: &str| v.get(k).and_then(Value::as_str);
        if v.get("has_drm").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let protocol = match str_of("protocol")? {
            "https" | "http" => Protocol::Https,
            "m3u8_native" | "m3u8" => Protocol::Hls,
            _ => return None,
        };
        let codec = |k: &str| str_of(k).filter(|c| *c != "none").map(str::to_owned);
        let vcodec = codec("vcodec");
        // Live audio comes as `vcodec: none` with no `acodec` at all: audio of a codec yt-dlp
        // didn't name, not nothing.
        let acodec = match (str_of("vcodec"), v.get("acodec")) {
            (Some("none"), None | Some(Value::Null)) => Some("unknown".to_owned()),
            _ => codec("acodec"),
        };
        if vcodec.is_none() && acodec.is_none() {
            return None;
        }
        let mut user_agent = None;
        let mut headers = Vec::new();
        if let Some(map) = v.get("http_headers").and_then(Value::as_object) {
            for (name, value) in map {
                let Some(value) = value.as_str() else { continue };
                if name.eq_ignore_ascii_case("user-agent") {
                    user_agent = Some(value.to_owned());
                } else if !name.eq_ignore_ascii_case("cookie") {
                    headers.push(format!("{name}: {value}"));
                }
            }
        }
        let num = |k: &str| v.get(k).and_then(Value::as_f64);
        Some(Format {
            url: str_of("url")?.to_owned(),
            protocol,
            height: num("height").unwrap_or(0.0).max(0.0) as u32,
            fps: num("fps").unwrap_or(0.0).max(0.0).round() as u32,
            vcodec,
            acodec,
            bitrate: num("tbr").or_else(|| num("vbr")).or_else(|| num("abr")).unwrap_or(0.0),
            hdr: str_of("dynamic_range").is_some_and(|d| d != "SDR"),
            language_preference: v.get("language_preference").and_then(Value::as_i64).unwrap_or(-1),
            available_at: num("available_at"),
            user_agent,
            headers,
            chunk_size: v
                .pointer("/downloader_options/http_chunk_size")
                .and_then(Value::as_u64)
                .filter(|n| protocol == Protocol::Https && CHUNK_SIZES.contains(n)),
        })
    }

    /// Decoders this app's players handle in hardware most widely, best compression first:
    /// AV1, then VP9, then H.264.
    fn codec_rank(&self) -> u8 {
        match self.vcodec.as_deref() {
            Some(c) if c.starts_with("av01") => 3,
            Some(c) if c.starts_with("vp09") || c.starts_with("vp9") => 2,
            Some(c) if c.starts_with("avc1") => 1,
            _ => 0,
        }
    }

    fn audio_rank(&self) -> u8 {
        match self.acodec.as_deref() {
            Some(c) if c.starts_with("opus") => 2,
            Some(c) if c.starts_with("mp4a") => 1,
            _ => 0,
        }
    }
}

/// Every playable format of one video, from one yt-dlp run.
#[derive(Clone, Debug)]
pub struct Resolved {
    formats: Vec<Format>,
    pub live: bool,
    available_at: Option<f64>,
    /// A live stream's rewind window, read from its HLS playlist.
    pub dvr: Option<Dvr>,
}

impl Resolved {
    /// The protocol to prefer: HLS for live streams, adaptive HTTPS otherwise.
    fn preferred(&self) -> Protocol {
        if self.live { Protocol::Hls } else { Protocol::Https }
    }

    fn videos(&self) -> Vec<&Format> {
        let all: Vec<&Format> = self.formats.iter().filter(|f| f.vcodec.is_some() && f.height > 0).collect();
        let preferred: Vec<&Format> = all.iter().copied().filter(|f| f.protocol == self.preferred()).collect();
        if preferred.is_empty() { all } else { preferred }
    }

    /// Heights there are to choose from, highest first.
    pub fn qualities(&self) -> Vec<u32> {
        let mut heights: Vec<u32> = self.videos().iter().map(|f| f.height).collect();
        heights.sort_unstable_by(|a, b| b.cmp(a));
        heights.dedup();
        heights
    }

    /// The best video at or under `cap` (the lowest there is when none fits) and the best audio
    /// for it: same protocol, the original language, Opus before AAC. SDR before HDR at equal
    /// height: the player renders 8-bit SDR.
    pub fn stream(&self, cap: u32) -> Option<Stream> {
        let videos = self.videos();
        let fits: Vec<&Format> = videos.iter().copied().filter(|f| f.height <= cap).collect();
        let pool = if fits.is_empty() {
            let lowest = videos.iter().map(|f| f.height).min()?;
            videos.into_iter().filter(|f| f.height == lowest).collect()
        } else {
            fits
        };
        let video = pool.into_iter().max_by(|a, b| {
            (a.height, a.fps, !a.hdr, a.codec_rank())
                .cmp(&(b.height, b.fps, !b.hdr, b.codec_rank()))
                .then(a.bitrate.total_cmp(&b.bitrate))
        })?;
        let audio = if video.acodec.is_some() {
            None
        } else {
            let audios: Vec<&Format> = self.formats.iter().filter(|f| f.acodec.is_some() && f.vcodec.is_none()).collect();
            let same: Vec<&Format> = audios.iter().copied().filter(|f| f.protocol == video.protocol).collect();
            let pool = if same.is_empty() { audios } else { same };
            pool.into_iter().max_by(|a, b| {
                (a.language_preference, a.audio_rank())
                    .cmp(&(b.language_preference, b.audio_rank()))
                    .then(a.bitrate.total_cmp(&b.bitrate))
            })
        };
        let available_at = [video.available_at, audio.and_then(|a| a.available_at), self.available_at].into_iter().flatten().reduce(f64::max);
        Some(Stream {
            video: video.url.clone(),
            audio: audio.map(|a| a.url.clone()),
            user_agent: video.user_agent.clone(),
            headers: video.headers.clone(),
            available_at,
            height: video.height,
            // Both URLs share mpv's options, so the smaller size, as mpv's yt-dlp hook picks.
            request_size: [Some(video), audio].into_iter().flatten().filter_map(|f| f.chunk_size).min(),
        })
    }
}

/// Reads yt-dlp's `-J` output. `None` when it lists nothing playable.
pub fn parse(info: &Value) -> Option<Resolved> {
    let mut formats: Vec<Format> = info.get("formats").and_then(Value::as_array).map_or_else(Vec::new, |fs| fs.iter().filter_map(Format::parse).collect());
    if formats.is_empty() {
        // A single-format answer (some live streams): the info is the format.
        formats.extend(Format::parse(info));
    }
    let resolved = Resolved {
        formats,
        live: info.get("is_live").and_then(Value::as_bool).unwrap_or(false),
        available_at: info.get("available_at").and_then(Value::as_f64),
        dvr: None,
    };
    resolved.stream(u32::MAX).map(|_| resolved)
}

/// yt-dlp's own error line, for showing on the watch page.
fn error_of(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().find(|l| l.starts_with("ERROR:")).unwrap_or("").trim_start_matches("ERROR:").trim();
    // "[youtube] <id>: Sign in to confirm your age" reads better without the prefix.
    let message = line.split_once("]: ").or_else(|| line.split_once(": ")).map_or(line, |(_, m)| m).trim();
    if message.is_empty() { "yt-dlp couldn't get this video's streams.".into() } else { message.chars().take(300).collect() }
}

/// yt-dlp's arguments: no user config, and `runtime` for YouTube's JavaScript challenges.
/// yt-dlp enables only Deno by default, and `--ignore-config` keeps a user's config from enabling
/// another, so the runtime is always passed explicitly (see [`JsRuntime`]). Formats are picked by
/// the app from the full list.
pub fn ytdlp_args(runtime: &JsRuntime) -> Vec<String> {
    let mut args = vec!["--ignore-config".to_owned()];
    args.extend(runtime.ytdlp_args());
    args
}

/// yt-dlp: `GHOST_TV_YTDLP`, then the managed and shipped copies, then PATH (`ghost_sys::tools`).
/// Starts nothing, so the UI thread may ask.
pub fn ytdlp() -> Option<PathBuf> {
    Tool::YtDlp.find()
}

/// How the resolver finds yt-dlp: `present` on the UI thread (at start, and again while it was
/// missing, so one that turns up later is used without a restart), `per_request` on its own
/// threads before each resolve, so a version the tools updater puts in place mid-run is used from
/// the next video on. Neither waits for a start-up check: a version not checked yet gives way to
/// the one before it (the app checks them on a thread of its own).
#[derive(Clone, Copy)]
pub struct Lookup {
    pub present: fn() -> Option<PathBuf>,
    pub per_request: fn() -> Option<PathBuf>,
}

impl Lookup {
    pub const SYSTEM: Lookup = Lookup { present: ytdlp, per_request: ytdlp };
}

fn missing() -> String {
    Tool::YtDlp.missing("yt-dlp", "videos can't play")
}

/// How often the UI thread looks again for a yt-dlp that wasn't there: a lookup reads files.
const RECHECK_EVERY: Duration = Duration::from_secs(5);

/// Spaces out looking again for a missing yt-dlp.
#[derive(Debug, Default)]
struct Recheck {
    last: Option<Instant>,
}

impl Recheck {
    /// Whether to look now; if so, counts this look.
    fn due(&mut self, now: Instant, every: Duration) -> bool {
        if self.last.is_some_and(|t| now.saturating_duration_since(t) < every) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// Finds yt-dlp for this request, then resolves.
fn run_found(lookup: Lookup, args: &[String], id: &str, session: Option<&str>) -> Result<Resolved, String> {
    let ytdlp = (lookup.per_request)().ok_or_else(missing)?;
    run(&ytdlp, args, id, session)
}

/// yt-dlp's `visionos` player client answers in ~1.4 s with URLs YouTube accepts at once, up to
/// 4K HDR and live. Its default clients (TV) add a ~5 s `available_at` wait. Measured 2026-11-28
/// with yt-dlp 2026.11.23; the default clients remain the fallback when this one fails.
const FAST_CLIENT: &str = "youtube:player_client=visionos";

/// Resolves anonymously; when YouTube's bot check stops that and `session` (a cookie header) is
/// given, retries once signed in.
fn run(ytdlp: &PathBuf, args: &[String], id: &str, session: Option<&str>) -> Result<Resolved, String> {
    let anonymous = run_with(ytdlp, args, Via::Client(FAST_CLIENT), id).or_else(|first| {
        run_with(ytdlp, args, Via::DefaultClients, id).map_err(|second| if is_bot_check(&first) { first } else { second })
    });
    match (anonymous, session) {
        (Err(e), Some(cookie)) if is_bot_check(&e) => {
            let file = CookieFile::write(cookie).map_err(|e| format!("Couldn't hand your session to yt-dlp ({e})."))?;
            run_with(ytdlp, args, Via::Cookies(&file.path), id)
        }
        (Err(e), None) if is_bot_check(&e) => Err(BOT_CHECK.into()),
        (result, _) => result,
    }
}

/// YouTube's "Sign in to confirm you're not a bot", as yt-dlp reports it.
pub fn is_bot_check(message: &str) -> bool {
    message.contains("not a bot") || message == BOT_CHECK
}

/// How yt-dlp asks YouTube.
enum Via<'a> {
    Client(&'a str),
    DefaultClients,
    /// Signed in, with the session in a Netscape cookie file (yt-dlp picks clients that take one).
    Cookies(&'a std::path::Path),
}

fn run_with(ytdlp: &PathBuf, args: &[String], via: Via, id: &str) -> Result<Resolved, String> {
    let mut cmd = Command::new(ytdlp);
    match via {
        Via::Client(client) => {
            cmd.args(["--extractor-args", client]);
        }
        Via::DefaultClients => {}
        Via::Cookies(path) => {
            cmd.arg("--cookies").arg(path);
        }
    }
    cmd.args(args)
        .args(["-J", "--no-warnings", "--no-playlist", "--socket-timeout", "10", "--"])
        .arg(id)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = ghost_sys::spawn_helper(&mut cmd)
        .and_then(std::process::Child::wait_with_output)
        .map_err(|e| format!("Couldn't run yt-dlp ({}): {e}", ytdlp.display()))?;
    if !output.status.success() {
        return Err(error_of(&output.stderr));
    }
    let info: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("yt-dlp's answer couldn't be read ({e})."))?;
    let mut resolved = parse(&info).ok_or_else(|| "yt-dlp found no playable stream for this video.".to_owned())?;
    if resolved.live {
        resolved.dvr = resolved.stream(u32::MAX).and_then(|s| fetch_dvr(&s));
    }
    Ok(resolved)
}

/// The session as a Netscape cookie file for yt-dlp, readable only by this user and deleted when
/// dropped. Secret: never log its contents or keep it past the run.
struct CookieFile {
    path: PathBuf,
}

/// Cookie files are `<prefix><pid>-<n><suffix>`, which is what the leftover sweep matches.
const COOKIE_PREFIX: &str = "ghost-tv-cookies-";
const COOKIE_SUFFIX: &str = ".txt";

impl CookieFile {
    fn write(header: &str) -> std::io::Result<Self> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        static SWEEP: std::sync::Once = std::sync::Once::new();
        let dir = ghost_sys::dirs::run();
        // On Windows the run folder is ordinary disk, so a crash's cookie file would stay for good.
        SWEEP.call_once(|| {
            for (path, e) in ghost_sys::remove_leftovers(&dir, COOKIE_PREFIX, COOKIE_SUFFIX) {
                eprintln!("ghost-tv: couldn't delete a YouTube cookie file an earlier run left ({}: {e}); it holds a session, so delete it yourself. Playback is unaffected.", path.display());
            }
        });
        let path = dir.join(format!("{COOKIE_PREFIX}{}-{}{COOKIE_SUFFIX}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut file = ghost_sys::create_private_file(&path)?;
        let file_guard = Self { path };
        file.write_all(netscape_cookies(header).as_bytes())?;
        Ok(file_guard)
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("ghost-tv: couldn't delete the YouTube cookie file {} ({e}); it holds a session. The next launch tries again, or delete it yourself.", self.path.display());
        }
    }
}

/// A `Cookie:` header for youtube.com as a Netscape cookie file (session cookies, every one
/// secure, for the whole domain).
fn netscape_cookies(header: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for pair in header.split(';') {
        let Some((name, value)) = pair.trim().split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || name.contains(['\t', '\n', '\r']) || value.contains(['\t', '\n', '\r']) {
            continue;
        }
        out += &format!(".youtube.com\tTRUE\t/\tTRUE\t0\t{name}\t{value}\n");
    }
    out
}

/// The live playlist's rewind window. Without it the live stream still plays, without a timeline.
fn fetch_dvr(stream: &Stream) -> Option<Dvr> {
    let url = stream.audio.as_deref().unwrap_or(&stream.video);
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(5))).build().into();
    let mut req = agent.get(url);
    if let Some(ua) = &stream.user_agent {
        req = req.header("User-Agent", ua);
    }
    let body = req.call().ok()?.body_mut().with_config().limit(4 << 20).read_to_string().ok()?;
    Dvr::parse(&body)
}

struct Queue {
    jobs: Mutex<Vec<String>>,
    ready: Condvar,
}

type Done = (String, Result<Resolved, String>);

pub struct Resolver {
    lookup: Lookup,
    /// yt-dlp was found at start; without it every request fails with a message saying so.
    available: bool,
    recheck: Recheck,
    args: Arc<Vec<String>>,
    waker: Waker,
    queue: Arc<Queue>,
    tx: mpsc::Sender<Done>,
    done: mpsc::Receiver<Done>,
    resolved: HashMap<String, (Instant, Resolved)>,
    failed: HashMap<String, String>,
    asked: HashSet<String>,
    reports: Reports,
    /// The signed-in session's cookie header, when the person allows retrying a click the bot
    /// check stopped with it. Secret.
    session: Option<Arc<str>>,
    /// Background lookups wait until then after YouTube's bot check.
    paused_until: Option<Instant>,
}

impl Resolver {
    /// `args` are yt-dlp's base arguments. Without yt-dlp every request fails with a message
    /// saying so.
    pub fn new(lookup: Lookup, args: Vec<String>, waker: Waker, reports: Reports) -> Self {
        let queue = Arc::new(Queue { jobs: Mutex::new(Vec::new()), ready: Condvar::new() });
        let (tx, done) = mpsc::channel();
        let args = Arc::new(args);
        let available = (lookup.present)().is_some();
        {
            // Background requests resolve one at a time: it's CPU-heavy and the newest matters.
            let (queue, tx, waker, args) = (queue.clone(), tx.clone(), waker.clone(), args.clone());
            std::thread::Builder::new().name("stream-resolve".into()).spawn(move || loop {
                let id = {
                    let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if let Some(id) = jobs.pop() {
                            jobs.clear();
                            break id;
                        }
                        jobs = queue.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let result = run_found(lookup, &args, &id, None);
                if tx.send((id, result)).is_err() {
                    return;
                }
                waker();
                // The resolver's own thread, not the UI's: it spaces background lookups out.
                #[allow(clippy::disallowed_methods)]
                std::thread::sleep(BACKGROUND_GAP);
            }).ok();
        }
        Self {
            lookup,
            available,
            recheck: Recheck::default(),
            args,
            waker,
            queue,
            tx,
            done,
            resolved: HashMap::new(),
            failed: HashMap::new(),
            asked: HashSet::new(),
            reports,
            session: None,
            paused_until: None,
        }
    }

    /// Whether there's a yt-dlp to run, looked for again (at most every [`RECHECK_EVERY`]) while
    /// there wasn't one.
    fn is_available(&mut self) -> bool {
        if !self.available && self.recheck.due(Instant::now(), RECHECK_EVERY) {
            self.available = (self.lookup.present)().is_some();
        }
        self.available
    }

    /// The session a click may retry with after YouTube's bot check; None to stay anonymous.
    pub fn set_session(&mut self, cookie: Option<&str>) {
        self.session = cookie.map(Arc::from);
    }

    /// Resolves in the background (a hover, the next queued video), unless fresh or asked for.
    pub fn want(&mut self, video_id: &str) {
        if self.paused_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        if !self.is_available() || self.get(video_id).is_some() || !self.asked.insert(video_id.to_owned()) {
            return;
        }
        let mut jobs = self.queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.push(video_id.to_owned());
        self.queue.ready.notify_one();
    }

    /// Resolves now on its own thread (a click), so it never waits behind a background one.
    pub fn want_now(&mut self, video_id: &str) {
        self.failed.remove(video_id);
        if self.get(video_id).is_some() {
            return;
        }
        if !self.is_available() {
            self.failed.insert(video_id.to_owned(), missing());
            return;
        }
        self.asked.insert(video_id.to_owned());
        let (id, args, tx, waker, lookup) = (video_id.to_owned(), self.args.clone(), self.tx.clone(), self.waker.clone(), self.lookup);
        let (session, trace) = (self.session.clone(), self.reports.trace);
        std::thread::spawn(move || {
            let done = trace("resolve a clicked video", "yt-dlp.resolve");
            let result = run_found(lookup, &args, &id, session.as_deref());
            done.finish(result.is_ok());
            if tx.send((id, result)).is_ok() {
                waker();
            }
        });
    }

    /// A fresh resolution, if one is ready (its URLs may not be fetchable yet: see `ready_at`).
    pub fn get(&self, video_id: &str) -> Option<&Resolved> {
        self.resolved.get(video_id).filter(|(at, _)| at.elapsed() < FRESH_FOR).map(|(_, r)| r)
    }

    pub fn failure(&self, video_id: &str) -> Option<&str> {
        self.failed.get(video_id).map(String::as_str)
    }

    /// `video_id`'s best streams under `cap`, if freshly resolved.
    pub fn stream(&self, video_id: &str, cap: u32) -> Option<Stream> {
        self.get(video_id).and_then(|r| r.stream(cap))
    }

    pub fn poll(&mut self) {
        for (id, result) in self.done.try_iter() {
            self.asked.remove(&id);
            match result {
                Ok(resolved) => {
                    if self.resolved.len() >= KEEP {
                        self.resolved.retain(|_, (at, _)| at.elapsed() < FRESH_FOR);
                        if self.resolved.len() >= KEEP {
                            self.resolved.clear();
                        }
                    }
                    self.failed.remove(&id);
                    self.resolved.insert(id, (Instant::now(), resolved));
                }
                Err(message) => {
                    (self.reports.breadcrumb)("resolve", &format!("Couldn't resolve a stream: {message}"));
                    if is_bot_check(&message) {
                        self.paused_until = Some(Instant::now() + BOT_COOLDOWN);
                    }
                    if self.failed.len() >= KEEP {
                        self.failed.clear();
                    }
                    self.failed.insert(id, message);
                }
            }
        }
    }
}

/// yt-dlp as the player's source: a video opens once it's resolved (`want_now` starts that), with
/// the URLs of its best formats under the cap.
impl Source for Resolver {
    type Relay = Infallible;

    fn open(&self, item: &Video, cap: Option<u32>) -> Result<Opened<Infallible>, PlayError> {
        match (self.stream(&item.video_id, cap.unwrap_or(u32::MAX)), self.failure(&item.video_id)) {
            (Some(stream), _) => Ok(Opened::Url(stream)),
            (None, Some(message)) => Err(PlayError::Failed(message.to_owned())),
            (None, None) => Err(PlayError::Pending),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cookie_header_becomes_a_netscape_file_without_unsafe_fields() {
        let file = netscape_cookies("SID=a b; __Secure-3PSID=x=y ;bad\tname=1; novalue; =empty");
        assert_eq!(
            file,
            "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSID\ta b\n.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PSID\tx=y\n"
        );
    }

    #[test]
    fn the_bot_check_is_recognised_from_yt_dlp_and_from_our_own_message() {
        let stderr = b"ERROR: [youtube] abcdefghijk: Sign in to confirm you\xe2\x80\x99re not a bot. Use --cookies-from-browser\n";
        assert!(is_bot_check(&error_of(stderr)));
        assert!(is_bot_check(BOT_CHECK));
        assert!(!is_bot_check("Sign in to confirm your age"));
    }

    #[test]
    fn a_cookie_file_is_private_and_removed_when_dropped() {
        let file = CookieFile::write("SID=x").unwrap();
        let path = file.path.clone();
        assert!(path.starts_with(ghost_sys::dirs::run()), "{}", path.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        drop(file);
        assert!(!path.exists());
    }

    fn vod() -> Value {
        json!({ "is_live": false, "formats": [
            { "format_id": "sb0", "protocol": "mhtml", "url": "https://sb", "vcodec": "none", "acodec": "none" },
            { "format_id": "18", "protocol": "https", "url": "https://muxed360", "vcodec": "avc1.42", "acodec": "mp4a.40.2", "height": 360, "fps": 30 },
            { "format_id": "140", "protocol": "https", "url": "https://aac", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.0, "language_preference": 10 },
            { "format_id": "251", "protocol": "https", "url": "https://opus", "vcodec": "none", "acodec": "opus", "abr": 130.0, "language_preference": 10,
              "available_at": 105.0 },
            { "format_id": "251-dub", "protocol": "https", "url": "https://opus-dub", "vcodec": "none", "acodec": "opus", "abr": 160.0, "language_preference": -1 },
            { "format_id": "299", "protocol": "https", "url": "https://avc1080", "vcodec": "avc1.64", "acodec": "none", "height": 1080, "fps": 60, "tbr": 9000.0,
              "http_headers": { "User-Agent": "UA, with comma", "Accept": "*/*", "Cookie": "SID=x" }, "available_at": 100.0 },
            { "format_id": "303", "protocol": "https", "url": "https://vp1080", "vcodec": "vp9", "acodec": "none", "height": 1080, "fps": 60, "tbr": 5000.0 },
            { "format_id": "400", "protocol": "https", "url": "https://av1440", "vcodec": "av01.0.12M.08", "acodec": "none", "height": 1440, "fps": 60 },
            { "format_id": "700", "protocol": "https", "url": "https://av1440hdr", "vcodec": "av01.0.12M.10", "acodec": "none", "height": 1440, "fps": 60, "dynamic_range": "HDR10" },
            { "format_id": "701", "protocol": "https", "url": "https://av2160hdr", "vcodec": "av01.0.13M.10", "acodec": "none", "height": 2160, "fps": 60, "dynamic_range": "HDR10" },
            { "format_id": "drm", "protocol": "https", "url": "https://drm", "vcodec": "av01", "acodec": "none", "height": 4320, "has_drm": true },
        ]})
    }

    #[test]
    fn picks_the_best_video_under_the_cap_with_the_original_language_audio() {
        let r = parse(&vod()).unwrap();
        assert_eq!(r.qualities(), [2160, 1440, 1080, 360], "DRM and storyboards left out");
        let s = r.stream(1440).unwrap();
        assert_eq!((s.video.as_str(), s.audio.as_deref(), s.height), ("https://av1440", Some("https://opus"), 1440), "SDR AV1 over HDR, Opus over AAC, original over dub");
        assert_eq!(s.available_at, Some(105.0), "the later of video and audio");
        assert_eq!(r.stream(1080).unwrap().video, "https://vp1080", "VP9 over H.264 at equal height and fps");
        assert_eq!(r.stream(2160).unwrap().video, "https://av2160hdr", "HDR when it's all there is at that height");
        let low = r.stream(240).unwrap();
        assert_eq!((low.video.as_str(), low.audio), ("https://muxed360", None), "under every height: the lowest, muxed needs no audio");
    }

    #[test]
    fn headers_carry_over_without_cookies_and_edl_joins_the_pair() {
        let r = parse(&vod()).unwrap();
        let s = Resolved { formats: r.formats.iter().filter(|f| f.height != 1440 && f.height != 2160 && f.height != 4320).cloned().collect(), ..r.clone() }
            .stream(1080)
            .unwrap();
        let avc = Resolved { formats: r.formats.iter().filter(|f| f.vcodec.as_deref() != Some("vp9")).cloned().collect(), ..r }.stream(1080).unwrap();
        assert_eq!(avc.user_agent.as_deref(), Some("UA, with comma"));
        assert_eq!(avc.headers, ["Accept: */*"]);
        assert_eq!(
            s.mpv_url(),
            "edl://!new_stream;!no_clip;!no_chapters;%14%https://vp1080;!new_stream;!no_clip;!no_chapters;%12%https://opus"
        );
    }

    #[test]
    fn chunk_sizes_are_read_within_bounds_and_the_smaller_one_is_used() {
        let size = |options: Value| {
            let format = json!({ "protocol": "https", "url": "https://v", "vcodec": "vp9", "acodec": "opus", "height": 720, "downloader_options": options });
            Format::parse(&format).unwrap().chunk_size
        };
        assert_eq!(size(json!({ "http_chunk_size": 10485760 })), Some(10 << 20));
        assert_eq!(size(json!({})), None, "absent");
        assert_eq!(size(Value::Null), None, "no options");
        for absurd in [json!(0), json!(-1), json!(1u64 << 40), json!(1024), json!("10485760"), json!(10485760.5)] {
            assert_eq!(size(json!({ "http_chunk_size": absurd })), None, "{absurd}");
        }
        let hls = json!({ "protocol": "m3u8_native", "url": "https://v", "vcodec": "avc1", "height": 720, "downloader_options": { "http_chunk_size": 10485760 } });
        assert_eq!(Format::parse(&hls).unwrap().chunk_size, None, "only HTTPS is fetched in ranges");

        let pair = |video: Option<u64>, audio: Option<u64>| {
            let options = |n: Option<u64>| n.map_or(json!({}), |n| json!({ "http_chunk_size": n }));
            parse(&json!({ "formats": [
                { "protocol": "https", "url": "https://v", "vcodec": "vp9", "acodec": "none", "height": 1080, "downloader_options": options(video) },
                { "protocol": "https", "url": "https://a", "vcodec": "none", "acodec": "opus", "downloader_options": options(audio) },
            ]}))
            .unwrap()
            .stream(1080)
            .unwrap()
            .request_size
        };
        assert_eq!(pair(Some(10 << 20), Some(4 << 20)), Some(4 << 20));
        assert_eq!(pair(Some(2 << 20), Some(10 << 20)), Some(2 << 20));
        assert_eq!(pair(None, Some(10 << 20)), Some(10 << 20));
        assert_eq!(pair(None, None), None);
    }

    #[test]
    fn live_streams_prefer_hls_video_and_audio() {
        let info = json!({ "is_live": true, "formats": [
            { "protocol": "https", "url": "https://dash-video", "vcodec": "vp9", "acodec": "none", "height": 1080, "fps": 30 },
            { "protocol": "m3u8_native", "url": "https://hls-1080", "vcodec": "avc1", "acodec": "none", "height": 1080, "fps": 30 },
            { "protocol": "m3u8_native", "url": "https://hls-720", "vcodec": "avc1", "acodec": "none", "height": 720, "fps": 30 },
            { "protocol": "https", "url": "https://dash-audio", "vcodec": "none", "acodec": "opus" },
            // As YouTube lists live audio today: no acodec at all.
            { "format_id": "233", "protocol": "m3u8_native", "url": "https://hls-audio-low", "vcodec": "none", "format_note": "Default, low", "tbr": 48.0 },
            { "format_id": "234", "protocol": "m3u8_native", "url": "https://hls-audio", "vcodec": "none", "format_note": "Default, high", "tbr": 128.0 },
        ]});
        let r = parse(&info).unwrap();
        assert!(r.live);
        assert_eq!(r.qualities(), [1080, 720]);
        let s = r.stream(1440).unwrap();
        assert_eq!((s.video.as_str(), s.audio.as_deref()), ("https://hls-1080", Some("https://hls-audio")));
    }

    #[test]
    fn nothing_playable_is_none_and_errors_read_as_youtubes_message() {
        assert!(parse(&json!({ "formats": [] })).is_none());
        let stderr = b"[youtube] abc: Downloading webpage\nERROR: [youtube] abcdefghijk: Sign in to confirm your age\n";
        assert_eq!(error_of(stderr), "Sign in to confirm your age");
        assert_eq!(error_of(b""), "yt-dlp couldn't get this video's streams.");
    }

    #[cfg(unix)]
    static NOW_RUNNING: Mutex<Option<PathBuf>> = Mutex::new(None);

    #[cfg(unix)]
    fn current() -> Option<PathBuf> {
        NOW_RUNNING.lock().unwrap().clone()
    }

    #[cfg(unix)]
    /// Waits on this test's thread for the resolver's answer about `id`.
    fn failure_of(r: &mut Resolver, id: &str) -> String {
        for _ in 0..500 {
            r.poll();
            if let Some(f) = r.failure(id) {
                return f.to_owned();
            }
            #[allow(clippy::disallowed_methods)]
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no answer for {id}");
    }

    #[cfg(unix)]
    #[test]
    #[allow(clippy::disallowed_methods)]
    fn each_request_uses_the_yt_dlp_in_place_when_it_starts() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("ghost-tv-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stub = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\necho 'ERROR: [youtube] x: ran {name}' >&2\nexit 1\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        *NOW_RUNNING.lock().unwrap() = Some(stub("first"));
        let lookup = Lookup { present: current, per_request: current };
        let mut r = Resolver::new(lookup, Vec::new(), Arc::new(|| {}), crate::Reports::NONE);
        r.want_now("aaaaaaaaaaa");
        assert!(failure_of(&mut r, "aaaaaaaaaaa").contains("ran first"));
        // The tools updater put a new version in place mid-run.
        *NOW_RUNNING.lock().unwrap() = Some(stub("second"));
        r.want_now("bbbbbbbbbbb");
        assert!(failure_of(&mut r, "bbbbbbbbbbb").contains("ran second"), "the next video uses it");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_yt_dlp_is_looked_for_at_most_every_few_seconds() {
        let mut recheck = Recheck::default();
        let start = Instant::now();
        let every = Duration::from_secs(5);
        assert!(recheck.due(start, every), "the first time");
        assert!(!recheck.due(start + Duration::from_millis(16), every), "not on the next frame");
        assert!(!recheck.due(start + Duration::from_millis(4999), every));
        assert!(recheck.due(start + every, every), "after the gap");
        assert!(!recheck.due(start + every + Duration::from_secs(1), every), "counted from the last look");
        assert!(recheck.due(start + every * 2, every));
    }

    #[test]
    fn without_yt_dlp_a_request_says_so() {
        let lookup = Lookup { present: || None, per_request: || None };
        let mut r = Resolver::new(lookup, Vec::new(), Arc::new(|| {}), crate::Reports::NONE);
        r.want_now("ccccccccccc");
        assert!(r.failure("ccccccccccc").is_some_and(|f| f.contains("isn't installed")));
    }

    #[cfg(unix)]
    static LATE: Mutex<Option<PathBuf>> = Mutex::new(None);

    #[cfg(unix)]
    fn late() -> Option<PathBuf> {
        LATE.lock().unwrap().clone()
    }

    #[cfg(unix)]
    #[test]
    #[allow(clippy::disallowed_methods)]
    fn a_yt_dlp_that_turns_up_later_is_used_without_a_restart() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("ghost-tv-resolve-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Resolver::new(Lookup { present: late, per_request: late }, Vec::new(), Arc::new(|| {}), crate::Reports::NONE);
        r.want_now("ddddddddddd");
        assert!(r.failure("ddddddddddd").is_some_and(|f| f.contains("isn't installed")), "none at start");
        let path = dir.join("late");
        std::fs::write(&path, "#!/bin/sh\necho 'ERROR: [youtube] x: ran late' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        *LATE.lock().unwrap() = Some(path);
        // A few seconds later.
        r.recheck = Recheck::default();
        r.want_now("eeeeeeeeeee");
        assert!(failure_of(&mut r, "eeeeeeeeeee").contains("ran late"), "found on the next request");
        std::fs::remove_dir_all(&dir).ok();
    }
}
