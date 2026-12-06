//! The uninstall's files: the install folder and the working folders beside it, and, only when
//! asked, the app's data folders. Never anything else.

use std::path::{Path, PathBuf};

use crate::place::{self, beside};
use crate::product::{EXE, UNINSTALLER};

/// Why `root` won't be deleted, if it shouldn't be: it must be an install (its program and
/// uninstaller in it), absolute, and none of `protected` (the profile, the app data roots, the
/// app's own data folders) nor a folder holding one of them.
pub fn refuse(root: &Path, protected: &[PathBuf]) -> Option<String> {
    if !root.is_absolute() || root.parent().is_none() {
        return Some(format!("{} isn't a full path to an install folder", root.display()));
    }
    if !root.join(EXE).is_file() || !root.join(UNINSTALLER).is_file() {
        return Some(format!("{} isn't a ghost-tv install (it has no {EXE} and {UNINSTALLER})", root.display()));
    }
    let same = |a: &Path, b: &Path| normal(a) == normal(b);
    let holds = |p: &Path| normal(p).starts_with(&format!("{}\\", normal(root)));
    protected.iter().find(|p| same(p, root) || holds(p)).map(|p| format!("{} is or holds {}, which an uninstall never deletes", root.display(), p.display()))
}

/// Lowercase with `\` separators and no trailing one, for comparing Windows paths.
fn normal(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// What the uninstall removed and what it couldn't.
#[derive(Debug, Default)]
pub struct Removed {
    pub removed: Vec<PathBuf>,
    pub left: Vec<(PathBuf, String)>,
}

/// Moves `root` aside, so the install is gone at once or not at all, then deletes it and the
/// working folders the updater and the setup keep beside it (`.<folder>.*`), except `keep` (the
/// running uninstaller, moved there). `Err` when `root` couldn't be moved: nothing was removed.
pub fn install(root: &Path, keep: Option<&Path>) -> Result<Removed, String> {
    let going = beside(root, &format!("uninstall-{}", std::process::id()));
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
    let prefix = format!(".{}.", root.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()));
    if let (Some(parent), true) = (root.parent(), prefix.len() > 2) {
        let siblings: Vec<PathBuf> = std::fs::read_dir(parent).into_iter().flatten().flatten().map(|e| e.path()).collect();
        for path in siblings {
            let ours = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix));
            if ours && keep.is_none_or(|k| normal(k) != normal(&path)) && path != going {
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
        for f in [EXE, UNINSTALLER, "tools/qjs.exe"] {
            std::fs::write(root.join(f), f).unwrap();
        }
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
        assert!(refuse(&local, &[]).is_some(), "no program in it");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join(EXE), "x").unwrap();
        std::fs::write(data.join(UNINSTALLER), "x").unwrap();
        assert!(refuse(&data, std::slice::from_ref(&data)).unwrap().contains("never deletes"), "the data folder, even with the files");
        let profile = dir.path().join("profile");
        let around = profile.clone();
        std::fs::create_dir_all(&around).unwrap();
        std::fs::write(around.join(EXE), "x").unwrap();
        std::fs::write(around.join(UNINSTALLER), "x").unwrap();
        assert!(refuse(&around, &[profile.join("AppData")]).is_some(), "a folder holding a protected one");
    }

    #[test]
    fn removes_the_install_and_its_working_folders_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = installed(dir.path());
        let programs = root.parent().unwrap().to_path_buf();
        for name in [".ghost-tv.staged", ".ghost-tv.updates", ".ghost-tv.old-12"] {
            std::fs::create_dir_all(programs.join(name)).unwrap();
        }
        std::fs::write(programs.join(".ghost-tv.update.json"), "{}").unwrap();
        let me = programs.join(".ghost-tv.uninstaller-1.exe");
        std::fs::write(&me, "running").unwrap();
        std::fs::create_dir_all(programs.join("other-app")).unwrap();
        std::fs::create_dir_all(programs.join("ghost-tv-old-backup")).unwrap();
        let data = dir.path().join("Local").join("ghost-tv");
        std::fs::create_dir_all(&data).unwrap();

        let done = install(&root, Some(&me)).unwrap();
        assert!(done.left.is_empty(), "{:?}", done.left);
        let mut left: Vec<_> = std::fs::read_dir(&programs).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [".ghost-tv.uninstaller-1.exe", "ghost-tv-old-backup", "other-app"]);
        assert!(data.is_dir(), "user data stays");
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
