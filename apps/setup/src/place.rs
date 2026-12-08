//! Putting the payload in place: it unpacks beside the install folder and is swapped in with
//! renames, as the updater swaps versions (`ghost_update::folder`). Until the swap the install is
//! untouched; if the swap fails the previous version is put back, so a failed setup never leaves
//! a half-written install.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ghost_update::folder::{Folder, Tries};

use crate::paths;
use crate::product::{self, EXE};

/// A virus scanner can hold a just-written file a moment: a few seconds of tries.
const SWAP: Tries = Tries { count: 40, quick: 10, quick_wait: Duration::from_millis(20), slow_wait: Duration::from_millis(250) };

#[derive(Debug)]
pub enum PlaceError {
    /// Nothing was changed: the install (if any) is as it was.
    Unchanged(String),
    /// The swap failed and the previous version couldn't be put back.
    Broken(String),
}

impl std::fmt::Display for PlaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaceError::Unchanged(why) | PlaceError::Broken(why) => f.write_str(why),
        }
    }
}

/// The setup's working folders beside the install, `.<folder>.<what><pid>-<n>`: its staging
/// folder, the previous version set aside, and an uninstall's folder on its way out.
pub const SETUP_BESIDE: [&str; 3] = ["setup-", "setup-old-", "uninstall-"];
/// The uninstaller's moved copy beside the install, `.<folder>.uninstaller-<pid>-<n>.exe`.
pub const UNINSTALLER_COPY: (&str, &str) = ("uninstaller-", ".exe");

/// `<parent>\.<folder>.<what>`, where the updater keeps its folders too.
pub fn beside(root: &Path, what: &str) -> PathBuf {
    let name = root.file_name().map_or_else(|| "ghost-tv".to_owned(), |n| n.to_string_lossy().into_owned());
    root.parent().unwrap_or(root).join(format!(".{name}.{what}"))
}

/// Whether `entry`, a name beside the install folder `folder`, is one of the working entries the
/// setup or the updater make there ([`SETUP_BESIDE`], [`UNINSTALLER_COPY`],
/// `ghost_update::folder::BESIDE` and `BESIDE_PID`). Only these are ever removed beside it: a
/// user's `.<folder>.notes.txt` isn't one.
pub fn working(folder: &str, entry: &str) -> bool {
    let Some(what) = entry.strip_prefix('.').and_then(|e| e.strip_prefix(folder)).and_then(|e| e.strip_prefix('.')) else {
        return false;
    };
    let pid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u32>().is_ok_and(|p| p != 0);
    ghost_update::folder::BESIDE.contains(&what)
        || ghost_update::folder::BESIDE_TMP.iter().any(|record| ghost_update::folder::temp_pid(what, record).is_some())
        || ghost_update::folder::BESIDE_PID.iter().any(|name| what.strip_prefix(name).and_then(|w| w.strip_prefix('-')).is_some_and(pid))
        || SETUP_BESIDE.iter().any(|prefix| ghost_sys::leftover_pid(what, prefix, "").is_some())
        || ghost_sys::leftover_pid(what, UNINSTALLER_COPY.0, UNINSTALLER_COPY.1).is_some()
}

/// What [`install`] did, for the log.
#[derive(Debug, Default)]
pub struct Placed {
    pub replaced: bool,
    /// Left behind (a folder a scanner still held); harmless, and the next setup or uninstall
    /// removes it.
    pub leftovers: Vec<PathBuf>,
}

/// What's at the install folder before an install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Nothing yet.
    New,
    /// An empty folder.
    Empty,
    /// A ghost-tv install (it has [`MARKER`]): replaced whole.
    Install,
}

/// Whether ghost-tv may be installed at `root`, and what's there: refused when `root` is
/// protected ([`paths::refuse`]), a file, or a folder with anything in it that isn't a ghost-tv
/// install, since installing replaces the folder whole. Reads only.
pub fn target(root: &Path, protected: &[PathBuf]) -> Result<Target, String> {
    if let Some(why) = paths::refuse(root, protected) {
        return Err(why);
    }
    match std::fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Target::New),
        Err(e) => Err(format!("{} can't be read ({e})", root.display())),
        Ok(m) if !m.is_dir() => Err(format!("{} is a file, not a folder", root.display())),
        Ok(_) if product::is_install(root) => Ok(Target::Install),
        Ok(_) => match std::fs::read_dir(root).map(|mut entries| entries.next().is_none()) {
            Ok(true) => Ok(Target::Empty),
            Ok(false) => Err(format!(
                "{} already holds files and isn't a ghost-tv install, and installing would replace everything in it. Choose an empty or new folder (such as {}), or leave --dir out to install in the usual place",
                root.display(),
                root.join(product::FOLDER).display()
            )),
            Err(e) => Err(format!("{} can't be read ({e})", root.display())),
        },
    }
}

