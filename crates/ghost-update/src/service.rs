//! The updater's worker thread: timed and asked-for checks, downloads, putting updates in place.
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

use std::collections::VecDeque;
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
use crate::tools::{pointer, schedule};
use crate::version::Version;

/// The first check waits this long after launch, so it never competes with the first frames.
pub const FIRST_CHECK: Duration = Duration::from_secs(10);
/// The stable channel's ([`crate::Channel::interval`]).
pub const INTERVAL: Duration = Duration::from_secs(6 * 3600);
/// The most a download that keeps failing waits before the app fetches it by itself again.
const LONGEST_WAIT: Duration = Duration::from_secs(24 * 3600);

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
        let spawned = std::thread::Builder::new().name("ghost-tv updater".into()).spawn(move || Worker::new(config, command_rx, event_tx, Box::new(wake)).run());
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

/// A download is the whole package, so one that keeps failing isn't fetched again at every check.
/// Only fetches the app starts by itself wait; kept in memory, so a restart tries again.
struct Backoff {
    version: Version,
    failures: u32,
    until: Instant,
}

impl Backoff {
    /// `version`'s fetch failed at `now`, after `last`. The wait starts at the check `interval` and
    /// doubles with each failure in a row.
    fn after(last: Option<Self>, version: Version, now: Instant, interval: Duration) -> Self {
        let failures = last.filter(|l| l.version == version).map_or(0, |l| l.failures).saturating_add(1);
        let until = now + schedule::next_check(failures, LONGEST_WAIT, interval);
        Self { version, failures, until }
    }

    fn holds(&self, version: &Version, now: Instant) -> bool {
        self.version == *version && now < self.until
    }
}

struct Worker {
    config: Config,
    client: Client,
    bucket: Bucket,
    refused: Option<Version>,
    offered: Option<Offer>,
    /// Nothing more until a restart once a version is in place.
    placed: Option<Version>,
    backoff: Option<Backoff>,
    commands: Receiver<Command>,
    /// Commands read ahead of their turn.
    waiting: VecDeque<Command>,
    events: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
}

impl Worker {
    fn new(config: Config, commands: Receiver<Command>, events: Sender<Event>, wake: Box<dyn Fn() + Send>) -> Self {
        let client = Client::new(config.transport, &config.running);
        let bucket = config.store.bucket();
        let refused = config.store.load().refused();
        Self { config, client, bucket, refused, offered: None, placed: None, backoff: None, commands, waiting: VecDeque::new(), events, wake }
    }

    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok() {
            (self.wake)();
        }
    }

    fn run(mut self) {
        let mut due = Instant::now() + self.config.first_check;
        loop {
            let wait = if self.config.policy.check { due.saturating_duration_since(Instant::now()) } else { Duration::from_secs(3600) };
            // A command that's waiting is handed over before a timed check that's due.
            match self.waiting.pop_front().map_or_else(|| self.commands.recv_timeout(wait), Ok) {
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
                Ok(Command::Confirm) => self.confirm(),
                Ok(Command::Refuse(version)) => self.refuse(version),
                Ok(Command::NoAnswer(version)) => {
                    self.no_answer(version);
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

    /// A try that got no answer says little (a scan or a busy machine does that), so the version
    /// is tried once more; a second time in a row refuses it. Says whether it did.
    fn no_answer(&mut self, version: Version) -> bool {
        let text = version.to_string();
        let again = self.config.store.load().slow.as_deref() == Some(text.as_str());
        if again {
            self.refuse(version);
        } else {
            self.config.store.update(|s| s.slow = Some(text));
        }
        again
    }

    fn confirm(&self) {
        if let Err(e) = self.config.install.confirm(&self.config.running) {
            eprintln!("ghost-tv: couldn't record that this version started cleanly ({e}); the next start tries again.");
        }
    }

    /// Before a download, which can take minutes: a trial's confirmation doesn't wait it out.
    fn confirm_waiting(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            if command == Command::Confirm {
                self.confirm();
            } else {
                self.waiting.push_back(command);
            }
        }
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
                // Its download just failed: a timed check leaves it, and the notice, as they are.
                let next = match next {
                    Next::Fetch(o) if !manual && self.backoff.as_ref().is_some_and(|b| b.holds(&o.version, Instant::now())) => Next::Nothing,
                    next => next,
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
        self.confirm_waiting();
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
                let error = match error {
                    // Refused now, so it's said as a build that doesn't start: nothing tries it again.
                    UpdateError::NoAnswer { detail } if self.no_answer(version.clone()) => UpdateError::NotStarting { detail },
                    error => error,
                };
                eprintln!("ghost-tv: update to {version} failed: {error}");
                // It would fail the same way at every check.
                if matches!(error, UpdateError::NotStarting { .. }) {
                    self.refuse(version.clone());
                }
                self.backoff = Some(Backoff::after(self.backoff.take(), version.clone(), Instant::now(), self.config.interval));
                self.emit(Event::Failed { version, error });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::Channel;
    use crate::keys::{DEV_PLACEHOLDER, DEV_PLACEHOLDER_SPARE};
    use crate::marker::{Marker, Stage};

    #[test]
    fn a_failing_download_waits_twice_as_long_each_time_and_at_most_a_day() {
        let (now, interval) = (Instant::now(), Duration::from_secs(30 * 60));
        let mut backoff = None;
        for minutes in [30, 60, 120, 240, 480, 960, 24 * 60, 24 * 60] {
            let failed = Backoff::after(backoff.take(), Version::dev(34), now, interval);
            let wait = Duration::from_secs(minutes * 60);
            assert!(failed.holds(&Version::dev(34), now + wait - Duration::from_secs(1)), "{minutes}");
            assert!(!failed.holds(&Version::dev(34), now + wait), "{minutes}");
            assert!(!failed.holds(&Version::dev(35), now), "another version isn't held");
            backoff = Some(failed);
        }
        let newer = Backoff::after(backoff, Version::dev(35), now, interval);
        assert!(!newer.holds(&Version::dev(35), now + interval), "a new version starts afresh");
    }

    #[test]
    fn a_waiting_confirmation_goes_before_a_download() {
        let dir = tempfile::tempdir().unwrap();
        let image = crate::appimage::AppImage::new(dir.path().join("ghost-tv.AppImage"));
        std::fs::write(image.path(), b"running").unwrap();
        let trial = Marker { from: "0.0.0-dev-33".into(), to: "0.0.0-dev-34".into(), previous: image.previous(), stage: Stage::Started };
        crate::marker::write(&image.marker(), &trial).unwrap();
        let config = Config {
            source: Source::Feed(String::new()),
            transport: Transport::HttpsOnly,
            keys: Keys::from_text(Channel::Dev, DEV_PLACEHOLDER, DEV_PLACEHOLDER_SPARE).unwrap(),
            running: Version::dev(34),
            target: String::new(),
            install: Install::AppImage(image.clone()),
            probe: |_, _| Ok(()),
            store: Store::new(dir.path().join("update.json")),
            policy: Policy { check: true, auto: true },
            first_check: FIRST_CHECK,
            interval: INTERVAL,
        };
        let ((commands, command_rx), (events, _event_rx)) = (mpsc::channel(), mpsc::channel());
        let mut worker = Worker::new(config, command_rx, events, Box::new(|| {}));
        for command in [Command::Install, Command::Confirm, Command::Check { manual: true }] {
            commands.send(command).unwrap();
        }
        worker.confirm_waiting();
        assert!(!image.marker().exists(), "confirmed");
        assert_eq!(Vec::from(worker.waiting), [Command::Install, Command::Check { manual: true }], "the rest keep their turn");
    }
}
