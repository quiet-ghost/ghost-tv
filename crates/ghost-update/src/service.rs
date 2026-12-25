//! The updater's worker thread: timed and asked-for checks, downloads, putting updates in place.
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use crate::channel::Source;
use crate::decide::{self, Bucket, Decision, Next, Offer, Policy};
use crate::error::{Fetch, UpdateError};
use crate::feed::{self, Transport};
use crate::http::Client;
use crate::install::{Install, Restart};
use crate::keys::Keys;
use crate::state::{self, Store};
use crate::tools::pointer;
use crate::version::Version;

/// The first check waits this long after launch, so it never competes with the first frames.
pub const FIRST_CHECK: Duration = Duration::from_secs(10);
/// The stable channel's ([`crate::Channel::interval`]).
pub const INTERVAL: Duration = Duration::from_secs(6 * 3600);

/// Whether a downloaded AppImage starts here and is that version:
/// [`appimage::answers`](crate::appimage::answers), or a test's stand-in.
pub type Probe = fn(&Path, &Version) -> Result<(), UpdateError>;

pub struct Config {
    pub source: Source,
    pub transport: Transport,
    pub keys: Keys,
    pub running: Version,
    pub target: String,
    pub install: Install,
    /// Asked before an AppImage is replaced; the Windows applier asks the new exe itself.
    pub probe: Probe,
    pub store: Store,
    pub policy: Policy,
    pub first_check: Duration,
    pub interval: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `manual`: the person asked, so the result is said.
    Check { manual: bool },
    Install,
    Policy(Policy),
    Confirm,
    /// Rolled back, or didn't start: never fetched by itself again (an Install still fetches it).
    Refuse(Version),
    /// Rolled back because it didn't answer in time: fetched by itself once more, then refused.
    NoAnswer(Version),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Checking { manual: bool },
    Checked { manual: bool, at: SystemTime, decision: Decision, next: Next },
    CheckFailed { manual: bool, error: UpdateError },
    Downloading { version: Version, done: u64, total: u64 },
    /// [`Restart`] finishes it (Windows) and starts it.
    Ready { version: Version, restart: Restart },
    Failed { version: Version, error: UpdateError },
}

pub struct Service {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Service {
    pub fn start(config: Config, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("ghost-tv updater".into()).spawn(move || Worker::new(config, event_tx, Box::new(wake)).run(&command_rx));
        if let Err(e) = spawned {
            eprintln!("ghost-tv: the updater's thread didn't start ({e}); no update checks this run.");
        }
        Self { commands, events }
    }

