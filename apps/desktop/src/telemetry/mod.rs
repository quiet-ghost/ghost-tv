//! Crash and error reports to Sentry (docs/development.md, "Crash reports"). Inert without an app
//! DSN ([`Dsn`]); with one, development builds always report and release builds only while
//! Settings › General › "Send crash and error reports" is on. For Sentry's small free quotas the
//! same error goes once per [`REPEAT_WINDOW`], and every report is scrubbed first (`scrub`). The
//! YouTube worker reports to its own project: [`worker_command`] passes it its DSN and the same
//! decision.

mod file_url;
mod images;
mod scrub;

use ghost_module_youtube::worker::WorkerProgram;
use scrub::Scrub;
use sentry::protocol::{Event, Level};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

const APP_DSN: Dsn = Dsn { var: "SENTRY_DSN_APP", built_in: option_env!("GHOST_TV_SENTRY_DSN_APP") };
const WORKER_DSN: Dsn = Dsn { var: "SENTRY_DSN_WORKER", built_in: option_env!("GHOST_TV_SENTRY_DSN_WORKER") };

/// Proxy variables, in every usual spelling. Bun's `fetch` follows them and Node's doesn't (it
/// needs `NODE_USE_ENV_PROXY`), so the compiled worker goes without them: its signed-in requests
/// take the same route as the Linux worker's, never a proxy that happens to be in the environment.
const PROXY_VARS: [&str; 8] = ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy"];

/// Where a Sentry project's DSN comes from: the environment variable `var` when it's set (for
/// development: `scripts/dev` loads it from `.env`), else the DSN built in at compile time
/// (release builds: the release workflow sets `GHOST_TV_SENTRY_DSN_*` from GitHub Actions
/// variables), else none. A DSN only allows sending events, so building it in is fine; it's still
/// kept out of the repo.
struct Dsn {
    var: &'static str,
    built_in: Option<&'static str>,
}

impl Dsn {
    fn get(&self) -> Option<String> {
        Self::pick(std::env::var(self.var).ok(), self.built_in)
    }

    /// The runtime value, else the built-in one; blank ones count as unset.
    fn pick(runtime: Option<String>, built_in: Option<&str>) -> Option<String> {
        let given = |d: &str| Some(d.trim().to_owned()).filter(|d| !d.is_empty());
        runtime.as_deref().and_then(given).or_else(|| built_in.and_then(given))
    }
}

/// Whether reports may go now. Off until [`set_consent`] in release builds.
static CONSENT: AtomicBool = AtomicBool::new(false);
/// A client is set up (a DSN was given).
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The names of the accounts signed in, scrubbed out of every report.
static ACCOUNTS: RwLock<Vec<String>> = RwLock::new(Vec::new());
/// The errors reported lately, to send each only once per [`REPEAT_WINDOW`].
static REPEATS: Mutex<Repeats> = Mutex::new(Repeats::new());

/// How long the same error stays one event: its repeats within it are breadcrumbs.
const REPEAT_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The contexts an event keeps: never the device's (Sentry adds its architecture and model).
const CONTEXTS: &[&str] = &["os", "rust", "app", "trace"];

/// Development builds (`scripts/dev`, debug builds) report without asking.
pub fn dev() -> bool {
    is_dev(crate::channel())
}

fn is_dev(channel: Option<&str>) -> bool {
    channel == Some("dev")
}

fn environment() -> &'static str {
    if dev() { "dev" } else { "release" }
}

/// Whether reports may go: a development build always, any other only once the person opted in.
fn consent(channel: Option<&str>, opted_in: bool) -> bool {
    is_dev(channel) || opted_in
}

fn release() -> String {
    format!("ghost-tv@{}", env!("CARGO_PKG_VERSION"))
}

/// Whether a client is set up: false without an app DSN.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Reports go when this is a development build or the person opted in.
pub fn set_consent(opted_in: bool) {
    let on = consent(crate::channel(), opted_in);
    CONSENT.store(on, Ordering::Relaxed);
    if on && active() {
        images::find_in_background();
    }
}

fn consented() -> bool {
    CONSENT.load(Ordering::Relaxed)
}

