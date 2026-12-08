//! The applier: `ghost-tv.exe --apply-update …`, run from a copy in
//! `.<folder>.updates\helper-<pid>\` once the app has exited. It takes no paths: the install is the
//! folder its copy sits beside, and it acts only on what that install's records say (the staged
//! update's, with the token it was started with; or the trial marker, for a roll-back).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Folder, HELPER_DIR, HELPER_FLAG, Manifest, Swapped, Tries, is_link};
use crate::error::UpdateError;
use crate::install::Relaunch;
use crate::install_mark;
use crate::marker::{self, Marker, Note, Stage};
use crate::version::Version;

/// How long the closing app gets to exit before the update gives up.
const EXIT_WAIT: Duration = Duration::from_secs(60);
/// A new version that fails within this long of the applier starting it is rolled back at once.
/// Shorter than the app's own confirmation (10 s), so the applier's copy is gone by then.
const WATCH: Duration = Duration::from_secs(8);
/// `--version` answers before anything else in the app's `main`, in well under a second; what can
/// hold it is a virus scan of the brand-new exe (Defender, SmartScreen), which can take tens of
/// seconds on a slow disk. The app has quit, so nobody waits on this unless they asked to Restart.
/// Past it the update is taken back, but offered again ([`Probe::TimedOut`]).
pub const PROBE_WAIT: Duration = Duration::from_secs(60);

/// Why the new exe didn't answer `--version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// Still running at [`PROBE_WAIT`] (ended then): maybe only slow, so it's offered again.
    TimedOut(String),
    /// It couldn't start, exited with an error or named another version: it's broken here.
    Failed(String),
}

impl std::fmt::Display for Probe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Probe::TimedOut(why) | Probe::Failed(why) => f.write_str(why),
        }
    }
}

/// What the app's `main` hands the applier.
///
/// The applier doesn't take the app's single-instance name: a launch that reached a process
/// holding it without running the app would be started again as that process's exe, the
/// applier's copy. Another ghost-tv running from the install holds its files open, so the folder
/// can't be renamed: that's how the swap finds it, retries, and gives up with nothing changed.
pub struct Host<'a> {
    /// This exe's version: the staged update it applies must be this one.
    pub version: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperArgs {
    pub job: Job,
    /// The app that started the applier, which must exit first.
    pub wait: u32,
    /// Start the app afterwards, in this folder with these arguments.
    pub relaunch: Option<(PathBuf, Vec<OsString>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Update { from: Version, to: Version, token: String },
    RollBack { bad: Version },
}

impl HelperArgs {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let mut it = args.into_iter();
        let job = it.next()?.into_string().ok()?;
        let (mut from, mut to, mut token, mut bad) = (None, None, None, None);
        let (mut wait, mut cwd, mut relaunch, mut rest) = (None, None, false, Vec::new());
        while let Some(flag) = it.next() {
            let mut value = || it.next();
            match flag.to_str()? {
                "--from" => from = Some(Version::parse(value()?.to_str()?).ok()?),
                "--to" => to = Some(Version::parse(value()?.to_str()?).ok()?),
                "--token" => token = Some(value()?.into_string().ok()?).filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_hexdigit())),
                "--bad" => bad = Some(Version::parse(value()?.to_str()?).ok()?),
                "--wait" => wait = value()?.to_str()?.parse().ok(),
                "--cwd" => cwd = Some(PathBuf::from(value()?)),
                "--relaunch" => relaunch = true,
                "--" => {
                    rest = it.by_ref().collect();
                    break;
                }
                _ => return None,
            }
        }
        let job = match job.as_str() {
            "update" => Job::Update { from: from?, to: to?, token: token? },
            "roll-back" => Job::RollBack { bad: bad? },
            _ => return None,
        };
        let relaunch = relaunch.then(|| (cwd.unwrap_or_default(), rest));
        Some(Self { job, wait: wait?, relaunch })
    }
}

impl Folder {
    /// The install an applier's copy at `exe` serves: `<parent>\.<name>.updates\helper-<pid>\ghost-tv.exe`
    /// serves `<parent>\<name>`.
    pub fn of_helper(exe: &Path) -> Option<Folder> {
        let helper = exe.parent()?;
        if !exe.file_name()?.to_str()?.eq_ignore_ascii_case(super::EXE) {
            return None;
        }
        let pid = helper.file_name()?.to_str()?.strip_prefix(HELPER_DIR)?;
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let updates = helper.parent()?;
        let name = updates.file_name()?.to_str()?.strip_prefix('.')?.strip_suffix(&format!(".{}", super::BESIDE[1]))?;
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            return None;
        }
        Some(Folder::new(updates.parent()?.join(name)))
    }
}

