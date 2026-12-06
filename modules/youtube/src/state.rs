//! YouTube's state: the worker, the stream resolver, the account, and the channel page's and
//! watch page's details.

use crate::Reports;
use crate::protocol::{ChannelInfo, Request, VideoDetails, WorkerError};
use crate::resolve::Resolver;
use crate::worker::{Reply, Worker};
use browser_signin::{Check, CookieKeyLoad, Engine, Profile, SignIn, Site};
use ghost_player::Dvr;
use rune::{Tx, Waker};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Long enough that skimming a grid doesn't start a lookup per card.
const HOVER_DWELL: Duration = Duration::from_millis(800);

/// Where the session stands. Each state carries only what's valid in it.
pub enum Account {
    /// Reading the saved session from the keyring at launch.
    Restoring { vault: mpsc::Receiver<Result<Option<String>, String>> },
    SignedOut { notice: Option<String> },
    /// The sign-in browser is open; `check` asks the worker whether its profile has signed in.
    SigningIn { browser: SignIn, check: Check },
    /// The worker is reading the session from `from` (a browser profile's label), once.
    Importing { request: u64, from: String, wait: browser_signin::ImportWait },
    /// Verifying a cookie with YouTube; `fresh` cookies (from the browser) are saved once accepted.
    Connecting { request: u64, cookie: String, fresh: bool },
    /// `cookie` is the session's current header (secret: never log or show it).
    /// `handle` is the `@handle` ("" without a channel); `avatar` the account photo's URL.
    SignedIn { name: String, handle: String, avatar: Option<String>, cookie: String },
}

/// Something fetched from the worker: asked for, arrived, or failed.
pub enum Remote<T> {
    Loading { request: u64 },
    Ready(T),
    Failed(String),
}

impl<T> Remote<T> {
    pub fn awaits(&self, id: u64) -> bool {
        matches!(self, Remote::Loading { request } if *request == id)
    }

