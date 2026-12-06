//! The managed tools folder (`tools` in [`crate::dirs::data`]): the versions of yt-dlp and
//! Streamlink that ghost-tv's tools updater (`ghost_update::tools`) downloaded, checked against
//! the signed tools list and unpacked. This module reads it for [`crate::tools`] and defines the
//! files the updater writes.
//!
//! ```text
//! tools/<tool>/<version>_<id>/           the unpacked copy (<id>: the first 12 hex digits of
//!                                        its archive's SHA-256), renamed into place whole
//! tools/<tool>/<version>_<id>/.ghost-tv-tool  MARKER: tool, version, program, archive SHA-256
//! tools/<tool>/<version>_<id>/.lock      held shared by every ghost-tv that runs this copy
//! tools/<tool>/current                   POINTER: the copy to run (`<version> <id>`), and the
//!                                        one before it
//! tools/<tool>/failed                    `<version> <sha256> <unix seconds>`: start-up checks
//!                                        that failed here, skipped for [`FAILED_FOR`]
//! ```
//!
//! A start-up check (`--version`) runs a program, which takes seconds: only [`Mode::Check`]
//! lookups, on background threads, run one; the UI thread's [`Mode::Cached`] lookups use the
//! results ([`Checks`]).
//!
//! The archive's id in a folder's name lets a re-published archive of the same version go in
//! beside the copy a running ghost-tv holds; versions are still compared by version only.
//!
//! A version is used only through the pointer and only with its marker, so a folder someone
//! copied in, or one an interrupted unpack left, is never run. This guards against accidents and
//! other users (group- or world-writable files are refused), not against a program running as
//! this user: that can already change what this user runs (`PATH`, shell start-up files).

use crate::tools::Tool;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

pub const MARKER: &str = ".ghost-tv-tool";
pub const LOCK: &str = ".lock";
pub const POINTER: &str = "current";
pub const FAILED: &str = "failed";
const MARKER_HEADER: &str = "ghost-tv tool 1";
/// A Streamlink portable build compiles its Python files on its first run.
pub const SELF_CHECK_TIMEOUT: Duration = Duration::from_secs(60);
/// Markers, pointers and failed lists are a few lines; more isn't one.
const MAX_SMALL_FILE: u64 = 16 * 1024;

/// A tool's version as its upstream numbers it: digits separated by `.` or `-` (`2026.11.23`,
/// `8.6.3-1`), compared number by number, a missing number counting as 0.
#[derive(Clone, Debug)]
pub struct ToolVersion {
    text: String,
    parts: Vec<u64>,
}

impl ToolVersion {
    pub fn parse(text: &str) -> Option<Self> {
        if text.is_empty() || text.len() > 64 {
            return None;
        }
        let parts = text.split(['.', '-']).map(|p| if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) { p.parse().ok() } else { None }).collect::<Option<Vec<u64>>>()?;
        Some(Self { text: text.to_owned(), parts })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    fn trimmed(&self) -> &[u64] {
        let end = self.parts.iter().rposition(|p| *p != 0).map_or(0, |i| i + 1);
        self.parts.get(..end).unwrap_or_default()
    }
}

impl PartialEq for ToolVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ToolVersion {}

impl PartialOrd for ToolVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ToolVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.trimmed().cmp(other.trimmed())
    }
}

impl std::fmt::Display for ToolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// A relative path inside an unpacked tool, `/`-separated, that can't leave its folder or mean
/// something else on Windows (`\`, drive letters, `.` and `..`, empty parts).
pub fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != ".." && part.len() <= 255 && !part.chars().any(|c| c == '\\' || c == ':' || c.is_control()))
}

/// Written last into an unpacked version: what the updater checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub tool: String,
    pub version: ToolVersion,
    /// The program, relative to the version's folder (`yt-dlp_linux`, `bin/streamlink.exe`).
    pub exe: String,
    pub sha256: String,
    /// The signed list's sequence that named it.
    pub sequence: u64,
}

impl Marker {
    pub fn encode(&self) -> String {
        format!("{MARKER_HEADER}\ntool {}\nversion {}\nexe {}\nsha256 {}\nsequence {}\n", self.tool, self.version, self.exe, self.sha256, self.sequence)
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != MARKER_HEADER {
            return None;
        }
        let fields: HashMap<&str, &str> = lines.filter_map(|l| l.split_once(' ')).collect();
        let exe = (*fields.get("exe")?).to_owned();
        let sha256 = (*fields.get("sha256")?).to_owned();
        if !safe_relative(&exe) || sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(Self { tool: (*fields.get("tool")?).to_owned(), version: ToolVersion::parse(fields.get("version")?)?, exe, sha256, sequence: fields.get("sequence")?.parse().ok()? })
    }
}

/// One installed copy: a version, from one archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub version: ToolVersion,
    /// The first 12 hex digits of the archive's SHA-256.
    pub id: String,
}

impl Slot {
    pub fn new(version: &ToolVersion, sha256: &str) -> Self {
        Self { version: version.clone(), id: sha256.get(..12).unwrap_or(sha256).to_ascii_lowercase() }
    }

    /// Its folder's name, `<version>_<id>`.
    pub fn dir_name(&self) -> String {
        format!("{}_{}", self.version, self.id)
    }