    /// A stopped worker drops it.
    pub fn send(&self, command: Command) {
        self.commands.send(command).ok();
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// A pointer is unsigned, so it only chooses which feed to fetch: that feed must verify with
/// `keys`, be their channel's, and be for exactly the build the pointer named.
pub fn check(client: &Client, keys: &Keys, source: &Source, transport: Transport, running: &Version, target: &str, bucket: Bucket) -> Result<Decision, UpdateError> {
    let (url, pointed) = match source {
        Source::Feed(url) => (url.clone(), None),
        Source::Pointer { pointer: address, releases } => {
            let body = client.fetch_small(address, Fetch::Pointer, pointer::MAX_BYTES)?;
            let number = pointer::parse(&body).map_err(UpdateError::Pointer)?;
            if !Version::dev(number).newer_than(running) {
                return Ok(Decision::UpToDate);
            }
            (format!("{releases}dev-{number}/dev.json"), Some(number))
        }
    };
    let signed = client.fetch_feed(&url)?;
    keys.verify(&signed.feed, &signed.signature)?;
    let feed = feed::parse(&signed.feed, transport, keys.channel())?;
    if let Some(pointed) = pointed
        && feed.version != Version::dev(pointed)
    {
        return Err(UpdateError::Mismatch { pointed, signed: feed.version });
    }
    Ok(decide::decide(&feed, running, target, bucket))
}

struct Worker {
    config: Config,
    client: Client,
    bucket: Bucket,
    refused: Option<Version>,
    offered: Option<Offer>,
    /// Nothing more until a restart once a version is in place.
    placed: Option<Version>,
    events: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
}

impl Worker {
    fn new(config: Config, events: Sender<Event>, wake: Box<dyn Fn() + Send>) -> Self {
        let client = Client::new(config.transport, &config.running);
        let bucket = config.store.bucket();
        let refused = config.store.load().refused();
        Self { config, client, bucket, refused, offered: None, placed: None, events, wake }
    }

    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok() {
            (self.wake)();
        }
    }

    fn run(mut self, commands: &Receiver<Command>) {
        let mut due = Instant::now() + self.config.first_check;
        loop {
            let wait = if self.config.policy.check { due.saturating_duration_since(Instant::now()) } else { Duration::from_secs(3600) };
            match commands.recv_timeout(wait) {
                Ok(Command::Check { manual }) => {
                    self.check(manual);
                    due = Instant::now() + self.config.interval;
                }
                Ok(Command::Install) => {
                    if let Some(offer) = self.offered.clone() {
                        // Asked for: a version refused earlier is fetched all the same.
                        if self.refused.as_ref() == Some(&offer.version) {
                            self.refused = None;
                            self.config.store.update(|s| {
                                s.refused = None;
                                s.slow = None;
                            });
                        }
                        self.fetch(offer);
                    }
                }
                Ok(Command::Policy(policy)) => {
                    let was = self.config.policy;
                    self.config.policy = policy;
                    let turned_on = policy.auto && !was.auto;
                    let in_place = self.config.install.method() == decide::Method::InPlace;
                    if let Some(offer) = self.offered.clone().filter(|o| turned_on && in_place && self.refused.as_ref() != Some(&o.version)) {
                        self.fetch(offer);
                    }
                }
                Ok(Command::Confirm) => {
                    if let Err(e) = self.config.install.confirm() {
                        eprintln!("ghost-tv: couldn't record that this version started cleanly ({e}); the next start tries again.");
                    }
                }
                Ok(Command::Refuse(version)) => self.refuse(version),
                Ok(Command::NoAnswer(version)) => {
                    let text = version.to_string();
                    if self.config.store.load().slow.as_deref() == Some(text.as_str()) {
                        self.refuse(version);
                    } else {
                        self.config.store.update(|s| s.slow = Some(text));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.config.policy.check && Instant::now() >= due {
                        self.check(false);
                        due = Instant::now() + self.config.interval;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn refuse(&mut self, version: Version) {
        let text = version.to_string();
        self.config.store.update(|s| s.refused = Some(text));
        self.refused = Some(version);
    }

    fn check(&mut self, manual: bool) {
        if self.placed.is_some() {
            return;
        }
        self.emit(Event::Checking { manual });
        let c = &self.config;
        match check(&self.client, &c.keys, &c.source, c.transport, &c.running, &c.target, self.bucket) {
            Ok(decision) => {
                let saved = self.config.store.update(|s| s.last_check = Some(state::now_secs()));
                let at = saved.last_check().unwrap_or_else(SystemTime::now);
                let next = decide::next(&decision, self.config.policy, self.config.install.method(), self.refused.as_ref());
                self.offered = match &next {
                    Next::Notify(o) | Next::Fetch(o) | Next::Link(o) => Some(o.clone()),
                    Next::Nothing => None,
                };
                self.emit(Event::Checked { manual, at, decision, next: next.clone() });
                if let Next::Fetch(offer) = next {
                    self.fetch(offer);
                }
            }
            Err(error) => {
                eprintln!("ghost-tv: update check failed: {error}");
                self.emit(Event::CheckFailed { manual, error });
            }
        }
    }

    fn fetch(&mut self, offer: Offer) {
        if self.placed.is_some() || self.config.install.method() != decide::Method::InPlace {
            return;
        }
        let version = offer.version.clone();
        let (client, events, wake) = (&self.client, &self.events, &self.wake);
        let mut last_percent = None;
        let mut progress = |done: u64, total: u64| {
            let percent = done.saturating_mul(100).checked_div(total).unwrap_or(0);
            if last_percent != Some(percent) {
                last_percent = Some(percent);
                if events.send(Event::Downloading { version: version.clone(), done, total }).is_ok() {
                    wake();
                }
            }
        };
        let probe = matches!(self.config.install, Install::AppImage(_)).then_some(self.config.probe);
        let result = self.config.install.put_in_place(&self.config.running, &version, &offer.target, |dest| {
            client.download(&offer.target, dest, &mut progress)?;
            // Still in the private staging folder: a build that can't start changes nothing.
            probe.map_or(Ok(()), |probe| probe(dest, &version))
        });
        match result {
            Ok(restart) => {
                self.placed = Some(version.clone());
                self.offered = None;
                self.emit(Event::Ready { version, restart });
            }
            Err(error) => {
                eprintln!("ghost-tv: update to {version} failed: {error}");
                // It would fail the same way at every check.
                if matches!(error, UpdateError::NotStarting { .. }) {
                    self.refuse(version.clone());
                }
                self.emit(Event::Failed { version, error });
            }
        }
    }
}
