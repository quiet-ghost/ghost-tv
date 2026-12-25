//! Linux: the AppImage is replaced by one `rename(2)` from a private folder on the same
//! filesystem; the running app keeps its mounted image. The old file stays as `<name>.previous`
//! until the new version confirms its start.

use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::error::UpdateError;
use crate::marker::{self, Marker, Note, Stage, Start, Verdict};
use crate::version::{self, Version};

/// How long a downloaded AppImage gets to answer `--version`: it mounts itself first, which a cold
/// or scanned disk makes slow.
const PROBE_WAIT: Duration = Duration::from_secs(60);
/// The answer is one short line.
const MAX_ANSWER_BYTES: u64 = 4 * 1024;
/// Linux's "exec format error".
const ENOEXEC: i32 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppImage {
    path: PathBuf,
}

impl AppImage {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("/"))
    }

    fn name(&self) -> String {
        self.path.file_name().map_or_else(|| "ghost-tv.AppImage".to_owned(), |n| n.to_string_lossy().into_owned())
    }

    pub fn previous(&self) -> PathBuf {
        let mut name = OsString::from(self.path.file_name().unwrap_or_default());
        name.push(".previous");
        self.dir().join(name)
    }

    pub fn marker(&self) -> PathBuf {
        self.dir().join(format!(".{}.update.json", self.name()))
    }

    pub fn note(&self) -> PathBuf {
        self.dir().join(format!(".{}.update-note.json", self.name()))
    }

    fn staging(&self) -> PathBuf {
        self.dir().join(format!(".{}.update-{}", self.name(), std::process::id()))
    }

    /// 0700, so no one can swap the file before it's checked.
    fn make_staging(&self) -> Result<PathBuf, UpdateError> {
        let dir = self.staging();
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| UpdateError::io("clear", &dir, &e))?;
        }
        #[cfg(unix)]
        let builder = {
            let mut b = std::fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b
        };
        #[cfg(not(unix))]
        let builder = std::fs::DirBuilder::new();
        builder.create(&dir).map_err(|e| UpdateError::io("create", &dir, &e))?;
        Ok(dir)
    }

    /// The same probe the update makes.
    pub fn writable(&self) -> Result<(), UpdateError> {
        let dir = self.make_staging()?;
        std::fs::remove_dir(&dir).map_err(|e| UpdateError::io("remove", &dir, &e))
    }

    /// `fetch` must verify the download.
    pub fn install(&self, from: &Version, to: &Version, fetch: impl FnOnce(&Path) -> Result<(), UpdateError>) -> Result<(), UpdateError> {
        let staging = self.make_staging()?;
        let result = self.install_from(&staging, from, to, fetch);
        std::fs::remove_dir_all(&staging).ok();
        result
    }

    fn install_from(&self, staging: &Path, from: &Version, to: &Version, fetch: impl FnOnce(&Path) -> Result<(), UpdateError>) -> Result<(), UpdateError> {
        let new = staging.join(self.name());
        fetch(&new)?;
        make_executable(&new)?;
        let previous = self.previous();
        marker::remove(&previous)?;
        if std::fs::hard_link(&self.path, &previous).is_err() {
            std::fs::copy(&self.path, &previous).map_err(|e| UpdateError::io("keep a copy of", &self.path, &e))?;
        }
        let m = Marker { from: from.to_string(), to: to.to_string(), previous: previous.clone(), stage: Stage::Applied };
        let placed = marker::write(&self.marker(), &m).and_then(|()| std::fs::rename(&new, &self.path).map_err(|e| UpdateError::io("replace", &self.path, &e)));
        if placed.is_err() {
            marker::remove(&self.marker()).ok();
            marker::remove(&previous).ok();
        }
        placed?;
        sync_dir(self.dir());
        Ok(())
    }

    /// A rollback renames the previous file back, so `relaunch` is what to start instead.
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
            Verdict::Failed { bad, back_to } => self.roll_back(bad, back_to),
            // Only Windows records a window being up; as a confirmed start.
            Verdict::Kept { .. } => {
                if let Err(e) = self.confirm(running) {
                    eprintln!("ghost-tv: couldn't finish the last update's trial ({e}).");
                }
                Start::Normal
            }
        }
    }

    fn roll_back(&self, bad: Version, back_to: Version) -> Start {
        let previous = self.previous();
        if !previous.is_file() {
            eprintln!("ghost-tv: {bad} didn't start cleanly last time, and {} is gone, so it can't go back to {back_to}.", previous.display());
            marker::remove(&self.marker()).ok();
            return Start::Normal;
        }
        if let Err(e) = std::fs::rename(&previous, &self.path) {
            eprintln!("ghost-tv: {bad} didn't start cleanly last time, and going back to {back_to} failed ({e}); starting {bad} again.");
            marker::remove(&self.marker()).ok();
            return Start::Normal;
        }
        marker::remove(&self.marker()).ok();
        if let Err(e) = marker::write(&self.note(), &Note::RolledBack { bad: bad.to_string() }) {
            eprintln!("ghost-tv: couldn't leave a note about going back ({e}).");
        }
        sync_dir(self.dir());
        Start::RollingBack { bad, back_to, relaunch: Some(self.path.clone()) }
    }

    /// Ends `running`'s trial: the marker and the copy kept for going back are removed. Any other
    /// marker stays, with that copy: the next version can be put in place before this one is
    /// confirmed, and both are then its.
    pub fn confirm(&self, running: &Version) -> Result<(), UpdateError> {
        let on_trial = marker::read::<Marker>(&self.marker())
            .is_some_and(|m| m.stage != Stage::Applied && Version::parse(&m.to).is_ok_and(|to| to.precedence(running).is_eq()));
        if !on_trial {
            return Ok(());
        }
        marker::remove(&self.previous())?;
        marker::remove(&self.marker())
    }
}

