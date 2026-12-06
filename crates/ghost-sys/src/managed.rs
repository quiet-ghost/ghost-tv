//! The managed tools folder (`tools` in [`crate::dirs::data`]): the versions of yt-dlp and
//! Streamlink that ghost-tv's tools updater (`ghost_update::tools`) downloaded, checked against
//! the signed tools list and unpacked. This module reads it for [`crate::tools`] and defines the
//! files the updater writes.
//!
//! ```text
//! tools/<tool>/<version>/                the unpacked version; MARKER is written last
//! tools/<tool>/<version>/.ghost-tv-tool  MARKER: tool, version, program, archive SHA-256
//! tools/<tool>/<version>/.lock           held shared by every ghost-tv that runs this version
//! tools/<tool>/current                   POINTER: the version to run, and the one before it
//! tools/<tool>/failed                    versions that failed their start-up check here
//! ```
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
use std::sync::Mutex;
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

/// Which version runs. `pinned`: the signed list rolled this tool back, so it runs even when it is
/// older than the copy ghost-tv ships.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pointer {
    pub current: Option<ToolVersion>,
    pub previous: Option<ToolVersion>,
    pub pinned: bool,
}

impl Pointer {
    pub fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(v) = &self.current {
            out.push_str(&format!("current {v}\n"));
        }
        if let Some(v) = &self.previous {
            out.push_str(&format!("previous {v}\n"));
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
            match line.split_once(' ') {
                Some(("current", v)) => p.current = ToolVersion::parse(v),
                Some(("previous", v)) => p.previous = ToolVersion::parse(v),
                None if line == "pinned" => p.pinned = true,
                _ => {}
            }
        }
        p
    }
}

pub fn tool_dir(root: &Path, tool: Tool) -> PathBuf {
    root.join(tool.name())
}

pub fn version_dir(root: &Path, tool: Tool, version: &ToolVersion) -> PathBuf {
    tool_dir(root, tool).join(version.as_str())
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

pub fn read_failed(root: &Path, tool: Tool) -> Vec<ToolVersion> {
    read_small(&tool_dir(root, tool).join(FAILED)).map(|t| t.lines().filter_map(ToolVersion::parse).collect()).unwrap_or_default()
}

pub fn add_failed(root: &Path, tool: Tool, version: &ToolVersion) -> io::Result<()> {
    let mut failed = read_failed(root, tool);
    if failed.contains(version) {
        return Ok(());
    }
    failed.push(version.clone());
    // The newest few are enough: an old failed version never comes back without a rollback.
    let keep = failed.len().saturating_sub(20);
    let text: String = failed.iter().skip(keep).map(|v| format!("{v}\n")).collect();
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

/// The program of a version the updater put in place, or why it isn't one.
pub fn verified(root: &Path, tool: Tool, version: &ToolVersion) -> Result<PathBuf, String> {
    let dir = version_dir(root, tool, version);
    let marker_path = dir.join(MARKER);
    if !private(&dir) || !private(&marker_path) {
        return Err(format!("{} or its marker is missing, a link, or writable by other users", dir.display()));
    }
    let text = read_small(&marker_path).map_err(|e| format!("its marker can't be read ({e})"))?;
    let marker = Marker::decode(&text).ok_or("its marker isn't valid")?;
    if marker.tool != tool.name() || marker.version.as_str() != version.as_str() {
        return Err("its marker names another tool or version".into());
    }
    let exe = dir.join(&marker.exe);
    if !exe.is_file() {
        return Err(format!("it has no {}", marker.exe));
    }
    Ok(exe)
}

/// The version ghost-tv ships, as `scripts/appimage/pins.txt` pins it.
pub fn bundled(tool: Tool) -> Option<ToolVersion> {
    bundled_in(include_str!("../../../scripts/appimage/pins.txt"), tool)
}

fn bundled_in(pins: &str, tool: Tool) -> Option<ToolVersion> {
    pins.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(tool.name())).then(|| words.next().and_then(ToolVersion::parse)).flatten()
    })
}

/// What [`pick`] does besides reading files, so tests choose.
pub trait Host {
    fn self_check(&self, exe: &Path) -> Result<(), String>;
    /// Keeps the version's folder from being cleaned up while this process may run it.
    fn hold(&self, dir: &Path);
    fn report(&self, message: String);
}

/// The managed version to run: the pointer's current one, else its previous one, each only when
/// verified, not known to fail, newer than the shipped copy (unless pinned) and passing its
/// start-up check. A failed check is recorded, so later runs skip it, and reported once.
pub fn pick(root: &Path, tool: Tool, host: &dyn Host) -> Option<PathBuf> {
    pick_with(root, tool, bundled(tool).as_ref(), host)
}

