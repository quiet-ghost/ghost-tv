//! Windows: the install folder is swapped whole, since Windows won't replace a running program's
//! files. The staged update's own exe, started with `--apply-update` once the app has exited,
//! renames the install aside and the staged folder in; between the two renames the path is briefly
//! absent. No KTM transaction around them: it needs unsafe Win32 calls. Manual checks are in
//! docs/releasing.md.
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

use std::ffi::OsString;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::error::UpdateError;
use crate::install::Relaunch;
use crate::marker::{self, Marker, Note, Stage, Start, Verdict};
use crate::version::Version;

pub const HELPER_FLAG: &str = "--apply-update";
pub const EXE: &str = "ghost-tv.exe";
/// Far above the install's ~200 MB: guards against a zip bomb.
const MAX_UNPACKED_BYTES: u64 = 4 << 30;
/// Far above the install's ~2,100 files: an archive of millions of tiny entries is refused too.
const MAX_ENTRIES: usize = 100_000;

/// The updater's working entries beside the install folder, `.<folder>.<name>`: the staged update,
/// downloads, the trial marker and the note for the next start.
pub const BESIDE: [&str; 4] = ["staged", "updates", "update.json", "update-note.json"];
/// And those named `.<folder>.<name>-<pid>`: the previous version set aside, a failed update's
/// folder, the writability probe.
pub const BESIDE_PID: [&str; 3] = ["old", "failed", "probe"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    root: PathBuf,
    exe: String,
}

/// The exiting app or a virus scanner can hold files a moment: quick tries, then up to ~2 min.
#[derive(Clone, Copy, Debug)]
pub struct Tries {
    pub count: u32,
    pub quick: u32,
    pub quick_wait: Duration,
    pub slow_wait: Duration,
}

impl Tries {
    pub const HELPER: Tries = Tries { count: 530, quick: 50, quick_wait: Duration::from_millis(10), slow_wait: Duration::from_millis(250) };
    pub const ONCE: Tries = Tries { count: 1, quick: 0, quick_wait: Duration::ZERO, slow_wait: Duration::ZERO };

    fn run<T>(self, mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
        let mut attempt = 0;
        loop {
            match f() {
                Ok(v) => return Ok(v),
                Err(e) if attempt + 1 >= self.count => return Err(e),
                Err(_) => {
                    std::thread::sleep(if attempt < self.quick { self.quick_wait } else { self.slow_wait });
                    attempt += 1;
                }
            }
        }
    }
}