/// Unpacks `zip` beside `root` and swaps it in. Call [`target`] first: `root` must be new, empty
/// or an install. Working folders an earlier, interrupted setup left beside it go first.
pub fn install(zip: impl Read + Seek, root: &Path) -> Result<Placed, PlaceError> {
    let pid = std::process::id();
    let parent = root.parent().ok_or_else(|| PlaceError::Unchanged(format!("{} has no parent folder to install in", root.display())))?;
    std::fs::create_dir_all(parent).map_err(|e| PlaceError::Unchanged(format!("couldn't create {} ({e})", parent.display())))?;
    let mut placed = Placed::default();
    placed.leftovers.extend(stale(root, Stale::Setup));
    let staging = beside(root, &format!("{}{pid}-0", SETUP_BESIDE[0]));
    remove(&staging).map_err(|e| PlaceError::Unchanged(format!("couldn't clear {} ({e})", staging.display())))?;
    let unpacked = ghost_update::folder::extract_from(zip, &staging).map_err(|e| e.to_string()).and_then(|()| {
        if !staging.join(EXE).is_file() {
            Err(format!("the setup's archive has no {EXE} at its top"))
        } else if !product::is_install(&staging) {
            Err(format!("the setup's archive has no {}", product::MARKER))
        } else {
            Ok(())
        }
    });
    if let Err(why) = unpacked {
        remove(&staging).ok();
        return Err(PlaceError::Unchanged(format!("couldn't unpack ghost-tv ({why})")));
    }
    let existing = std::fs::symlink_metadata(root).is_ok();
    if existing && product::is_install(root) {
        let aside = beside(root, &format!("{}{pid}-0", SETUP_BESIDE[1]));
        if let Err(e) = Folder::new(root.to_path_buf()).swap_in(&staging, &aside, SWAP) {
            remove(&staging).ok();
            let installed = root.join(EXE).is_file();
            return Err(if installed {
                PlaceError::Unchanged(format!("couldn't replace the installed version ({e})"))
            } else {
                PlaceError::Broken(format!("couldn't replace the installed version ({e}); the previous version is in {}", aside.display()))
            });
        }
        placed.replaced = true;
        if remove(&aside).is_err() {
            placed.leftovers.push(aside);
        }
    } else {
        // New, or an empty folder (`target` refused anything else): only an empty one is removed.
        if existing && let Err(e) = std::fs::remove_dir(root) {
            remove(&staging).ok();
            return Err(PlaceError::Unchanged(format!("couldn't use {} ({e}); it must be empty", root.display())));
        }
        if let Err(e) = rename(&staging, root) {
            remove(&staging).ok();
            return Err(PlaceError::Unchanged(format!("couldn't move ghost-tv into {} ({e})", root.display())));
        }
    }
    // An update staged for, or a trial of, the version just replaced would undo this install on
    // the next start; a note for it would show an old message or refuse a version again.
    let folder = Folder::new(root.to_path_buf());
    for left in [folder.staged(), folder.marker(), folder.note()] {
        if remove(&left).is_err() {
            placed.leftovers.push(left);
        }
    }
    placed.leftovers.extend(stale(root, Stale::Uninstaller));
    Ok(placed)
}

/// What an earlier run of this program may have left beside the install.
#[derive(Clone, Copy)]
pub enum Stale {
    /// A setup's staging and set-aside folders, and an uninstall's folder on its way out.
    Setup,
    /// An uninstaller's moved copy whose delete didn't happen.
    Uninstaller,
}

