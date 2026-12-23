//! Windows: the install folder is swapped whole, since Windows won't replace a running program's
//! files. The steps (docs/releasing.md, "How a Windows update is applied"):
//!
//! 1. While the app runs, [`Folder::stage`] downloads the zip (its size and SHA-256 checked
//!    against the signed feed), unpacks it beside the install as `.<folder>.staged`, and records
//!    which install and version it's for, with a random token, in `.<folder>.updates\staged.json`.
//! 2. As the app quits, [`Folder::hand_off`] copies the staged version's exe (with the Visual C++
//!    runtime beside it) to `.<folder>.updates\helper-<pid>\` and starts it with [`HELPER_FLAG`],
//!    so neither folder holds a running program.
//! 3. That copy ([`apply`]) waits for the app to exit, checks the record, and swaps the folders
//!    in one NTFS transaction (two renames where the volume has none), keeping the previous version
//!    as `.<folder>.old-<pid>` until the new one has started once ([`Folder::start`],
//!    [`Folder::confirm`]).
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

pub mod apply;
pub mod place;
pub mod tidy;
mod unpack;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use apply::{HelperArgs, Host, Job, run_helper_if_asked};
pub use unpack::{entry_problem, extract, extract_from, windows_name_problem};

use crate::error::UpdateError;
use crate::feed::Target;
use crate::install::Relaunch;
use crate::install_mark;
use crate::marker::{self, Marker, Start, Verdict};
use crate::version::Version;

pub const HELPER_FLAG: &str = "--apply-update";
pub const EXE: &str = "ghost-tv.exe";
/// The Visual C++ runtime the install carries beside the exe: a copy of the exe needs it beside it
/// too, on a PC without the runtime installed.
const RUNTIME: [&str; 3] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"];
/// In `.updates`: the staged update's record, the appliers' folders, their log.
const MANIFEST: &str = "staged.json";
const HELPER_DIR: &str = "helper-";
const LOG: &str = "apply.log";
/// Left free after an update, so it never fills the disk.
const SPARE_BYTES: u64 = 256 << 20;

/// The updater's working entries beside the install folder, `.<folder>.<name>`: the staged update,
/// downloads, the trial marker and the note for the next start.
pub const BESIDE: [&str; 4] = ["staged", "updates", "update.json", "update-note.json"];
/// Those records as a process writes them, `.<folder>.<record>.<pid>.tmp` (`marker::temp_name`): left
/// behind only by a crash mid-write.
pub const BESIDE_TMP: [&str; 2] = ["update.json", "update-note.json"];

/// The pid in `<record>.<pid>.tmp`, a record's temporary name.
pub fn temp_pid(name: &str, record: &str) -> Option<u32> {
    let pid = name.strip_prefix(record)?.strip_prefix('.')?.strip_suffix(".tmp")?;
    (!pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).then(|| pid.parse().ok()).flatten().filter(|p| *p != 0)
}
/// And those named `.<folder>.<name>-<pid>`: the previous version set aside, a failed update's
/// folder, the writability probe.
pub const BESIDE_PID: [&str; 3] = ["old", "failed", "probe"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    root: PathBuf,
    exe: String,
}

/// The exiting app or a virus scanner can hold files a moment: quick tries, then a few more.
#[derive(Clone, Copy, Debug)]
pub struct Tries {
    pub count: u32,
    pub quick: u32,
    pub quick_wait: Duration,
    pub slow_wait: Duration,
}

impl Tries {
    /// About 30 seconds.
    pub const HELPER: Tries = Tries { count: 168, quick: 50, quick_wait: Duration::from_millis(10), slow_wait: Duration::from_millis(250) };
    pub const ONCE: Tries = Tries { count: 1, quick: 0, quick_wait: Duration::ZERO, slow_wait: Duration::ZERO };

    fn wait(self, attempt: u32) {
        std::thread::sleep(if attempt < self.quick { self.quick_wait } else { self.slow_wait });
    }
}

/// How [`Folder::swap_in`] swapped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Swapped {
    /// One NTFS transaction: a crash or a power loss leaves the old folder or the new, whole.
    Transacted,
    /// Two renames (`why`: the volume takes no transaction): for an instant the folder is absent.
    Renamed { why: String },
}