fn make_executable(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| UpdateError::io("make executable", path, &e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Whether the downloaded `image` starts on this system and is `version`: it's run with
/// `--version`, as a relaunch would start it. One that can't start at all (a missing library, a
/// broken file) has to be caught before it replaces the app: rolling back is the new version's own
/// code, which would never run.
pub fn answers(image: &Path, version: &Version) -> Result<(), UpdateError> {
    answers_within(image, version, PROBE_WAIT)
}

fn answers_within(image: &Path, version: &Version, wait: Duration) -> Result<(), UpdateError> {
    make_executable(image)?;
    // A file, not a pipe: nothing fills up, and a process it leaves behind can't hold the read open.
    let mut name = image.file_name().unwrap_or_default().to_owned();
    name.push(".answer");
    let answer = image.with_file_name(name);
    let result = run_for_version(image, &answer, wait).and_then(|status| {
        let mut said = Vec::new();
        std::fs::File::open(&answer).and_then(|f| f.take(MAX_ANSWER_BYTES).read_to_end(&mut said)).map_err(|e| UpdateError::io("read", &answer, &e))?;
        let checked = if status.success() { version::answers(&String::from_utf8_lossy(&said), version) } else { Err(format!("--version failed ({status})")) };
        checked.map_err(|detail| UpdateError::NotStarting { detail })
    });
    std::fs::remove_file(&answer).ok();
    result
}

/// Whether the system's refusal to start it is about the file: it isn't a program, or what runs it
/// (an interpreter, the loader) is missing. Running out of memory or processes, say, isn't.
fn cannot_ever_start(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || (cfg!(unix) && error.raw_os_error() == Some(ENOEXEC))
}

fn run_for_version(image: &Path, answer: &Path, wait: Duration) -> Result<ExitStatus, UpdateError> {
    let out = std::fs::File::create(answer).map_err(|e| UpdateError::io("create", answer, &e))?;
    let mut command = Command::new(image);
    command.arg("--version").stdin(Stdio::null()).stdout(out).stderr(Stdio::null());
    let (env, env_remove) = relaunch_env(std::env::vars_os());
    for name in env_remove {
        command.env_remove(name);
    }
    command.envs(env);
    let started = Instant::now();
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            // Another thread's fork can hold the download open for writing for a moment.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && started.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let detail = format!("it couldn't be started ({e})");
                return Err(if cannot_ever_start(&e) { UpdateError::NotStarting { detail } } else { UpdateError::NoAnswer { detail } });
            }
        }
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if started.elapsed() < wait => std::thread::sleep(Duration::from_millis(20)),
            result => {
                // The child alone: the runtime's mount process ends by itself once the app is gone,
                // and killing it would leave the mount behind.
                child.kill().ok();
                child.wait().ok();
                let detail = match result {
                    Err(e) => format!("it couldn't be watched ({e})"),
                    Ok(_) => format!("it didn't answer --version within {} s", wait.as_secs()),
                };
                return Err(UpdateError::NoAnswer { detail });
            }
        }
    }
}