pub fn pick_with(root: &Path, tool: Tool, bundled: Option<&ToolVersion>, host: &dyn Host) -> Option<PathBuf> {
    let pointer = read_pointer(root, tool);
    let failed = read_failed(root, tool);
    let name = tool.name();
    for version in [&pointer.current, &pointer.previous].into_iter().flatten() {
        if failed.contains(version) || (!pointer.pinned && bundled.is_some_and(|b| version <= b)) {
            continue;
        }
        let Ok(exe) = verified(root, tool, version) else { continue };
        match host.self_check(&exe) {
            Ok(()) => {
                host.hold(&version_dir(root, tool, version));
                return Some(exe);
            }
            Err(why) => {
                if let Err(e) = add_failed(root, tool, version) {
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
    let mut command = std::process::Command::new(exe);
    command.arg("--version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    let mut child = crate::spawn_helper(&mut command).map_err(|e| format!("it can't be started: {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("`--version` {status}")),
            Ok(None) if Instant::now() >= deadline => {
                child.kill().ok();
                child.wait().ok();
                return Err(format!("`--version` didn't answer within {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("couldn't wait for `--version`: {e}")),
        }
    }
}

/// Holds the version's lock shared, so no ghost-tv's cleanup can take it exclusively. Dropping
/// the returned file releases the hold.
pub fn hold_shared(dir: &Path) -> io::Result<File> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(LOCK))?;
    file.lock_shared()?;
    Ok(file)
}

/// This process: start-up checks run once per program, holds last until it exits, reports wait
/// for the app.
pub struct Live;

type Checked = Vec<(PathBuf, Result<(), String>)>;
static CHECKED: Mutex<Checked> = Mutex::new(Vec::new());
static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
static REPORTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl Host for Live {
    fn self_check(&self, exe: &Path) -> Result<(), String> {
        let mut checked = CHECKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, result)) = checked.iter().find(|(p, _)| p == exe) {
            return result.clone();
        }
        let result = self_check(exe, SELF_CHECK_TIMEOUT);
        checked.push((exe.to_path_buf(), result.clone()));
        result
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
        let p = Pointer { current: Some(v("2")), previous: Some(v("1")), pinned: true };
        assert_eq!(Pointer::decode(&p.encode()), p);
        assert_eq!(Pointer::decode("garbage\ncurrent ../x\n"), Pointer::default());
    }

    #[test]
    fn the_shipped_versions_come_from_the_pins() {
        let pins = "# c\nyt-dlp 2026.11.23 abc https://x\nyt-dlp-source 2026.11.23 abc https://x\nstreamlink 8.6.3-1 abc https://x\n";
        assert_eq!(bundled_in(pins, Tool::YtDlp), Some(v("2026.11.23")));
        assert_eq!(bundled_in(pins, Tool::Streamlink), Some(v("8.6.3-1")));
        assert_eq!(bundled_in(pins, Tool::Qjs), None);
        assert!(bundled(Tool::YtDlp).is_some() && bundled(Tool::Streamlink).is_some(), "pins.txt names both");
    }

    #[derive(Default)]
    struct Fake {
        broken: Vec<PathBuf>,
        held: RefCell<Vec<PathBuf>>,
        reports: RefCell<Vec<String>>,
    }

    impl Host for Fake {
        fn self_check(&self, exe: &Path) -> Result<(), String> {
            if self.broken.iter().any(|b| b == exe) { Err("exit status: 1".into()) } else { Ok(()) }
        }
        fn hold(&self, dir: &Path) {
            self.held.borrow_mut().push(dir.to_path_buf());
        }
        fn report(&self, message: String) {
            self.reports.borrow_mut().push(message);
        }
    }

    /// An installed version, as the updater leaves it.
    pub(crate) fn install(root: &Path, tool: Tool, version: &str, exe: &str) -> PathBuf {
        let dir = version_dir(root, tool, &v(version));
        std::fs::create_dir_all(dir.join(exe).parent().expect("parent")).expect("mkdir");
        std::fs::write(dir.join(exe), "#!/bin/sh\n").expect("exe");
        let marker = Marker { tool: tool.name().into(), version: v(version), exe: exe.into(), sha256: "b".repeat(64), sequence: 1 };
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
        write_pointer(root, tool, &Pointer { current: current.map(v), previous: previous.map(v), pinned }).expect("pointer");
    }

    #[test]
    fn picks_the_current_version_then_the_previous_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let bundled = v("2026.11.23");
        let new = install(root, Tool::YtDlp, "2026.12.01", "yt-dlp_linux");
        let old = install(root, Tool::YtDlp, "2026.11.30", "yt-dlp_linux");
        let fake = Fake::default();
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &fake), None, "no pointer: the shipped copy");
        point(root, Tool::YtDlp, Some("2026.12.01"), Some("2026.11.30"), false);
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &fake), Some(new.clone()));
        assert_eq!(fake.held.borrow().first(), new.parent().map(Path::to_path_buf).as_ref(), "held while in use");
        // The current one fails its start-up check: the previous one, reported once, then skipped.
        let broken = Fake { broken: vec![new.clone()], ..Fake::default() };
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &broken), Some(old.clone()));
        assert_eq!(broken.reports.borrow().len(), 1);
        assert!(broken.reports.borrow()[0].contains("yt-dlp 2026.12.01"), "{:?}", broken.reports.borrow());
        assert_eq!(read_failed(root, Tool::YtDlp), vec![v("2026.12.01")]);
        let later = Fake::default();
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &later), Some(old), "a failed version isn't tried again");
        assert!(later.reports.borrow().is_empty());
        // Both fail: nothing managed, so the shipped copy runs.
        let none = Fake { broken: vec![new, root.join("yt-dlp/2026.11.30/yt-dlp_linux")], ..Fake::default() };
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &none), None);
    }

    #[test]
    fn never_runs_what_the_updater_did_not_put_there() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let fake = Fake::default();
        // A folder dropped in by hand: no marker.
        let dropped = version_dir(root, Tool::YtDlp, &v("2027.1.1"));
        std::fs::create_dir_all(&dropped).expect("mkdir");
        std::fs::write(dropped.join("yt-dlp_linux"), "x").expect("exe");
        point(root, Tool::YtDlp, Some("2027.1.1"), None, false);
        assert_eq!(pick_with(root, Tool::YtDlp, None, &fake), None);
        // A marker for another version.
        install(root, Tool::YtDlp, "2027.1.2", "yt-dlp_linux");
        let wrong = version_dir(root, Tool::YtDlp, &v("2027.1.2")).join(MARKER);
        let text = std::fs::read_to_string(&wrong).expect("marker").replace("2027.1.2", "2027.1.3");
        std::fs::write(&wrong, text).expect("marker");
        point(root, Tool::YtDlp, Some("2027.1.2"), None, false);
        assert_eq!(pick_with(root, Tool::YtDlp, None, &fake), None);
        // A marker naming a program that isn't there.
        install(root, Tool::YtDlp, "2027.1.4", "yt-dlp_linux");
        std::fs::remove_file(version_dir(root, Tool::YtDlp, &v("2027.1.4")).join("yt-dlp_linux")).expect("rm");
        point(root, Tool::YtDlp, Some("2027.1.4"), None, false);
        assert_eq!(pick_with(root, Tool::YtDlp, None, &fake), None);
        // Another tool's version.
        install(root, Tool::Streamlink, "8.7.0-1", "AppRun");
        point(root, Tool::YtDlp, Some("8.7.0-1"), None, false);
        assert_eq!(pick_with(root, Tool::YtDlp, None, &fake), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_version_other_users_can_write_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        install(root, Tool::YtDlp, "2027.1.1", "yt-dlp_linux");
        point(root, Tool::YtDlp, Some("2027.1.1"), None, false);
        let folder = version_dir(root, Tool::YtDlp, &v("2027.1.1"));
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        assert_eq!(pick_with(root, Tool::YtDlp, None, &Fake::default()), None);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        assert!(pick_with(root, Tool::YtDlp, None, &Fake::default()).is_some());
    }

    #[test]
    fn the_shipped_copy_wins_over_an_older_managed_one_unless_pinned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let exe = install(root, Tool::YtDlp, "2026.11.1", "yt-dlp_linux");
        point(root, Tool::YtDlp, Some("2026.11.1"), None, false);
        let bundled = v("2026.11.23");
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &Fake::default()), None, "an app update shipped a newer one");
        point(root, Tool::YtDlp, Some("2026.11.1"), None, true);
        assert_eq!(pick_with(root, Tool::YtDlp, Some(&bundled), &Fake::default()), Some(exe), "the list rolled it back on purpose");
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
        let free = (0..250).any(|_| other.try_lock().is_ok() || {
            std::thread::sleep(Duration::from_millis(20));
            false
        });
        assert!(free, "free once released");
    }
}