/// What the download step records for the applier: which install, which version, and a token
/// the hand-off passes on, so an applier acts only on the update it was started for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub root: PathBuf,
    pub from: String,
    pub to: String,
    /// The zip's, from the signed feed.
    pub sha256: String,
    pub token: String,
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

    /// Downloads, the appliers' copies, the staged update's record and `apply.log`.
    pub fn updates(&self) -> PathBuf {
        self.beside(BESIDE[1])
    }

    pub fn marker(&self) -> PathBuf {
        self.beside(BESIDE[2])
    }

    pub fn note(&self) -> PathBuf {
        self.beside(BESIDE[3])
    }

    pub fn manifest(&self) -> PathBuf {
        self.updates().join(MANIFEST)
    }

    pub fn log_path(&self) -> PathBuf {
        self.updates().join(LOG)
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

    /// The install the setup made, with nothing at its top it didn't put there. A marker without a
    /// listing (an early setup's) is held to `new_listing`, the incoming version's, once known.
    pub fn check_install(&self, new_listing: Option<&[String]>) -> Result<(), UpdateError> {
        if is_link(&self.root) || !install_mark::is_install(&self.root) {
            return Err(UpdateError::NotInstalled { folder: self.root.clone() });
        }
        let names = install_mark::foreign(&self.root, |name| new_listing.is_none_or(|l| l.iter().any(|n| n.eq_ignore_ascii_case(name)))).map_err(UpdateError::Listing)?;
        if names.is_empty() { Ok(()) } else { Err(UpdateError::Foreign { folder: self.root.clone(), names }) }
    }

    /// `fetch` must verify the download (`http::Client::download`). Returns the token for the
    /// hand-off.
    pub fn stage(&self, from: &Version, to: &Version, target: &Target, fetch: impl FnOnce(&Path) -> Result<(), UpdateError>) -> Result<String, UpdateError> {
        self.check_install(None)?;
        self.check_space(target.size.saturating_add(dir_size(&self.root)))?;
        let updates = self.updates();
        own_dir(&updates)?;
        marker::remove(&self.manifest())?;
        let archive = updates.join(format!("ghost-tv-{to}.zip"));
        marker::remove(&archive)?;
        let staged = fetch(&archive).and_then(|()| {
            let file = open_verified(&archive, target)?;
            self.unpack(file)
        });
        std::fs::remove_file(&archive).ok();
        let listing = staged?;
        let recorded = self.check_install(Some(&listing)).and_then(|()| {
            let token = new_token();
            let m = Manifest { root: self.root.clone(), from: from.to_string(), to: to.to_string(), sha256: target.sha256.clone(), token: token.clone() };
            marker::write(&self.manifest(), &m).map(|()| token)
        });
        if recorded.is_err() {
            self.clear(&self.staged()).ok();
        }
        recorded
    }

    /// Unpacks the verified archive, from the handle it was verified through, as the staged update;
    /// on failure nothing is left of it.
    fn unpack(&self, mut archive: std::fs::File) -> Result<Vec<String>, UpdateError> {
        use std::io::Seek as _;
        self.check_space(unpack::unpacked_size(&mut archive)?)?;
        archive.rewind().map_err(|e| UpdateError::Archive { detail: e.to_string() })?;
        let staged = self.staged();
        self.clear(&staged)?;
        std::fs::create_dir(&staged).map_err(|e| UpdateError::io("create", &staged, &e))?;
        // Marked from the start, so an interrupted unpack is still ghost-tv's to clear; the zip's
        // own marker replaces it.
        let placeholder = std::fs::write(staged.join(install_mark::MARKER), format!("{}\n", install_mark::APP_ID)).map_err(|e| UpdateError::io("write", &staged, &e));
        let result = placeholder.and_then(|()| extract_from(&mut archive, &staged)).and_then(|()| self.check_staged());
        if result.is_err() {
            self.clear(&staged).ok();
        }
        result
    }

    /// The staged update is a whole version: its exe, and exactly the top-level entries its marker
    /// lists. Returns the listing.
    pub fn check_staged(&self) -> Result<Vec<String>, UpdateError> {
        let staged = self.staged();
        let bad = |detail: String| Err(UpdateError::Archive { detail });
        if is_link(&staged) {
            return bad(format!("{} is a link", staged.display()));
        }
        let listing = install_mark::listed(&staged).unwrap_or_default();
        if listing.is_empty() {
            return bad(format!("it has no {} listing its files", install_mark::MARKER));
        }
        if !staged.join(&self.exe).is_file() {
            return bad(format!("it has no {} at its top", self.exe));
        }
        let unlisted = install_mark::foreign(&staged, |_| false).map_err(UpdateError::Listing)?;
        if !unlisted.is_empty() {
            return bad(format!("it holds {}, which its {} doesn't list", install_mark::some_of(&unlisted), install_mark::MARKER));
        }
        let missing: Vec<String> = listing.iter().filter(|n| std::fs::symlink_metadata(staged.join(n)).is_err()).cloned().collect();
        if !missing.is_empty() {
            return bad(format!("it lacks {}, which its {} lists", install_mark::some_of(&missing), install_mark::MARKER));
        }
        Ok(listing)
    }

    fn check_space(&self, needed: u64) -> Result<(), UpdateError> {
        let parent = self.parent();
        match ghost_sys::available_space(parent) {
            Ok(free) => enough_space(parent, needed, free),
            Err(e) => {
                eprintln!("ghost-tv: couldn't tell the free space beside {} ({e}); updating anyway.", self.root.display());
                Ok(())
            }
        }
    }

    /// Removes `path`, a working folder beside the install, only if it's ghost-tv's: not a link, and
    /// holding ghost-tv's marker. Anything else is left, and said.
    fn clear(&self, path: &Path) -> Result<(), UpdateError> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(UpdateError::io("read", path, &e)),
            Ok(_) if is_link(path) => Err(UpdateError::Listing(format!("{} is a link, so ghost-tv left it; move it away", path.display()))),
            Ok(m) if m.is_dir() && install_mark::is_install(path) => remove_marked(path),
            Ok(_) => Err(UpdateError::Listing(format!("{} isn't ghost-tv's (it has no {}), so it was left; move it away", path.display(), install_mark::MARKER))),
        }
    }

    /// Call as the app quits: the applier waits for this process to exit.
    pub fn hand_off(&self, from: &Version, to: &Version, token: &str, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        let mut args: Vec<OsString> = vec!["update".into(), "--from".into(), from.to_string().into(), "--to".into(), to.to_string().into(), "--token".into(), token.into()];
        self.start_helper(&self.staged(), &mut args, relaunch)
    }

    fn start_helper(&self, from_folder: &Path, args: &mut Vec<OsString>, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        own_dir(&self.updates())?;
        let dir = self.updates().join(format!("{HELPER_DIR}{}", std::process::id()));
        if is_link(&dir) {
            return Err(found_link(&dir));
        }
        remove_dir(&dir)?;
        std::fs::create_dir(&dir).map_err(|e| UpdateError::io("create", &dir, &e))?;
        for name in std::iter::once(self.exe.as_str()).chain(RUNTIME) {
            let source = from_folder.join(name);
            if name == self.exe || source.is_file() {
                std::fs::copy(&source, dir.join(name)).map_err(|e| UpdateError::io("copy", &source, &e))?;
            }
        }
        let helper = dir.join(&self.exe);
        let mut command = Command::new(&helper);
        command.arg(HELPER_FLAG).args(args.drain(..));
        command.arg("--wait").arg(std::process::id().to_string());
        if let Some(r) = relaunch {
            command.arg("--relaunch").arg("--cwd").arg(&r.cwd).arg("--").args(&r.args);
        }
        command.current_dir(self.updates());
        crate::install::detach(&mut command);
        command.spawn().map(drop).map_err(|e| UpdateError::io("start", &helper, &e))
    }

    /// A rollback runs the previous version's exe as the applier, so the app must exit at once.
    pub fn start(&self, running: &Version) -> Start {
        let found: Option<Marker> = marker::read(&self.marker());
        match marker::verdict(found.as_ref(), running) {
            // A ghost-tv started while an applier works on this install (a second launch, or the
            // one the applier relaunches as it finishes): it runs the version that's in place and
            // reads the applier's note, but leaves the trial marker and the working folders to the
            // applier; its open files make a swap still to come retry and give up.
            Verdict::None if self.applier_running() => marker::take_note(&self.note()).unwrap_or(Start::Normal),
            Verdict::Stale if self.applier_running() => Start::Normal,
            Verdict::None => {
                self.tidy(tidy::When::Start);
                marker::take_note(&self.note()).unwrap_or(Start::Normal)
            }
            Verdict::Stale => {
                marker::remove(&self.marker()).ok();
                self.tidy(tidy::When::Start);
                Start::Normal
            }
            Verdict::FirstStart { from, to } => {
                if let Some(mut m) = found {
                    m.stage = marker::Stage::Started;
                    if let Err(e) = marker::write(&self.marker(), &m) {
                        eprintln!("ghost-tv: couldn't record the update's first start ({e}); it can't be undone if it fails.");
                    }
                }
                Start::Trial { from, to }
            }
            Verdict::Kept { from, to } => {
                eprintln!("ghost-tv: {to} ended without quitting last time, after its window was up; keeping it, and {from}'s folder goes.");
                if let Err(e) = self.confirm() {
                    eprintln!("ghost-tv: couldn't finish the update's trial ({e}).");
                }
                Start::Normal
            }
            Verdict::Failed { bad, back_to } => {
                // Only the folder the trial marker names, and only if it's a whole version.
                let previous = found.map(|m| m.previous).filter(|p| self.is_version_aside(p));
                let Some(previous) = previous else {
                    eprintln!("ghost-tv: {bad} didn't start cleanly last time, and {back_to}'s folder is gone, so it can't go back.");
                    marker::remove(&self.marker()).ok();
                    return Start::Normal;
                };
                let mut args: Vec<OsString> = vec!["roll-back".into(), "--bad".into(), bad.to_string().into()];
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

    /// Named as this install's working entries are, beside it.
    fn ours(&self, path: &Path) -> bool {
        let prefix = format!(".{}.", self.name());
        path.parent() == Some(self.parent()) && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
    }

    /// A whole version set aside beside the install: `.<folder>.old-<pid>` exactly, marked, not a
    /// link.
    fn is_version_aside(&self, path: &Path) -> bool {
        let named = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(&format!(".{}.{}-", self.name(), BESIDE_PID[0]))).is_some_and(|pid| {
            !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())
        });
        named && path.parent() == Some(self.parent()) && !is_link(path) && install_mark::is_install(path) && path.join(&self.exe).is_file()
    }

    /// The new version's window is up: from now on only a recorded failure takes it back.
    pub fn shown(&self) {
        self.advance(marker::Stage::Started, marker::Stage::Shown);
    }

    /// The new version panicked during its trial, a panic that ends it: the next start takes it
    /// back. Never brings back a trial marker a confirmation removed.
    pub fn crashed(&self) {
        if let Some(m) = marker::read::<Marker>(&self.marker()) {
            self.advance(m.stage, marker::Stage::Crashed);
        }
    }

    fn advance(&self, from: marker::Stage, to: marker::Stage) {
        if let Some(mut m) = marker::read::<Marker>(&self.marker())
            && m.stage == from
            && matches!(from, marker::Stage::Started | marker::Stage::Shown)
        {
            m.stage = to;
            if let Err(e) = marker::write_if_present(&self.marker(), &m) {
                eprintln!("ghost-tv: couldn't record the update's trial ({e}).");
            }
        }
    }

    /// Whether an applier for this install is running now: its copy of the exe can't be opened for
    /// writing while it runs (Windows: a sharing violation; Linux: "text file busy"). Any other
    /// failure (read-only, access refused, a scanner's lock) isn't one, so a stale helper never
    /// stops the clean-up for good.
    pub fn applier_running(&self) -> bool {
        let updates = self.updates();
        if is_link(&updates) {
            return false;
        }
        std::fs::read_dir(&updates).into_iter().flatten().flatten().any(|e| {
            let named = e.file_name().to_str().is_some_and(|n| n.starts_with(HELPER_DIR));
            let exe = e.path().join(&self.exe);
            named && !is_link(&e.path()) && exe.is_file() && std::fs::OpenOptions::new().write(true).open(&exe).is_err_and(|e| in_use(&e))
        })
    }

    /// The new version started cleanly: the trial marker goes first (so nothing can take this
    /// version back now), then the previous one and the update's working files, as far as they can
    /// go now; what stays (a file a scanner or an Explorer window holds) goes at a later start.
    /// `Err` only when the trial marker stays.
    pub fn confirm(&self) -> Result<(), UpdateError> {
        let found = marker::read::<Marker>(&self.marker());
        marker::remove(&self.marker())?;
        if let Some(m) = found
            && self.ours(&m.previous)
            && let Err(e) = self.clear(&m.previous)
        {
            eprintln!("ghost-tv: the previous version stays beside the app for now ({e}); a later start removes it.");
        }
        self.tidy(tidy::When::Confirmed);
        Ok(())
    }

    /// Removes what [`tidy`] plans; whatever can't go now is left for the next time.
    fn tidy(&self, when: tidy::When) {
        if self.applier_running() {
            return;
        }
        let running = |pid: u32| pid == std::process::id() || !ghost_sys::wait_for_exit(pid, Duration::ZERO);
        let beside = listing(self.parent(), install_mark::is_install);
        for removal in tidy::beside(&self.name(), &beside, when, running) {
            apply_removal(self.parent(), &removal, &self.exe);
        }
        let updates = self.updates();
        if is_link(&updates) || !updates.is_dir() {
            return;
        }
        let entries = listing(&updates, |path| helper_only(path, &self.exe));
        for removal in tidy::updates(&entries, self.staged().exists(), when, running) {
            apply_removal(&updates, &removal, &self.exe);
        }
        std::fs::remove_dir(&updates).ok();
    }

    /// Renames the install aside and `incoming` into its place, in one transaction where the volume
    /// takes one. On failure the install is as it was.
    pub fn swap_in(&self, incoming: &Path, aside: &Path, tries: Tries) -> Result<Swapped, UpdateError> {
        self.swap_in_with(incoming, aside, tries, |from, to| std::fs::rename(from, to))
    }

    /// [`Folder::swap_in`], with the two-rename fallback's renames done by `rename`.
    fn swap_in_with(&self, incoming: &Path, aside: &Path, tries: Tries, rename: impl Fn(&Path, &Path) -> std::io::Result<()>) -> Result<Swapped, UpdateError> {
        if !incoming.join(&self.exe).is_file() {
            return Err(UpdateError::Archive { detail: format!("{} has no {}", incoming.display(), self.exe) });
        }
        self.clear(aside)?;
        let mut attempt = 0;
        let mut cleared_again = false;
        loop {
            // Checked before every try: a missing or replaced incoming folder ends the swap with the
            // install untouched, never a rename of the install away and back.
            self.check_incoming(incoming)?;
            let tried = match ghost_sys::swap_dirs_atomically(&self.root, incoming, aside) {
                Ok(()) => return Ok(Swapped::Transacted),
                Err(ghost_sys::SwapError::Missing(e)) => return Err(UpdateError::io("swap in", incoming, &e)),
                Err(ghost_sys::SwapError::Unsupported(why)) => match self.swap_renaming(incoming, aside, &rename) {
                    Ok(()) => return Ok(Swapped::Renamed { why: why.to_string() }),
                    Err(Renaming::NothingMoved(e)) => e,
                    // The install went aside and came back: not again now; the update is offered later.
                    Err(Renaming::PutBack(e)) => return Err(UpdateError::io("move into place", incoming, &e)),
                    Err(Renaming::Broken(e)) => return Err(e),
                },
                Err(ghost_sys::SwapError::Failed(e)) => e,
            };
            match retry(&tried) {
                Retry::Wait => {}
                // The aside folder came back: waiting won't clear it; clearing it once more may.
                Retry::Clear if !cleared_again => {
                    cleared_again = true;
                    self.clear(aside)?;
                    continue;
                }
                Retry::Clear => return Err(UpdateError::io("move aside", aside, &tried)),
                Retry::Stop => return Err(UpdateError::io("swap in", incoming, &tried)),
            }
            attempt += 1;
            if attempt >= tries.count {
                return Err(UpdateError::Busy { folder: self.root.clone(), detail: tried.to_string() });
            }
            tries.wait(attempt);
        }
    }

    /// The folder about to be swapped in is still a whole version: there, not a link, marked, with
    /// its exe.
    fn check_incoming(&self, incoming: &Path) -> Result<(), UpdateError> {
        if is_link(incoming) || !incoming.is_dir() || !install_mark::is_install(incoming) || !incoming.join(&self.exe).is_file() {
            return Err(UpdateError::Archive { detail: format!("{} is gone or isn't a whole ghost-tv any more", incoming.display()) });
        }
        Ok(())
    }

    fn swap_renaming(&self, incoming: &Path, aside: &Path, rename: &impl Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), Renaming> {
        rename(&self.root, aside).map_err(Renaming::NothingMoved)?;
        if let Err(e) = rename(incoming, &self.root) {
            return Err(match rename(aside, &self.root) {
                Ok(()) => Renaming::PutBack(e),
                Err(r) => Renaming::Broken(UpdateError::Io {
                    action: "put back",
                    path: self.root.clone(),
                    detail: format!("{e}; the previous version is at {} ({r})", aside.display()),
                }),
            });
        }
        Ok(())
    }

    /// The staged update's swap, as the applier makes it: checks the staged version and the
    /// install, records the trial, swaps. On failure the install is as it was and the trial
    /// marker is gone.
    pub fn apply(&self, from: &Version, to: &Version, pid: u32, tries: Tries) -> Result<Swapped, UpdateError> {
        self.apply_with(from, to, pid, |incoming, aside| self.swap_in(incoming, aside, tries))
    }

    fn apply_with(&self, from: &Version, to: &Version, pid: u32, swap: impl FnOnce(&Path, &Path) -> Result<Swapped, UpdateError>) -> Result<Swapped, UpdateError> {
        let listing = self.check_staged()?;
        self.check_install(Some(&listing))?;
        let old = self.aside(BESIDE_PID[0], pid);
        // Written first: a crash after the swap still leaves the new version on trial. A marker
        // left by a swap that didn't happen names a version that isn't running, which a start
        // forgets.
        let m = Marker { from: from.to_string(), to: to.to_string(), previous: old.clone(), stage: marker::Stage::Applied };
        marker::write(&self.marker(), &m)?;
        swap(&self.staged(), &old).inspect_err(|_| {
            marker::remove(&self.marker()).ok();
        })
    }
}