    /// The copy a folder named `<version>_<id>` holds.
    pub fn from_dir_name(name: &str) -> Option<Self> {
        let (version, id) = name.rsplit_once('_')?;
        Self::parse(version, id)
    }

    fn parse(version: &str, id: &str) -> Option<Self> {
        let valid = id.len() == 12 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !valid {
            return None;
        }
        Some(Self { version: ToolVersion::parse(version)?, id: id.to_owned() })
    }

    /// Whether `sha256` is this copy's archive.
    pub fn is(&self, sha256: &str) -> bool {
        sha256.to_ascii_lowercase().starts_with(&self.id)
    }
}

/// Which copy runs. `pinned`: the signed list rolled this tool back, so it runs even when it is
/// older than the copy ghost-tv ships.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pointer {
    pub current: Option<Slot>,
    pub previous: Option<Slot>,
    pub pinned: bool,
}

impl Pointer {
    pub fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(s) = &self.current {
            out.push_str(&format!("current {} {}\n", s.version, s.id));
        }
        if let Some(s) = &self.previous {
            out.push_str(&format!("previous {} {}\n", s.version, s.id));
        }
        if self.pinned {
            out.push_str("pinned\n");
        }
        out
    }

    /// Unreadable lines are skipped: a broken pointer means the shipped copy runs.
    pub fn decode(text: &str) -> Self {
        let mut p = Pointer::default();
        for line in text.lines() {
            let words: Vec<&str> = line.split(' ').collect();
            match words.as_slice() {
                ["current", v, id] => p.current = Slot::parse(v, id),
                ["previous", v, id] => p.previous = Slot::parse(v, id),
                ["pinned"] => p.pinned = true,
                _ => {}
            }
        }
        p
    }
}

pub fn tool_dir(root: &Path, tool: Tool) -> PathBuf {
    root.join(tool.name())
}

pub fn slot_dir(root: &Path, tool: Tool, slot: &Slot) -> PathBuf {
    tool_dir(root, tool).join(slot.dir_name())
}

fn read_small(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(MAX_SMALL_FILE).read_to_string(&mut text)?;
    Ok(text)
}

/// Written aside, then renamed over, so a reader sees the old or the new file, never half.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        std::fs::remove_file(&tmp).ok();
    })
}

pub fn read_pointer(root: &Path, tool: Tool) -> Pointer {
    read_small(&tool_dir(root, tool).join(POINTER)).map(|t| Pointer::decode(&t)).unwrap_or_default()
}

pub fn write_pointer(root: &Path, tool: Tool, pointer: &Pointer) -> io::Result<()> {
    write_atomic(&tool_dir(root, tool).join(POINTER), &pointer.encode())
}

/// A version that failed its start-up check here, for one archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub version: ToolVersion,
    pub sha256: String,
    /// Seconds since the Unix epoch.
    pub at: u64,
}

/// A failure is tried again after this long: one check that failed on a busy machine shouldn't
/// keep a good version out for good, and a broken one costs a download a week at most.
pub const FAILED_FOR: Duration = Duration::from_secs(7 * 24 * 3600);

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The failures not yet expired.
pub fn read_failed(root: &Path, tool: Tool) -> Vec<Failure> {
    read_failed_at(root, tool, now_secs())
}

fn read_failed_at(root: &Path, tool: Tool, now: u64) -> Vec<Failure> {
    let Ok(text) = read_small(&tool_dir(root, tool).join(FAILED)) else { return Vec::new() };
    text.lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            let version = ToolVersion::parse(words.next()?)?;
            let sha256 = words.next().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))?.to_owned();
            let at = words.next()?.parse().ok()?;
            Some(Failure { version, sha256, at })
        })
        // One dated more than a day ahead was written under a wrong clock: it holds nothing back.
        .filter(|f| now.saturating_sub(f.at) < FAILED_FOR.as_secs() && f.at <= now.saturating_add(24 * 3600))
        .collect()
}

/// Whether this version, from this archive, failed here recently.
pub fn has_failed(root: &Path, tool: Tool, version: &ToolVersion, sha256: &str) -> bool {
    read_failed(root, tool).iter().any(|f| f.version.as_str() == version.as_str() && f.sha256 == sha256)
}

pub fn add_failed(root: &Path, tool: Tool, version: &ToolVersion, sha256: &str) -> io::Result<()> {
    let mut failed = read_failed(root, tool);
    failed.retain(|f| !(f.version.as_str() == version.as_str() && f.sha256 == sha256));
    failed.push(Failure { version: version.clone(), sha256: sha256.to_owned(), at: now_secs() });
    let keep = failed.len().saturating_sub(20);
    let text: String = failed.iter().skip(keep).map(|f| format!("{} {} {}\n", f.version, f.sha256, f.at)).collect();
    std::fs::create_dir_all(tool_dir(root, tool))?;
    write_atomic(&tool_dir(root, tool).join(FAILED), &text)
}

/// Not a link, and not group- or world-writable (Unix): another user couldn't have put it there.
fn private(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.permissions().mode() & 0o022 == 0)
    }
    #[cfg(not(unix))]
    {
        std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink())
    }
}

