//! The tools updater in the shell (`ghost_update::tools`): its worker, the Settings › General row
//! "Update yt-dlp and Streamlink automatically", and what the app says when a tool couldn't be
//! updated or an updated one didn't start. Gated like the app updater: shipped builds only, or a
//! debug build given `GHOST_TV_TOOLS_LIST` (whose tools go to `tools-test`, never `tools`). The
//! list is verified with the tools list's own keys, built in; a build without them doesn't update
//! tools, and never falls back to the app update keys.

use std::time::SystemTime;

use crate::shell::AppState;
use crate::shell::core::INGEST;
use crate::shell::update::{Gate, Off, Run};
use ghost_kernel::{Builder, SettingRow, Shell, Slot};
use ghost_sys::managed::{self, ToolVersion};
use ghost_sys::tools::Tool;
use ghost_update::tools::service::{Command, Config, Event, Service};
use ghost_update::tools::{self as tools_update, Change, ToolsFolder};
use ghost_update::{ToolsKeys, Transport, Version};
use rune::Tx;

pub static TOOLS: Slot<Tools> = Slot::new();

pub struct Tools {
    pub status: Status,
    service: Option<Service>,
    gate: Gate,
}

impl Default for Tools {
    fn default() -> Self {
        Self { status: Status::default(), service: None, gate: gate() }
    }
}

pub fn gate() -> Gate {
    crate::shell::update::decide(Run::of_process(tools_update::LIST_OVERRIDE_VAR), tools_update::POINTER_URL)
}

/// What the settings row shows, folded from the worker's events. No rune here, so it's tested
/// headless.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub checking: bool,
    pub last_check: Option<SystemTime>,
    /// The managed version in use per tool; a tool not here runs the shipped copy.
    pub in_use: Vec<(Tool, ToolVersion)>,
    /// The last check's problem, until a check without one.
    pub problem: Option<String>,
    /// Failed updates already shown as a toast this run: a timed check says each once.
    toasted: Vec<(Tool, ToolVersion)>,
}

impl Status {
    fn set_in_use(&mut self, tool: Tool, version: Option<ToolVersion>) {
        self.in_use.retain(|(t, _)| *t != tool);
        if let Some(version) = version {
            self.in_use.push((tool, version));
        }
    }

    /// Returns lines to show once as toasts.
    pub fn on(&mut self, event: &Event) -> Vec<String> {
        match event {
            Event::Checking { .. } => {
                self.checking = true;
                Vec::new()
            }
            Event::Downloading { .. } => Vec::new(),
            Event::NotYet { manual } => {
                self.checking = false;
                if *manual { vec!["The yt-dlp and Streamlink list isn't available yet; ghost-tv checks again in a few minutes.".to_owned()] } else { Vec::new() }
            }
            Event::CheckFailed { manual, error } => {
                self.checking = false;
                let message = format!("Couldn't check for yt-dlp and Streamlink updates: {error}. The versions you have still work; ghost-tv tries again later.");
                self.problem = Some(message.clone());
                if *manual { vec![message] } else { Vec::new() }
            }
            Event::Checked { manual, at, outcomes } => {
                self.checking = false;
                self.last_check = Some(*at);
                self.problem = None;
                let mut said = Vec::new();
                for outcome in outcomes {
                    let name = outcome.tool.name();
                    match &outcome.result {
                        Ok(Change::Nothing { in_use }) => self.set_in_use(outcome.tool, in_use.clone()),
                        Ok(Change::Updated { version }) => {
                            self.set_in_use(outcome.tool, Some(version.clone()));
                            said.push(format!("{name} updated to {version}; the next video or stream uses it."));
                        }
                        Ok(Change::RolledBack { version }) => {
                            self.set_in_use(outcome.tool, Some(version.clone()));
                            said.push(format!("{name} went back to {version}: the newer version had problems."));
                        }
                        Ok(Change::Shipped) => self.set_in_use(outcome.tool, None),
                        Err((version, error)) => {
                            let message = format!("Couldn't update {name} to {version}: {error}. The {name} you have still works; ghost-tv tries again later.");
                            self.problem = Some(message.clone());
                            let first = !self.toasted.contains(&(outcome.tool, version.clone()));
                            if first {
                                self.toasted.push((outcome.tool, version.clone()));
                            }
                            if first || *manual {
                                said.push(message);
                            }
                        }
                    }
                }
                said
            }
        }
    }
}

fn tools(s: &Shell) -> &Tools {
    s.slots.get(&TOOLS)
}

fn tools_mut(s: &mut Shell) -> &mut Tools {
    s.slots.get_mut(&TOOLS)
}

pub fn register(b: &mut Builder) {
    b.slot(&TOOLS);
    b.setup("tools.start", |s, waker| setup(s, &waker));
    b.schedule(INGEST, "shell.tools", poll).after("shell.update");
    row(b);
}

/// The managed versions in use now, before any check this run.
fn in_use(root: &std::path::Path) -> Vec<(Tool, ToolVersion)> {
    tools_update::TOOLS.into_iter().filter_map(|tool| managed::in_use(root, tool, tool.shipped_version().as_ref()).map(|v| (tool, v))).collect()
}