enum Renaming {
    /// The install couldn't be moved aside: nothing moved.
    NothingMoved(std::io::Error),
    /// The install was moved aside and put back after the incoming folder couldn't go in.
    PutBack(std::io::Error),
    Broken(UpdateError),
}

/// `needed` bytes and [`SPARE_BYTES`] must fit in `free` on the volume of `folder`.
fn enough_space(folder: &Path, needed: u64, free: u64) -> Result<(), UpdateError> {
    let needed = needed.saturating_add(SPARE_BYTES);
    if free >= needed { Ok(()) } else { Err(UpdateError::Space { folder: folder.to_owned(), needed, available: free }) }
}

/// Removes a marked folder with its marker last, so a delete that stops partway (a file held
/// open) leaves a folder still marked as ghost-tv's, which a later start can remove.
fn remove_marked(path: &Path) -> Result<(), UpdateError> {
    let entries = std::fs::read_dir(path).map_err(|e| UpdateError::io("remove", path, &e))?;
    let mut first = None;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                // Something unread may still be in there: the marker stays.
                first.get_or_insert(UpdateError::io("list", path, &e));
                continue;
            }
        };
        if entry.file_name() == install_mark::MARKER {
            continue;
        }
        let p = entry.path();
        let removed = if entry.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        if let Err(e) = removed
            && first.is_none()
        {
            first = Some(UpdateError::io("remove", &p, &e));
        }
    }
    if let Some(e) = first {
        return Err(e);
    }
    marker::remove(&path.join(install_mark::MARKER))?;
    std::fs::remove_dir(path).map_err(|e| UpdateError::io("remove", path, &e))
}