/// The marker of a copy the updater put in place, and its program, or why it isn't one.
pub fn verified(root: &Path, tool: Tool, slot: &Slot) -> Result<(Marker, PathBuf), String> {
    let dir = slot_dir(root, tool, slot);
    let marker_path = dir.join(MARKER);
    if !private(&dir) || !private(&marker_path) {
        return Err(format!("{} or its marker is missing, a link, or writable by other users", dir.display()));
    }
    let text = read_small(&marker_path).map_err(|e| format!("its marker can't be read ({e})"))?;
    let marker = Marker::decode(&text).ok_or("its marker isn't valid")?;
    if marker.tool != tool.name() || marker.version.as_str() != slot.version.as_str() || !slot.is(&marker.sha256) {
        return Err("its marker names another tool, version or archive".into());
    }
    let exe = dir.join(&marker.exe);
    if !exe.is_file() {
        return Err(format!("it has no {}", marker.exe));
    }
    Ok((marker, exe))
}

/// Beside the shipped tools (`tools\versions.txt` in the Windows install,
/// `usr/lib/ghost-tv/tools/versions.txt` in the AppImage): `<tool> <version>` per line.
pub const SHIPPED_VERSIONS: &str = "versions.txt";

/// `name`'s version in a `<name> <version> …` list (the shipped manifest, or the AppImage's pins).
pub fn version_in(text: &str, tool: Tool) -> Option<ToolVersion> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(tool.name())).then(|| words.next().and_then(ToolVersion::parse)).flatten()
    })
}

/// The version `scripts/appimage/pins.txt` pins: the AppImage's, for one built before it carried
/// its manifest.
pub fn pinned(tool: Tool) -> Option<ToolVersion> {
    version_in(include_str!("../../../scripts/appimage/pins.txt"), tool)
}

/// Current, then previous: the versions that may run, in order, without running anything.
/// Each is verified, hasn't failed here for its archive, and is newer than the shipped one
/// unless the list pinned it.
pub fn candidates(root: &Path, tool: Tool, shipped: Option<&ToolVersion>) -> Vec<(Slot, PathBuf, String)> {
    let pointer = read_pointer(root, tool);
    let failed = read_failed(root, tool);
    [pointer.current.clone(), pointer.previous.clone()]
        .into_iter()
        .flatten()
        .filter(|s| pointer.pinned || shipped.is_none_or(|v| s.version > *v))
        .filter_map(|s| verified(root, tool, &s).ok().map(|(m, exe)| (s, exe, m.sha256)))
        .filter(|(s, _, sha)| !failed.iter().any(|f| f.version.as_str() == s.version.as_str() && &f.sha256 == sha))
        .collect()
}

/// The managed version that runs, as far as is known without running it (for the settings row).
pub fn in_use(root: &Path, tool: Tool, shipped: Option<&ToolVersion>) -> Option<ToolVersion> {
    candidates(root, tool, shipped).into_iter().next().map(|(s, _, _)| s.version)
}

/// Whether a lookup may run a start-up check itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Use only checks already done: for the UI thread. An unchecked version is passed over for
    /// the one before it, or the shipped copy.
    Cached,
    /// Run the check (or wait for one running): background threads only.
    Check,
}

/// What [`pick`] does besides reading files, so tests choose.
pub trait Host {
    /// The check's result if it has finished; `None` if not run yet or still running.
    fn known(&self, exe: &Path) -> Option<Result<(), String>>;
    /// Runs the check, or waits for the one running.
    fn check(&self, exe: &Path) -> Result<(), String>;
    /// Keeps the version's folder from being cleaned up while this process may run it.
    fn hold(&self, dir: &Path);
    fn report(&self, message: String);
}

/// The managed version to run, from [`candidates`], once its start-up check passed. A version
/// that fails it is recorded (so it's skipped until [`FAILED_FOR`] passes) and reported once.
pub fn pick(root: &Path, tool: Tool, shipped: Option<&ToolVersion>, host: &dyn Host, mode: Mode) -> Option<PathBuf> {
    let name = tool.name();
    for (slot, exe, sha256) in candidates(root, tool, shipped) {
        let version = &slot.version;
        // Before the check: another ghost-tv's cleanup must not remove it from under us.
        host.hold(&slot_dir(root, tool, &slot));
        let verdict = match mode {
            Mode::Cached => host.known(&exe),
            Mode::Check => Some(host.check(&exe)),
        };
        match verdict {
            Some(Ok(())) => return Some(exe),
            None => {}
            Some(Err(why)) => {
                if let Err(e) = add_failed(root, tool, version, &sha256) {
                    eprintln!("ghost-tv: couldn't note that {name} {version} failed ({e}).");
                }
                host.report(format!("The updated {name} {version} didn't start ({why}), so ghost-tv went back to the copy before it."));
            }
        }
    }
    None
}

/// Runs `exe --version`: it must exit 0 within `timeout`.
pub fn self_check(exe: &Path, timeout: Duration) -> Result<(), String> {
    check_once(exe, timeout).map_err(|(why, _)| why)
}