/// The new runtime sets its own variables, and entries inside the old mount (`$APPDIR`) vanish
/// once this process exits. Returns what to set and what to remove.
pub fn relaunch_env(vars: impl IntoIterator<Item = (OsString, OsString)>) -> (Vec<(OsString, OsString)>, Vec<OsString>) {
    const RUNTIME: [&str; 4] = ["APPIMAGE", "APPDIR", "ARGV0", "OWD"];
    const LISTS: [&str; 5] = ["PATH", "LD_LIBRARY_PATH", "XDG_DATA_DIRS", "GSETTINGS_SCHEMA_DIR", "QT_PLUGIN_PATH"];
    let vars: Vec<(OsString, OsString)> = vars.into_iter().collect();
    let appdir = vars.iter().find(|(k, _)| k == "APPDIR").and_then(|(_, v)| v.to_str()).filter(|v| !v.is_empty()).map(str::to_owned);
    let mut set = Vec::new();
    let mut remove: Vec<OsString> = RUNTIME.iter().map(OsString::from).collect();
    let Some(appdir) = appdir else { return (set, remove) };
    for (key, value) in &vars {
        let (Some(k), Some(v)) = (key.to_str(), value.to_str()) else { continue };
        if !LISTS.contains(&k) || !v.contains(&appdir) {
            continue;
        }
        let kept: Vec<&str> = v.split(':').filter(|entry| !entry.is_empty() && !entry.starts_with(&appdir)).collect();
        if kept.is_empty() {
            remove.push(key.clone());
        } else {
            set.push((key.clone(), OsString::from(kept.join(":"))));
        }
    }
    (set, remove)
}

