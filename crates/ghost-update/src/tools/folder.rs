//! The managed tools folder from the updater's side: one updater at a time (a lock file, so a
//! development build beside the installed app can't interleave with it), downloads and unpacks
//! in `.tmp/`, a version checked and then renamed into place whole with its marker already inside, the pointer
//! switched by an atomic rename, and old versions removed only when no ghost-tv holds them.
//! A crash at any step leaves the previous version in use; the next run clears `.tmp/`.

use std::fs::File;
use std::path::{Path, PathBuf};

use ghost_sys::managed::{self, Marker, Pointer, Slot, ToolVersion};
use ghost_sys::tools::Tool;

use crate::error::UpdateError;
use crate::http::Sha256;
use crate::tools::ToolError;
use crate::tools::list::Artifact;
use crate::tools::unpack::{self, LIMITS};

const UPDATE_LOCK: &str = ".update.lock";
/// The highest list sequence accepted, per [`crate::tools::list::SEQUENCE_EPOCH`].
fn sequence_file() -> String {
    format!(".sequence-{}", crate::tools::list::SEQUENCE_EPOCH)
}
const TMP: &str = ".tmp";
/// [`ToolsFolder::lock`]'s tries and the wait between them: at most 9 × 20 ms.
const LOCK_TRIES: u32 = 10;
const LOCK_GAP: std::time::Duration = std::time::Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolsFolder {
    root: PathBuf,
}

/// A version a signed list names, for [`ToolsFolder::install`].
#[derive(Clone, Copy, Debug)]
pub struct Wanted<'a> {
    pub tool: Tool,
    pub version: &'a ToolVersion,
    pub artifact: &'a Artifact,
    /// The list's.
    pub sequence: u64,
}

/// A version in place: its copy, its program, and whether this install just ran its start-up
/// check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub slot: Slot,
    pub exe: PathBuf,
    pub checked: bool,
}

/// Held while this process updates the folder.
#[derive(Debug)]
pub struct UpdateLock {
    _file: File,
}

impl ToolsFolder {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `None` while another ghost-tv is updating.
    ///
    /// Tried a few times over at most about 0.2 s first: a process this one forks (a tool, a
    /// player) inherits every open descriptor, this lock's included, until it execs, when
    /// close-on-exec (std opens every file with it) drops it. Another ghost-tv updating holds it
    /// for the whole update, so it still gives `None` within that bound.
    pub fn lock(&self) -> Result<Option<UpdateLock>, UpdateError> {
        self.lock_within(LOCK_TRIES, LOCK_GAP)
    }