/// [`self_check`]; a failure also says whether the program ran and exited non-zero (worth one
/// retry), rather than not starting or not answering in time (not worth waiting for again).
fn check_once(exe: &Path, timeout: Duration) -> Result<(), (String, bool)> {
    let mut command = std::process::Command::new(exe);
    command.arg("--version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    // Just written: a process forked elsewhere meanwhile may hold the file open until it execs.
    let mut busy = 0;
    let mut child = loop {
        match crate::spawn_helper(&mut command) {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && busy < 40 => {
                busy += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            started => break started.map_err(|e| (format!("it can't be started: {e}"), false))?,
        }
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err((format!("`--version` {status}"), true)),
            Ok(None) if Instant::now() >= deadline => {
                child.kill().ok();
                child.wait().ok();
                return Err((format!("`--version` didn't answer within {} s", timeout.as_secs()), false));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err((format!("couldn't wait for `--version`: {e}"), false)),
        }
    }
}

/// [`self_check`], tried a second time after a non-zero exit before it counts as failed (a virus
/// scanner can make one start fail); never after a timeout, which would double the wait.
pub fn self_check_twice(exe: &Path) -> Result<(), String> {
    self_check_twice_within(exe, SELF_CHECK_TIMEOUT)
}

fn self_check_twice_within(exe: &Path, timeout: Duration) -> Result<(), String> {
    match check_once(exe, timeout) {
        Err((_, true)) => self_check(exe, timeout),
        other => other.map_err(|(why, _)| why),
    }
}

/// Holds the version's lock shared, so no ghost-tv's cleanup can take it exclusively. Dropping
/// the returned file releases the hold.
pub fn hold_shared(dir: &Path) -> io::Result<File> {
    let path = dir.join(LOCK);
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(io::Error::other("its lock isn't a file"));
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    file.lock_shared()?;
    Ok(file)
}

enum CheckState {
    Running,
    Done(Result<(), String>),
}

/// Start-up checks, each program's run once per process. No lock is held while one runs, so a
/// caller that only reads ([`Checks::known`]) never waits for it.
pub struct Checks {
    states: Mutex<Vec<(PathBuf, CheckState)>>,
    finished: Condvar,
    run: fn(&Path) -> Result<(), String>,
}

impl Checks {
    pub const fn new(run: fn(&Path) -> Result<(), String>) -> Self {
        Self { states: Mutex::new(Vec::new()), finished: Condvar::new(), run }
    }

    fn states(&self) -> std::sync::MutexGuard<'_, Vec<(PathBuf, CheckState)>> {
        self.states.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn known(&self, exe: &Path) -> Option<Result<(), String>> {
        self.states().iter().find_map(|(p, s)| match s {
            CheckState::Done(r) if p == exe => Some(r.clone()),
            _ => None,
        })
    }

    pub fn check(&self, exe: &Path) -> Result<(), String> {
        let mut states = self.states();
        loop {
            match states.iter().find(|(p, _)| p == exe).map(|(_, s)| s) {
                Some(CheckState::Done(r)) => return r.clone(),
                Some(CheckState::Running) => states = self.finished.wait(states).unwrap_or_else(std::sync::PoisonError::into_inner),
                None => break,
            }
        }
        states.push((exe.to_path_buf(), CheckState::Running));
        drop(states);
        let mut finish = Finish { checks: self, exe, result: None };
        let result = (self.run)(exe);
        finish.result = Some(result.clone());
        result
    }

    /// Whether a check of a program under `dir` is running now. Reads only memory.
    pub fn running_under(&self, dir: &Path) -> bool {
        self.states().iter().any(|(p, s)| matches!(s, CheckState::Running) && p.starts_with(dir))
    }

    /// A result found elsewhere: the updater checks a version before putting it in place.
    pub fn record(&self, exe: &Path, result: Result<(), String>) {
        let mut states = self.states();
        states.retain(|(p, _)| p != exe);
        states.push((exe.to_path_buf(), CheckState::Done(result)));
        drop(states);
        self.finished.notify_all();
    }
}

/// Records a check's result however it ends, so one that panics doesn't stay running with
/// callers waiting on it.
struct Finish<'a> {
    checks: &'a Checks,
    exe: &'a Path,
    result: Option<Result<(), String>>,
}

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        let result = self.result.take().unwrap_or_else(|| Err("the check didn't finish".into()));
        self.checks.record(self.exe, result);
    }
}

static CHECKS: Checks = Checks::new(self_check_twice);
static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
static REPORTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static REPORTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether this process is running a start-up check of a program under `dir`. Reads only memory,
/// so the UI thread may ask.
pub fn checking_under(dir: &Path) -> bool {
    CHECKS.running_under(dir)
}

/// Notes that `exe` passed its start-up check in this process (the updater ran it before putting
/// the version in place), so the next play can use it without running anything.
pub fn passed(exe: &Path) {
    CHECKS.record(exe, Ok(()));
}

/// This process: [`CHECKS`], holds that last until it exits, reports that wait for the app.
pub struct Live;

impl Host for Live {
    fn known(&self, exe: &Path) -> Option<Result<(), String>> {
        CHECKS.known(exe)
    }

    fn check(&self, exe: &Path) -> Result<(), String> {
        CHECKS.check(exe)
    }