/// Makes `path` a folder ghost-tv writes in: made if missing, refused if it's a link (a planted
/// junction would send the writes elsewhere) or not a folder.
fn own_dir(path: &Path) -> Result<(), UpdateError> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if is_link(path) {
                Err(found_link(path))
            } else if path.is_dir() {
                Ok(())
            } else {
                Err(UpdateError::Listing(format!("{} isn't a folder, so ghost-tv left it; move it away, and the next check tries again", path.display())))
            }
        }
        Err(e) => Err(UpdateError::io("create", path, &e)),
    }
}

fn found_link(path: &Path) -> UpdateError {
    UpdateError::Listing(format!("{} is a link (a symbolic link or a junction), so ghost-tv won't write through it; remove it, and the next check tries again", path.display()))
}

/// Opens the downloaded archive once, with nobody else allowed to write, rename or delete it while
/// it's open, and checks its size and SHA-256 against the signed feed through that handle; returns
/// it rewound, so what's unpacked is what was checked.
fn open_verified(archive: &Path, target: &Target) -> Result<std::fs::File, UpdateError> {
    use std::io::{Read as _, Seek as _};
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    if is_link(archive) {
        return Err(found_link(archive));
    }
    let mut file = options.open(archive).map_err(|e| UpdateError::io("open", archive, &e))?;
    let mut hasher = crate::http::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size: u64 = 0;
    loop {
        let n = file.read(&mut buf).map_err(|e| UpdateError::io("read", archive, &e))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > target.size {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or_default());
    }
    if size != target.size {
        return Err(UpdateError::Size { expected: target.size, actual: size });
    }
    if hasher.hex() != target.sha256 {
        return Err(UpdateError::Hash);
    }
    file.rewind().map_err(|e| UpdateError::io("read", archive, &e))?;
    Ok(file)
}

