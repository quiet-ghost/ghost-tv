//! The Windows install's marker, `.ghost-tv-install` at the top of the install folder: what tells
//! the setup, the uninstaller and the updater that a folder is a ghost-tv install they may replace.
//! Its first line is [`APP_ID`]; then the folder's top-level entries as packed, one per line. A
//! folder holding a top-level entry its marker doesn't list holds someone else's files, and
//! nothing replaces it whole.

use std::path::Path;

/// The uninstall entry's key, as the AppStream id.
pub const APP_ID: &str = "dev.quietghost.ghost_tv";
pub const MARKER: &str = ".ghost-tv-install";

/// Far above a listing's few hundred bytes; a bigger file isn't a marker.
const MAX_MARKER_BYTES: u64 = 1 << 20;

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// The uninstall entry, under `HKEY_CURRENT_USER`.
pub fn uninstall_key() -> String {
    format!(r"{UNINSTALL}\{APP_ID}")
}

/// The marker for the folder at `root` as it is now: [`APP_ID`], then each top-level entry in it
/// (the marker too), sorted.
pub fn listing(root: &Path) -> std::io::Result<String> {
    let mut names = vec![MARKER.to_owned()];
    for entry in std::fs::read_dir(root)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name != MARKER {
            names.push(name);
        }
    }
    names.sort();
    Ok(format!("{APP_ID}\n{}\n", names.join("\n")))
}

/// The entries `root`'s marker lists (empty for a marker without a listing); `None` when `root`
/// isn't a ghost-tv install (no marker, another app's, or one over [`MAX_MARKER_BYTES`]).
pub fn listed(root: &Path) -> Option<Vec<String>> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(root.join(MARKER)).ok()?.take(MAX_MARKER_BYTES + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > MAX_MARKER_BYTES {
        return None;
    }
    let mut lines = text.lines().map(str::trim);
    if lines.next() != Some(APP_ID) {
        return None;
    }
    Some(lines.filter(|l| !l.is_empty()).map(str::to_owned).collect())
}

/// Whether `root` is a ghost-tv install: it holds [`MARKER`] naming this app.
pub fn is_install(root: &Path) -> bool {
    listed(root).is_some()
}

/// The top-level entries in the install at `root` that aren't ghost-tv's: not in its marker's
/// listing, or, for a marker without one, those `unlisted` doesn't accept. Names are compared as
/// Windows does, ignoring case. Sorted; empty when `root` isn't an install. `Err` when the folder
/// can't be listed: nothing can be said to be ghost-tv's then.
pub fn foreign(root: &Path, unlisted: impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
    let Some(listed) = listed(root) else { return Ok(Vec::new()) };
    let listed: Vec<String> = listed.iter().map(|n| n.to_lowercase()).collect();
    let ours = |name: &str| if listed.is_empty() { unlisted(name) } else { listed.contains(&name.to_lowercase()) };
    let unreadable = |e: std::io::Error| format!("{} can't be listed ({e})", root.display());
    let mut foreign = Vec::new();
    for entry in std::fs::read_dir(root).map_err(unreadable)? {
        let name = entry.map_err(unreadable)?.file_name().to_string_lossy().into_owned();
        if !ours(&name) {
            foreign.push(name);
        }
    }
    foreign.sort();
    Ok(foreign)
}

/// `names` for a message: the first few, then how many more.
pub fn some_of(names: &[String]) -> String {
    const SHOWN: usize = 5;
    let first = names.iter().take(SHOWN).map(String::as_str).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(SHOWN) {
        0 => first,
        more => format!("{first} and {more} more"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(entries: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for e in entries {
            std::fs::write(dir.path().join(e), "x").unwrap();
        }
        dir
    }

    #[test]
    fn the_listing_names_every_entry_and_nothing_else_is_ours() {
        let dir = folder(&["ghost-tv.exe", "LICENSE"]);
        std::fs::create_dir(dir.path().join("tools")).unwrap();
        let text = listing(dir.path()).unwrap();
        assert_eq!(text, format!("{APP_ID}\n{MARKER}\nLICENSE\nghost-tv.exe\ntools\n"));
        std::fs::write(dir.path().join(MARKER), &text).unwrap();
        assert!(is_install(dir.path()));
        assert_eq!(foreign(dir.path(), |_| false).unwrap(), Vec::<String>::new());
        std::fs::write(dir.path().join("notes.txt"), "mine").unwrap();
        std::fs::write(dir.path().join("GHOST-TV.EXE.bak"), "mine").unwrap();
        assert_eq!(foreign(dir.path(), |_| true).unwrap(), ["GHOST-TV.EXE.bak", "notes.txt"], "a listing wins over the fallback");
    }

    #[test]
    fn only_this_apps_marker_counts() {
        let dir = folder(&[]);
        assert!(!is_install(dir.path()));
        assert_eq!(foreign(dir.path(), |_| false).unwrap(), Vec::<String>::new(), "not an install: nothing to call foreign");
        std::fs::write(dir.path().join(MARKER), "other.app\n").unwrap();
        assert!(!is_install(dir.path()));
        std::fs::write(dir.path().join(MARKER), format!("{APP_ID}\n")).unwrap();
        assert_eq!(listed(dir.path()), Some(Vec::new()));
        std::fs::write(dir.path().join("kid.jpg"), "x").unwrap();
        assert_eq!(foreign(dir.path(), |n| n != "kid.jpg").unwrap(), ["kid.jpg"], "no listing: the fallback decides");
        std::fs::write(dir.path().join(MARKER), format!("{APP_ID}\n{}", "x".repeat(1 << 20))).unwrap();
        assert!(!is_install(dir.path()), "over a mebibyte isn't a marker");
    }

    #[test]
    fn long_lists_are_cut_short() {
        let names: Vec<String> = (1..=8).map(|n| format!("f{n}")).collect();
        assert_eq!(some_of(&names[..2]), "f1, f2");
        assert_eq!(some_of(&names), "f1, f2, f3, f4, f5 and 3 more");
        assert!(uninstall_key().ends_with(r"\Uninstall\dev.quietghost.ghost_tv"));
    }
}