impl Folder {
    pub fn new(root: PathBuf) -> Self {
        Self { root, exe: EXE.to_owned() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn exe(&self) -> PathBuf {
        self.root.join(&self.exe)
    }

    fn parent(&self) -> &Path {
        self.root.parent().unwrap_or(&self.root)
    }

    fn name(&self) -> String {
        self.root.file_name().map_or_else(|| "ghost-tv".to_owned(), |n| n.to_string_lossy().into_owned())
    }

    fn beside(&self, what: &str) -> PathBuf {
        self.parent().join(format!(".{}.{what}", self.name()))
    }

    pub fn staged(&self) -> PathBuf {
        self.beside(BESIDE[0])
    }

    /// Downloads, the helper's exe copy and its `apply.log`.
    pub fn updates(&self) -> PathBuf {
        self.beside(BESIDE[1])
    }

    pub fn marker(&self) -> PathBuf {
        self.beside(BESIDE[2])
    }

    pub fn note(&self) -> PathBuf {
        self.beside(BESIDE[3])
    }

    fn aside(&self, what: &str, pid: u32) -> PathBuf {
        self.beside(&format!("{what}-{pid}"))
    }

    /// Where the update unpacks.
    pub fn writable(&self) -> Result<(), UpdateError> {
        let probe = self.aside(BESIDE_PID[2], std::process::id());
        std::fs::create_dir(&probe).map_err(|e| UpdateError::io("create", &probe, &e))?;
        std::fs::remove_dir(&probe).map_err(|e| UpdateError::io("remove", &probe, &e))
    }

    /// `fetch` must verify the download.
    pub fn stage(&self, to: &Version, fetch: impl FnOnce(&Path) -> Result<(), UpdateError>) -> Result<PathBuf, UpdateError> {
        let updates = self.updates();
        std::fs::create_dir_all(&updates).map_err(|e| UpdateError::io("create", &updates, &e))?;
        let archive = updates.join(format!("ghost-tv-{to}.zip"));
        fetch(&archive)?;
        let staged = self.staged();
        let unpacked = remove_dir(&staged).and_then(|()| extract(&archive, &staged)).and_then(|()| {
            let exe = staged.join(&self.exe);
            if exe.is_file() { Ok(()) } else { Err(UpdateError::Archive { detail: format!("it has no {} at its top", self.exe) }) }
        });
        std::fs::remove_file(&archive).ok();
        if unpacked.is_err() {
            remove_dir(&staged).ok();
        }
        unpacked.map(|()| staged)
    }

    /// Call as the app quits: the helper waits for this process to exit.
    pub fn hand_off(&self, from: &Version, to: &Version, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        let mut args: Vec<OsString> = vec!["update".into(), "--from".into(), from.to_string().into(), "--to".into(), to.to_string().into()];
        self.start_helper(&self.staged(), &mut args, relaunch)
    }

    fn start_helper(&self, from_folder: &Path, args: &mut Vec<OsString>, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        let updates = self.updates();
        std::fs::create_dir_all(&updates).map_err(|e| UpdateError::io("create", &updates, &e))?;
        let helper = updates.join(format!("ghost-tv-update-{}.exe", std::process::id()));
        let source = from_folder.join(&self.exe);
        std::fs::copy(&source, &helper).map_err(|e| UpdateError::io("copy", &source, &e))?;
        let mut command = Command::new(&helper);
        command.arg(HELPER_FLAG).args(args.drain(..));
        command.arg("--wait").arg(std::process::id().to_string()).arg("--root").arg(&self.root);
        if let Some(r) = relaunch {
            command.arg("--relaunch").arg("--cwd").arg(&r.cwd).arg("--").args(&r.args);
        }
        command.current_dir(&updates);
        crate::install::detach(&mut command);
        command.spawn().map(drop).map_err(|e| UpdateError::io("start", &helper, &e))
    }

    /// On failure the install is as it was.
    pub fn swap_in(&self, incoming: &Path, aside: &Path, tries: Tries) -> Result<(), UpdateError> {
        if !incoming.join(&self.exe).is_file() {
            return Err(UpdateError::Archive { detail: format!("{} has no {}", incoming.display(), self.exe) });
        }
        remove_dir(aside)?;
        tries.run(|| std::fs::rename(&self.root, aside)).map_err(|e| UpdateError::io("move aside", &self.root, &e))?;
        if let Err(e) = tries.run(|| std::fs::rename(incoming, &self.root)) {
            let restored = tries.run(|| std::fs::rename(aside, &self.root));
            return Err(match restored {
                Ok(()) => UpdateError::io("move into place", incoming, &e),
                Err(r) => UpdateError::Io {
                    action: "put back",
                    path: self.root.clone(),
                    detail: format!("{e}; the previous version is at {} ({r})", aside.display()),
                },
            });
        }
        Ok(())
    }

    pub fn apply(&self, from: &Version, to: &Version, pid: u32, tries: Tries) -> Result<(), UpdateError> {
        let old = self.aside(BESIDE_PID[0], pid);
        self.swap_in(&self.staged(), &old, tries)?;
        let m = Marker { from: from.to_string(), to: to.to_string(), previous: old, stage: Stage::Applied };
        marker::write(&self.marker(), &m)
    }

    pub fn roll_back(&self, previous: &Path, bad: &Version, pid: u32, tries: Tries) -> Result<(), UpdateError> {
        let failed = self.aside(BESIDE_PID[1], pid);
        self.swap_in(previous, &failed, tries)?;
        marker::remove(&self.marker()).ok();
        marker::write(&self.note(), &Note::RolledBack { bad: bad.to_string() })
    }

    /// A rollback runs the previous version's exe as the helper, so the app must exit at once.
    pub fn start(&self, running: &Version) -> Start {
        let found: Option<Marker> = marker::read(&self.marker());
        match marker::verdict(found.as_ref(), running) {
            Verdict::None => marker::take_note(&self.note()).unwrap_or(Start::Normal),
            Verdict::Stale => {
                marker::remove(&self.marker()).ok();
                Start::Normal
            }
            Verdict::FirstStart { from, to } => {
                if let Some(mut m) = found {
                    m.stage = Stage::Started;
                    if let Err(e) = marker::write(&self.marker(), &m) {
                        eprintln!("ghost-tv: couldn't record the update's first start ({e}); it can't be undone if it fails.");
                    }
                }
                Start::Trial { from, to }
            }
            Verdict::Failed { bad, back_to } => {
                let previous = found.map(|m| m.previous).filter(|p| self.ours(p) && p.join(&self.exe).is_file());
                let Some(previous) = previous else {
                    eprintln!("ghost-tv: {bad} didn't start cleanly last time, and {back_to}'s folder is gone, so it can't go back.");
                    marker::remove(&self.marker()).ok();
                    return Start::Normal;
                };
                let mut args: Vec<OsString> = vec!["roll-back".into(), "--previous".into(), previous.clone().into(), "--bad".into(), bad.to_string().into()];
                let relaunch = Relaunch::this_process();
                match self.start_helper(&previous, &mut args, Some(&relaunch)) {
                    Ok(()) => Start::RollingBack { bad, back_to, relaunch: None },
                    Err(e) => {
                        eprintln!("ghost-tv: {bad} didn't start cleanly last time, and going back to {back_to} failed ({e}); starting {bad} again.");
                        marker::remove(&self.marker()).ok();
                        Start::Normal
                    }
                }
            }
        }
    }

    /// Guards deletes: only folders this install made beside itself.
    fn ours(&self, path: &Path) -> bool {
        let prefix = format!(".{}.", self.name());
        path.parent() == Some(self.parent()) && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
    }

    pub fn confirm(&self) -> Result<(), UpdateError> {
        if let Some(m) = marker::read::<Marker>(&self.marker())
            && self.ours(&m.previous)
        {
            remove_dir(&m.previous)?;
        }
        marker::remove(&self.marker())?;
        if let Ok(entries) = std::fs::read_dir(self.parent()) {
            let failed = format!(".{}.failed-", self.name());
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(&failed) {
                    remove_dir(&entry.path()).ok();
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(self.updates()) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("ghost-tv-update-") {
                    std::fs::remove_file(entry.path()).ok();
                }
            }
        }
        Ok(())
    }
}

fn remove_dir(path: &Path) -> Result<(), UpdateError> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(UpdateError::io("remove", path, &e)),
        _ => Ok(()),
    }
}