/// What a failed swap attempt calls for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Retry {
    /// Something holds a file (a sharing violation, a transactional conflict, access refused):
    /// waiting can clear it.
    Wait,
    /// The aside name is taken (already exists; not empty, as Linux says it).
    Clear,
    /// Anything else (a folder not found, a bad name, a full disk): waiting won't help.
    Stop,
}

/// A file open in a running program: what writing to a running exe fails with.
fn in_use(e: &std::io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    const TEXT_FILE_BUSY: i32 = 26;
    e.raw_os_error() == Some(if cfg!(windows) { SHARING_VIOLATION } else { TEXT_FILE_BUSY })
}

fn retry(e: &std::io::Error) -> Retry {
    use std::io::ErrorKind;
    const SHARING_VIOLATION: i32 = 32;
    const TRANSACTIONAL_CONFLICT: i32 = 6800;
    let held = cfg!(windows) && matches!(e.raw_os_error(), Some(SHARING_VIOLATION | TRANSACTIONAL_CONFLICT));
    match e.kind() {
        _ if held => Retry::Wait,
        ErrorKind::PermissionDenied => Retry::Wait,
        ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => Retry::Clear,
        _ => Retry::Stop,
    }
}

/// A symbolic link or another reparse point (a junction): never followed, never deleted.
pub(crate) fn is_link(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// `dir`'s entries for a [`tidy`] plan; `ours` judges each folder.
fn listing(dir: &Path, ours: impl Fn(&Path) -> bool) -> Vec<tidy::Entry> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| {
            let path = e.path();
            let link = is_link(&path);
            let dir = !link && path.is_dir();
            tidy::Entry { name: e.file_name().to_string_lossy().into_owned(), dir, link, ours: dir && ours(&path) }
        })
        .collect()
}