    pub fn ready(&self) -> Option<&T> {
        match self {
            Remote::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// The channel page's header, for the channel whose tabs the feed shows.
pub struct ChannelPage {
    pub channel_id: String,
    pub info: Remote<ChannelInfo>,
}

/// The watched video's details (channel, subscribers, description).
pub struct WatchDetails {
    pub video_id: String,
    pub info: Remote<VideoDetails>,
    pub expanded: bool,
}

/// What YouTube keeps while the window is open.
pub struct YouTube {
    /// The YouTube.js worker (`Err`: why it isn't running).
    pub worker: Result<Worker, String>,
    /// yt-dlp, resolving streams ahead of a click.
    pub resolver: Option<Resolver>,
    pub account: Account,
    /// The channel page's header, while a channel's tabs are the page.
    pub channel: Option<ChannelPage>,
    /// The watched video's details.
    pub details: Option<WatchDetails>,
    /// The card the pointer rests on and since when; resolving starts after `HOVER_DWELL`.
    hover: Option<(String, Instant)>,
    /// Browser imports waiting on their profile's cookie key (Windows), sent once it's read.
    keyed: Vec<KeyedImport>,
    waker: Option<Waker>,
    reports: Reports,
}

/// A browser import whose request id is taken but whose request waits on `key`.
struct KeyedImport {
    request: u64,
    profile: Profile,
    site: Site,
    key: CookieKeyLoad,
}

impl YouTube {
    /// Nothing running: no worker, resolver, files or keyring (scenes and tests build this).
    pub fn new(reports: Reports) -> Self {
        Self {
            worker: Err("starting".into()),
            resolver: None,
            account: Account::SignedOut { notice: None },
            channel: None,
            details: None,
            hover: None,
            keyed: Vec::new(),
            waker: None,
            reports,
        }
    }

    /// Starts the worker and the resolver. `Err`: why the worker couldn't start (the resolver
    /// runs either way).
    pub fn start(&mut self, waker: Waker) -> Result<(), String> {
        self.waker = Some(waker.clone());
        self.worker = Worker::spawn(waker.clone(), self.reports);
        let runtime = crate::js_runtime::JsRuntime::find();
        (self.reports.breadcrumb)("resolve", &runtime.describe());
        self.resolver = Some(Resolver::new(crate::resolve::Lookup::SYSTEM, crate::resolve::ytdlp_args(&runtime), waker, self.reports));
        self.worker.as_ref().map(|_| ()).map_err(Clone::clone)
    }

    /// Sends `request` to the worker; its reply carries the id.
    pub fn send(&mut self, request: Request<'_>) -> Result<u64, String> {
        match &mut self.worker {
            Ok(w) => w.send(request),
            Err(e) => Err(e.clone()),
        }
    }

    pub fn signed_in(&self) -> bool {
        matches!(self.account, Account::SignedIn { .. })
    }

    /// Starts reading `site`'s session from `profile`, once; its replies carry the id returned.
    /// Where the app reads a Chromium profile's cookie key (Windows), that's read first on a
    /// thread, and the request goes from [`YouTube::send_keyed`] once it's read.
    pub fn import(&mut self, profile: &Profile, site: Site) -> Result<u64, String> {
        let worker = match &mut self.worker {
            Ok(w) => w,
            Err(e) => return Err(e.clone()),
        };
        let waker = self.waker.clone();
        let wake = move || {
            if let Some(w) = waker {
                w();
            }
        };
        let key = if profile.engine == Engine::Chromium { CookieKeyLoad::import(&profile.dir, wake) } else { None };
        let Some(key) = key else { return worker.send(Request::BrowserImport { profile, site, cookie_key: None }) };
        let request = worker.reserve();
        self.keyed.push(KeyedImport { request, profile: profile.clone(), site, key });
        Ok(request)
    }

    /// Sends the imports whose cookie key has been read. One that can't be sent comes back as
    /// its reply (the failure), for the app to take as the worker's.
    pub fn send_keyed(&mut self) -> Vec<Reply> {
        let mut failed = Vec::new();
        let mut waiting = Vec::new();
        for mut import in std::mem::take(&mut self.keyed) {
            let Some(key) = import.key.get() else {
                waiting.push(import);
                continue;
            };
            let request = Request::BrowserImport { profile: &import.profile, site: import.site, cookie_key: Some(&key) };
            let sent = match &mut self.worker {
                Ok(w) => w.send_as(import.request, request),
                Err(e) => Err(e.clone()),
            };
            if let Err(message) = sent {
                failed.push(Reply {
                    id: Some(import.request),
                    outcome: Err(WorkerError { code: "worker_unavailable".into(), message }),
                    session_update: None,
                });
            }
        }
        self.keyed = waiting;
        failed
    }

    /// Tells the worker to stop the browser import `request` (killing a keyring lookup waiting on
    /// its unlock prompt). Its late replies are ignored: nothing waits on that id any more. One
    /// still waiting on its cookie key is dropped before it's sent.
    pub fn cancel_import(&mut self, request: u64) {
        let waiting = self.keyed.len();
        self.keyed.retain(|import| import.request != request);
        if self.keyed.len() != waiting {
            return;
        }
        // Without a running worker there's no import left to stop: nothing to tell the person.
        if let Ok(w) = &mut self.worker
            && let Err(e) = w.send(Request::Cancel { request })
        {
            (self.reports.error)("worker", &e, None);
        }
    }

    /// Stops a sign-in under way: the browser import, or the sign-in window.
    pub fn cancel_sign_in(&mut self) {
        if let Account::Importing { request, .. } = self.account {
            self.cancel_import(request);
            self.account = Account::SignedOut { notice: None };
        }
        if let Account::SigningIn { .. } = self.account
            && let Account::SigningIn { browser, .. } = std::mem::replace(&mut self.account, Account::SignedOut { notice: None })
        {
            browser.finish();
        }
    }

    /// Gives the resolver the session it may retry a bot-checked click with (`allowed`: the
    /// person turned that on), or takes it back.
    pub fn share_session(&mut self, allowed: bool) {
        let cookie = match &self.account {
            Account::SignedIn { cookie, .. } if allowed => Some(cookie.as_str()),
            _ => None,
        };
        if let Some(r) = &mut self.resolver {
            r.set_session(cookie);
        }
    }

    /// The pointer entered or left a card: resolving starts once it rests there. Runs without a
    /// view commit.
    pub fn hover(&mut self, video_id: &str, inside: bool, tx: &mut Tx) {
        if inside {
            self.hover = Some((video_id.to_owned(), Instant::now()));
            tx.wake_after(HOVER_DWELL);
        } else if self.hover.as_ref().is_some_and(|(id, _)| id == video_id) {
            self.hover = None;
        }
        tx.live_only();
    }

    /// A video started: what was rested on before doesn't need resolving ahead.
    pub fn forget_hover(&mut self) {
        self.hover = None;
    }

    /// Resolving in the background: the card rested on, then `next` (the queue's head while
    /// something plays); then what finished.
    pub fn poll_streams(&mut self, next: Option<&str>) {
        if let Some((id, since)) = &self.hover
            && since.elapsed() >= HOVER_DWELL
        {
            if let Some(r) = &mut self.resolver {
                r.want(id);
            }
            self.hover = None;
        }
        if let (Some(id), Some(r)) = (next, &mut self.resolver) {
            r.want(id);
        }
        if let Some(r) = &mut self.resolver {
            r.poll();
        }
    }

    /// `video_id`'s live rewind window, once resolved.
    pub fn dvr(&self, video_id: &str) -> Option<Dvr> {
        self.resolver.as_ref()?.get(video_id)?.dvr
    }

    /// Whether `video_id` resolved as a live stream.
    pub fn is_live(&self, video_id: &str) -> bool {
        self.resolver.as_ref().and_then(|r| r.get(video_id)).is_some_and(|r| r.live)
    }

    /// Heights `video_id` offers, highest first (empty until resolved).
    pub fn qualities(&self, video_id: &str) -> Vec<u32> {
        self.resolver.as_ref().and_then(|r| r.get(video_id)).map(|r| r.qualities()).unwrap_or_default()
    }

    /// Who's signed in, as reports must not name them.
    pub fn account_names(&self) -> Vec<String> {
        match &self.account {
            Account::SignedIn { name, handle, .. } => vec![name.clone(), handle.clone(), handle.trim_start_matches('@').to_owned()],
            _ => Vec::new(),
        }
    }
}