/// Best effort: makes the rename durable.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        d.sync_all().ok();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn fake(dir: &Path) -> AppImage {
        let path = dir.join("ghost-tv-x86_64.AppImage");
        std::fs::write(&path, b"#!/bin/sh\necho 0.1.0\n").unwrap();
        AppImage::new(path)
    }

    fn put(bytes: &'static [u8]) -> impl FnOnce(&Path) -> Result<(), UpdateError> {
        move |dest| std::fs::write(dest, bytes).map_err(|e| UpdateError::io("write", dest, &e))
    }

    #[test]
    fn relaunching_drops_the_old_mount() {
        let os = |k: &str, v: &str| (OsString::from(k), OsString::from(v));
        let (set, remove) = relaunch_env([
            os("APPDIR", "/tmp/.mount_ghostX"),
            os("APPIMAGE", "/home/a/ghost-tv.AppImage"),
            os("PATH", "/tmp/.mount_ghostX/usr/bin:/usr/bin"),
            os("LD_LIBRARY_PATH", "/tmp/.mount_ghostX/usr/lib"),
            os("HOME", "/home/a"),
        ]);
        assert_eq!(set, vec![os("PATH", "/usr/bin")]);
        assert!(remove.contains(&OsString::from("LD_LIBRARY_PATH")) && remove.contains(&OsString::from("APPIMAGE")));
        assert!(!remove.contains(&OsString::from("HOME")));
        let (set, remove) = relaunch_env([os("PATH", "/usr/bin")]);
        assert!(set.is_empty() && remove.len() == 4, "outside an AppImage only the runtime's variables go");
    }

    #[test]
    fn names_beside_the_appimage() {
        let a = AppImage::new(PathBuf::from("/opt/apps/ghost-tv.AppImage"));
        assert_eq!(a.previous(), PathBuf::from("/opt/apps/ghost-tv.AppImage.previous"));
        assert_eq!(a.marker(), PathBuf::from("/opt/apps/.ghost-tv.AppImage.update.json"));
    }

    #[test]
    fn replaces_in_place_keeps_the_previous_and_confirms() {
        let dir = tempfile::tempdir().unwrap();
        let a = fake(dir.path());
        a.writable().unwrap();
        a.install(&v("0.1.0"), &v("0.2.0"), put(b"#!/bin/sh\necho 0.2.0\n")).unwrap();
        assert_eq!(std::fs::read(a.path()).unwrap(), b"#!/bin/sh\necho 0.2.0\n", "replaced");
        assert_eq!(std::fs::read(a.previous()).unwrap(), b"#!/bin/sh\necho 0.1.0\n", "the previous one kept");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(a.path()).unwrap().permissions().mode() & 0o777, 0o755, "executable");
        }
        let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".update-")).collect();
        assert!(leftovers.is_empty(), "the download folder is gone: {leftovers:?}");
        let m: Marker = marker::read(&a.marker()).unwrap();
        assert_eq!((m.from.as_str(), m.to.as_str(), m.stage), ("0.1.0", "0.2.0", Stage::Applied));

        // The new version's first start:
        assert_eq!(a.start(&v("0.2.0")), Start::Trial { from: v("0.1.0"), to: v("0.2.0") });
        assert_eq!(marker::read::<Marker>(&a.marker()).unwrap().stage, Stage::Started);
        a.confirm(&v("0.2.0")).unwrap();
        assert!(!a.previous().exists() && !a.marker().exists(), "confirmed: nothing left to undo");
        assert_eq!(a.start(&v("0.2.0")), Start::Normal);
    }

    #[test]
    fn a_confirmation_ends_only_its_own_versions_trial() {
        let dir = tempfile::tempdir().unwrap();
        let a = fake(dir.path());
        let kept = |a: &AppImage| (marker::read::<Marker>(&a.marker()).map(|m| (m.to, m.stage)), a.previous().is_file());
        a.confirm(&v("0.1.0")).unwrap();
        a.install(&v("0.1.0"), &v("0.2.0"), put(b"two")).unwrap();
        a.confirm(&v("0.2.0")).unwrap();
        assert_eq!(kept(&a), (Some(("0.2.0".into(), Stage::Applied)), true), "not started yet, so not confirmed");
        assert!(matches!(a.start(&v("0.2.0")), Start::Trial { .. }));
        for other in ["0.1.0", "0.3.0"] {
            a.confirm(&v(other)).unwrap();
            assert_eq!(kept(&a), (Some(("0.2.0".into(), Stage::Started)), true), "{other} isn't on trial");
        }
        a.confirm(&v("0.2.0")).unwrap();
        assert_eq!(kept(&a), (None, false));
    }

    #[test]
    fn a_new_version_that_never_confirmed_is_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let a = fake(dir.path());
        a.install(&v("0.1.0"), &v("0.2.0"), put(b"broken")).unwrap();
        assert!(matches!(a.start(&v("0.2.0")), Start::Trial { .. }));
        // It crashed before confirming; the next launch is 0.2.0 again:
        assert_eq!(a.start(&v("0.2.0")), Start::RollingBack { bad: v("0.2.0"), back_to: v("0.1.0"), relaunch: Some(a.path().to_owned()) });
        assert_eq!(std::fs::read(a.path()).unwrap(), b"#!/bin/sh\necho 0.1.0\n", "the previous version is back");
        assert!(!a.previous().exists() && !a.marker().exists());
        // 0.1.0 starts and hears about it, once:
        assert_eq!(a.start(&v("0.1.0")), Start::RolledBack { bad: v("0.2.0") });
        assert_eq!(a.start(&v("0.1.0")), Start::Normal);
    }

    #[test]
    fn a_failed_download_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let a = fake(dir.path());
        let err = a.install(&v("0.1.0"), &v("0.2.0"), |_| Err(UpdateError::Hash)).unwrap_err();
        assert_eq!(err, UpdateError::Hash);
        assert_eq!(std::fs::read(a.path()).unwrap(), b"#!/bin/sh\necho 0.1.0\n");
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "no marker, no previous, no download folder: {names:?}");
        assert_eq!(a.start(&v("0.1.0")), Start::Normal);
    }

    #[test]
    fn a_stale_marker_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let a = fake(dir.path());
        a.install(&v("0.1.0"), &v("0.2.0"), put(b"new")).unwrap();
        // Someone put 0.1.0 back by hand:
        assert_eq!(a.start(&v("0.1.0")), Start::Normal);
        assert!(!a.marker().exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_download_must_answer_for_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("new.AppImage");
        let version = Version::dev(33);
        let probe = |script: &str, wait: Duration| {
            std::fs::write(&image, script).unwrap();
            answers_within(&image, &version, wait)
        };
        let long = Duration::from_secs(30);
        assert_eq!(probe("#!/bin/sh\n[ \"$1\" = --version ] && echo 'ghost-tv 0.0.0-dev-33'\n", long), Ok(()));
        for (script, why) in [
            ("#!/bin/sh\necho 'ghost-tv 0.0.0-dev-33'\nexit 1\n", "--version failed"),
            ("#!/bin/sh\necho 'ghost-tv 0.0.0-dev-32'\n", "printed \"ghost-tv 0.0.0-dev-32\""),
            ("#!/bin/sh\n", "printed \"\""),
            // Refused by the kernel, or handed to sh, which fails on it: either way it didn't start.
            ("\u{7f}ELF, and nothing a program has after it", ""),
            ("#!/nonexistent/interpreter\n", "it couldn't be started"),
        ] {
            let error = probe(script, long).unwrap_err();
            assert!(matches!(error, UpdateError::NotStarting { .. }), "{script:?}: {error:?}");
            let error = error.to_string();
            assert!(error.starts_with("the new version didn't start here (") && error.contains(why), "{script:?}: {error}");
        }
        // `exec`, so ending the child leaves nothing running.
        let started = Instant::now();
        let hung = probe("#!/bin/sh\nexec sleep 30\n", Duration::from_millis(300)).unwrap_err();
        assert!(matches!(hung, UpdateError::NoAnswer { .. }), "nothing learnt about it: {hung:?}");
        let hung = hung.to_string();
        assert!(hung.contains("couldn't be tried (it didn't answer --version within") && hung.ends_with("the next check tries again"), "{hung}");
        assert!(started.elapsed() < Duration::from_secs(20), "ended at the limit");
        // Something it started still holding its output doesn't hold up the answer.
        let started = Instant::now();
        assert_eq!(probe("#!/bin/sh\necho 'ghost-tv 0.0.0-dev-33'\nsleep 5 &\n", long), Ok(()));
        assert!(started.elapsed() < Duration::from_secs(4));
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "the answer's file is gone: {names:?}");
        // The system refusing for another reason (here, permission: it's a folder) says nothing either.
        let folder = dir.path().join("folder.AppImage");
        std::fs::create_dir(&folder).unwrap();
        let refused = answers_within(&folder, &version, long).unwrap_err();
        assert!(matches!(&refused, UpdateError::NoAnswer { detail } if detail.starts_with("it couldn't be started (")), "{refused:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_is_not_writable() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let a = fake(dir.path());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        // Root ignores modes (some CI containers): then there's nothing to test.
        let probe = std::fs::create_dir(dir.path().join("probe"));
        if probe.is_err() {
            assert!(a.writable().is_err());
        }
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}