fn setup(s: &mut Shell, waker: &rune::Waker) {
    let headless = crate::app::headless() || cfg!(test);
    let root = ghost_sys::tools::managed_root();
    if !headless && root.is_some() {
        // Start-up checks run here, so plays (which never run one) can use the updated versions.
        let spawned = std::thread::Builder::new().name("ghost-tv tools check".into()).spawn(|| {
            for tool in tools_update::TOOLS {
                tool.find_checked();
            }
        });
        if let Err(e) = spawned {
            eprintln!("ghost-tv: couldn't check the updated tools ahead of time ({e}); the first video or stream does it.");
        }
    }
    let enabled = s.app().settings.update_tools;
    let t = tools_mut(s);
    let Gate::On { feed, transport } = t.gate.clone() else { return };
    let Some(root) = root else {
        t.status.problem = Some("yt-dlp and Streamlink can't be updated: there's no home folder to keep them in.".into());
        return;
    };
    t.status.in_use = in_use(&root);
    let keys = match keys(transport) {
        Keys::Use(keys) => keys,
        Keys::NoneBuiltIn => {
            t.status.problem = Some("yt-dlp and Streamlink updates are off: this build has no tools list key. The versions it came with still work.".into());
            return;
        }
        Keys::Broken(e) => {
            t.status.problem = Some(format!("yt-dlp and Streamlink updates are off: this build's tools list key isn't a minisign public key ({}). The versions it came with still work.", e.detail));
            return;
        }
    };
    let Ok(running) = Version::parse(env!("CARGO_PKG_VERSION")) else { return };
    let store = ghost_update::state::Store::new(crate::settings::folders().1.join("tools-update.json"));
    t.status.last_check = store.load().last_check();
    let config = Config {
        // The gate's address is the pointer for shipped builds, a debug build's test list folder else.
        source: if transport == Transport::AllowLoopback { tools_update::Source::test(&feed) } else { tools_update::Source::published() },
        transport,
        keys,
        folder: ToolsFolder::new(root),
        target: ghost_update::feed::target_name(),
        running,
        store,
        enabled,
        first_check: tools_update::schedule::FIRST_CHECK,
        interval: tools_update::schedule::INTERVAL,
        retry: tools_update::schedule::RETRY,
    };
    let waker = waker.clone();
    t.service = Some(Service::start(config, move || waker()));
}

enum Keys {
    Use(ToolsKeys),
    NoneBuiltIn,
    Broken(ghost_update::KeyError),
}

/// The tools list keys built in, never the app update keys; only a debug build's test list may
/// name its own key.
fn keys(transport: Transport) -> Keys {
    let test_key = (cfg!(debug_assertions) && transport == Transport::AllowLoopback).then(|| std::env::var(tools_update::TEST_PUBKEY_VAR).ok()).flatten();
    keys_from(test_key, ghost_update::keys::TOOLS_BUILT_IN)
}

fn keys_from(test_key: Option<String>, built_in: bool) -> Keys {
    let made = match test_key.filter(|k| !k.trim().is_empty()) {
        Some(key) => ToolsKeys::from_text(&key, &key),
        None if built_in => ToolsKeys::built_in(),
        None => return Keys::NoneBuiltIn,
    };
    made.map_or_else(Keys::Broken, Keys::Use)
}

fn poll(s: &mut Shell, _: f64, _: &mut Tx) -> bool {
    let t = tools_mut(s);
    let events = t.service.as_ref().map(Service::events).unwrap_or_default();
    let mut said = Vec::new();
    for event in &events {
        said.extend(t.status.on(event));
    }
    let fallbacks = managed::take_reports();
    let changed = !events.is_empty() || !fallbacks.is_empty();
    said.extend(fallbacks);
    for line in said {
        s.app_mut().show_toast(line);
    }
    changed
}

pub fn toggle(s: &mut Shell) {
    let app = s.app_mut();
    app.settings.update_tools = !app.settings.update_tools;
    app.store.settings_changed();
    let on = app.settings.update_tools;
    if let Some(service) = &tools(s).service {
        service.send(Command::Enabled(on));
    }
}

fn describe(s: &Shell) -> String {
    let t = tools(s);
    let on = s.app().settings.update_tools;
    match &t.gate {
        Gate::Off(Off::Development) => return format!("{DESCRIPTION} Off in development builds."),
        Gate::Off(_) => return format!("{DESCRIPTION} Off in this run."),
        Gate::On { .. } => {}
    }
    if let Some(problem) = &t.status.problem {
        return problem.clone();
    }
    let versions: Vec<String> = t.status.in_use.iter().map(|(tool, v)| format!("{} {v}", tool.name())).collect();
    let mut parts = vec![if versions.is_empty() { "Using the versions ghost-tv came with".to_owned() } else { format!("Using {}", versions.join(" and ")) }];
    if t.status.checking {
        parts.push("checking\u{2026}".into());
    } else if let Some(at) = t.status.last_check.filter(|_| on) {
        let then = at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        parts.push(format!("checked {}", crate::shell::palette::ago(media_core::now_ms(), then).to_lowercase()));
    }
    parts.join(" · ")
}