/// Sets up the client, before any other thread starts so they all report. Keep the guard for the
/// app's lifetime: dropping it sends what's queued (two seconds at most). `None` without a DSN.
pub fn start() -> Option<sentry::ClientInitGuard> {
    let dsn = APP_DSN.get()?;
    let dsn = match dsn.parse() {
        Ok(dsn) => dsn,
        Err(e) => {
            let var = APP_DSN.var;
            eprintln!("ghost-tv: the app's Sentry DSN ({var}, or the one built in) isn't a Sentry DSN ({e}); crash reports are off for this run.");
            return None;
        }
    };
    set_consent(false);
    let rate = if dev() { 0.1 } else { 0.02 };
    let mut options = sentry::ClientOptions::new()
        .release(release())
        .environment(environment())
        // Never the machine's hostname.
        .server_name("ghost-tv")
        .send_default_pii(false)
        .in_app_include(["ghost_tv", "mpv_surface"])
        .traces_sampler(move |_| if consented() { rate } else { 0.0 })
        .before_send(|event| scrubbed(images::attach(trimmed(event), images::found())))
        .before_breadcrumb(scrubbed)
        .before_send_log(scrubbed);
    options.dsn = Some(dsn);
    let guard = sentry::init(options);
    ACTIVE.store(guard.is_enabled(), Ordering::Relaxed);
    Some(guard)
}

/// A report as it may leave: scrubbed, and only with consent.
fn scrubbed<T: serde::Serialize + serde::de::DeserializeOwned>(report: T) -> Option<T> {
    if !consented() {
        return None;
    }
    static HOME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let home = HOME.get_or_init(|| ghost_sys::dirs::home().and_then(|h| h.into_os_string().into_string().ok()).filter(|h| h.len() > 1));
    let accounts = ACCOUNTS.read().unwrap_or_else(|e| e.into_inner());
    Scrub { home: home.as_deref(), accounts: &accounts }.report(report)
}