/// How a run ended. The process exits with [`Outcome::code`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied(Swapped),
    /// Not this applier's to do: nothing was touched.
    Refused(String),
    /// The install is as it was; the next start says why.
    Unchanged(String),
    /// The new version failed to start, and the previous one is back.
    RolledBack(String),
    /// A swap failed halfway and couldn't be undone: the install folder is missing, both versions
    /// are beside it, and the message says where. Running the setup again repairs it.
    Broken(String),
}

impl Outcome {
    pub fn code(&self) -> i32 {
        match self {
            Outcome::Applied(_) => 0,
            Outcome::Unchanged(_) | Outcome::RolledBack(_) | Outcome::Broken(_) => 1,
            Outcome::Refused(_) => 2,
        }
    }
}

/// How a started app did in its first moments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launched {
    /// Still running, or exited without an error.
    Fine,
    Failed(String),
}

/// What the applier asks of the system, apart from the files it moves: tests stand in for it.
pub trait Effects {
    /// True once `pid` has exited, waiting a bounded time.
    fn wait_for_exit(&self, pid: u32) -> bool;
    /// The user's profile folder, as the system names it.
    fn profile(&self) -> Option<PathBuf>;
    /// Runs `exe --version` and waits for it (it's gone when this returns): `Err` says why it
    /// isn't `version` answering.
    fn probe(&self, exe: &Path, version: &Version) -> Result<(), Probe>;
    fn swap(&self, folder: &Folder, incoming: &Path, aside: &Path) -> Result<Swapped, UpdateError>;
    /// The uninstall entry's `DisplayVersion`, if the entry names `root`; `Ok(false)` when none does.
    fn set_version(&self, root: &Path, version: &Version) -> Result<bool, String>;
    /// Starts `exe`, watching it for a moment when `watch`.
    fn launch(&self, exe: &Path, relaunch: &Relaunch, watch: bool) -> Result<Launched, UpdateError>;
}

/// The real system.
pub struct System {
    pub tries: Tries,
    pub probe_wait: Duration,
}

/// Whether `said`, what `--version` printed, is `ghost-tv <version>` (a channel may follow).
fn answers(said: &str, version: &Version) -> Result<(), String> {
    let line = said.trim();
    let named = line.strip_prefix("ghost-tv ").and_then(|rest| rest.split_whitespace().next()).and_then(|v| Version::parse(v).ok());
    match named {
        Some(v) if v.precedence(version) == std::cmp::Ordering::Equal => Ok(()),
        _ => Err(format!("--version printed {line:?}, not ghost-tv {version}")),
    }
}

impl Effects for System {
    fn wait_for_exit(&self, pid: u32) -> bool {
        ghost_sys::wait_for_exit(pid, EXIT_WAIT)
    }

    fn profile(&self) -> Option<PathBuf> {
        ghost_sys::profile_dir()
    }

    fn probe(&self, exe: &Path, version: &Version) -> Result<(), Probe> {
        use std::io::Read as _;
        use std::process::Stdio;
        let mut command = std::process::Command::new(exe);
        command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        // No console window flashes for a console build; a GUI build shows none anyway.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|e| Probe::Failed(format!("it couldn't be started ({e})")))?;
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() < self.probe_wait => std::thread::sleep(Duration::from_millis(50)),
                result => {
                    // Ended before the rollback, so it holds nothing in the folder.
                    child.kill().ok();
                    child.wait().ok();
                    return Err(match result {
                        Err(e) => Probe::Failed(format!("it couldn't be watched ({e})")),
                        _ => Probe::TimedOut(format!("it didn't answer --version within {} s", self.probe_wait.as_secs())),
                    });
                }
            }
        };
        let mut said = String::new();
        if let Some(mut out) = child.stdout.take() {
            out.read_to_string(&mut said).ok();
        }
        if !status.success() {
            return Err(Probe::Failed(format!("--version failed ({status})")));
        }
        answers(&said, version).map_err(Probe::Failed)
    }

    fn swap(&self, folder: &Folder, incoming: &Path, aside: &Path) -> Result<Swapped, UpdateError> {
        folder.swap_in(incoming, aside, self.tries)
    }

    fn set_version(&self, root: &Path, version: &Version) -> Result<bool, String> {
        set_display_version(root, version)
    }

    fn launch(&self, exe: &Path, relaunch: &Relaunch, watch: bool) -> Result<Launched, UpdateError> {
        let mut child = relaunch.spawn_child(exe)?;
        if !watch {
            return Ok(Launched::Fine);
        }
        let started = Instant::now();
        while started.elapsed() < WATCH {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(Launched::Fine),
                Ok(Some(status)) => return Ok(Launched::Failed(format!("it exited at once ({status})"))),
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => return Ok(Launched::Fine),
            }
        }
        Ok(Launched::Fine)
    }
}