/// A helper's folder holds the exe and its runtime only.
fn helper_only(dir: &Path, exe: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().all(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            e.path().is_file() && (name == exe || RUNTIME.contains(&name.as_str()))
        })
    })
}

fn apply_removal(dir: &Path, removal: &tidy::Remove, exe: &str) {
    let result = match removal {
        tidy::Remove::Helper(name) => remove_helper(&dir.join(name), exe),
        tidy::Remove::Folder(name) => remove_marked(&dir.join(name)).map_err(|e| e.to_string()),
        tidy::Remove::Empty(name) => std::fs::remove_dir(dir.join(name)).map_err(|e| e.to_string()),
        tidy::Remove::File(name) => marker::remove(&dir.join(name)).map_err(|e| e.to_string()),
    };
    if let Err(e) = result {
        eprintln!("ghost-tv: couldn't remove what an earlier update left in {} ({e}); it's tried again next time.", dir.display());
    }
}

/// An applier's folder, exe first: Windows won't delete a running program's file, so while the
/// applier runs (whatever happened to the app that started it) its folder stays whole.
fn remove_helper(dir: &Path, exe: &str) -> Result<(), String> {
    match std::fs::remove_file(dir.join(exe)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{} is in use ({e})", dir.display())),
        _ => {}
    }
    remove_dir(dir).map_err(|e| e.to_string())
}

/// The size of the files under `dir`, for the free-space check.
fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() && !is_link(&e.path()) => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

fn new_token() -> String {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 16];
    if ring::rand::SystemRandom::new().fill(&mut bytes).is_err() {
        // Still unique to this staging: the token pairs a hand-off with its update, it guards no secret.
        bytes[..8].copy_from_slice(&crate::state::now_secs().to_le_bytes());
        bytes[8..12].copy_from_slice(&std::process::id().to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn remove_dir(path: &Path) -> Result<(), UpdateError> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(UpdateError::io("remove", path, &e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