/// Removes what `kind` names beside `root` whose process no longer runs; returns what stayed.
pub fn stale(root: &Path, kind: Stale) -> Vec<PathBuf> {
    let Some(parent) = root.parent() else { return Vec::new() };
    let name = root.file_name().map_or_else(|| product::FOLDER.to_owned(), |n| n.to_string_lossy().into_owned());
    let failed = match kind {
        Stale::Setup => SETUP_BESIDE
            .iter()
            .flat_map(|what| ghost_sys::remove_leftover_dirs(parent, &format!(".{name}.{what}")))
            .collect::<Vec<_>>(),
        Stale::Uninstaller => ghost_sys::remove_leftovers(parent, &format!(".{name}.{}", UNINSTALLER_COPY.0), UNINSTALLER_COPY.1),
    };
    failed.into_iter().map(|(path, _)| path).collect()
}

fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= SWAP.count => return Err(e),
            Err(_) => {
                std::thread::sleep(SWAP.slow_wait);
                tries += 1;
            }
        }
    }
}

/// Removes a file or a folder; one that isn't there is fine.
pub fn remove(path: &Path) -> std::io::Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{archive, layout};
    use std::io::Cursor;

    fn zip_of(dir: &Path, version: &str) -> Cursor<Vec<u8>> {
        let package = dir.join(format!("stage-{version}"));
        layout::complete(&package);
        std::fs::write(package.join(EXE), version).unwrap();
        let zip = dir.join(format!("{version}.zip"));
        archive::zip_folder(&package, &zip).unwrap();
        Cursor::new(std::fs::read(zip).unwrap())
    }

    #[test]
    fn installs_then_upgrades_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Programs").join("ghost-tv");
        let first = install(zip_of(dir.path(), "0.1.0"), &root).unwrap();
        assert!(!first.replaced && first.leftovers.is_empty());
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "0.1.0");
        std::fs::write(root.join("left-by-0.1.0.txt"), "x").unwrap();
        // The updater had staged something for 0.1.0 and recorded a trial.
        let folder = Folder::new(root.clone());
        std::fs::create_dir_all(folder.staged()).unwrap();
        std::fs::write(folder.marker(), "{}").unwrap();
        std::fs::write(folder.note(), r#"{"kind":"rolled_back","bad":"0.2.0"}"#).unwrap();

        let second = install(zip_of(dir.path(), "0.2.0"), &root).unwrap();
        assert!(second.replaced && second.leftovers.is_empty(), "{second:?}");
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "0.2.0");
        assert!(!root.join("left-by-0.1.0.txt").exists(), "the folder is replaced whole");
        assert!(!folder.staged().exists() && !folder.marker().exists() && !folder.note().exists());
        let beside: Vec<_> = std::fs::read_dir(root.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(beside, ["ghost-tv"], "no staging or old folder left");
    }

    #[test]
    fn a_bad_archive_leaves_the_install_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Programs").join("ghost-tv");
        install(zip_of(dir.path(), "0.1.0"), &root).unwrap();
        let err = install(Cursor::new(b"not a zip".to_vec()), &root).unwrap_err();
        assert!(matches!(err, PlaceError::Unchanged(_)), "{err}");
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "0.1.0");

        let package = dir.path().join("no-exe");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("readme.txt"), "x").unwrap();
        std::fs::write(package.join(product::MARKER), product::marker_text()).unwrap();
        let zip = dir.path().join("no-exe.zip");
        archive::zip_folder(&package, &zip).unwrap();
        let err = install(Cursor::new(std::fs::read(zip).unwrap()), &root).unwrap_err();
        assert!(err.to_string().contains("no ghost-tv.exe"), "{err}");
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "0.1.0");
        let beside: Vec<_> = std::fs::read_dir(root.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(beside, ["ghost-tv"]);
    }

    #[test]
    fn only_a_new_or_empty_folder_or_an_install_is_a_target() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("Local");
        let protected = [local.clone(), local.join("ghost-tv")];
        let docs = dir.path().join("Documents");
        std::fs::create_dir_all(docs.join("Taxes")).unwrap();
        std::fs::write(docs.join("Taxes").join("2025.pdf"), "keep me").unwrap();
        let err = target(&docs, &protected).unwrap_err();
        assert!(err.contains("isn't a ghost-tv install") && err.contains("empty or new folder"), "{err}");
        // Even with the two programs in it, a folder without the marker isn't an install.
        std::fs::write(docs.join(EXE), "x").unwrap();
        std::fs::write(docs.join(product::UNINSTALLER), "x").unwrap();
        assert!(target(&docs, &protected).is_err());
        assert_eq!(std::fs::read_to_string(docs.join("Taxes").join("2025.pdf")).unwrap(), "keep me");

        let empty = dir.path().join("Apps");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(target(&empty, &protected), Ok(Target::Empty));
        install(zip_of(dir.path(), "0.1.0"), &empty).unwrap();
        assert_eq!(std::fs::read_to_string(empty.join(EXE)).unwrap(), "0.1.0");
        assert_eq!(target(&empty, &protected), Ok(Target::Install));
        install(zip_of(dir.path(), "0.2.0"), &empty).unwrap();
        assert_eq!(std::fs::read_to_string(empty.join(EXE)).unwrap(), "0.2.0", "an existing install upgrades");

        assert_eq!(target(&local.join("Programs").join("ghost-tv"), &protected), Ok(Target::New));
        assert!(target(&local, &protected).unwrap_err().contains("never installs over"), "a protected folder");
        assert!(target(&local.join("ghost-tv"), &protected).is_err(), "the app's data folder");
        assert!(target(&local.join("Programs").join("..").join("ghost-tv"), &protected).is_err(), "the data folder through ..");
        let file = dir.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(target(&file, &protected).unwrap_err().contains("is a file"));
    }

    #[test]
    fn an_interrupted_setup_is_cleaned_up_by_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Programs").join("ghost-tv");
        let programs = root.parent().unwrap().to_path_buf();
        // A pid no system hands out: those processes have ended.
        for name in [".ghost-tv.setup-4000000000-0", ".ghost-tv.setup-old-4000000000-0", ".ghost-tv.uninstall-4000000000-0"] {
            std::fs::create_dir_all(programs.join(name).join("big")).unwrap();
        }
        std::fs::write(programs.join(".ghost-tv.uninstaller-4000000000-0.exe"), "x").unwrap();
        let mine = format!(".ghost-tv.setup-{}-1", std::process::id());
        std::fs::create_dir_all(programs.join(&mine)).unwrap();
        std::fs::create_dir_all(programs.join("other-app")).unwrap();
        install(zip_of(dir.path(), "0.1.0"), &root).unwrap();
        let mut left: Vec<_> = std::fs::read_dir(&programs).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [mine, "ghost-tv".to_owned(), "other-app".to_owned()], "a running process's folder stays");
    }

    #[test]
    fn working_folders_sit_beside_the_install() {
        let root = Path::new("/x/Programs/ghost-tv");
        assert_eq!(beside(root, "setup-7"), Path::new("/x/Programs/.ghost-tv.setup-7"));
        assert_eq!(beside(root, "staged"), Folder::new(root.to_path_buf()).staged(), "the updater's names");
    }

    #[test]
    fn only_the_working_names_are_ours() {
        let folder = Folder::new(PathBuf::from("/x/Programs/ghost-tv"));
        for path in [folder.staged(), folder.updates(), folder.marker(), folder.note()] {
            assert!(working("ghost-tv", &path.file_name().unwrap().to_string_lossy()), "{}", path.display());
        }
        for name in [".ghost-tv.update.json.9.tmp", ".ghost-tv.update-note.json.10.tmp", ".ghost-tv.old-1", ".ghost-tv.failed-22", ".ghost-tv.probe-3", ".ghost-tv.setup-4-0", ".ghost-tv.setup-old-5-1", ".ghost-tv.uninstall-6-0", ".ghost-tv.uninstaller-7-0.exe"] {
            assert!(working("ghost-tv", name), "{name}");
        }
        assert!(working("Media", ".Media.staged"), "named after a custom folder");
        let mine = [
            ".ghost-tv.mine.txt",
            ".ghost-tv.old-",
            ".ghost-tv.old-0",
            ".ghost-tv.old-1x",
            ".ghost-tv.setup-4",
            ".ghost-tv.setup-4-0.zip",
            ".ghost-tv.uninstaller-7-0",
            ".ghost-tv.staged.bak",
            ".ghost-tv.staged",
            "ghost-tv.staged",
            ".ghost-tvx.staged",
        ];
        for name in mine.iter().filter(|n| **n != ".ghost-tv.staged") {
            assert!(!working("ghost-tv", name), "{name}");
        }
        assert!(!working("Media", ".Media.notes.txt"));
        assert!(!working("Media", ".ghost-tv.staged"), "another folder's");
    }
}