#[cfg(windows)]
fn set_display_version(root: &Path, version: &Version) -> Result<bool, String> {
    use windows_registry::CURRENT_USER;
    let name = install_mark::uninstall_key();
    let Ok(key) = CURRENT_USER.options().read().write().open(&name) else { return Ok(false) };
    let location = key.get_string("InstallLocation").unwrap_or_default();
    if location.is_empty() || !same_folder(Path::new(&location), root) {
        return Ok(false);
    }
    key.set_string("DisplayVersion", version.to_string()).map(|()| true).map_err(|e| format!("HKCU\\{name} DisplayVersion: {e}"))
}

#[cfg(not(windows))]
fn set_display_version(_root: &Path, _version: &Version) -> Result<bool, String> {
    Ok(false)
}

/// Whether two names are the same folder: compared resolved where they exist, else as Windows
/// compares names (case, separators, a trailing separator).
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    let key = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let text = p.to_string_lossy().replace('/', "\\").to_lowercase();
        let text = text.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(text);
        text.trim_end_matches('\\').to_owned()
    };
    key(a) == key(b)
}

/// Call first thing in `main`: an applier does its job and exits.
pub fn run_helper_if_asked(host: &Host<'_>) {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|a| a == HELPER_FLAG) {
        return;
    }
    let folder = std::env::current_exe().ok().and_then(|exe| Folder::of_helper(&exe));
    let code = match (HelperArgs::parse(args), folder) {
        (Some(parsed), Some(folder)) => run(&folder, &parsed, host.version, &System { tries: Tries::HELPER, probe_wait: PROBE_WAIT }).code(),
        _ => 2,
    };
    std::process::exit(code);
}

/// The whole run. Every path out leaves the install whole: the new version, or the previous one.
pub fn run(folder: &Folder, args: &HelperArgs, version: &str, effects: &dyn Effects) -> Outcome {
    let log = Log(folder.log_path());
    let paired = Version::parse(version).map_err(|e| e.to_string()).and_then(|v| pair(folder, args, &v, effects.profile().as_deref()));
    let job = match paired {
        Ok(job) => job,
        Err(why) => {
            log.line(&format!("refused: {why}; nothing was changed"));
            return Outcome::Refused(why);
        }
    };
    let relaunch = args.relaunch.as_ref().map(|(cwd, rest)| Relaunch { args: rest.clone(), cwd: cwd.clone(), env: Vec::new(), env_remove: Vec::new() });
    match job {
        Paired::Update { from, to } => update(folder, &from, &to, args.wait, relaunch.as_ref(), effects, &log),
        Paired::RollBack { previous, bad, back_to } => {
            log.line(&format!("{bad} didn't start cleanly; putting {back_to} back from {} once process {} has exited", previous.display(), args.wait));
            if !effects.wait_for_exit(args.wait) {
                return Outcome::Unchanged(log.failed(&format!("ghost-tv {bad} was still running a minute later")));
            }
            roll_back(folder, &previous, &bad, &back_to, relaunch.as_ref(), effects, &log)
        }
    }
}

enum Paired {
    Update { from: Version, to: Version },
    RollBack { previous: PathBuf, bad: Version, back_to: Version },
}

