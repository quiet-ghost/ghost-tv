//! The updater in the shell: its worker, notice, settings, palette command and restart.
//! It runs only in shipped builds, and in debug builds given `GHOST_TV_UPDATE_FEED`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::build_info::BuildInfo;
use crate::shell::AppState;
use crate::shell::core::INGEST;
use ghost_kernel::{Builder, CommandEntry, SettingRow, Shell, Slot};
use ghost_update::{Channel, Command, Event, Install, Notice, Policy, Restart, Service, Source, Start, Status, Transport, Version};
use rune::Tx;

// Without its channel's real keys a shipped build could never verify an update (docs/releasing.md).
#[cfg(not(debug_assertions))]
const _: () = assert!(
    matches!(option_env!("GHOST_TV_CHANNEL"), Some(c) if !c.is_empty()) || ghost_update::THIS_BUILD.keys_built_in(),
    "a ghost-tv release build needs its channel's update keys: GHOST_TV_UPDATE_PUBKEY and GHOST_TV_UPDATE_PUBKEY_SPARE for a stable version, GHOST_TV_DEV_PUBKEY and GHOST_TV_DEV_PUBKEY_SPARE for a 0.0.0-dev- version (docs/releasing.md, \"Update signing keys\"); for a local optimised build set GHOST_TV_CHANNEL=dev, as scripts/dev --release does"
);

pub static UPDATE: Slot<Updater> = Slot::new();

/// Up this long (or quit cleanly before), a new version's start counts as clean.
const CONFIRM_AFTER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    Development,
    Headless,
    Smoke,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gate {
    Off(Off),
    On { feed: String, transport: Transport },
}

/// What decides whether this run checks for updates (of the app, or of its tools).
pub struct Run {
    /// A test, or a headless run (`--snap` and the other tooling flags).
    pub headless: bool,
    pub debug_build: bool,
    /// `GHOST_TV_UPDATE_FEED` (`GHOST_TV_TOOLS_LIST` for the tools), read only by debug builds.
    pub feed_override: Option<String>,
    /// A `GHOST_TV_SMOKE*` variable is set.
    pub smoke: bool,
    pub channel: Option<&'static str>,
}

impl Run {
    /// This process, with `override_var` as the debug override.
    pub fn of_process(override_var: &str) -> Self {
        let debug_build = cfg!(debug_assertions);
        Run {
            headless: cfg!(test) || crate::app::headless(),
            debug_build,
            feed_override: debug_build.then(|| std::env::var(override_var).ok()).flatten(),
            smoke: std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("GHOST_TV_SMOKE")),
            channel: crate::channel(),
        }
    }
}

pub fn gate() -> Gate {
    decide(Run::of_process(ghost_update::FEED_OVERRIDE_VAR), &published(BuildInfo::this().updates))
}

/// The address a channel publishes at: its feed, or the pointer to its newest one.
fn published(channel: Channel) -> String {
    match channel.source() {
        Source::Feed(address) | Source::Pointer { pointer: address, .. } => address,
    }
}

/// Where the app looks for updates, as the gate decided: a debug build's test address, else the
/// channel's published ones.
fn source(channel: Channel, address: &str, transport: Transport) -> Source {
    match transport {
        Transport::AllowLoopback => channel.test_source(address),
        Transport::HttpsOnly => channel.source(),
    }
}

/// Only a shipped build (release, no channel) checks the real `url`; the debug override wins
/// over the run's kind, in debug builds only.
pub fn decide(run: Run, url: &str) -> Gate {
    if run.headless {
        return Gate::Off(Off::Headless);
    }
    if run.debug_build {
        return match run.feed_override.filter(|v| !v.trim().is_empty()) {
            Some(feed) => Gate::On { feed: feed.trim().to_owned(), transport: Transport::AllowLoopback },
            None => Gate::Off(Off::Development),
        };
    }
    if run.smoke {
        return Gate::Off(Off::Smoke);
    }
    if run.channel.is_some() {
        return Gate::Off(Off::Development);
    }
    Gate::On { feed: url.to_owned(), transport: Transport::HttpsOnly }
}

