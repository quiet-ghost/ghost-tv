//! Where an install may update itself: only inside this user's own profile folder, where no other
//! user can create the folders beside it that the update works in (`.staged`, `.updates`, the
//! previous version). A shared parent (a folder like `D:\Shared` that other users may write)
//! would let them plant those, so an install there links the setup instead.

use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The install, resolved (no link, no short name, no `\\?\` prefix).
    Inside(PathBuf),
    Outside,
    /// A folder between the profile and the install is a link or a junction.
    Linked(PathBuf),
    /// The profile or the install can't be resolved.
    Unknown(String),
}

/// Judges `root` against `profile` (the system's profile folder, not the environment's): both are
/// resolved by the file system, and `root` must be strictly inside `profile`, with no link
/// anywhere from the profile down to it, as named or as resolved.
pub fn judge(root: &Path, profile: &Path) -> Place {
    let resolve = |p: &Path| std::fs::canonicalize(p).map(|r| plain(&r)).map_err(|e| format!("{} can't be resolved ({e})", p.display()));
    let (real_root, real_profile) = match (resolve(root), resolve(profile)) {
        (Ok(r), Ok(p)) => (r, p),
        (Err(e), _) | (_, Err(e)) => return Place::Unknown(e),
    };
    let Some(below) = strictly_below(&real_root, &real_profile) else { return Place::Outside };
    // As resolved: every folder from the profile down.
    let mut path = real_profile.clone();
    for part in below {
        path.push(part);
        if super::is_link(&path) {
            return Place::Linked(path);
        }
    }
    // As named: a link on the way that resolves inside the profile is refused too.
    let mut named = PathBuf::new();
    for part in root.components() {
        named.push(part);
        let inside = std::fs::canonicalize(&named).ok().is_some_and(|r| strictly_below(&plain(&r), &real_profile).is_some());
        if inside && super::is_link(&named) {
            return Place::Linked(named);
        }
    }
    Place::Inside(real_root)
}

/// The parts of `path` below `base`, when it's strictly inside it; names compared as Windows does.
fn strictly_below(path: &Path, base: &Path) -> Option<Vec<std::ffi::OsString>> {
    let key = |c: Component<'_>| c.as_os_str().to_string_lossy().to_lowercase();
    let (mut p, mut b) = (path.components(), base.components());
    loop {
        match (b.next(), p.clone().next()) {
            (None, _) => break,
            (Some(x), Some(y)) if key(x) == key(y) => {
                p.next();
            }
            _ => return None,
        }
    }
    let rest: Vec<_> = p.map(|c| c.as_os_str().to_owned()).collect();
    (!rest.is_empty()).then_some(rest)
}

/// `\\?\C:\x` as `C:\x`, `\\?\UNC\s\x` as `\\s\x`: what Windows' resolution returns, named plainly.
pub fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    text.strip_prefix(r"\\?\").map_or_else(|| path.to_path_buf(), PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_inside_the_profile_qualifies() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("Users").join("me");
        let default = profile.join("AppData").join("Local").join("Programs").join("ghost-tv");
        let custom = profile.join("Apps").join("TV");
        let shared = dir.path().join("Shared").join("ghost-tv");
        for d in [&default, &custom, &shared] {
            std::fs::create_dir_all(d).unwrap();
        }
        let real = |p: &Path| plain(&std::fs::canonicalize(p).unwrap());
        assert_eq!(judge(&default, &profile), Place::Inside(real(&default)));
        assert_eq!(judge(&custom, &profile), Place::Inside(real(&custom)), "a custom folder in the profile");
        assert_eq!(judge(&shared, &profile), Place::Outside, "a shared folder");
        assert_eq!(judge(&profile, &profile), Place::Outside, "the profile itself");
        assert_eq!(judge(&profile.join("AppData").join("..").join("..").join("..").join("Shared").join("ghost-tv"), &profile), Place::Outside, "through ..");
        assert!(matches!(judge(&profile.join("missing"), &profile), Place::Unknown(_)));
        let other = dir.path().join("Users").join("me2").join("ghost-tv");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(judge(&other, &profile), Place::Outside, "a sibling whose name starts the same");
    }

    #[cfg(unix)]
    #[test]
    fn links_on_the_way_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("me");
        let shared = dir.path().join("Shared");
        std::fs::create_dir_all(shared.join("ghost-tv")).unwrap();
        std::fs::create_dir_all(profile.join("Real").join("ghost-tv")).unwrap();
        std::os::unix::fs::symlink(&shared, profile.join("Apps")).unwrap();
        assert_eq!(judge(&profile.join("Apps").join("ghost-tv"), &profile), Place::Outside, "a link out of the profile");
        std::os::unix::fs::symlink(profile.join("Real"), profile.join("Alias")).unwrap();
        assert!(matches!(judge(&profile.join("Alias").join("ghost-tv"), &profile), Place::Linked(_)), "a link inside the profile, as named");
        std::os::unix::fs::symlink(shared.join("ghost-tv"), profile.join("Real").join("tv")).unwrap();
        assert_eq!(judge(&profile.join("Real").join("tv"), &profile), Place::Outside, "the install itself a link out");
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_on_the_way_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("me");
        std::fs::create_dir_all(profile.join("Real").join("ghost-tv")).unwrap();
        std::fs::create_dir_all(dir.path().join("Shared").join("ghost-tv")).unwrap();
        // Junctions need no administrator; `mklink` is cmd's.
        let junction = |link: &Path, target: &Path| {
            let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stdout));
        };
        junction(&profile.join("Alias"), &profile.join("Real"));
        junction(&profile.join("Out"), &dir.path().join("Shared"));
        assert!(matches!(judge(&profile.join("Alias").join("ghost-tv"), &profile), Place::Linked(_)), "a junction inside the profile");
        assert_eq!(judge(&profile.join("Out").join("ghost-tv"), &profile), Place::Outside, "a junction out of it");
        assert!(matches!(judge(&profile.join("Real").join("ghost-tv"), &profile), Place::Inside(_)));
    }

    #[test]
    fn verbatim_names_read_plainly() {
        assert_eq!(plain(Path::new(r"\\?\C:\Users\me")), PathBuf::from(r"C:\Users\me"));
        assert_eq!(plain(Path::new(r"\\?\UNC\srv\share\x")), PathBuf::from(r"\\srv\share\x"));
        assert_eq!(plain(Path::new("/home/me")), PathBuf::from("/home/me"));
    }
}