/// Whether this applier, at this version, may act on `folder`: it must be a ghost-tv install, and
/// its records must name this update: the staged update's (this install, these versions, this
/// token), or a trial of `bad` whose previous version is this one.
fn pair(folder: &Folder, args: &HelperArgs, version: &Version, profile: Option<&Path>) -> Result<Paired, String> {
    let root = folder.root();
    if is_link(root) || !install_mark::is_install(root) {
        return Err(format!("{} isn't a ghost-tv install", root.display()));
    }
    match profile.map(|p| super::place::judge(root, p)) {
        Some(super::place::Place::Inside(_)) => {}
        _ => return Err(format!("{} isn't inside this user's profile folder", root.display())),
    }
    let same = |a: &Version, b: &str| Version::parse(b).is_ok_and(|b| a.precedence(&b) == std::cmp::Ordering::Equal);
    match &args.job {
        Job::Update { from, to, token } => {
            let m: Manifest = marker::read(&folder.manifest()).ok_or_else(|| format!("nothing is staged for {}", root.display()))?;
            if !same_folder(&m.root, root) {
                return Err(format!("the staged update is for {}, not {}", m.root.display(), root.display()));
            }
            if &m.token != token {
                return Err("the staged update isn't the one this applier was started for".into());
            }
            if !same(to, &m.to) || !same(from, &m.from) {
                return Err(format!("the staged update is {} to {}, not {from} to {to}", m.from, m.to));
            }
            if to.precedence(version) != std::cmp::Ordering::Equal {
                return Err(format!("this applier is {version}, not the staged {to}"));
            }
            let staged = folder.staged();
            if is_link(&staged) || !install_mark::is_install(&staged) {
                return Err(format!("{} isn't a staged ghost-tv", staged.display()));
            }
            Ok(Paired::Update { from: from.clone(), to: to.clone() })
        }
        Job::RollBack { bad } => {
            let m: Marker = marker::read(&folder.marker()).ok_or_else(|| format!("no update of {} is on trial", root.display()))?;
            // A trial that failed: ended before its first frame, or panicked.
            if !matches!(m.stage, Stage::Started | Stage::Crashed) || !same(bad, &m.to) || !same(version, &m.from) {
                return Err(format!("the trial is {} to {} ({:?}), not {bad} back to {version}", m.from, m.to, m.stage));
            }
            if !folder.is_version_aside(&m.previous) {
                return Err(format!("{} isn't a previous ghost-tv beside {}", m.previous.display(), root.display()));
            }
            Ok(Paired::RollBack { previous: m.previous, bad: bad.clone(), back_to: version.clone() })
        }
    }
}

fn update(folder: &Folder, from: &Version, to: &Version, wait: u32, relaunch: Option<&Relaunch>, effects: &dyn Effects, log: &Log) -> Outcome {
    log.line(&format!("putting {to} in place of {from} in {} once process {wait} has exited", folder.root().display()));
    // The update is dropped (the next check offers it again), the install is as it was, and the
    // next start says why.
    let give_up = |why: String, start_old: bool| {
        let message = log.failed(&why);
        marker::write(&folder.note(), &Note::ApplyFailed { version: to.to_string(), message: message.clone() }).ok();
        folder.clear(&folder.staged()).ok();
        marker::remove(&folder.manifest()).ok();
        if let Some(r) = relaunch.filter(|_| start_old)
            && let Err(e) = effects.launch(&folder.exe(), r, false)
        {
            log.line(&format!("couldn't start {}: {e}", folder.exe().display()));
        }
        Outcome::Unchanged(message)
    };
    if !effects.wait_for_exit(wait) {
        return give_up(format!("ghost-tv {from} was still running a minute after it was closed"), false);
    }
    // Again, now that the swap is next: the folders may have changed during the wait.
    if !matches!(effects.profile().map(|p| super::place::judge(folder.root(), &p)), Some(super::place::Place::Inside(_))) {
        return give_up(format!("{} isn't inside this user's profile folder any more", folder.root().display()), false);
    }
    let pid = std::process::id();
    let swapped = folder.apply_with(from, to, pid, |incoming, aside| effects.swap(folder, incoming, aside));
    let swapped = match swapped {
        Ok(s) => s,
        Err(e) if !folder.exe().is_file() => {
            return Outcome::Broken(log.failed(&format!("{e}. Run ghost-tv's setup again to repair the install")));
        }
        Err(e) => return give_up(format!("{e}; ghost-tv {from} is unchanged"), true),
    };
    match &swapped {
        Swapped::Transacted => log.line(&format!("{to} is in place (one transaction)")),
        Swapped::Renamed { why } => log.line(&format!("{to} is in place (two renames: the transaction failed, {why})")),
    }
    marker::remove(&folder.manifest()).ok();
    let previous = folder.aside(super::BESIDE_PID[0], std::process::id());
    match effects.probe(&folder.exe(), to) {
        Ok(()) => {}
        Err(Probe::TimedOut(why)) => {
            log.line(&format!("{to} didn't answer in time: {why}; it's offered again"));
            return roll_back_as(folder, &previous, to, from, relaunch, effects, log, Note::NoAnswer { version: to.to_string() });
        }
        Err(Probe::Failed(why)) => {
            log.line(&format!("{to} can't start: {why}"));
            return roll_back(folder, &previous, to, from, relaunch, effects, log);
        }
    }
    log.line(&format!("{to} answers --version"));
    match effects.set_version(folder.root(), to) {
        Ok(true) => log.line(&format!("the uninstall entry says {to}")),
        Ok(false) => log.line("no uninstall entry names this folder; none was changed"),
        Err(e) => log.line(&format!("couldn't change the uninstall entry's version ({e}); Apps & features shows the old one")),
    }
    let Some(r) = relaunch else { return Outcome::Applied(swapped) };
    let failed = match effects.launch(&folder.exe(), r, true) {
        Ok(Launched::Failed(why)) => why,
        Err(e) => format!("it couldn't be started ({e})"),
        Ok(Launched::Fine) => return Outcome::Applied(swapped),
    };
    if !folder.marker().exists() {
        // It confirmed its start before it ended: that ending is its own.
        log.line(&format!("{to} ended after confirming its start ({failed})"));
        return Outcome::Applied(swapped);
    }
    log.line(&format!("{to} failed to start ({failed})"));
    roll_back(folder, &previous, to, from, Some(r), effects, log)
}