fn running() -> Option<Version> {
    Version::parse(env!("CARGO_PKG_VERSION")).ok()
}

/// Found by `startup`, used by `setup` once the window exists.
struct Started {
    feed: String,
    transport: Transport,
    install: Install,
    start: Start,
}

static STARTED: std::sync::OnceLock<Started> = std::sync::OnceLock::new();

/// An update's trial is open: set at its start, cleared before it's confirmed, so nothing written
/// later (a panic, a frame) can bring a confirmed trial back.
static TRIAL_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The trial's first drawn frame was recorded.
static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The UI thread: a panic there ends the app (rune doesn't catch them); one elsewhere may be
/// survived (a worker thread's), so it says nothing about the new version.
static MAIN: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();

fn close_trial() {
    TRIAL_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// An update is on trial: this version hasn't yet counted as starting cleanly.
pub fn on_trial() -> bool {
    TRIAL_OPEN.load(std::sync::atomic::Ordering::SeqCst)
}

/// First thing in `main`: may exit, starting the previous version instead of a failed update.
pub fn startup() {
    let Gate::On { feed, transport } = gate() else { return };
    let Some(running) = running() else { return };
    let install = Install::detect();
    if let Install::Manual(m) = &install {
        eprintln!("ghost-tv: this copy can't update itself ({}).", m.reason());
    }
    let start = install.start(&running);
    if let Start::Trial { .. } = &start {
        MAIN.set(std::thread::current().id()).ok();
        TRIAL_OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
        // A panic that ends the new version during its trial takes it back at the next start.
        let trial = install.clone();
        let next = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if panic_counts(TRIAL_OPEN.load(std::sync::atomic::Ordering::SeqCst), MAIN.get() == Some(&std::thread::current().id())) {
                trial.crashed();
            }
            next(info);
        }));
    }
    if let Start::RollingBack { bad, back_to, relaunch } = &start {
        eprintln!("ghost-tv: {bad} didn't start cleanly last time; going back to {back_to}.");
        if let Some(path) = relaunch
            && let Err(e) = relaunch_with(path)
        {
            eprintln!("ghost-tv: couldn't start {back_to} ({e}); start ghost-tv again.");
        }
        std::process::exit(0);
    }
    STARTED.set(Started { feed, transport, install, start }).ok();
}

/// What starts this app again: the AppImage it runs from, else its executable. `APPIMAGE` alone doesn't say: a
/// terminal that is one hands its own on.
fn app_to_start(exe: PathBuf, appimage: Option<PathBuf>, appdir: Option<PathBuf>) -> PathBuf {
    match (appimage, appdir) {
        (Some(image), Some(mounted)) if image.is_absolute() && exe.starts_with(&mounted) => image,
        _ => exe,
    }
}

