//! The tools updater's worker thread: a check shortly after launch, then daily; after failures
//! sooner, backing off to daily ([`schedule::next_check`]); nothing while the setting is off. A
//! pointer or list not served yet ([`ToolsError::not_yet`]) is retried the same way, and the
//! first in a row is reported as [`Event::NotYet`], not as a failure.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use ghost_sys::tools::Tool;

use crate::feed::Transport;
use crate::http::Client;
use crate::keys::ToolsKeys;
use crate::state::{self, Store};
use crate::tools::{self, Attempts, Context, Outcome, Source, ToolsError, ToolsFolder, schedule};
use crate::version::Version;

pub struct Config {
    pub source: Source,
    pub transport: Transport,
    pub keys: ToolsKeys,
    pub folder: ToolsFolder,
    pub target: String,
    /// For the User-Agent, as the app updater sends it.
    pub running: Version,
    /// Remembers the last good check.
    pub store: Store,
    pub enabled: bool,
    pub first_check: Duration,
    pub interval: Duration,
    pub retry: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Check { manual: bool },
    Enabled(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Checking { manual: bool },
    Downloading { tool: Tool, done: u64, total: u64 },
    Checked { manual: bool, at: SystemTime, outcomes: Vec<Outcome> },
    CheckFailed { manual: bool, error: ToolsError },
    /// The pointer, or the list it names, isn't served yet; checked again soon.
    NotYet { manual: bool },
}

pub struct Service {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Service {
    pub fn start(config: Config, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("ghost-tv tools updater".into()).spawn(move || Worker { config, events: event_tx, wake: Box::new(wake), failures: 0, not_yet: false, attempts: Attempts::default() }.run(&command_rx));
        if let Err(e) = spawned {
            eprintln!("ghost-tv: the tools updater's thread didn't start ({e}); yt-dlp and Streamlink stay as they are this run.");
        }
        Self { commands, events }
    }

    pub fn send(&self, command: Command) {
        self.commands.send(command).ok();
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

struct Worker {
    config: Config,
    events: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
    failures: u32,
    /// The last check found nothing served yet.
    not_yet: bool,
    attempts: Attempts,
}

/// Failed checks in a row, which set how soon the next one is.
pub fn failures_after(before: u32, failed: bool) -> u32 {
    if failed { before.saturating_add(1) } else { 0 }
}

impl Worker {
    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok() {
            (self.wake)();
        }
    }

    fn run(mut self, commands: &Receiver<Command>) {
        let mut due = Instant::now() + self.config.first_check;
        loop {
            let wait = if self.config.enabled { due.saturating_duration_since(Instant::now()) } else { Duration::from_secs(3600) };
            match commands.recv_timeout(wait) {
                Ok(Command::Check { manual }) => {
                    self.check(manual);
                    due = Instant::now() + self.next();
                }
                Ok(Command::Enabled(on)) => {
                    // Turned on again: check soon rather than waiting out the day.
                    if on && !self.config.enabled {
                        due = Instant::now() + self.config.first_check;
                    }
                    self.config.enabled = on;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.config.enabled && Instant::now() >= due {
                        self.check(false);
                        due = Instant::now() + self.next();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn next(&self) -> Duration {
        schedule::next_check(self.failures, self.config.interval, self.config.retry)
    }

    fn check(&mut self, manual: bool) {
        self.emit(Event::Checking { manual });
        let c = &self.config;
        let client = Client::new(c.transport, &c.running);
        let cx = Context::live(&c.target);
        let (events, wake) = (&self.events, &self.wake);
        let mut last = None;
        let mut progress = |tool: Tool, done: u64, total: u64| {
            let percent = done.saturating_mul(100).checked_div(total).unwrap_or(0);
            if last != Some((tool, percent)) {
                last = Some((tool, percent));
                if events.send(Event::Downloading { tool, done, total }).is_ok() {
                    wake();
                }
            }
        };
        let result = tools::check(&client, &c.keys, &c.source, c.transport, &c.folder, &cx, &mut self.attempts, &mut progress);
        let not_yet_before = std::mem::replace(&mut self.not_yet, matches!(&result, Err(e) if e.not_yet()));
        match result {
            Err(error) if error.not_yet() && !not_yet_before => {
                self.failures = failures_after(self.failures, true);
                eprintln!("ghost-tv: the tools list isn't served yet ({error}); checking again soon.");
                self.emit(Event::NotYet { manual });
            }
            Ok(outcomes) => {
                self.failures = failures_after(self.failures, outcomes.iter().any(|o| o.result.is_err()));
                let saved = self.config.store.update(|s| s.last_check = Some(state::now_secs()));
                let at = saved.last_check().unwrap_or_else(SystemTime::now);
                self.emit(Event::Checked { manual, at, outcomes });
            }
            Err(ToolsError::Busy) => {}
            Err(error) => {
                self.failures = failures_after(self.failures, true);
                eprintln!("ghost-tv: checking for yt-dlp and Streamlink updates failed: {error}");
                self.emit(Event::CheckFailed { manual, error });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_in_a_row_back_off_to_daily() {
        let mut n = 0;
        let mut waits = Vec::new();
        for _ in 0..10 {
            n = failures_after(n, true);
            waits.push(schedule::next_check(n, schedule::INTERVAL, schedule::RETRY).as_secs() / 60);
        }
        assert_eq!(waits, [15, 30, 60, 120, 240, 480, 960, 1440, 1440, 1440], "a tool that keeps failing ends at once a day");
        assert_eq!(failures_after(u32::MAX, true), u32::MAX);
        assert_eq!(failures_after(7, false), 0, "a clean check starts over");
    }
}
