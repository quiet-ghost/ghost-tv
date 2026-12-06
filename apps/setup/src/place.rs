//! Putting the payload in place: it unpacks beside the install folder and is swapped in with
//! renames, as the updater swaps versions (`ghost_update::folder`). Until the swap the install is
//! untouched; if the swap fails the previous version is put back, so a failed setup never leaves
//! a half-written install.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ghost_update::folder::{Folder, Tries};

use crate::product::EXE;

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

/// `<parent>\.<folder>.<what>`, where the updater keeps its folders too.
pub fn beside(root: &Path, what: &str) -> PathBuf {
    let name = root.file_name().map_or_else(|| "ghost-tv".to_owned(), |n| n.to_string_lossy().into_owned());
    root.parent().unwrap_or(root).join(format!(".{name}.{what}"))
}

/// What [`install`] did, for the log.
#[derive(Debug, Default)]
pub struct Placed {
    pub replaced: bool,
    /// Left behind (a folder a scanner still held); harmless, and the next setup or uninstall
    /// removes it.
    pub leftovers: Vec<PathBuf>,
}

/// Unpacks `zip` beside `root` and swaps it in.
pub fn install(zip: impl Read + Seek, root: &Path) -> Result<Placed, PlaceError> {
    let pid = std::process::id();
    let parent = root.parent().ok_or_else(|| PlaceError::Unchanged(format!("{} has no parent folder to install in", root.display())))?;
    std::fs::create_dir_all(parent).map_err(|e| PlaceError::Unchanged(format!("couldn't create {} ({e})", parent.display())))?;
    let staging = beside(root, &format!("setup-{pid}"));
    remove(&staging).map_err(|e| PlaceError::Unchanged(format!("couldn't clear {} ({e})", staging.display())))?;
    let unpacked = ghost_update::folder::extract_from(zip, &staging).map_err(|e| e.to_string()).and_then(|()| {
        if staging.join(EXE).is_file() { Ok(()) } else { Err(format!("the setup's archive has no {EXE} at its top")) }
    });
    if let Err(why) = unpacked {
        remove(&staging).ok();
        return Err(PlaceError::Unchanged(format!("couldn't unpack ghost-tv ({why})")));
    }
    let mut placed = Placed::default();
    if root.exists() {
        let aside = beside(root, &format!("setup-old-{pid}"));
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
    } else if let Err(e) = rename(&staging, root) {
        remove(&staging).ok();
        return Err(PlaceError::Unchanged(format!("couldn't move ghost-tv into {} ({e})", root.display())));
    }
    // An update staged for, or a trial of, the version just replaced would undo this install on
    // the next start.
    let folder = Folder::new(root.to_path_buf());
    for left in [folder.staged(), folder.marker()] {
        if remove(&left).is_err() {
            placed.leftovers.push(left);
        }
    }
    Ok(placed)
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

        let second = install(zip_of(dir.path(), "0.2.0"), &root).unwrap();
        assert!(second.replaced && second.leftovers.is_empty(), "{second:?}");
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "0.2.0");
        assert!(!root.join("left-by-0.1.0.txt").exists(), "the folder is replaced whole");
        assert!(!folder.staged().exists() && !folder.marker().exists());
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
        let zip = dir.path().join("no-exe.zip");
        archive::zip_folder(&package, &zip).unwrap();
        let err = install(Cursor::new(std::fs::read(zip).unwrap()), &root).unwrap_err();
        assert!(err.to_string().contains("no ghost-tv.exe"), "{err}");
        assert_eq!(std::fs::read_to_string(root.join(EXE)).unwrap(), "0.1.0");
        let beside: Vec<_> = std::fs::read_dir(root.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(beside, ["ghost-tv"]);
    }

    #[test]
    fn working_folders_sit_beside_the_install() {
        let root = Path::new("/x/Programs/ghost-tv");
        assert_eq!(beside(root, "setup-7"), Path::new("/x/Programs/.ghost-tv.setup-7"));
        assert_eq!(beside(root, "staged"), Folder::new(root.to_path_buf()).staged(), "the updater's names");
    }
}