/// Starts this version again, which waits for this process to exit.
fn start_again() {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let started = match std::env::current_exe() {
        Ok(exe) => relaunch_with(&app_to_start(exe, var("APPIMAGE"), var("APPDIR"))).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = started {
        eprintln!("ghost-tv: couldn't start again ({e}); start ghost-tv yourself.");
    }
}

fn relaunch_with(path: &std::path::Path) -> Result<(), ghost_update::UpdateError> {
    relaunch().spawn(path)
}

/// `RUNE_RELAUNCH_AFTER` makes the new process wait for this one to exit, so it finds the
/// settings saved and the window gone.
fn relaunch() -> ghost_update::install::Relaunch {
    let (mut env, env_remove) = ghost_update::appimage::relaunch_env(std::env::vars_os());
    env.push((OsString::from("RUNE_RELAUNCH_AFTER"), OsString::from(std::process::id().to_string())));
    ghost_update::install::Relaunch { env, env_remove, ..ghost_update::install::Relaunch::this_process() }
}

pub struct Updater {
    pub status: Status,
    service: Option<Service>,
    gate: Gate,
    manual: Option<ghost_update::Manual>,
    restart: Option<Restart>,
    restarting: bool,
    /// Set on an update's first start; confirmed after [`CONFIRM_AFTER`].
    trial: Option<Instant>,
    running: Option<Version>,
    /// This process's build; scenes and tests show another's.
    build: BuildInfo,
}

impl Default for Updater {
    fn default() -> Self {
        Self { status: Status::new(None), service: None, gate: gate(), manual: None, restart: None, restarting: false, trial: None, running: running(), build: BuildInfo::this() }
    }
}

fn updater(s: &Shell) -> &Updater {
    s.slots.get(&UPDATE)
}

fn updater_mut(s: &mut Shell) -> &mut Updater {
    s.slots.get_mut(&UPDATE)
}

pub fn build_info(s: &Shell) -> BuildInfo {
    updater(s).build
}

/// Scenes and tests only: show what another build would.
pub fn show_as(s: &mut Shell, build: BuildInfo) {
    updater_mut(s).build = build;
}

/// Whether this build installs updates by itself: dev builds have a choice of their own.
pub fn auto_on(s: &Shell) -> bool {
    let settings = &s.app().settings;
    match updater(s).build.updates {
        Channel::Stable => settings.auto_update,
        Channel::Dev => settings.auto_update_dev,
    }
}

fn policy(s: &Shell) -> Policy {
    Policy { check: s.app().settings.check_updates, auto: auto_on(s) }
}

pub fn register(b: &mut Builder) {
    b.slot(&UPDATE);
    b.setup("update.start", |s, waker| setup(s, &waker));
    b.schedule(INGEST, "shell.update", poll);
    rows(b);
    b.command(
        CommandEntry::new("checkupdates", "Check for updates", 830, |s, _| check_now(s))
            .keywords("update updates upgrade version new release download install")
            .icon(&ghost_ui::icons::REFRESH)
            .featured(|_| false),
    );
}

fn setup(s: &mut Shell, waker: &rune::Waker) {
    let Some(started) = STARTED.get() else { return };
    let policy = policy(s);
    let u = updater_mut(s);
    let Some(running) = u.running.clone() else { return };
    let channel = u.build.updates;
    let store = ghost_update::state::Store::new(crate::settings::folders().1.join("update.json"));
    u.status = Status::new(store.load().last_check());
    u.status.started(&started.start, &running);
    u.manual = match &started.install {
        Install::Manual(m) => Some(m.clone()),
        Install::AppImage(_) | Install::Folder(_) => None,
    };
    let keys = match ghost_update::Keys::built_in(channel) {
        Ok(keys) => keys,
        Err(e) => {
            u.status.notice = Notice::Failed { message: format!("Updates are off: {e}.") };
            return;
        }
    };
    let config = ghost_update::Config {
        source: source(channel, &started.feed, started.transport),
        transport: started.transport,
        keys,
        running,
        target: ghost_update::feed::target_name(),
        install: started.install.clone(),
        store,
        policy,
        probe: ghost_update::appimage::answers,
        first_check: ghost_update::service::FIRST_CHECK,
        interval: channel.interval(),
    };
    let waker = waker.clone();
    let service = Service::start(config, move || waker());
    match &started.start {
        Start::RolledBack { bad } => service.send(Command::Refuse(bad.clone())),
        Start::NoAnswer { version } => service.send(Command::NoAnswer(version.clone())),
        Start::Trial { .. } => u.trial = Some(Instant::now()),
        Start::Normal | Start::RollingBack { .. } | Start::ApplyFailed { .. } => {}
    }
    u.service = Some(service);
}

fn poll(s: &mut Shell, _: f64, tx: &mut Tx) -> bool {
    let u = updater_mut(s);
    let events = u.service.as_ref().map(Service::events).unwrap_or_default();
    let changed = !events.is_empty();
    let mut said = Vec::new();
    for event in &events {
        if let Event::Ready { restart, .. } = event {
            u.restart = Some(restart.clone());
        }
        if let Some(running) = &u.running
            && let Some(line) = u.status.on(event, running)
        {
            said.push(line);
        }
    }
    if let Some(since) = u.trial {
        let up = since.elapsed();
        if up >= CONFIRM_AFTER {
            u.trial = None;
            close_trial();
            if let Some(service) = &u.service {
                service.send(Command::Confirm);
            }
        } else {
            tx.wake_after(CONFIRM_AFTER - up);
        }
    }
    for line in said {
        s.app_mut().show_toast(line);
    }
    // Test builds only, as `GHOST_TV_UPDATE_TEST_PANIC` in `drawn`: the update check presses the
    // notice's Restart. Not compiled into a release build.
    #[cfg(debug_assertions)]
    if ready(s) && !updater(s).restarting && std::env::var_os("GHOST_TV_UPDATE_TEST_RESTART").is_some() {
        restart(s, tx);
    }
    changed
}

pub fn check_now(s: &mut Shell) {
    let why = match (&updater(s).gate, &updater(s).service) {
        (_, Some(service)) => {
            service.send(Command::Check { manual: true });
            return;
        }
        (Gate::Off(Off::Development), _) => "Updates are off in development builds.",
        (Gate::Off(_), _) | (Gate::On { .. }, None) => "Updates are off in this run.",
    };
    s.app_mut().show_toast(why);
}

pub fn install(s: &mut Shell) {
    let u = updater(s);
    if let Some(Notice::Available { link: Some(link), .. }) = u.status.shown() {
        ghost_module_twitch::open_url(link);
        return;
    }
    if let Some(service) = &u.service {
        service.send(Command::Install);
    }
}

/// Quits and starts again: the update that's ready, else this version.
pub fn restart(s: &mut Shell, tx: &mut Tx) {
    crate::settings::save_before_restart(&s.app().settings);
    updater_mut(s).restarting = true;
    tx.quit();
}

pub fn dismiss(s: &mut Shell) {
    updater_mut(s).status.dismiss();
}

/// Windows swaps the folders only once this process has exited, so a staged update finishes here.
pub fn quit(s: &mut Shell) {
    let u = updater_mut(s);
    // A new version quitting normally started cleanly, however soon: closed by the person, or a
    // Windows logoff or shutdown, which rune passes on as a quit (WM_QUERYENDSESSION/WM_ENDSESSION).
    if u.trial.take().is_some() {
        close_trial();
        if let Some(started) = STARTED.get()
            && let Some(running) = &u.running
            && let Err(e) = started.install.confirm(running)
        {
            eprintln!("ghost-tv: couldn't record that this version started cleanly ({e}); the next start tries again.");
        }
    }
    let restarting = std::mem::take(&mut u.restarting);
    let Some(restart) = u.restart.take() else {
        if restarting {
            start_again();
        }
        return;
    };
    let relaunch = restarting.then(relaunch);
    if let Err(e) = restart.run(relaunch.as_ref()) {
        eprintln!("ghost-tv: the update couldn't finish at quit ({e}); this version still works, and the next check offers it again.");
    }
}

/// Whether a panic means the new version failed its trial: only while the trial is open, and only
/// one on the UI thread, which ends the app.
fn panic_counts(trial_open: bool, on_main_thread: bool) -> bool {
    trial_open && on_main_thread
}

/// A frame was drawn (encoded and submitted): the first one during a trial records that the new
/// version's window works, after which only a recorded failure takes it back.
pub fn drawn() {
    use std::sync::atomic::Ordering;
    if !TRIAL_OPEN.load(Ordering::SeqCst) || SHOWN.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(started) = STARTED.get() {
        started.install.shown();
    }
    // Test builds only (debug assertions, which a shipped build never has): the update check's
    // panic case. Not compiled into a release build.
    #[cfg(debug_assertions)]
    if std::env::var_os("GHOST_TV_UPDATE_TEST_PANIC").is_some() {
        panic!("GHOST_TV_UPDATE_TEST_PANIC: a panic on the UI thread during the update's trial");
    }
}

pub fn status(s: &Shell) -> &Status {
    &updater(s).status
}

pub fn running_version(s: &Shell) -> String {
    updater(s).build.short()
}

fn describe(s: &Shell) -> String {
    let u = updater(s);
    match (&u.gate, &u.manual) {
        (Gate::Off(Off::Development), _) => return "Off in development builds".into(),
        (Gate::Off(_), _) => return "Off in this run".into(),
        (Gate::On { .. }, Some(m)) => {
            let found = match &u.status.notice {
                Notice::Available { version, .. } => format!("Version {} available · ", version.short()),
                _ => String::new(),
            };
            return format!("{found}This copy can't update itself ({}): new versions are at {}", m.reason(), u.build.updates.releases_url());
        }
        (Gate::On { .. }, None) => {}
    }
    if u.status.checking {
        return "Checking\u{2026}".into();
    }
    let checked = u.status.last_check.map(|at| {
        let then = at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        crate::shell::palette::ago(media_core::now_ms(), then).to_lowercase()
    });
    match (&u.status.notice, checked) {
        (Notice::Available { version, .. }, _) => format!("Version {} available", version.short()),
        (Notice::Downloading { version, percent }, _) => format!("Downloading version {} · {percent}%", version.short()),
        (Notice::Ready { version }, _) => format!("Version {} ready · restart to use it", version.short()),
        (Notice::Failed { message }, _) => message.clone(),
        (Notice::RolledBack { bad }, _) => format!("Version {} didn't start properly, so this one came back", bad.short()),
        (Notice::None, Some(ago)) => format!("Up to date · checked {ago}"),
        (Notice::None, None) => "Not checked yet".into(),
    }
}

pub fn toggle_check(s: &mut Shell) {
    let app = s.app_mut();
    app.settings.check_updates = !app.settings.check_updates;
    app.store.settings_changed();
    send_policy(s);
}

pub fn toggle_auto(s: &mut Shell) {
    let (channel, on) = (updater(s).build.updates, !auto_on(s));
    let app = s.app_mut();
    match channel {
        Channel::Stable => app.settings.auto_update = on,
        Channel::Dev => app.settings.auto_update_dev = on,
    }
    app.store.settings_changed();
    send_policy(s);
}

fn send_policy(s: &mut Shell) {
    let policy = policy(s);
    if let Some(service) = &updater(s).service {
        service.send(Command::Policy(policy));
    }
}

pub fn active(s: &Shell) -> bool {
    updater(s).service.is_some()
}

pub fn ready(s: &Shell) -> bool {
    updater(s).restart.is_some()
}

const CHECK: &str = "Looks for a new version 10 seconds after ghost-tv starts and every 6 hours, and says when there is one.";
const CHECK_DEV: &str = "Looks for a new dev build 10 seconds after ghost-tv starts and every 30 minutes, and says when there is one.";
const AUTO: &str = "Downloads, checks and installs new versions in the background; they start the next time ghost-tv does. Off: ghost-tv asks first.";
const AUTO_DEV: &str = "Downloads, checks and installs new dev builds in the background; they start the next time ghost-tv does. Off: ghost-tv asks first.";

fn check_words(s: &Shell) -> String {
    match updater(s).build.updates {
        Channel::Stable => CHECK,
        Channel::Dev => CHECK_DEV,
    }
    .to_owned()
}

fn auto_words(s: &Shell) -> String {
    match updater(s).build.updates {
        Channel::Stable => AUTO,
        Channel::Dev => AUTO_DEV,
    }
    .to_owned()
}

fn rows(b: &mut Builder) {
    use crate::ui::settings::on_off;
    use crate::ui::update as controls;
    b.settings_section(ghost_kernel::SettingsSection {
        id: "updates",
        page: "general",
        order: 20,
        title: "Updates",
        heading: Some("Updates"),
        keywords: "update updates version new release upgrade",
        body: ghost_kernel::SectionBody::Rows,
    });
    b.setting(
        SettingRow::new("update-status", "updates", 0, "ghost-tv", "Whether a new version is out, and when ghost-tv last looked.", "update updates check version release upgrade status")
            .describe(describe)
            .control(controls::status_button),
    )
    .setting(
        SettingRow::new(
            "check-updates",
            "updates",
            10,
            "Check for updates",
            CHECK,
            "update updates version new release upgrade",
        )
        .describe(check_words)
        .detail(|s| on_off(s.app().settings.check_updates))
        .apply(|s, _| toggle_check(s))
        .control(controls::check_switch),
    )
    .setting(
        SettingRow::new(
            "auto-update",
            "updates",
            20,
            "Update ghost-tv automatically",
            AUTO,
            "update updates automatic auto install background upgrade",
        )
        .describe(auto_words)
        .detail(|s| on_off(auto_on(s)))
        .apply(|s, _| toggle_auto(s))
        .control(controls::auto_switch),
    );
}

pub fn scene_available(s: &mut Shell) {
    crate::app::scene_grid(s.app_mut());
    if let Ok(version) = Version::parse("0.2.0") {
        updater_mut(s).status.notice = Notice::Available { version, link: None };
    }
}

pub fn scene_ready(s: &mut Shell) {
    crate::app::scene_grid(s.app_mut());
    if let Ok(version) = Version::parse("0.2.0") {
        updater_mut(s).status.notice = Notice::Ready { version };
    }
}

pub fn scene_settings(s: &mut Shell) {
    crate::app::scene_grid(s.app_mut());
    crate::shell::settings::open(s.app_mut());
    crate::shell::settings::show(s.app_mut(), "general");
    let u = updater_mut(s);
    u.gate = Gate::On { feed: published(u.build.updates), transport: Transport::HttpsOnly };
    if let Ok(version) = Version::parse("0.2.0") {
        u.status.notice = Notice::Available { version, link: None };
    }
}

/// A shipped dev-channel build, for the scenes that show one.
fn show_as_dev(s: &mut Shell, version: &'static str) {
    show_as(s, BuildInfo::of(version, None, Some("fix(player): Twitch streams use much less CPU and GPU (#32)")));
}

pub fn scene_ready_dev(s: &mut Shell) {
    crate::app::scene_grid(s.app_mut());
    show_as_dev(s, "0.0.0-dev-33");
    updater_mut(s).status.notice = Notice::Ready { version: Version::dev(34) };
}

pub fn scene_about_dev(s: &mut Shell) {
    crate::app::settings::about_dark(s.app_mut());
    show_as_dev(s, "0.0.0-dev-34");
}

#[cfg(test)]
mod tests {
    use super::*;

    // Linux's paths, and only Linux has AppImages.
    #[cfg(not(windows))]
    #[test]
    fn a_restart_starts_the_appimage_only_when_this_app_runs_from_it() {
        let path = |p: &str| Some(PathBuf::from(p));
        let packed = PathBuf::from("/tmp/.mount_ghost1/usr/bin/ghost-tv");
        assert_eq!(app_to_start(packed.clone(), path("/apps/ghost-tv.AppImage"), path("/tmp/.mount_ghost1")), PathBuf::from("/apps/ghost-tv.AppImage"));
        let plain = PathBuf::from("/usr/bin/ghost-tv");
        assert_eq!(app_to_start(plain.clone(), path("/apps/terminal.AppImage"), path("/tmp/.mount_term1")), plain, "a terminal's");
        assert_eq!(app_to_start(plain.clone(), None, None), plain);
        assert_eq!(app_to_start(packed.clone(), None, path("/tmp/.mount_ghost1")), packed);
    }

    #[test]
    fn only_a_panic_that_ends_the_app_during_its_trial_counts() {
        assert!(panic_counts(true, true), "the UI thread's, while the trial is open");
        assert!(!panic_counts(true, false), "a worker thread's may be survived");
        assert!(!panic_counts(false, true), "after the confirmation (or before any trial)");
    }

    #[test]
    fn a_panic_after_the_confirmation_leaves_no_trial() {
        use ghost_update::marker::{self, Marker, Stage};
        let dir = std::env::temp_dir().join(format!("ghost-tv-trial-{}", std::process::id()));
        let root = dir.join("ghost-tv");
        std::fs::create_dir_all(&root).unwrap();
        let folder = ghost_update::folder::Folder::new(root);
        let install = Install::Folder(folder.clone());
        let started = Marker { from: "0.1.0".into(), to: "0.2.0".into(), previous: dir.join(".ghost-tv.old-1"), stage: Stage::Started };
        marker::write(&folder.marker(), &started).unwrap();
        // The order quit and the 10 s timer use: close the trial, then confirm. A panic hook that
        // runs at any point after the close does nothing; one that raced it writes only while the
        // marker is there, and the confirmation removes it after.
        let open = std::sync::atomic::AtomicBool::new(true);
        open.store(false, std::sync::atomic::Ordering::SeqCst);
        if panic_counts(open.load(std::sync::atomic::Ordering::SeqCst), true) {
            install.crashed();
        }
        install.crashed();
        install.confirm(&Version::parse("0.2.0").unwrap()).unwrap();
        install.crashed();
        install.shown();
        assert!(!folder.marker().exists(), "nothing brings the confirmed trial back");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tests_never_update() {
        assert_eq!(gate(), Gate::Off(Off::Headless));
    }

    #[test]
    fn only_a_shipped_build_checks_the_real_feed() {
        let shipped = || Run { headless: false, debug_build: false, feed_override: None, smoke: false, channel: None };
        let url = published(Channel::Stable);
        let real = Gate::On { feed: url.clone(), transport: Transport::HttpsOnly };
        assert_eq!(decide(shipped(), &url), real);
        let feed = Some("http://127.0.0.1:8000/stable.json".to_owned());
        assert_eq!(decide(Run { feed_override: feed.clone(), ..shipped() }, &url), real, "a release build ignores GHOST_TV_UPDATE_FEED");
        assert_eq!(decide(Run { headless: true, ..shipped() }, &url), Gate::Off(Off::Headless));
        assert_eq!(decide(Run { smoke: true, ..shipped() }, &url), Gate::Off(Off::Smoke));
        assert_eq!(decide(Run { channel: Some("dev"), ..shipped() }, &url), Gate::Off(Off::Development), "scripts/dev --release");
        assert_eq!(decide(Run { channel: Some("dry-run"), ..shipped() }, &url), Gate::Off(Off::Development));
        let debug = || Run { debug_build: true, channel: Some("dev"), ..shipped() };
        assert_eq!(decide(debug(), &url), Gate::Off(Off::Development));
        assert_eq!(decide(Run { feed_override: Some(" \n".into()), ..debug() }, &url), Gate::Off(Off::Development), "blank counts as unset");
        assert_eq!(
            decide(Run { feed_override: feed, ..debug() }, &url),
            Gate::On { feed: "http://127.0.0.1:8000/stable.json".into(), transport: Transport::AllowLoopback },
            "a debug build checks a test feed"
        );
        assert_eq!(decide(Run { headless: true, ..debug() }, &url), Gate::Off(Off::Headless), "headless wins over the override");
    }

    fn shell_of(version: &'static str) -> Shell {
        let mut s = crate::shell::build(crate::app::App::new(), true);
        show_as(&mut s, BuildInfo::of(version, None, None));
        s
    }

    fn said(s: &Shell, row: &str) -> Option<String> {
        s.kernel.row(row).and_then(|r| r.describe).map(|f| f(s))
    }

    #[test]
    fn a_dev_channel_build_is_shipped_and_looks_at_the_dev_channel() {
        let build = BuildInfo::of("0.0.0-dev-34", crate::build_info::channel_for(None, false), None);
        let address = published(build.updates);
        let run = Run { headless: false, debug_build: false, feed_override: None, smoke: false, channel: build.channel };
        assert_eq!(decide(run, &address), Gate::On { feed: address.clone(), transport: Transport::HttpsOnly }, "the gate the tools updater shares");
        assert_eq!(source(build.updates, &address, Transport::HttpsOnly), Channel::Dev.source());
        assert_ne!(Channel::Dev.source(), Channel::Stable.source());
        let test = "http://127.0.0.1:8000";
        assert_eq!(source(Channel::Dev, test, Transport::AllowLoopback), Channel::Dev.test_source(test));
    }

    #[test]
    fn each_channel_has_its_own_automatic_choice() {
        let mut s = shell_of("0.0.0-dev-34");
        assert_eq!(policy(&s), Policy { check: true, auto: true }, "dev builds download by themselves");
        toggle_auto(&mut s);
        assert!(!s.app().settings.auto_update_dev && !s.app().settings.auto_update);
        assert_eq!(policy(&s), Policy { check: true, auto: false });
        show_as(&mut s, BuildInfo::of("0.1.0", None, None));
        toggle_auto(&mut s);
        assert!(s.app().settings.auto_update && !s.app().settings.auto_update_dev, "only the stable choice");
        assert_eq!(policy(&s), Policy { check: true, auto: true });
    }

    #[test]
    fn a_dev_build_says_what_it_looks_for() {
        let stable = shell_of("0.1.0");
        for row in ["check-updates", "auto-update"] {
            assert_eq!(said(&stable, row).as_deref(), stable.kernel.row(row).map(|r| r.description), "{row}");
        }
        let mut s = shell_of("0.0.0-dev-34");
        assert_eq!(said(&s, "check-updates").as_deref(), Some("Looks for a new dev build 10 seconds after ghost-tv starts and every 30 minutes, and says when there is one."));
        assert_eq!(said(&s, "auto-update").as_deref(), Some("Downloads, checks and installs new dev builds in the background; they start the next time ghost-tv does. Off: ghost-tv asks first."));
        assert_eq!(running_version(&s), "dev-34");
        let u = updater_mut(&mut s);
        u.gate = Gate::On { feed: published(Channel::Dev), transport: Transport::HttpsOnly };
        u.status.notice = Notice::Available { version: Version::dev(35), link: None };
        assert_eq!(describe(&s), "Version dev-35 available");
        updater_mut(&mut s).manual = Some(ghost_update::Manual::NotPackaged);
        let manual = describe(&s);
        assert!(manual.starts_with("Version dev-35 available · This copy can't update itself"), "{manual}");
        assert!(manual.ends_with(&format!("new versions are at {}", Channel::Dev.releases_url())), "{manual}");
    }

    #[test]
    fn the_settings_and_the_palette_have_updates() {
        let mut s = shell_of("0.1.0");
        for row in ["check-updates", "auto-update", "update-status"] {
            assert_eq!(s.kernel.row(row).map(|r| r.section), Some("updates"), "{row} is in General › Updates");
            assert!(s.kernel.row(row).is_some(), "{row}");
        }
        assert!(s.kernel.command("checkupdates").is_some());
        assert!(s.app().settings.check_updates && !s.app().settings.auto_update, "checks on, automatic updates off");
        toggle_auto(&mut s);
        assert!(s.app().settings.auto_update);
        // No worker in tests: asking says why instead.
        check_now(&mut s);
        assert_eq!(s.app().toast.as_ref().map(|t| t.0.as_str()), Some("Updates are off in this run."));
        assert_eq!(describe(&s), "Off in this run");
        assert!(s.kernel.rows().iter().filter(|r| r.section == "about").all(|r| !r.keywords.contains("update")), "nothing about updates on About");
    }
}
