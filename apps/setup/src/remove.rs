//! The uninstall's files: the install folder and the working folders beside it, and, only when
//! asked, the app's data folders. Never anything else.

use std::path::{Path, PathBuf};

use crate::paths;
use crate::place::{self, beside};
use crate::product;

/// Why `root` won't be deleted, if it shouldn't be: it must be a ghost-tv install (it holds
/// [`MARKER`](crate::product::MARKER)) and pass [`paths::refuse`] against `protected`.
pub fn refuse(root: &Path, protected: &[PathBuf]) -> Option<String> {
    if let Some(why) = paths::refuse(root, protected) {
        return Some(why);
    }
    if !product::is_install(root) {
        return Some(format!("{} isn't a ghost-tv install (it has no {})", root.display(), product::MARKER));
    }
    None
}

/// What the uninstall removed and what it couldn't.
#[derive(Debug, Default)]
pub struct Removed {
    pub removed: Vec<PathBuf>,
    pub left: Vec<(PathBuf, String)>,
}

/// Moves `root` aside, so the install is gone at once or not at all, then deletes it and the
/// working entries the updater and the setup make beside it ([`place::working`]: those names only),
/// except `keep` (the running uninstaller, moved there). `Err` when `root` couldn't be moved:
/// nothing was removed.
pub fn install(root: &Path, keep: Option<&Path>) -> Result<Removed, String> {
    let going = beside(root, &format!("{}{}-0", place::SETUP_BESIDE[2], std::process::id()));
    let mut tries = 0;
    while let Err(e) = std::fs::rename(root, &going) {
        tries += 1;
        if tries >= 20 {
            return Err(format!("couldn't remove {} ({e}); a program in it may be running. Nothing was removed", root.display()));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let mut done = Removed::default();
    let note = |done: &mut Removed, path: PathBuf, result: std::io::Result<()>| match result {
        Ok(()) => done.removed.push(path),
        Err(e) => done.left.push((path, e.to_string())),
    };
    let result = remove_retrying(&going);
    note(&mut done, root.to_path_buf(), result);
    let folder = root.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    if let (Some(parent), false) = (root.parent(), folder.is_empty()) {
        let siblings: Vec<PathBuf> = std::fs::read_dir(parent).into_iter().flatten().flatten().map(|e| e.path()).collect();
        for path in siblings {
            let ours = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| place::working(&folder, n));
            if ours && keep.is_none_or(|k| !paths::same(k, &path)) && path != going {
                let result = remove_retrying(&path);
                note(&mut done, path, result);
            }
        }
    }
    Ok(done)
}

/// Removes the app's data folders that exist.
pub fn data(folders: &[PathBuf]) -> Removed {
    let mut done = Removed::default();
    for folder in folders.iter().filter(|f| f.exists()) {
        match remove_retrying(folder) {
            Ok(()) => done.removed.push(folder.clone()),
            Err(e) => done.left.push((folder.clone(), e.to_string())),
        }
    }
    done
}

/// A scanner or an exiting helper can hold a file a moment.
fn remove_retrying(path: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match place::remove(path) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 20 => return Err(e),
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(250));
                tries += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(dir: &Path) -> PathBuf {
        let root = dir.join("Local").join("Programs").join("ghost-tv");
        std::fs::create_dir_all(root.join("tools")).unwrap();
        for f in [product::EXE, product::UNINSTALLER, "tools/qjs.exe"] {
            std::fs::write(root.join(f), f).unwrap();
        }
        std::fs::write(root.join(product::MARKER), product::marker_text()).unwrap();
        root
    }

    #[test]
    fn only_an_install_is_ever_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = installed(dir.path());
        let local = dir.path().join("Local");
        let data = local.join("ghost-tv");
        assert_eq!(refuse(&root, &[local.clone(), data.clone()]), None);
        assert!(refuse(Path::new("ghost-tv"), &[]).is_some(), "relative");
        assert!(refuse(&local, &[]).is_some(), "no marker in it");
        let other = dir.path().join("Other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(product::EXE), "x").unwrap();
        std::fs::write(other.join(product::UNINSTALLER), "x").unwrap();
        assert!(refuse(&other, &[]).unwrap().contains("isn't a ghost-tv install"), "the two programs without the marker");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join(product::MARKER), product::marker_text()).unwrap();
        assert!(refuse(&data, std::slice::from_ref(&data)).unwrap().contains("never installs over or deletes"), "the data folder, even marked");
        assert!(refuse(&root.join("..").join("..").join("ghost-tv"), std::slice::from_ref(&data)).is_some(), "the data folder through ..");
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("AppData")).unwrap();
        std::fs::write(profile.join(product::MARKER), product::marker_text()).unwrap();
        assert!(refuse(&profile, &[profile.join("AppData")]).is_some(), "a folder holding a protected one");
    }

    #[test]
    fn removes_the_install_and_its_working_folders_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = installed(dir.path());
        let programs = root.parent().unwrap().to_path_buf();
        let folders = [".ghost-tv.staged", ".ghost-tv.updates", ".ghost-tv.old-12", ".ghost-tv.failed-13", ".ghost-tv.probe-14", ".ghost-tv.setup-15-0", ".ghost-tv.setup-old-16-2"];
        for name in folders {
            std::fs::create_dir_all(programs.join(name)).unwrap();
        }
        for name in [".ghost-tv.update.json", ".ghost-tv.update-note.json", ".ghost-tv.uninstaller-17-0.exe"] {
            std::fs::write(programs.join(name), "{}").unwrap();
        }
        let me = programs.join(".ghost-tv.uninstaller-1-0.exe");
        std::fs::write(&me, "running").unwrap();
        std::fs::create_dir_all(programs.join("other-app")).unwrap();
        std::fs::create_dir_all(programs.join("ghost-tv-old-backup")).unwrap();
        // A user's files that merely start like the working entries.
        for name in [".ghost-tv.mine.txt", ".ghost-tv.old-backup", ".ghost-tv.setup-notes", ".ghost-tv.uninstaller-1-0.exe.txt", ".ghost-tv.staged.bak"] {
            std::fs::write(programs.join(name), "mine").unwrap();
        }
        let data = dir.path().join("Local").join("ghost-tv");
        std::fs::create_dir_all(&data).unwrap();

        let done = install(&root, Some(&me)).unwrap();
        assert!(done.left.is_empty(), "{:?}", done.left);
        let mut left: Vec<_> = std::fs::read_dir(&programs).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let kept = [".ghost-tv.mine.txt", ".ghost-tv.old-backup", ".ghost-tv.setup-notes", ".ghost-tv.staged.bak", ".ghost-tv.uninstaller-1-0.exe", ".ghost-tv.uninstaller-1-0.exe.txt", "ghost-tv-old-backup", "other-app"];
        assert_eq!(left, kept);
        assert!(data.is_dir(), "user data stays");
    }

    #[test]
    fn a_custom_folder_keeps_the_files_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Media");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(product::MARKER), product::marker_text()).unwrap();
        std::fs::write(dir.path().join(".Media.notes.txt"), "mine").unwrap();
        std::fs::create_dir_all(dir.path().join(".Media.staged")).unwrap();
        let done = install(&root, None).unwrap();
        assert!(done.left.is_empty(), "{:?}", done.left);
        assert!(dir.path().join(".Media.notes.txt").is_file(), "a user's file beside the install stays");
        assert!(!dir.path().join(".Media.staged").exists() && !root.exists());
    }

    #[test]
    fn data_folders_go_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (roaming, local) = (dir.path().join("Roaming").join("ghost-tv"), dir.path().join("Local").join("ghost-tv"));
        std::fs::create_dir_all(roaming.join("x")).unwrap();
        let done = data(&[roaming.clone(), local.clone()]);
        assert_eq!(done.removed, std::slice::from_ref(&roaming));
        assert!(!roaming.exists() && done.left.is_empty());
    }
}
