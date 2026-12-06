//! The tools updater's worker thread: a check shortly after launch, then daily, backing off after
//! failures; nothing while the setting is off.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use ghost_sys::tools::Tool;

use crate::feed::Transport;
use crate::http::Client;
use crate::keys::Keys;
use crate::state::{self, Store};
use crate::tools::{self, Context, Outcome, ToolsError, ToolsFolder, schedule};
use crate::version::Version;

pub struct Config {
    pub list_url: String,
    pub transport: Transport,
    pub keys: Keys,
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
}

pub struct Service {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Service {
    pub fn start(config: Config, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("ghost-tv tools updater".into()).spawn(move || Worker { config, events: event_tx, wake: Box::new(wake), failures: 0 }.run(&command_rx));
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
        match tools::check(&client, &c.keys, &c.list_url, c.transport, &c.folder, &cx, &mut progress) {
            Ok(outcomes) => {
                self.failures = u32::from(outcomes.iter().any(|o| o.result.is_err()));
                let saved = self.config.store.update(|s| s.last_check = Some(state::now_secs()));
                let at = saved.last_check().unwrap_or_else(SystemTime::now);
                self.emit(Event::Checked { manual, at, outcomes });
            }
            Err(ToolsError::Busy) => {}
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                eprintln!("ghost-tv: checking for yt-dlp and Streamlink updates failed: {error}");
                self.emit(Event::CheckFailed { manual, error });
            }
        }
    }
}