    fn lock_within(&self, tries: u32, gap: std::time::Duration) -> Result<Option<UpdateLock>, UpdateError> {
        make_private_dirs(&self.root)?;
        let path = self.root.join(UPDATE_LOCK);
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| UpdateError::io("open", &path, &e))?;
        for attempt in 1..=tries.max(1) {
            match file.try_lock() {
                Ok(()) => return Ok(Some(UpdateLock { _file: file })),
                Err(std::fs::TryLockError::WouldBlock) if attempt < tries => std::thread::sleep(gap),
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(e)) => return Err(UpdateError::io("lock", &path, &e)),
            }
        }
        Ok(None)
    }

    /// The highest list sequence accepted here, by any ghost-tv.
    pub fn sequence(&self) -> u64 {
        std::fs::read_to_string(self.root.join(sequence_file())).ok().and_then(|t| t.trim().strip_prefix("sequence ").and_then(|n| n.parse().ok())).unwrap_or(0)
    }

    pub fn save_sequence(&self, _lock: &UpdateLock, sequence: u64) -> Result<(), UpdateError> {
        let path = self.root.join(sequence_file());
        let n = sequence.max(self.sequence());
        managed::write_atomic(&path, &format!("sequence {n}\n")).map_err(|e| UpdateError::io("write", &path, &e))
    }

    /// The tool's pointer, its current copy cleared unless it's verified.
    pub fn pointer(&self, tool: Tool) -> Pointer {
        let mut pointer = managed::read_pointer(&self.root, tool);
        if pointer.current.as_ref().is_some_and(|s| managed::verified(&self.root, tool, s).is_err()) {
            pointer.current = None;
        }
        pointer
    }

    pub fn set_pointer(&self, _lock: &UpdateLock, tool: Tool, pointer: &Pointer) -> Result<(), UpdateError> {
        let dir = managed::tool_dir(&self.root, tool);
        make_private_dirs(&dir)?;
        managed::write_pointer(&self.root, tool, pointer).map_err(|e| UpdateError::io("write", dir.join(managed::POINTER), &e))
    }

    /// What an earlier run left half done.
    pub fn clear_tmp(&self, _lock: &UpdateLock) {
        let tmp = self.root.join(TMP);
        if let Err(e) = std::fs::remove_dir_all(&tmp)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("ghost-tv: couldn't clear {} ({e}); trying again next time.", tmp.display());
        }
    }

    /// Puts `version` from `artifact` in place, in its own folder (`<version>_<id>`, so a
    /// re-published archive goes in beside a copy a running ghost-tv holds), unless it already is,
    /// verified. `fetch` must leave the archive at the path it's given, its size and SHA-256
    /// checked; `check` is the start-up check, run after the last write into the folder and
    /// before it can be used.
    pub fn install(&self, lock: &UpdateLock, wanted: &Wanted, fetch: &mut dyn FnMut(&Artifact, &Path) -> Result<(), UpdateError>, check: &dyn Fn(&Path) -> Result<(), String>) -> Result<Installed, ToolError> {
        let Wanted { tool, version, artifact, sequence } = *wanted;
        let slot = Slot::new(version, &artifact.sha256);
        let dir = managed::slot_dir(&self.root, tool, &slot);
        if let Ok((marker, exe)) = managed::verified(&self.root, tool, &slot)
            && marker.sha256 == artifact.sha256
            && marker.exe == artifact.exe
        {
            return Ok(Installed { slot, exe, checked: false });
        }
        // Only a copy of this very archive that isn't complete (an earlier crash, or edited by
        // hand) and that a running ghost-tv still holds can be in the way.
        if dir.exists() {
            self.remove_slot(lock, tool, &slot).map_err(|_| ToolError::InUse)?;
        }
        let tmp = self.root.join(TMP);
        make_private_dirs(&tmp)?;
        let stem = format!("{}-{}-{}", tool.name(), std::process::id(), crate::state::now_secs());
        let archive = tmp.join(format!("{stem}.zip"));
        let staged = tmp.join(&stem);
        let result = (|| {
            fetch(artifact, &archive)?;
            if sha256_of(&archive)? != artifact.sha256 {
                return Err(ToolError::Update(UpdateError::Hash));
            }
            unpack::unpack(&archive, &staged, &artifact.exe, LIMITS)?;
            std::fs::remove_file(&archive).ok();
            let marker = Marker { tool: tool.name().into(), version: version.clone(), exe: artifact.exe.clone(), sha256: artifact.sha256.clone(), sequence };
            write_new_private(&staged.join(managed::LOCK), "")?;
            write_new_private(&staged.join(managed::MARKER), &marker.encode())?;
            check(&staged.join(&artifact.exe)).map_err(ToolError::SelfCheck)?;
            make_private_dirs(&managed::tool_dir(&self.root, tool))?;
            std::fs::rename(&staged, &dir).map_err(|e| ToolError::Update(UpdateError::io("move into place", &dir, &e)))?;
            Ok(Installed { exe: dir.join(&artifact.exe), slot: slot.clone(), checked: true })
        })();
        if result.is_err() {
            std::fs::remove_file(&archive).ok();
            std::fs::remove_dir_all(&staged).ok();
        }
        result
    }

    /// Copies other than the pointer's current and previous ones, when no ghost-tv holds them.
    pub fn clean(&self, lock: &UpdateLock, tool: Tool) {
        let pointer = managed::read_pointer(&self.root, tool);
        let Ok(entries) = std::fs::read_dir(managed::tool_dir(&self.root, tool)) else { return };
        for entry in entries.flatten() {
            let Some(slot) = entry.file_name().to_str().and_then(Slot::from_dir_name) else { continue };
            let keep = [&pointer.current, &pointer.previous].iter().any(|s| s.as_ref() == Some(&slot));
            // One a running ghost-tv holds stays until it doesn't.
            if !keep && entry.file_type().is_ok_and(|t| t.is_dir()) {
                self.remove_slot(lock, tool, &slot).ok();
            }
        }
    }

    fn remove_slot(&self, _lock: &UpdateLock, tool: Tool, slot: &Slot) -> Result<(), UpdateError> {
        let dir = managed::slot_dir(&self.root, tool, slot);
        let lock_path = dir.join(managed::LOCK);
        match std::fs::OpenOptions::new().write(true).open(&lock_path) {
            Ok(file) => match file.try_lock() {
                Ok(()) => drop(file),
                Err(_) => return Err(UpdateError::io("remove", &dir, &std::io::Error::other("a running ghost-tv is using it"))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(UpdateError::io("open", &lock_path, &e)),
        }
        // Out of the way first, so nothing finds a half-removed version.
        let trash = self.root.join(TMP).join(format!("old-{}-{}-{}", tool.name(), slot.dir_name(), std::process::id()));
        make_private_dirs(&self.root.join(TMP))?;
        std::fs::rename(&dir, &trash).map_err(|e| UpdateError::io("remove", &dir, &e))?;
        std::fs::remove_dir_all(&trash).map_err(|e| UpdateError::io("remove", &trash, &e))
    }
}

fn make_private_dirs(path: &Path) -> Result<(), UpdateError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path).map_err(|e| UpdateError::io("create", path, &e))
}

