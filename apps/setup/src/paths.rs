//! Comparing Windows paths: one normal form for every comparison the setup makes, and the folders
//! it must never install over or delete.

use std::path::{Path, PathBuf};

/// `path` lowercased, with `\` separators, `.` and `..` resolved without touching the disk, no
/// trailing separator, and no `\\?\` prefix: two keys are equal when Windows would treat the paths
/// as the same name. Resolve links and short (8.3) names first with [`resolve`].
pub fn key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.strip_prefix(r"\\?\UNC\").map(|rest| format!(r"\\{rest}")).unwrap_or_else(|| text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned());
    // The prefix that `..` can't climb above: `c:`, `\\server\share` or a leading `\`.
    let (prefix, rest) = if let Some(unc) = text.strip_prefix(r"\\") {
        let mut parts = unc.splitn(3, '\\');
        let (server, share) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        (format!(r"\\{server}\{share}"), parts.next().unwrap_or_default().to_owned())
    } else if let (Some(drive), Some(rest)) = (text.get(..2).filter(|d| d.ends_with(':')), text.get(2..)) {
        (drive.to_owned(), rest.to_owned())
    } else {
        (String::new(), text.clone())
    };
    let rooted = rest.starts_with('\\') || prefix.starts_with(r"\\");
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    let joined = parts.join("\\");
    let whole = match (prefix.is_empty(), rooted) {
        (true, true) => format!("\\{joined}"),
        (true, false) => joined,
        (false, true) if prefix.starts_with(r"\\") => if joined.is_empty() { prefix } else { format!("{prefix}\\{joined}") },
        (false, true) => format!("{prefix}\\{joined}"),
        (false, false) => format!("{prefix}{joined}"),
    };
    whole.to_lowercase()
}

pub fn same(a: &Path, b: &Path) -> bool {
    key(a) == key(b)
}

/// Whether `path` is `root` or inside it.
pub fn within(path: &Path, root: &Path) -> bool {
    let (path, root) = (key(path), key(root));
    path == root || path.starts_with(&format!("{}\\", root.trim_end_matches('\\')))
}

/// `path` with its links, junctions and short names resolved by the file system, as far as it
/// exists; the part that doesn't is appended as given. Relative paths are made absolute first.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut existing = absolute.as_path();
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                existing = parent;
            }
            _ => return absolute,
        }
    }
}

/// Whether `path` is a link: a symbolic link, or on Windows any reparse point (a junction).
pub fn is_link(path: &Path) -> bool {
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

/// Why `folder` mustn't be installed into or deleted, if it mustn't: it must be absolute, not a
/// drive or share root, not a link, and neither one of `protected` (the profile, the app data
/// roots, Windows, Program Files, the app's data folders) nor a folder holding one. Both sides are
/// resolved first, so `..`, short names and links can't hide a protected folder.
pub fn refuse(folder: &Path, protected: &[PathBuf]) -> Option<String> {
    if !folder.is_absolute() {
        return Some(format!("{} isn't a full path", folder.display()));
    }
    if is_link(folder) {
        return Some(format!("{} is a link to another folder", folder.display()));
    }
    let real = resolve(folder);
    let k = key(&real);
    let depth = k.trim_start_matches('\\').split('\\').filter(|p| !p.is_empty()).count();
    let root_depth = if k.starts_with(r"\\") { 2 } else { 1 };
    if depth <= root_depth {
        return Some(format!("{} is a drive or share root", folder.display()));
    }
    protected
        .iter()
        .find(|p| within(&resolve(p), &real))
        .map(|p| format!("{} is or holds {}, which ghost-tv's setup never installs over or deletes", folder.display(), p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_windows_names() {
        assert_eq!(key(Path::new(r"C:\Users\A\AppData\Local\Programs\ghost-tv\")), r"c:\users\a\appdata\local\programs\ghost-tv");
        assert_eq!(key(Path::new("c:/users/a/appdata/local/programs/ghost-tv")), r"c:\users\a\appdata\local\programs\ghost-tv");
        assert_eq!(key(Path::new(r"C:\Users\A\AppData\Local\Programs\..\.\ghost-tv")), r"c:\users\a\appdata\local\ghost-tv");
        assert_eq!(key(Path::new(r"\\?\C:\X\Y")), r"c:\x\y");
        assert_eq!(key(Path::new(r"\\?\UNC\server\share\X")), r"\\server\share\x");
        assert_eq!(key(Path::new(r"C:\..\..\Windows")), r"c:\windows", "nothing climbs above the drive");
        assert_eq!(key(Path::new(r"\\server\share\..\..\x")), r"\\server\share\x");
        assert!(same(Path::new(r"C:\A\B"), Path::new("c:/a/b/")));
        assert!(!same(Path::new(r"C:\a\ghost-tv"), Path::new(r"C:\a\ghost-tv2")));
    }

    #[test]
    fn within_is_by_whole_names() {
        assert!(within(Path::new(r"C:\A\ghost-tv\x.exe"), Path::new(r"c:\a\GHOST-TV\")));
        assert!(within(Path::new(r"C:\A\ghost-tv"), Path::new(r"C:\A\ghost-tv")));
        assert!(!within(Path::new(r"C:\A\ghost-tv2\x.exe"), Path::new(r"C:\A\ghost-tv")));
        assert!(within(Path::new(r"C:\A\ghost-tv\..\B"), Path::new(r"C:\A")));
        assert!(!within(Path::new(r"C:\A\ghost-tv\..\..\B"), Path::new(r"C:\A")));
    }

    #[test]
    fn protected_folders_are_found_through_dots_and_case() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("Local");
        let data = local.join("ghost-tv");
        std::fs::create_dir_all(local.join("Programs").join("ghost-tv")).unwrap();
        let protected = [local.clone(), data.clone()];
        assert_eq!(refuse(&local.join("Programs").join("ghost-tv"), &protected), None);
        assert!(refuse(&local, &protected).is_some());
        assert!(refuse(&local.join("Programs").join(".."), &protected).is_some(), "the protected folder through ..");
        assert!(refuse(&local.join("Programs").join("..").join("ghost-tv"), &protected).is_some(), "the data folder through ..");
        assert!(refuse(dir.path(), &protected).is_some(), "a folder holding a protected one");
        assert!(refuse(Path::new("relative"), &protected).is_some());
        assert!(refuse(Path::new("/"), &[]).is_some(), "a root");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_refused_and_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("Documents");
        std::fs::create_dir_all(&docs).unwrap();
        let link = dir.path().join("Programs");
        std::os::unix::fs::symlink(&docs, &link).unwrap();
        assert!(refuse(&link, &[]).unwrap().contains("link"));
        // A protected folder named through a link is found all the same.
        assert!(refuse(dir.path(), &[link.join("..").join("Programs")]).is_some(), "the link's target, through ..");
        let real = dir.path().join("Real");
        std::fs::create_dir_all(real.join("AppData")).unwrap();
        let alias = dir.path().join("Alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        assert!(refuse(&real, &[alias.join("AppData")]).is_some(), "a protected folder named through a link");
    }

    #[cfg(windows)]
    #[test]
    fn short_names_resolve_to_long_ones() {
        // The runner's temp folder is under a short name (C:\Users\RUNNER~1\...).
        let temp = std::env::temp_dir();
        let long = std::fs::canonicalize(&temp).unwrap();
        assert!(same(&resolve(&temp), &long));
        assert!(within(&resolve(&temp.join("x")), &long));
    }
}