const DESCRIPTION: &str = "Checks once a day for newer versions that ghost-tv has tested, and uses them from the next video or stream. Off: the versions you have now stay.";

fn row(b: &mut Builder) {
    use crate::ui::settings::on_off;
    b.setting(
        SettingRow::new("update-tools", "updates", 30, "Update yt-dlp and Streamlink automatically", DESCRIPTION, "update updates yt-dlp streamlink tools youtube twitch automatic")
            .describe(describe)
            .detail(|s| on_off(s.app().settings.update_tools))
            .apply(|s, _| toggle(s))
            .control(crate::ui::update::tools_switch),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghost_update::UpdateError;
    use ghost_update::tools::{Outcome, ToolError, ToolsError};

    fn v(s: &str) -> ToolVersion {
        ToolVersion::parse(s).unwrap()
    }

    fn checked(outcomes: Vec<Outcome>) -> Event {
        Event::Checked { manual: false, at: SystemTime::UNIX_EPOCH, outcomes }
    }

    #[test]
    fn tests_never_update_tools() {
        assert_eq!(gate(), Gate::Off(Off::Headless));
    }

    #[test]
    fn the_row_is_on_by_default_and_separate_from_app_updates() {
        let mut s = crate::shell::build(crate::app::App::new(), true);
        assert_eq!(s.kernel.row("update-tools").map(|r| r.section), Some("updates"));
        assert!(s.app().settings.update_tools && s.app().settings.check_updates);
        toggle(&mut s);
        assert!(!s.app().settings.update_tools && s.app().settings.check_updates, "only this setting");
        assert!(describe(&s).ends_with("Off in this run."), "{}", describe(&s));
    }

    #[test]
    fn without_a_tools_key_nothing_updates_and_nothing_falls_back() {
        assert!(matches!(keys_from(None, false), Keys::NoneBuiltIn), "no tools key: off, not the update keys");
        assert!(matches!(keys_from(Some(" ".into()), false), Keys::NoneBuiltIn));
        assert!(matches!(keys_from(None, true), Keys::Use(_)));
        assert!(matches!(keys_from(Some("RWQnope".into()), true), Keys::Broken(_)));
        // A release build never reads the test key's variable.
        if !cfg!(debug_assertions) {
            assert!(matches!(keys(Transport::AllowLoopback), Keys::NoneBuiltIn | Keys::Use(_)));
        }
    }

    #[test]
    fn a_failure_toasts_once_unless_asked() {
        let failed = || vec![Outcome { tool: Tool::Streamlink, result: Err((v("8.7.0-1"), ToolError::Update(UpdateError::Hash))) }];
        let mut st = Status::default();
        assert_eq!(st.on(&checked(failed())).len(), 1, "the first time");
        assert!(st.on(&checked(failed())).is_empty(), "a timed check after it: only the settings row");
        assert!(st.problem.as_deref().is_some_and(|p| p.contains("streamlink")));
        let asked = Event::Checked { manual: true, at: SystemTime::UNIX_EPOCH, outcomes: failed() };
        assert_eq!(st.on(&asked).len(), 1, "asked for: said again");
    }

    #[test]
    fn a_list_not_served_yet_is_no_error() {
        let mut st = Status::default();
        st.on(&Event::Checking { manual: false });
        assert!(st.on(&Event::NotYet { manual: false }).is_empty());
        assert!(!st.checking);
        assert_eq!(st.problem, None, "the settings row shows no problem");
        let said = st.on(&Event::NotYet { manual: true });
        assert!(said.len() == 1 && said[0].contains("checks again"), "{said:?}");
        assert_eq!(st.problem, None);
    }

    #[test]
    fn says_what_changed_and_what_failed_once() {
        let mut st = Status::default();
        assert!(st.on(&Event::Checking { manual: false }).is_empty());
        let said = st.on(&checked(vec![
            Outcome { tool: Tool::YtDlp, result: Ok(Change::Updated { version: v("2026.12.01") }) },
            Outcome { tool: Tool::Streamlink, result: Err((v("8.7.0-1"), ToolError::Update(UpdateError::Hash))) },
        ]));
        assert_eq!(said.len(), 2);
        assert!(said[0].starts_with("yt-dlp updated to 2026.12.01"), "{said:?}");
        assert!(said[1].starts_with("Couldn't update streamlink to 8.7.0-1") && said[1].contains("The streamlink you have still works"), "{said:?}");
        assert_eq!(st.in_use, vec![(Tool::YtDlp, v("2026.12.01"))]);
        assert!(st.problem.is_some() && !st.checking);
        let quiet = st.on(&Event::CheckFailed { manual: false, error: ToolsError::Busy });
        assert!(quiet.is_empty(), "a timed check that fails stays quiet");
        assert!(st.problem.as_deref().is_some_and(|p| p.contains("still work")));
        st.on(&checked(vec![Outcome { tool: Tool::YtDlp, result: Ok(Change::Shipped) }]));
        assert!(st.in_use.is_empty() && st.problem.is_none());
    }
}