/// Refuses entries outside `into`, links, more than [`MAX_ENTRIES`] entries or [`MAX_UNPACKED_BYTES`]
/// in all, names Windows can't hold as given ([`windows_name_problem`]), and two entries whose names
/// differ only in case (one would overwrite the other on Windows).
pub fn extract(archive: &Path, into: &Path) -> Result<(), UpdateError> {
    let file = std::fs::File::open(archive).map_err(|e| UpdateError::io("open", archive, &e))?;
    extract_from(file, into)
}

/// [`extract`] from any zip reader: the Windows setup unpacks the same archive from inside itself.
pub fn extract_from(reader: impl Read + Seek, into: &Path) -> Result<(), UpdateError> {
    let bad = |detail: String| UpdateError::Archive { detail };
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| bad(e.to_string()))?;
    if zip.len() > MAX_ENTRIES {
        return Err(bad(format!("it has {} entries, more than {MAX_ENTRIES}", zip.len())));
    }
    std::fs::create_dir_all(into).map_err(|e| UpdateError::io("create", into, &e))?;
    let mut total: u64 = 0;
    let mut seen = std::collections::HashSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        let name = entry.name().map(|n| n.into_owned()).map_err(|e| bad(e.to_string()))?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(bad(format!("{name:?} would unpack outside the folder")));
        };
        if let Some(why) = windows_name_problem(&name) {
            return Err(bad(format!("{name:?} {why}")));
        }
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(bad(format!("{name:?} differs from another entry only in case")));
        }
        if entry.is_symlink() {
            return Err(bad(format!("{name:?} is a link")));
        }
        let out = into.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| UpdateError::io("create", &out, &e))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| UpdateError::io("create", parent, &e))?;
        }
        let mut file = std::fs::File::create(&out).map_err(|e| UpdateError::io("create", &out, &e))?;
        let left = MAX_UNPACKED_BYTES - total;
        let copied = std::io::copy(&mut (&mut entry).take(left + 1), &mut file).map_err(|e| UpdateError::io("unpack", &out, &e))?;
        total += copied;
        if total > MAX_UNPACKED_BYTES {
            return Err(bad("it unpacks to more than 4 GiB".into()));
        }
    }
    Ok(())
}