    fn hold(&self, dir: &Path) {
        let mut held = HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if held.iter().any(|(p, _)| p == dir) {
            return;
        }
        match hold_shared(dir) {
            Ok(file) => held.push((dir.to_path_buf(), file)),
            Err(e) => eprintln!("ghost-tv: couldn't mark {} in use ({e}); another ghost-tv might clean it up.", dir.display()),
        }
    }

    fn report(&self, message: String) {
        let mut reported = REPORTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if reported.contains(&message) {
            return;
        }
        reported.push(message.clone());
        eprintln!("ghost-tv: {message}");
        REPORTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(message);
    }
}

/// What [`pick`] reported since the last call, for the app to show once.
pub fn take_reports() -> Vec<String> {
    std::mem::take(&mut *REPORTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    pub(crate) fn v(text: &str) -> ToolVersion {
        ToolVersion::parse(text).expect("a version")
    }

    #[test]
    fn versions_compare_number_by_number() {
        assert!(v("2026.11.23") > v("2026.9.30"));
        assert!(v("2026.01.05") < v("2026.1.6"), "leading zeros are numbers");
        assert!(v("8.6.3-1") > v("8.6.3"), "a build number is newer");
        assert!(v("8.6.3-2") > v("8.6.3-1"));
        assert_eq!(v("8.6.3"), v("8.6.3.0"));
        assert_eq!(v("2026.11.23").to_string(), "2026.11.23");
        for bad in ["", "v1", "1..2", "1.2.", "../x", "1 2", "1.2a", &"9".repeat(65)] {
            assert!(ToolVersion::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn relative_paths_stay_inside() {
        for ok in ["yt-dlp_linux", "bin/streamlink.exe", "AppRun", "usr/bin/python3.15"] {
            assert!(safe_relative(ok), "{ok}");
        }
        for bad in ["", "/etc/passwd", "../x", "a/../../x", "a//b", "./a", "C:/x", "a\\b", "a/", "a\nb"] {
            assert!(!safe_relative(bad), "{bad:?}");
        }
    }

    #[test]
    fn markers_and_pointers_round_trip() {
        let m = Marker { tool: "yt-dlp".into(), version: v("2026.11.23"), exe: "yt-dlp_linux".into(), sha256: "a".repeat(64), sequence: 7 };
        assert_eq!(Marker::decode(&m.encode()), Some(m.clone()));
        assert_eq!(Marker::decode(&m.encode().replace("yt-dlp_linux", "../x")), None, "an exe outside the folder");
        assert_eq!(Marker::decode("ghost-tv tool 2\n"), None);
        let p = Pointer { current: Some(Slot::new(&v("2"), SHA)), previous: Some(Slot::new(&v("1"), &"c".repeat(64))), pinned: true };
        assert_eq!(Pointer::decode(&p.encode()), p);
        assert_eq!(Pointer::decode("garbage\ncurrent ../x\ncurrent 2\ncurrent 2 BBBBBBBBBBBB\n"), Pointer::default(), "no id, or not lowercase hex");
        let slot = Slot::new(&v("8.6.3-1"), SHA);
        assert_eq!(slot.dir_name(), "8.6.3-1_bbbbbbbbbbbb");
        assert_eq!(Slot::from_dir_name("8.6.3-1_bbbbbbbbbbbb"), Some(slot.clone()));
        assert_eq!(Slot::from_dir_name("8.6.3-1"), None, "a folder without an archive id isn't a copy");
        assert!(slot.is(SHA) && !slot.is(&"c".repeat(64)));
    }

    #[test]
    fn versions_come_from_a_manifest_or_the_pins() {
        let pins = "# c\nyt-dlp 2026.11.23 abc https://x\nyt-dlp-source 2026.11.23 abc https://x\nstreamlink 8.6.3-1 abc https://x\n";
        assert_eq!(version_in(pins, Tool::YtDlp), Some(v("2026.11.23")));
        assert_eq!(version_in(pins, Tool::Streamlink), Some(v("8.6.3-1")));
        assert_eq!(version_in(pins, Tool::Qjs), None);
        assert_eq!(version_in("yt-dlp 2026.12.01\nstreamlink 8.7.0-1\n", Tool::Streamlink), Some(v("8.7.0-1")), "the manifest's shape");
        assert!(pinned(Tool::YtDlp).is_some() && pinned(Tool::Streamlink).is_some(), "pins.txt names both");
    }

    #[derive(Default)]
    struct Fake {
        broken: Vec<PathBuf>,
        /// Programs whose check hasn't run: `Cached` passes them over.
        unchecked: Vec<PathBuf>,
        checks: RefCell<u32>,
        held: RefCell<Vec<PathBuf>>,
        reports: RefCell<Vec<String>>,
    }

    impl Fake {
        fn verdict(&self, exe: &Path) -> Result<(), String> {
            if self.broken.iter().any(|b| b == exe) { Err("exit status: 1".into()) } else { Ok(()) }
        }
    }

    impl Host for Fake {
        fn known(&self, exe: &Path) -> Option<Result<(), String>> {
            (!self.unchecked.iter().any(|u| u == exe)).then(|| self.verdict(exe))
        }
        fn check(&self, exe: &Path) -> Result<(), String> {
            *self.checks.borrow_mut() += 1;
            self.verdict(exe)
        }
        fn hold(&self, dir: &Path) {
            self.held.borrow_mut().push(dir.to_path_buf());
        }
        fn report(&self, message: String) {
            self.reports.borrow_mut().push(message);
        }
    }

    pub(crate) const SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// An installed version, as the updater leaves it.
    pub(crate) fn slot(version: &str) -> Slot {
        Slot::new(&v(version), SHA)
    }

    pub(crate) fn install(root: &Path, tool: Tool, version: &str, exe: &str) -> PathBuf {
        let dir = slot_dir(root, tool, &slot(version));
        std::fs::create_dir_all(dir.join(exe).parent().expect("parent")).expect("mkdir");
        std::fs::write(dir.join(exe), "#!/bin/sh\n").expect("exe");
        let marker = Marker { tool: tool.name().into(), version: v(version), exe: exe.into(), sha256: SHA.into(), sequence: 1 };
        std::fs::write(dir.join(MARKER), marker.encode()).expect("marker");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
            std::fs::set_permissions(dir.join(MARKER), std::fs::Permissions::from_mode(0o600)).expect("chmod");
        }
        dir.join(exe)
    }

    pub(crate) fn point(root: &Path, tool: Tool, current: Option<&str>, previous: Option<&str>, pinned: bool) {
        std::fs::create_dir_all(tool_dir(root, tool)).expect("mkdir");
        write_pointer(root, tool, &Pointer { current: current.map(slot), previous: previous.map(slot), pinned }).expect("pointer");
    }

    #[test]
    fn picks_the_current_version_then_the_previous_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let shipped = v("2026.11.23");
        let s = Some(&shipped);
        let new = install(root, Tool::YtDlp, "2026.12.01", "yt-dlp_linux");
        let old = install(root, Tool::YtDlp, "2026.11.30", "yt-dlp_linux");
        let fake = Fake::default();
        assert_eq!(pick(root, Tool::YtDlp, s, &fake, Mode::Check), None, "no pointer: the shipped copy");
        point(root, Tool::YtDlp, Some("2026.12.01"), Some("2026.11.30"), false);
        assert_eq!(pick(root, Tool::YtDlp, s, &fake, Mode::Check), Some(new.clone()));
        assert_eq!(fake.held.borrow().first(), new.parent().map(Path::to_path_buf).as_ref(), "held while in use");
        // The current one fails its start-up check: the previous one, reported once, then skipped.
        let broken = Fake { broken: vec![new.clone()], ..Fake::default() };
        assert_eq!(pick(root, Tool::YtDlp, s, &broken, Mode::Check), Some(old.clone()));
        assert_eq!(broken.reports.borrow().len(), 1);
        assert!(broken.reports.borrow()[0].contains("yt-dlp 2026.12.01"), "{:?}", broken.reports.borrow());
        assert!(broken.held.borrow().first() == new.parent().map(Path::to_path_buf).as_ref(), "held before its check");
        assert!(has_failed(root, Tool::YtDlp, &v("2026.12.01"), SHA));
        assert_eq!(in_use(root, Tool::YtDlp, s), Some(v("2026.11.30")), "a failed current isn't reported as in use");
        let later = Fake::default();
        assert_eq!(pick(root, Tool::YtDlp, s, &later, Mode::Check), Some(old), "a failed version isn't tried again");
        assert!(later.reports.borrow().is_empty());
        let none = Fake { broken: vec![new, slot_dir(root, Tool::YtDlp, &slot("2026.11.30")).join("yt-dlp_linux")], ..Fake::default() };
        assert_eq!(pick(root, Tool::YtDlp, s, &none, Mode::Check), None, "both fail: the shipped copy");
    }

    #[test]
    fn a_cached_lookup_never_runs_a_check() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let new = install(root, Tool::YtDlp, "2026.12.01", "yt-dlp_linux");
        let old = install(root, Tool::YtDlp, "2026.11.30", "yt-dlp_linux");
        point(root, Tool::YtDlp, Some("2026.12.01"), Some("2026.11.30"), false);
        let cold = Fake { unchecked: vec![new.clone(), old.clone()], ..Fake::default() };
        assert_eq!(pick(root, Tool::YtDlp, None, &cold, Mode::Cached), None, "nothing checked yet: the shipped copy");
        let half = Fake { unchecked: vec![new], ..Fake::default() };
        assert_eq!(pick(root, Tool::YtDlp, None, &half, Mode::Cached), Some(old), "the last version known to start");
        assert_eq!((*cold.checks.borrow(), *half.checks.borrow()), (0, 0));
    }

    #[test]
    fn failures_are_per_archive_and_expire() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        add_failed(root, Tool::YtDlp, &v("2026.12.01"), SHA).expect("add");
        assert!(has_failed(root, Tool::YtDlp, &v("2026.12.01"), SHA));
        assert!(!has_failed(root, Tool::YtDlp, &v("2026.12.01"), &"c".repeat(64)), "another archive of it");
        let at = read_failed(root, Tool::YtDlp)[0].at;
        assert!(read_failed_at(root, Tool::YtDlp, at + FAILED_FOR.as_secs()).is_empty(), "tried again after a week");
        assert_eq!(read_failed_at(root, Tool::YtDlp, at + FAILED_FOR.as_secs() - 1).len(), 1);
        assert_eq!(read_failed_at(root, Tool::YtDlp, at - 23 * 3600).len(), 1, "a clock a little behind");
        assert!(read_failed_at(root, Tool::YtDlp, at - 25 * 3600).is_empty(), "written more than a day ahead: a wrong clock, ignored");
    }

    #[test]
    fn never_runs_what_the_updater_did_not_put_there() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let fake = Fake::default();
        let dropped = slot_dir(root, Tool::YtDlp, &slot("2027.1.1"));
        std::fs::create_dir_all(&dropped).expect("mkdir");
        std::fs::write(dropped.join("yt-dlp_linux"), "x").expect("exe");
        point(root, Tool::YtDlp, Some("2027.1.1"), None, false);
        assert_eq!(pick(root, Tool::YtDlp, None, &fake, Mode::Check), None, "no marker");
        install(root, Tool::YtDlp, "2027.1.2", "yt-dlp_linux");
        let wrong = slot_dir(root, Tool::YtDlp, &slot("2027.1.2")).join(MARKER);
        let text = std::fs::read_to_string(&wrong).expect("marker").replace("2027.1.2", "2027.1.3");
        std::fs::write(&wrong, text).expect("marker");
        point(root, Tool::YtDlp, Some("2027.1.2"), None, false);
        assert_eq!(pick(root, Tool::YtDlp, None, &fake, Mode::Check), None, "a marker for another version");
        install(root, Tool::YtDlp, "2027.1.4", "yt-dlp_linux");
        std::fs::remove_file(slot_dir(root, Tool::YtDlp, &slot("2027.1.4")).join("yt-dlp_linux")).expect("rm");
        point(root, Tool::YtDlp, Some("2027.1.4"), None, false);
        assert_eq!(pick(root, Tool::YtDlp, None, &fake, Mode::Check), None, "no program");
        install(root, Tool::Streamlink, "8.7.0-1", "AppRun");
        point(root, Tool::YtDlp, Some("8.7.0-1"), None, false);
        assert_eq!(pick(root, Tool::YtDlp, None, &fake, Mode::Check), None, "another tool's version");
    }

    #[cfg(unix)]
    #[test]
    fn a_version_other_users_can_write_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        install(root, Tool::YtDlp, "2027.1.1", "yt-dlp_linux");
        point(root, Tool::YtDlp, Some("2027.1.1"), None, false);
        let folder = slot_dir(root, Tool::YtDlp, &slot("2027.1.1"));
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        assert_eq!(pick(root, Tool::YtDlp, None, &Fake::default(), Mode::Check), None);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        assert!(pick(root, Tool::YtDlp, None, &Fake::default(), Mode::Check).is_some());
    }

    #[test]
    fn the_shipped_copy_wins_over_an_older_managed_one_unless_pinned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let exe = install(root, Tool::YtDlp, "2026.11.1", "yt-dlp_linux");
        point(root, Tool::YtDlp, Some("2026.11.1"), None, false);
        let shipped = v("2026.11.23");
        assert_eq!(pick(root, Tool::YtDlp, Some(&shipped), &Fake::default(), Mode::Check), None, "an app update shipped a newer one");
        point(root, Tool::YtDlp, Some("2026.11.1"), None, true);
        assert_eq!(pick(root, Tool::YtDlp, Some(&shipped), &Fake::default(), Mode::Check), Some(exe), "the list rolled it back on purpose");
        assert!(pick(root, Tool::YtDlp, None, &Fake::default(), Mode::Check).is_some(), "no shipped copy: nothing to be older than");
    }

    static RUNS: AtomicU32 = AtomicU32::new(0);

    fn slow_ok(_: &Path) -> Result<(), String> {
        RUNS.fetch_add(1, AtomicOrdering::SeqCst);
        std::thread::sleep(Duration::from_millis(400));
        Ok(())
    }

    #[test]
    fn a_slow_check_runs_once_and_never_blocks_a_reader() {
        let checks = Arc::new(Checks::new(slow_ok));
        let exe = PathBuf::from("/x/yt-dlp_linux");
        assert_eq!(checks.known(&exe), None, "cold");
        let (a, b) = (checks.clone(), checks.clone());
        let (ea, eb) = (exe.clone(), exe.clone());
        let first = std::thread::spawn(move || a.check(&ea));
        std::thread::sleep(Duration::from_millis(50));
        let second = std::thread::spawn(move || b.check(&eb));
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        assert_eq!(checks.known(&exe), None, "still running: the reader passes it over");
        assert!(started.elapsed() < Duration::from_millis(100), "and doesn't wait for it");
        assert!(checks.running_under(Path::new("/x")), "running, as the UI thread can tell");
        assert!(!checks.running_under(Path::new("/y")));
        assert_eq!(first.join().expect("first"), Ok(()));
        assert!(!checks.running_under(Path::new("/x")), "finished");
        assert_eq!(second.join().expect("second"), Ok(()), "the second caller waits for the first one's result");
        assert_eq!(RUNS.load(AtomicOrdering::SeqCst), 1, "one run for both");
        assert_eq!(checks.known(&exe), Some(Ok(())));
        let seeded = PathBuf::from("/x/other");
        checks.record(&seeded, Ok(()));
        assert_eq!(checks.known(&seeded), Some(Ok(())), "a result the updater found");
    }

    #[test]
    fn a_real_start_up_check() {
        let dir = tempfile::tempdir().expect("tempdir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let script = |name: &str, body: &str| {
                let path = dir.path().join(name);
                std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write");
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
                path
            };
            assert_eq!(self_check(&script("ok", "exit 0"), Duration::from_secs(10)), Ok(()));
            assert!(self_check(&script("bad", "exit 3"), Duration::from_secs(10)).is_err_and(|e| e.contains('3')));
            assert!(self_check(&script("slow", "sleep 5"), Duration::from_millis(200)).is_err_and(|e| e.contains("didn't answer")));
            // Fails the first time only, as a start a virus scanner held up might.
            let flag = dir.path().join("tried");
            let flaky = script("flaky", &format!("[ -e {0} ] && exit 0; touch {0}; exit 1", flag.display()));
            assert_eq!(self_check_twice(&flaky), Ok(()), "tried again before it counts");
        }
        assert!(self_check(&dir.path().join("missing"), Duration::from_secs(1)).is_err());
    }

    #[test]
    fn a_held_version_cannot_be_locked_for_removal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let held = hold_shared(dir.path()).expect("hold");
        let other = std::fs::OpenOptions::new().write(true).open(dir.path().join(LOCK)).expect("open");
        assert!(other.try_lock().is_err(), "in use");
        drop(held);
        // A child another test forks may hold a copy of the descriptor until it execs.
        let free = (0..250).any(|_| {
            other.try_lock().is_ok() || {
                std::thread::sleep(Duration::from_millis(20));
                false
            }
        });
        assert!(free, "free once released");
    }

    static PANICS: AtomicU32 = AtomicU32::new(0);

    fn panics(_: &Path) -> Result<(), String> {
        PANICS.fetch_add(1, AtomicOrdering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        panic!("a check that panics");
    }

    #[test]
    fn a_check_that_panics_is_recorded_as_failed_and_wakes_waiters() {
        let checks = Arc::new(Checks::new(panics));
        let exe = PathBuf::from("/x/panics");
        let (a, ea) = (checks.clone(), exe.clone());
        let first = std::thread::spawn(move || a.check(&ea));
        std::thread::sleep(Duration::from_millis(20));
        let (b, eb) = (checks.clone(), exe.clone());
        let waiter = std::thread::spawn(move || b.check(&eb));
        assert!(first.join().is_err(), "the panic reaches its caller");
        assert_eq!(waiter.join().expect("the waiter wakes"), Err("the check didn't finish".into()));
        assert_eq!(checks.known(&exe), Some(Err("the check didn't finish".into())));
        assert_eq!(PANICS.load(AtomicOrdering::SeqCst), 1);
    }

    static SLOW_PICK: AtomicU32 = AtomicU32::new(0);

    fn slow_pick(_: &Path) -> Result<(), String> {
        SLOW_PICK.fetch_add(1, AtomicOrdering::SeqCst);
        std::thread::sleep(Duration::from_millis(800));
        Ok(())
    }

    /// [`Live`], with its own checks, for a lookup test.
    struct Local(Arc<Checks>);

    impl Host for Local {
        fn known(&self, exe: &Path) -> Option<Result<(), String>> {
            self.0.known(exe)
        }
        fn check(&self, exe: &Path) -> Result<(), String> {
            self.0.check(exe)
        }
        fn hold(&self, _: &Path) {}
        fn report(&self, _: String) {}
    }

    #[test]
    fn a_request_during_a_slow_check_gets_the_previous_copy_at_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let new = install(&root, Tool::YtDlp, "2026.12.01", "yt-dlp_linux");
        let old = install(&root, Tool::YtDlp, "2026.11.30", "yt-dlp_linux");
        point(&root, Tool::YtDlp, Some("2026.12.01"), Some("2026.11.30"), false);
        let checks = Arc::new(Checks::new(slow_pick));
        checks.record(&old, Ok(()));
        let (c, r) = (checks.clone(), root.clone());
        // The start-up thread checks the new copy (slow).
        let startup = std::thread::spawn(move || pick(&r, Tool::YtDlp, None, &Local(c), Mode::Check));
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        assert_eq!(pick(&root, Tool::YtDlp, None, &Local(checks.clone()), Mode::Cached), Some(old), "the previous copy");
        assert!(started.elapsed() < Duration::from_millis(200), "at once, not after the check");
        assert_eq!(startup.join().expect("startup"), Some(new.clone()));
        assert_eq!(pick(&root, Tool::YtDlp, None, &Local(checks), Mode::Cached), Some(new), "the new copy once checked");
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_is_not_retried() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("runs");
        let path = dir.path().join("slow");
        std::fs::write(&path, format!("#!/bin/sh\necho run >> {}\nsleep 5\n", log.display())).expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let started = Instant::now();
        assert!(self_check_twice_within(&path, Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(2), "one wait, not two");
        assert_eq!(std::fs::read_to_string(&log).expect("log").lines().count(), 1);
    }
}