/// An event with only the contexts in [`CONTEXTS`].
fn trimmed(mut event: Event<'static>) -> Event<'static> {
    event.contexts.retain(|name, _| CONTEXTS.contains(&name.as_str()));
    event
}

/// Whether an error goes as an event or only as a breadcrumb.
#[derive(Debug, PartialEq, Eq)]
enum Repeat {
    /// Send it: new, or last sent more than [`REPEAT_WINDOW`] ago; `suppressed` repeats were
    /// breadcrumbs since then.
    Report { suppressed: u32 },
    /// A breadcrumb only: the `count`th repeat since it was last sent.
    Suppress { count: u32 },
}

/// When each error was last sent, and how often it repeated since.
struct Repeats(BTreeMap<String, (Instant, u32)>);

impl Repeats {
    const fn new() -> Self {
        Self(BTreeMap::new())
    }

    fn check(&mut self, key: &str, now: Instant) -> Repeat {
        let fresh = |sent: Instant| now.saturating_duration_since(sent) < REPEAT_WINDOW;
        if let Some((sent, count)) = self.0.get_mut(key)
            && fresh(*sent)
        {
            *count += 1;
            return Repeat::Suppress { count: *count };
        }
        let suppressed = self.0.get(key).map_or(0, |&(_, count)| count);
        // Errors not seen for a while are forgotten, so the map stays small.
        self.0.retain(|_, &mut (sent, _)| fresh(sent));
        self.0.insert(key.to_owned(), (now, 0));
        Repeat::Report { suppressed }
    }
}

/// Keeps the signed-in accounts' names and handles out of reports.
pub fn set_accounts(names: Vec<String>) {
    if !active() {
        return;
    }
    let mut accounts = ACCOUNTS.write().unwrap_or_else(|e| e.into_inner());
    if *accounts != names {
        *accounts = names;
    }
}

/// Sends what's queued. Call before the window closes: the process may end without destructors.
pub fn flush() {
    if let Some(client) = sentry::Hub::current().client() {
        client.flush(Some(Duration::from_secs(2)));
    }
}

/// Something failed that the person saw: an issue in Sentry (one per `summary`, with `detail`
/// attached), and a log line. The same failure again within [`REPEAT_WINDOW`] is only a
/// breadcrumb with its count (no event, no log); the next event for it says how many it had.
pub fn error(area: &'static str, summary: &str, detail: Option<&str>) {
    if !active() || !consented() {
        return;
    }
    let key = format!("{area}\n{summary}\n{}", detail.unwrap_or_default());
    let repeat = REPEATS.lock().unwrap_or_else(|e| e.into_inner()).check(&key, Instant::now());
    let suppressed = match repeat {
        Repeat::Report { suppressed } => suppressed,
        Repeat::Suppress { count } => {
            let mut data = sentry::protocol::Map::new();
            data.insert("repeats".into(), count.into());
            sentry::add_breadcrumb(sentry::Breadcrumb {
                category: Some(area.into()),
                message: Some(format!("{summary} (again, {count}× since it was reported)")),
                level: Level::Error,
                data,
                ..Default::default()
            });
            return;
        }
    };
    match detail {
        Some(detail) => sentry::logger_error!(area = area, "{}: {}", summary, detail),
        None => sentry::logger_error!(area = area, "{}", summary),
    }
    sentry::with_scope(
        |scope| {
            scope.set_tag("area", area);
            if let Some(detail) = detail {
                scope.set_extra("detail", detail.into());
            }
            if suppressed > 0 {
                scope.set_extra("repeats", suppressed.into());
            }
        },
        || sentry::capture_message(summary, Level::Error),
    );
}

/// Something went wrong that the app recovers from: a breadcrumb for the next issue, and a log line.
pub fn breadcrumb(area: &'static str, message: &str) {
    if !active() {
        return;
    }
    sentry::logger_warn!(area = area, "{}", message);
    sentry::add_breadcrumb(sentry::Breadcrumb {
        category: Some(area.into()),
        message: Some(message.into()),
        level: Level::Warning,
        ..Default::default()
    });
}

/// A trace of one operation (`name`, `op` as Sentry groups them); finish it when it ends.
// Transactions skip the scrubber (this sentry has no `before_send_transaction`): their names,
// and the tags, extra and contexts they pick up from the scope, must stay fixed strings.
pub fn transaction(name: &str, op: &str) -> sentry::Transaction {
    sentry::start_transaction(sentry::TransactionContext::new(name, op))
}

/// The command for the YouTube worker, with reporting on or off as decided here: on, it gets its
/// DSN (see [`Dsn`]), release and environment, and `GHOST_TV_SENTRY=on`; off, the DSN is removed
/// from its environment and `GHOST_TV_SENTRY=off`.
///
/// A script is the bundle, run with `node`; reports on, Node preloads `instrument.js` beside it
/// (Sentry's ESM setup). In development builds Node maps its stack traces to the sources
/// (`--enable-source-maps`, about 55 ms and 40 MiB more at start). Release builds leave reports
/// at bundle positions, which Sentry maps with the source maps the release uploads: Node's mapping
/// would hide the bundle's debug IDs from it (docs/releasing.md, "Sentry"). The worker's failure
/// diagnostics read the source map themselves when Node doesn't.
///
/// The compiled worker (Windows) has Sentry built in and loads it itself on `GHOST_TV_SENTRY=on`;
/// its runtime maps its stack traces to the sources from the map built into it. It runs without
/// the proxy variables ([`PROXY_VARS`]).
pub fn worker_command(program: &WorkerProgram) -> Command {
    worker_command_with(program, WORKER_DSN.get().filter(|_| consented()), dev())
}

/// [`worker_command`] with the worker's DSN, if reports are on, and whether this is a dev build.
fn worker_command_with(program: &WorkerProgram, dsn: Option<String>, dev: bool) -> Command {
    let (mut cmd, instrument) = match program {
        WorkerProgram::Script(script) => {
            let mut node = Command::new("node");
            if dev {
                node.arg("--enable-source-maps");
            }
            (node, Some(script.with_file_name("instrument.js")))
        }
        WorkerProgram::Compiled(exe) => {
            let mut compiled = Command::new(exe);
            for var in PROXY_VARS {
                compiled.env_remove(var);
            }
            (compiled, None)
        }
    };
    cmd.env_remove("SENTRY_DSN");
    let dsn = dsn.filter(|_| instrument.as_deref().is_none_or(Path::exists));
    if let Some(dsn) = dsn {
        if let Some(instrument) = &instrument {
            cmd.arg("--import").arg(file_url::import_specifier(instrument));
        }
        cmd.env(WORKER_DSN.var, dsn)
            .env("GHOST_TV_SENTRY", "on")
            .env("GHOST_TV_SENTRY_RELEASE", release())
            .env("GHOST_TV_SENTRY_ENVIRONMENT", environment());
    } else {
        cmd.env_remove(WORKER_DSN.var).env("GHOST_TV_SENTRY", "off");
    }
    if let WorkerProgram::Script(script) = program {
        cmd.arg(script);
    }
    cmd
}

/// The YouTube module's reports, for its threads too: here, scrubbed, with consent.
pub const REPORTS: ghost_module_youtube::Reports = ghost_module_youtube::Reports {
    error,
    breadcrumb,
    trace: |name, op| {
        let trace = transaction(name, op);
        ghost_module_youtube::Trace::new(move |ok| {
            trace.set_status(if ok { sentry::protocol::SpanStatus::Ok } else { sentry::protocol::SpanStatus::UnknownError });
            trace.finish();
        })
    },
    command: worker_command,
};

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    fn env<'a>(cmd: &'a Command, name: &str) -> Option<Option<&'a std::ffi::OsStr>> {
        cmd.get_envs().find(|(key, _)| *key == name).map(|(_, value)| value)
    }

    #[test]
    fn the_compiled_worker_runs_as_it_is_and_turns_reports_on_itself() {
        let exe = WorkerProgram::Compiled(std::path::PathBuf::from("install").join("ghost-tv-youtube-worker.exe"));
        let on = worker_command_with(&exe, Some(RUNTIME.into()), false);
        assert_eq!(on.get_program(), exe.path().as_os_str());
        assert!(args(&on).is_empty(), "no Node flags or script: {:?}", args(&on));
        assert_eq!(env(&on, "GHOST_TV_SENTRY"), Some(Some("on".as_ref())));
        assert_eq!(env(&on, WORKER_DSN.var), Some(Some(RUNTIME.as_ref())));

        let off = worker_command_with(&exe, None, true);
        assert!(args(&off).is_empty(), "{:?}", args(&off));
        assert_eq!(env(&off, "GHOST_TV_SENTRY"), Some(Some("off".as_ref())));
        assert_eq!(env(&off, WORKER_DSN.var), Some(None), "the DSN is removed");
    }

    #[test]
    fn only_the_compiled_worker_goes_without_the_proxy_variables() {
        let exe = WorkerProgram::Compiled(std::path::PathBuf::from("install").join("ghost-tv-youtube-worker.exe"));
        let compiled = worker_command_with(&exe, None, false);
        for var in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy"] {
            // Windows' names ignore case: there both spellings are one entry, under the first.
            let removed = compiled.get_envs().any(|(key, value)| {
                value.is_none() && if cfg!(windows) { key.eq_ignore_ascii_case(var) } else { key == var }
            });
            assert!(removed, "{var} is removed");
        }
        let script = worker_command_with(&WorkerProgram::Script(std::path::PathBuf::from("main.js")), None, false);
        assert_eq!(env(&script, "HTTPS_PROXY"), None, "Node's environment is left as it was");
    }

    #[test]
    fn the_bundle_runs_with_node_and_preloads_sentry_only_when_it_is_there() {
        let dir = std::env::temp_dir().join(format!("ghost-tv-worker-command-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let script = WorkerProgram::Script(dir.join("main.js"));
        let without = worker_command_with(&script, Some(RUNTIME.into()), false);
        assert_eq!(without.get_program(), "node");
        assert_eq!(args(&without), [dir.join("main.js").to_string_lossy()]);
        assert_eq!(env(&without, "GHOST_TV_SENTRY"), Some(Some("off".as_ref())), "no instrument.js, no reports");

        std::fs::write(dir.join("instrument.js"), "").expect("instrument.js");
        let with = worker_command_with(&script, Some(RUNTIME.into()), true);
        let instrument = file_url::import_specifier(&dir.join("instrument.js")).to_string_lossy().into_owned();
        assert_eq!(args(&with), ["--enable-source-maps".into(), "--import".into(), instrument, dir.join("main.js").to_string_lossy().into_owned()]);
        assert_eq!(env(&with, "GHOST_TV_SENTRY"), Some(Some("on".as_ref())));
        std::fs::remove_dir_all(&dir).ok();
    }

    const RUNTIME: &str = "https://runtime@sentry.invalid/1";
    const BUILT_IN: &str = "https://built-in@sentry.invalid/2";

    #[test]
    fn a_shipped_build_reports_only_after_the_person_opts_in() {
        assert!(!consent(None, false), "a shipped build sends nothing before consent");
        assert!(consent(None, true));
        assert!(!consent(Some("dry-run"), false), "CI's builds ask like a shipped one");
        assert!(consent(Some("dev"), false), "development builds report without asking");
    }

    #[test]
    fn the_runtime_dsn_overrides_the_one_built_in() {
        assert_eq!(Dsn::pick(Some(RUNTIME.into()), Some(BUILT_IN)).as_deref(), Some(RUNTIME));
        assert_eq!(Dsn::pick(Some(RUNTIME.into()), None).as_deref(), Some(RUNTIME));
    }

    #[test]
    fn without_a_runtime_dsn_the_built_in_one_is_used() {
        assert_eq!(Dsn::pick(None, Some(BUILT_IN)).as_deref(), Some(BUILT_IN));
        // A blank variable (an empty `.env` line) counts as unset.
        assert_eq!(Dsn::pick(Some("  ".into()), Some(BUILT_IN)).as_deref(), Some(BUILT_IN));
        assert_eq!(Dsn::pick(Some(format!(" {RUNTIME}\n")), Some(BUILT_IN)).as_deref(), Some(RUNTIME));
    }

    #[test]
    fn without_either_there_is_no_dsn() {
        assert_eq!(Dsn::pick(None, None), None);
        assert_eq!(Dsn::pick(Some(String::new()), Some("")), None);
        assert_eq!(Dsn::pick(None, Some(" ")), None);
    }

    #[test]
    fn a_repeated_error_goes_once_per_window_and_counts_its_repeats() {
        let mut repeats = Repeats::new();
        let start = Instant::now();
        assert_eq!(repeats.check("player\nPlayback failed\nx", start), Repeat::Report { suppressed: 0 });
        assert_eq!(repeats.check("player\nPlayback failed\nx", start + MINUTE), Repeat::Suppress { count: 1 });
        assert_eq!(repeats.check("player\nPlayback failed\nx", start + 9 * MINUTE), Repeat::Suppress { count: 2 });
        // Another error isn't held back by the first.
        assert_eq!(repeats.check("worker\nstopped\n", start + 9 * MINUTE), Repeat::Report { suppressed: 0 });
        assert_eq!(repeats.check("player\nPlayback failed\nx", start + 10 * MINUTE), Repeat::Report { suppressed: 2 });
        assert_eq!(repeats.check("player\nPlayback failed\nx", start + 11 * MINUTE), Repeat::Suppress { count: 1 });
    }

    #[test]
    fn errors_unseen_for_a_window_are_forgotten() {
        let mut repeats = Repeats::new();
        let start = Instant::now();
        repeats.check("a", start);
        repeats.check("b", start + 5 * MINUTE);
        repeats.check("c", start + 12 * MINUTE);
        assert_eq!(repeats.0.keys().collect::<Vec<_>>(), ["b", "c"]);
    }

    #[test]
    fn events_keep_only_the_os_rust_and_app_contexts() {
        use sentry::protocol::{Context, DeviceContext, OsContext, RuntimeContext};
        let mut event = Event::default();
        event.contexts.insert("os".into(), Context::Os(Box::new(OsContext { name: Some("Linux".into()), ..Default::default() })));
        event.contexts.insert("rust".into(), Context::Runtime(Box::new(RuntimeContext { name: Some("rustc".into()), ..Default::default() })));
        event.contexts.insert("device".into(), Context::Device(Box::new(DeviceContext { arch: Some("x86_64".into()), model: Some("Laptop 1".into()), ..Default::default() })));
        event.contexts.insert("culture".into(), Context::Other(Default::default()));
        assert_eq!(trimmed(event).contexts.keys().collect::<Vec<_>>(), ["os", "rust"]);
    }
}