/// Puts `previous` back in place of `bad`, which is kept as `.<folder>.failed-<pid>` until the
/// next start.
fn roll_back(folder: &Folder, previous: &Path, bad: &Version, back_to: &Version, relaunch: Option<&Relaunch>, effects: &dyn Effects, log: &Log) -> Outcome {
    roll_back_as(folder, previous, bad, back_to, relaunch, effects, log, Note::RolledBack { bad: bad.to_string() })
}

/// [`roll_back`], leaving `note` for the previous version's next start: `RolledBack` refuses `bad`
/// from then on, `NoAnswer` offers it again.
#[allow(clippy::too_many_arguments)]
fn roll_back_as(folder: &Folder, previous: &Path, bad: &Version, back_to: &Version, relaunch: Option<&Relaunch>, effects: &dyn Effects, log: &Log, note: Note) -> Outcome {
    let failed = folder.aside(super::BESIDE_PID[1], std::process::id());
    let outcome = match effects.swap(folder, previous, &failed) {
        Ok(_) => {
            marker::remove(&folder.marker()).ok();
            marker::write(&folder.note(), &note).ok();
            if let Err(e) = effects.set_version(folder.root(), back_to) {
                log.line(&format!("couldn't change the uninstall entry's version back ({e})"));
            }
            log.line(&format!("{back_to} is back"));
            Outcome::RolledBack(format!("{bad} didn't start, so {back_to} is back"))
        }
        Err(e) if !folder.exe().is_file() => Outcome::Broken(log.failed(&format!("{e}. Run ghost-tv's setup again to repair the install"))),
        Err(e) => {
            // Not tried again at every start: the version in place stays, and says so.
            marker::remove(&folder.marker()).ok();
            let message = log.failed(&format!("couldn't put {back_to} back ({e}); {bad} stays"));
            marker::write(&folder.note(), &Note::ApplyFailed { version: back_to.to_string(), message: message.clone() }).ok();
            Outcome::Unchanged(message)
        }
    };
    if let Some(r) = relaunch
        && let Err(e) = effects.launch(&folder.exe(), r, false)
    {
        log.line(&format!("couldn't start {}: {e}", folder.exe().display()));
    }
    outcome
}

/// `apply.log` in `.updates`, for anyone wondering what happened after the app closed.
struct Log(PathBuf);

impl Log {
    /// Only into a real `.updates` folder (the applier's copy runs from inside it): never through
    /// a link, never making folders.
    fn line(&self, line: &str) {
        if self.0.parent().is_none_or(|dir| is_link(dir) || !dir.is_dir()) || is_link(&self.0) {
            return;
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.0) {
            std::io::Write::write_all(&mut f, format!("[pid {}] {line}\n", std::process::id()).as_bytes()).ok();
        }
    }

    fn failed(&self, why: &str) -> String {
        self.line(&format!("couldn't: {why}"));
        why.to_owned()
    }
}

#[cfg(test)]
mod tests;