/// Never through a link or over a file the archive left (it refuses those names; this holds
/// anyway).
fn write_new_private(path: &Path, text: &str) -> Result<(), UpdateError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| UpdateError::io("write", path, &e))?;
    std::io::Write::write_all(&mut file, text.as_bytes()).map_err(|e| UpdateError::io("write", path, &e))?;
    file.sync_all().map_err(|e| UpdateError::io("write", path, &e))
}

fn sha256_of(path: &Path) -> Result<String, UpdateError> {
    use std::io::Read as _;
    let mut file = File::open(path).map_err(|e| UpdateError::io("open", path, &e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| UpdateError::io("read", path, &e))?;
        if n == 0 {
            return Ok(hasher.hex());
        }
        hasher.update(buf.get(..n).unwrap_or_default());
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn folder() -> (tempfile::TempDir, ToolsFolder) {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = ToolsFolder::new(dir.path().join("tools"));
        (dir, folder)
    }

    /// Takes the lock through a descriptor of its own, as another process (or a forked child
    /// still holding an inherited one) would.
    fn hold(folder: &ToolsFolder) -> File {
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(folder.root().join(UPDATE_LOCK)).expect("open");
        file.try_lock().expect("lock");
        file
    }

    #[test]
    fn a_lock_released_within_the_retry_window_is_taken() {
        let (_dir, folder) = folder();
        folder.lock().expect("lock").expect("free");
        let held = hold(&folder);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(held);
        });
        let started = Instant::now();
        assert!(folder.lock().expect("lock").is_some(), "a child's inherited descriptor goes when it execs");
        assert!(started.elapsed() < Duration::from_millis(500));
        release.join().expect("release");
    }

    #[test]
    fn a_lock_held_throughout_is_busy_within_the_bound() {
        let (_dir, folder) = folder();
        folder.lock().expect("lock").expect("free");
        let _held = hold(&folder);
        let started = Instant::now();
        assert!(folder.lock().expect("lock").is_none(), "another ghost-tv is updating");
        let waited = started.elapsed();
        assert!(waited >= LOCK_GAP * (LOCK_TRIES - 1), "it tried for the whole window: {waited:?}");
        assert!(waited < Duration::from_millis(900), "and gave up well under a second: {waited:?}");
        assert!(folder.lock_within(1, Duration::ZERO).expect("lock").is_none(), "one try, no wait");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_lock_file_is_closed_on_exec() {
        use std::os::fd::AsRawFd as _;
        let (_dir, folder) = folder();
        let lock = folder.lock().expect("lock").expect("free");
        let fdinfo = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", lock._file.as_raw_fd())).expect("fdinfo");
        let flags = fdinfo.lines().find_map(|l| l.strip_prefix("flags:")).map(str::trim).expect("flags");
        let flags = u32::from_str_radix(flags, 8).expect("octal");
        assert_ne!(flags & 0o2_000_000, 0, "O_CLOEXEC: a child keeps it only until it execs (flags {flags:o})");
    }
}
