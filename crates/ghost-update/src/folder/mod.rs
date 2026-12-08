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
        std::fs::create_dir_all(&updates).map_err(|e| UpdateError::io("create", &updates, &e))?;
        marker::remove(&self.manifest())?;
        let archive = updates.join(format!("ghost-tv-{to}.zip"));
        let staged = fetch(&archive).and_then(|()| self.unpack(&archive));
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

    /// Unpacks `archive` as the staged update; on failure nothing is left of it.
    fn unpack(&self, archive: &Path) -> Result<Vec<String>, UpdateError> {
        self.check_space(unpack::unpacked_size(archive)?)?;
        let staged = self.staged();
        self.clear(&staged)?;
        std::fs::create_dir(&staged).map_err(|e| UpdateError::io("create", &staged, &e))?;
        // Marked from the start, so an interrupted unpack is still ghost-tv's to clear; the zip's
        // own marker replaces it.
        let placeholder = std::fs::write(staged.join(install_mark::MARKER), format!("{}\n", install_mark::APP_ID)).map_err(|e| UpdateError::io("write", &staged, &e));
        let result = placeholder.and_then(|()| extract(archive, &staged)).and_then(|()| self.check_staged());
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
            Ok(m) if m.is_dir() && install_mark::is_install(path) => remove_dir(path),
            Ok(_) => Err(UpdateError::Listing(format!("{} isn't ghost-tv's (it has no {}), so it was left; move it away", path.display(), install_mark::MARKER))),
        }
    }

    /// Call as the app quits: the applier waits for this process to exit.
    pub fn hand_off(&self, from: &Version, to: &Version, token: &str, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        let mut args: Vec<OsString> = vec!["update".into(), "--from".into(), from.to_string().into(), "--to".into(), to.to_string().into(), "--token".into(), token.into()];
        self.start_helper(&self.staged(), &mut args, relaunch)
    }

    fn start_helper(&self, from_folder: &Path, args: &mut Vec<OsString>, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        let dir = self.updates().join(format!("{HELPER_DIR}{}", std::process::id()));
        remove_dir(&dir)?;
        std::fs::create_dir_all(&dir).map_err(|e| UpdateError::io("create", &dir, &e))?;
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
            Verdict::Failed { bad, back_to } => {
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

    /// A whole version set aside beside the install: `.<folder>.old-<pid>`, marked, not a link.
    fn is_version_aside(&self, path: &Path) -> bool {
        self.ours(path) && !is_link(path) && install_mark::is_install(path) && path.join(&self.exe).is_file()
    }

    /// The new version started cleanly: the previous one, the trial marker and the update's
    /// working files go.
    pub fn confirm(&self) -> Result<(), UpdateError> {
        if let Some(m) = marker::read::<Marker>(&self.marker())
            && self.ours(&m.previous)
        {
            self.clear(&m.previous)?;
        }
        marker::remove(&self.marker())?;
        self.tidy(tidy::When::Confirmed);
        Ok(())
    }

    /// Removes what [`tidy`] plans; whatever can't go now is left for the next time.
    fn tidy(&self, when: tidy::When) {
        let running = |pid: u32| pid == std::process::id() || !ghost_sys::wait_for_exit(pid, Duration::ZERO);
        let beside = listing(self.parent(), install_mark::is_install);
        for removal in tidy::beside(&self.name(), &beside, when, running) {
            apply_removal(self.parent(), &removal);
        }
        let updates = self.updates();
        if is_link(&updates) || !updates.is_dir() {
            return;
        }
        let entries = listing(&updates, |path| helper_only(path, &self.exe));
        for removal in tidy::updates(&entries, self.staged().exists(), when, running) {
            apply_removal(&updates, &removal);
        }
        std::fs::remove_dir(&updates).ok();
    }

    /// Renames the install aside and `incoming` into its place, in one transaction where the volume
    /// takes one. On failure the install is as it was.
    pub fn swap_in(&self, incoming: &Path, aside: &Path, tries: Tries) -> Result<Swapped, UpdateError> {
        if !incoming.join(&self.exe).is_file() {
            return Err(UpdateError::Archive { detail: format!("{} has no {}", incoming.display(), self.exe) });
        }
        self.clear(aside)?;
        let mut attempt = 0;
        loop {
            let tried = match ghost_sys::swap_dirs_atomically(&self.root, incoming, aside) {
                Ok(()) => return Ok(Swapped::Transacted),
                Err(ghost_sys::SwapError::Unsupported(why)) => match self.swap_renaming(incoming, aside) {
                    Ok(()) => return Ok(Swapped::Renamed { why: why.to_string() }),
                    Err(Renaming::Unchanged(e)) => e,
                    Err(Renaming::Broken(e)) => return Err(e),
                },
                Err(ghost_sys::SwapError::Failed(e)) => e,
            };
            attempt += 1;
            if attempt >= tries.count {
                return Err(UpdateError::Busy { folder: self.root.clone(), detail: tried.to_string() });
            }
            tries.wait(attempt);
        }
    }

    fn swap_renaming(&self, incoming: &Path, aside: &Path) -> Result<(), Renaming> {
        std::fs::rename(&self.root, aside).map_err(Renaming::Unchanged)?;
        if let Err(e) = std::fs::rename(incoming, &self.root) {
            return Err(match std::fs::rename(aside, &self.root) {
                Ok(()) => Renaming::Unchanged(e),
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
    Unchanged(std::io::Error),
    Broken(UpdateError),
}

/// `needed` bytes and [`SPARE_BYTES`] must fit in `free` on the volume of `folder`.
fn enough_space(folder: &Path, needed: u64, free: u64) -> Result<(), UpdateError> {
    let needed = needed.saturating_add(SPARE_BYTES);
    if free >= needed { Ok(()) } else { Err(UpdateError::Space { folder: folder.to_owned(), needed, available: free }) }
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

fn apply_removal(dir: &Path, removal: &tidy::Remove) {
    let result = match removal {
        tidy::Remove::Folder(name) => remove_dir(&dir.join(name)).map_err(|e| e.to_string()),
        tidy::Remove::Empty(name) => std::fs::remove_dir(dir.join(name)).map_err(|e| e.to_string()),
        tidy::Remove::File(name) => marker::remove(&dir.join(name)).map_err(|e| e.to_string()),
    };
    if let Err(e) = result {
        eprintln!("ghost-tv: couldn't remove what an earlier update left in {} ({e}); it's tried again next time.", dir.display());
    }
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