/// Why Windows can't create an entry named `name` (parts split at `/` or `\`) as given, if it
/// can't: a device name (`CON`, `NUL`, `COM1`, … with any extension), a part ending in a dot or a
/// space, or a character Windows doesn't allow in names (`:` names a stream; `<>"|?*` and control
/// characters).
pub fn windows_name_problem(name: &str) -> Option<&'static str> {
    // With the superscript digits Windows also reads as COM and LPT ports.
    const DEVICES: [&str; 31] = [
        "con", "prn", "aux", "nul", "conin$", "conout$", "clock$", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "com\u{b9}",
        "com\u{b2}", "com\u{b3}", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "lpt\u{b9}", "lpt\u{b2}", "lpt\u{b3}",
    ];
    for part in name.split(['/', '\\']).filter(|p| !p.is_empty()) {
        if part.chars().any(|c| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')) {
            return Some("has a character Windows doesn't allow in a name");
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Some("has a part ending in a dot or a space");
        }
        let stem = part.split('.').next().unwrap_or(part).trim_end().to_lowercase();
        if DEVICES.contains(&stem.as_str()) {
            return Some("names a Windows device");
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperArgs {
    pub job: Job,
    pub wait: u32,
    pub root: PathBuf,
    pub relaunch: Option<(PathBuf, Vec<OsString>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Update { from: Version, to: Version },
    RollBack { previous: PathBuf, bad: Version },
}

impl HelperArgs {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let mut it = args.into_iter();
        let job = it.next()?.into_string().ok()?;
        let (mut from, mut to, mut previous, mut bad) = (None, None, None, None);
        let (mut wait, mut root, mut cwd, mut relaunch, mut rest) = (None, None, None, false, Vec::new());
        while let Some(flag) = it.next() {
            let mut value = || it.next();
            match flag.to_str()? {
                "--from" => from = Version::parse(value()?.to_str()?).ok(),
                "--to" => to = Version::parse(value()?.to_str()?).ok(),
                "--previous" => previous = Some(PathBuf::from(value()?)),
                "--bad" => bad = Version::parse(value()?.to_str()?).ok(),
                "--wait" => wait = value()?.to_str()?.parse().ok(),
                "--root" => root = Some(PathBuf::from(value()?)),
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
            "update" => Job::Update { from: from?, to: to? },
            "roll-back" => Job::RollBack { previous: previous?, bad: bad? },
            _ => return None,
        };
        let relaunch = relaunch.then(|| (cwd.unwrap_or_default(), rest));
        Some(Self { job, wait: wait?, root: root?, relaunch })
    }
}

/// Call first thing in `main`: the helper does its job and exits.
pub fn run_helper_if_asked() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == HELPER_FLAG) {
        let code = match HelperArgs::parse(args) {
            Some(parsed) => run_helper(&parsed, Tries::HELPER),
            None => 2,
        };
        std::process::exit(code);
    }
}

/// 1 when it couldn't: the install is then as it was, and the next start says why.
pub fn run_helper(args: &HelperArgs, tries: Tries) -> i32 {
    let folder = Folder::new(args.root.clone());
    let log = |line: &str| {
        let path = folder.updates().join("apply.log");
        std::fs::create_dir_all(folder.updates()).ok();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            std::io::Write::write_all(&mut f, format!("[pid {}] {line}\n", std::process::id()).as_bytes()).ok();
        }
    };
    let pid = std::process::id();
    let code = match &args.job {
        Job::Update { from, to } => {
            log(&format!("putting {to} in place of {from} in {} once process {} has exited", folder.root.display(), args.wait));
            match folder.apply(from, to, pid, tries) {
                Ok(()) => {
                    log(&format!("{to} is in place"));
                    0
                }
                Err(e) => {
                    log(&format!("couldn't put {to} in place: {e}; {from} is unchanged"));
                    marker::write(&folder.note(), &Note::ApplyFailed { version: to.to_string(), message: e.to_string() }).ok();
                    1
                }
            }
        }
        Job::RollBack { previous, bad } => {
            log(&format!("{bad} didn't start cleanly; putting {} back", previous.display()));
            match folder.roll_back(previous, bad, pid, tries) {
                Ok(()) => {
                    log("the previous version is back");
                    0
                }
                Err(e) => {
                    log(&format!("couldn't go back: {e}"));
                    marker::remove(&folder.marker()).ok();
                    1
                }
            }
        }
    };
    if let Some((cwd, rest)) = &args.relaunch {
        let relaunch = Relaunch { args: rest.clone(), cwd: cwd.clone(), env: Vec::new(), env_remove: Vec::new() };
        if let Err(e) = relaunch.spawn(&folder.exe()) {
            log(&format!("couldn't start {}: {e}", folder.exe().display()));
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn install(dir: &Path, version: &str) -> Folder {
        let root = dir.join("Programs").join("ghost-tv");
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(root.join(EXE), format!("exe {version}")).unwrap();
        std::fs::write(root.join("lib").join("libmpv-2.dll"), format!("mpv {version}")).unwrap();
        Folder::new(root)
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut w = zip::ZipWriter::new(&mut out);
        for (name, bytes) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap();
        out.into_inner()
    }

    fn put(bytes: Vec<u8>) -> impl FnOnce(&Path) -> Result<(), UpdateError> {
        move |dest| std::fs::write(dest, bytes).map_err(|e| UpdateError::io("write", dest, &e))
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn stages_swaps_keeps_the_old_folder_and_confirms() {
        let dir = tempfile::tempdir().unwrap();
        let f = install(dir.path(), "0.1.0");
        f.writable().unwrap();
        let staged = f.stage(&v("0.2.0"), put(zip_of(&[(EXE, b"exe 0.2.0"), ("lib/libmpv-2.dll", b"mpv 0.2.0")]))).unwrap();
        assert_eq!(read(staged.join(EXE)), "exe 0.2.0");
        assert_eq!(read(f.exe()), "exe 0.1.0", "staging doesn't touch the install");
        // What the helper does once the app has exited:
        f.apply(&v("0.1.0"), &v("0.2.0"), 42, Tries::ONCE).unwrap();
        assert_eq!(read(f.exe()), "exe 0.2.0");
        assert_eq!(read(f.root().join("lib/libmpv-2.dll")), "mpv 0.2.0");
        let old = f.aside("old", 42);
        assert_eq!(read(old.join(EXE)), "exe 0.1.0", "the previous folder is kept");
        assert!(!f.staged().exists());
        assert_eq!(f.start(&v("0.2.0")), Start::Trial { from: v("0.1.0"), to: v("0.2.0") });
        f.confirm().unwrap();
        assert!(!old.exists() && !f.marker().exists(), "confirmed: the old folder is gone");
    }

    #[test]
    fn a_failed_swap_puts_the_install_back() {
        let dir = tempfile::tempdir().unwrap();
        let f = install(dir.path(), "0.1.0");
        // Nothing staged: the swap refuses before moving anything.
        assert!(f.apply(&v("0.1.0"), &v("0.2.0"), 7, Tries::ONCE).is_err());
        assert_eq!(read(f.exe()), "exe 0.1.0");
        // The helper notes it for the next start:
        let args = HelperArgs { job: Job::Update { from: v("0.1.0"), to: v("0.2.0") }, wait: 1, root: f.root().to_owned(), relaunch: None };
        assert_eq!(run_helper(&args, Tries::ONCE), 1);
        assert!(matches!(f.start(&v("0.1.0")), Start::ApplyFailed { version, .. } if version == v("0.2.0")));
        assert_eq!(read(f.exe()), "exe 0.1.0", "the install still works");
    }

    #[test]
    fn the_helper_rolls_a_failed_update_back() {
        let dir = tempfile::tempdir().unwrap();
        let f = install(dir.path(), "0.1.0");
        f.stage(&v("0.2.0"), put(zip_of(&[(EXE, b"exe 0.2.0")]))).unwrap();
        let update = HelperArgs { job: Job::Update { from: v("0.1.0"), to: v("0.2.0") }, wait: 1, root: f.root().to_owned(), relaunch: None };
        assert_eq!(run_helper(&update, Tries::ONCE), 0);
        assert!(matches!(f.start(&v("0.2.0")), Start::Trial { .. }));
        let previous = marker::read::<Marker>(&f.marker()).unwrap().previous;
        // 0.2.0 never confirmed: its next start hands the roll-back to 0.1.0's exe.
        let back = HelperArgs { job: Job::RollBack { previous, bad: v("0.2.0") }, wait: 1, root: f.root().to_owned(), relaunch: None };
        assert_eq!(run_helper(&back, Tries::ONCE), 0);
        assert_eq!(read(f.exe()), "exe 0.1.0");
        assert!(!f.marker().exists());
        assert_eq!(f.start(&v("0.1.0")), Start::RolledBack { bad: v("0.2.0") });
        f.confirm().unwrap();
        let left: Vec<_> = std::fs::read_dir(f.parent()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains("failed")).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn unpacking_refuses_escapes_and_needs_the_exe() {
        let dir = tempfile::tempdir().unwrap();
        let f = install(dir.path(), "0.1.0");
        let escape = f.stage(&v("0.2.0"), put(zip_of(&[(EXE, b"x"), ("../evil.exe", b"x")])));
        assert!(matches!(escape, Err(UpdateError::Archive { .. })), "{escape:?}");
        assert!(!f.parent().join("evil.exe").exists());
        let no_exe = f.stage(&v("0.2.0"), put(zip_of(&[("readme.txt", b"x")])));
        assert!(matches!(no_exe, Err(UpdateError::Archive { .. })));
        assert!(!f.staged().exists(), "nothing half-unpacked is kept");
        let not_zip = f.stage(&v("0.2.0"), put(b"not a zip".to_vec()));
        assert!(matches!(not_zip, Err(UpdateError::Archive { .. })));
    }

    #[test]
    fn unpacking_refuses_names_windows_cant_hold() {
        let dir = tempfile::tempdir().unwrap();
        let f = install(dir.path(), "0.1.0");
        let devices = ["CONIN$", "conout$.txt", "x/CLOCK$", "COM\u{b9}", "com\u{b2}.log", "x/LPT\u{b3}", "lpt\u{b9}.dll"];
        for name in ["tools/aux.txt", "NUL", "lpt1.dll", "x/com9", "a./b", "a /b", "c:stream", "x/y:z", "q?.txt", "pipe|"].into_iter().chain(devices) {
            let staged = f.stage(&v("0.2.0"), put(zip_of(&[(EXE, b"x"), (name, b"x")])));
            assert!(matches!(staged, Err(UpdateError::Archive { .. })), "{name}: {staged:?}");
        }
        let twins = f.stage(&v("0.2.0"), put(zip_of(&[(EXE, b"x"), ("tools/QJS.exe", b"x"), ("tools/qjs.exe", b"y")])));
        assert!(matches!(twins, Err(UpdateError::Archive { ref detail }) if detail.contains("only in case")), "{twins:?}");
        assert!(!f.staged().exists());
        for fine in ["auxiliary.txt", "console/x", "com10", "a.b/c.d", "con-figure", "conin", "clock", "com\u{b9}0", "lpt\u{b2}x"] {
            assert_eq!(windows_name_problem(fine), None, "{fine}");
        }
        assert_eq!(read(f.exe()), "exe 0.1.0", "the install is untouched");
    }

    #[test]
    fn helper_arguments_round_trip() {
        let os = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let parsed = HelperArgs::parse(os(&["update", "--from", "0.1.0", "--to", "0.2.0", "--wait", "12", "--root", "C:/x/ghost-tv", "--relaunch", "--cwd", "C:/", "--", "--scene", "grid"])).unwrap();
        assert_eq!(parsed.job, Job::Update { from: v("0.1.0"), to: v("0.2.0") });
        assert_eq!((parsed.wait, parsed.root.as_path()), (12, Path::new("C:/x/ghost-tv")));
        assert_eq!(parsed.relaunch, Some((PathBuf::from("C:/"), os(&["--scene", "grid"]))));
        assert!(HelperArgs::parse(os(&["update", "--from", "0.1.0", "--wait", "1", "--root", "x"])).is_none(), "no --to");
        assert!(HelperArgs::parse(os(&["explode"])).is_none());
        assert!(HelperArgs::parse(os(&["roll-back", "--previous", "x", "--bad", "0.2.0", "--wait", "1", "--root", "y", "--surprise"])).is_none());
    }

    #[test]
    fn retries_until_it_works() {
        let mut calls = 0;
        let quick = Tries { count: 5, quick: 5, quick_wait: Duration::ZERO, slow_wait: Duration::ZERO };
        let result = quick.run(|| {
            calls += 1;
            if calls < 3 { Err(std::io::Error::other("held")) } else { Ok(calls) }
        });
        assert_eq!(result.unwrap(), 3);
        assert!(quick.run(|| Err::<(), _>(std::io::Error::other("held"))).is_err());
    }
}
