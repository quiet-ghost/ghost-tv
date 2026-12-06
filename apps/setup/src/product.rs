//! The names the install is known by, and the values its uninstall entry holds.

use std::path::{Path, PathBuf};

/// The uninstall entry's key, as the AppStream id (`dev.quietghost.ghost_tv`).
pub const APP_ID: &str = "dev.quietghost.ghost_tv";
pub const NAME: &str = "ghost-tv";
/// Who Apps & features says made it: the copyright holder in `LICENSE`.
pub const PUBLISHER: &str = "quietghost";
pub const HOMEPAGE: &str = "https://ghost-tv.quietghost.dev";
/// The install folder's name under `%LOCALAPPDATA%\Programs`. The app's data folder,
/// `%LOCALAPPDATA%\ghost-tv`, has the same name one level up: never confuse the two.
pub const FOLDER: &str = "ghost-tv";
pub const EXE: &str = ghost_update::folder::EXE;
/// This crate's program, copied into the install folder.
pub const UNINSTALLER: &str = "ghost-tv-uninstall.exe";
/// Shortcuts and Apps & features show it; `ghost-tv.exe` carries no icon resource.
pub const ICON: &str = "ghost-tv.ico";
pub const SHORTCUT: &str = "ghost-tv.lnk";
/// In the install folder: what tells the setup and the uninstaller that a folder is a ghost-tv
/// install, which they may replace or delete. Its first line is [`APP_ID`]; then the folder's
/// top-level entries as packed, one per line ([`marker_listing`]). The update zip carries it too.
pub const MARKER: &str = ".ghost-tv-install";

/// A marker with no listing, as the first builds wrote it: [`foreign`] then compares against the
/// current layout instead.
pub fn marker_text() -> String {
    format!("{APP_ID}\n")
}

/// The marker for the folder at `root` as it is now: [`APP_ID`], then each top-level entry in it
/// (the marker too), sorted. `ghost-tv-pack mark` writes it before the zip is made.
pub fn marker_listing(root: &Path) -> std::io::Result<String> {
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

/// Far above a listing's few hundred bytes; a bigger file isn't a marker.
const MAX_MARKER_BYTES: u64 = 1 << 20;

/// The entries `root`'s marker lists (empty for a marker without a listing); `None` when `root`
/// isn't a ghost-tv install (no marker, another app's, or one over [`MAX_MARKER_BYTES`]).
fn listed(root: &Path) -> Option<Vec<String>> {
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
/// listing (or, for a marker without one, not in the current layout, `layout::is_packed`). Names are
/// compared as Windows does, ignoring case. The app leaves nothing of its own at the top while it
/// runs (Streamlink's `__pycache__` is under `tools\`). Sorted; empty when `root` isn't an install.
/// `Err` when the folder can't be listed: nothing can be said to be ghost-tv's then.
pub fn foreign(root: &Path) -> Result<Vec<String>, String> {
    let Some(listed) = listed(root) else { return Ok(Vec::new()) };
    let listed: Vec<String> = listed.iter().map(|n| n.to_lowercase()).collect();
    let ours = |name: &str| if listed.is_empty() { crate::layout::is_packed(name) } else { listed.contains(&name.to_lowercase()) };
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

/// Today as `YYYYMMDD`, the uninstall entry's `InstallDate`, from the system clock (UTC).
pub fn install_date(now: std::time::SystemTime) -> String {
    let days = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400);
    let (y, m, d) = civil(i64::try_from(days).unwrap_or(0));
    format!("{y:04}{m:02}{d:02}")
}

/// Days since 1970-01-01 as a proleptic Gregorian date (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// Under `HKEY_CURRENT_USER`.
pub fn uninstall_key() -> String {
    format!(r"{UNINSTALL}\{APP_ID}")
}

/// Where the setup installs: `<%LOCALAPPDATA%>\Programs\ghost-tv`, the folder the updater
/// recognises as the per-user install (`ghost_update::Install::detect`).
pub fn default_root(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Programs").join(FOLDER)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Number(u32),
}

/// The uninstall entry for the install at `root` (Apps & features reads it).
pub fn uninstall_entry(root: &Path, version: &str, size_kb: u32, date: &str) -> Vec<(&'static str, Value)> {
    let path = |file: &str| root.join(file).to_string_lossy().into_owned();
    let uninstaller = path(UNINSTALLER);
    vec![
        ("DisplayName", Value::Text(NAME.to_owned())),
        ("DisplayVersion", Value::Text(version.to_owned())),
        ("Publisher", Value::Text(PUBLISHER.to_owned())),
        ("DisplayIcon", Value::Text(path(ICON))),
        ("InstallLocation", Value::Text(root.to_string_lossy().into_owned())),
        ("UninstallString", Value::Text(format!("\"{uninstaller}\" --uninstall"))),
        ("QuietUninstallString", Value::Text(format!("\"{uninstaller}\" --uninstall --silent"))),
        ("URLInfoAbout", Value::Text(HOMEPAGE.to_owned())),
        ("InstallDate", Value::Text(date.to_owned())),
        ("EstimatedSize", Value::Number(size_kb)),
        ("NoModify", Value::Number(1)),
        ("NoRepair", Value::Number(1)),
    ]
}

/// The app's Credential Manager targets (`apps/desktop/src/shell/vault.rs`).
pub const CREDENTIALS: [&str; 3] = ["ghost-tv.youtube-session", "ghost-tv.twitch-session", "ghost-tv.twitch-web-session"];
/// A split secret has at most this many parts per half (`shell/vault/split.rs`).
const MAX_PARTS: u32 = 32;

/// Every Credential Manager entry the app may have written: each target, and its parts
/// `<target>.part-a1` … `.part-b32`.
pub fn credential_targets() -> Vec<String> {
    let mut all = Vec::new();
    for target in CREDENTIALS {
        all.push(target.to_owned());
        for half in ['a', 'b'] {
            all.extend((1..=MAX_PARTS).map(|n| format!("{target}.part-{half}{n}")));
        }
    }
    all
}

/// The total size of the files under `dir`, for Apps & features.
pub fn size_kb(dir: &Path) -> u32 {
    fn walk(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => walk(&e.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    }
    u32::try_from(walk(dir) / 1024).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_install_and_the_data_folder_differ() {
        let local = Path::new(r"C:\Users\A\AppData\Local");
        let root = default_root(local);
        assert_eq!(root, local.join("Programs").join("ghost-tv"));
        assert_ne!(root, local.join("ghost-tv"), "the app's data folder (ghost_sys::dirs)");
        assert!(uninstall_key().ends_with(r"\Uninstall\dev.quietghost.ghost_tv"));
    }

    #[test]
    fn the_uninstall_entry_names_the_uninstaller_and_the_folder() {
        let root = Path::new("/x/Programs/ghost-tv");
        let entry = uninstall_entry(root, "0.1.0", 1234, "20261206");
        let get = |name: &str| entry.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
        let uninstaller = root.join(UNINSTALLER).to_string_lossy().into_owned();
        assert_eq!(get("DisplayName"), Some(Value::Text("ghost-tv".into())));
        assert_eq!(get("DisplayVersion"), Some(Value::Text("0.1.0".into())));
        assert_eq!(get("Publisher"), Some(Value::Text(PUBLISHER.into())));
        assert_eq!(get("InstallLocation"), Some(Value::Text(root.to_string_lossy().into_owned())));
        assert_eq!(get("UninstallString"), Some(Value::Text(format!("\"{uninstaller}\" --uninstall"))));
        assert_eq!(get("QuietUninstallString"), Some(Value::Text(format!("\"{uninstaller}\" --uninstall --silent"))));
        assert_eq!(get("DisplayIcon"), Some(Value::Text(root.join(ICON).to_string_lossy().into_owned())));
        assert_eq!(get("EstimatedSize"), Some(Value::Number(1234)));
        assert_eq!((get("NoModify"), get("NoRepair")), (Some(Value::Number(1)), Some(Value::Number(1))));
        assert_eq!(get("InstallDate"), Some(Value::Text("20261206".into())));
        assert_eq!(entry.len(), 12);
    }

    #[test]
    fn install_dates_are_calendar_dates() {
        let day = |days: u64| install_date(std::time::UNIX_EPOCH + std::time::Duration::from_secs(days * 86_400 + 3_600));
        assert_eq!(day(0), "19700101");
        assert_eq!(day(11_016), "20000229", "a leap day");
        assert_eq!(day(20_793), "20261206");
        assert_eq!(day(20_818), "20261231");
    }

    #[test]
    fn only_a_folder_with_the_marker_is_an_install() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_install(dir.path()));
        std::fs::write(dir.path().join(MARKER), "something.else\n").unwrap();
        assert!(!is_install(dir.path()));
        std::fs::write(dir.path().join(MARKER), marker_text()).unwrap();
        assert!(is_install(dir.path()));
    }

    #[test]
    fn the_listing_names_the_packed_entries() {
        let dir = tempfile::tempdir().unwrap();
        crate::layout::complete(dir.path());
        let text = marker_listing(dir.path()).unwrap();
        assert!(text.starts_with(&format!("{APP_ID}\n.ghost-tv-install\n")), "{text}");
        assert!(text.lines().any(|l| l == "tools") && text.lines().any(|l| l == EXE));
        std::fs::write(dir.path().join(MARKER), &text).unwrap();
        assert!(is_install(dir.path()));
        assert_eq!(foreign(dir.path()).unwrap(), Vec::<String>::new(), "only ghost-tv's files");
        std::fs::create_dir_all(dir.path().join("tools").join("streamlink").join("pkgs").join("__pycache__")).unwrap();
        assert_eq!(foreign(dir.path()).unwrap(), Vec::<String>::new(), "written below a listed folder");
    }

    #[test]
    fn anything_else_at_the_top_is_foreign() {
        let dir = tempfile::tempdir().unwrap();
        crate::layout::complete(dir.path());
        std::fs::write(dir.path().join(MARKER), marker_listing(dir.path()).unwrap()).unwrap();
        std::fs::create_dir_all(dir.path().join("Photos")).unwrap();
        std::fs::write(dir.path().join("Photos").join("kid.jpg"), "x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "x").unwrap();
        std::fs::write(dir.path().join("GHOST-TV.EXE.bak"), "x").unwrap();
        assert_eq!(foreign(dir.path()).unwrap(), ["GHOST-TV.EXE.bak", "Photos", "notes.txt"]);
        std::fs::remove_file(dir.path().join("GHOST-TV.EXE.bak")).unwrap();
        std::fs::rename(dir.path().join(EXE), dir.path().join("GHOST-TV.EXE")).unwrap();
        assert_eq!(foreign(dir.path()).unwrap(), ["Photos", "notes.txt"], "names ignore case");
    }

    #[test]
    fn a_marker_without_a_listing_is_held_to_the_layout() {
        let dir = tempfile::tempdir().unwrap();
        crate::layout::complete(dir.path());
        std::fs::write(dir.path().join("vcruntime140.dll"), "x").unwrap();
        assert!(is_install(dir.path()));
        assert_eq!(foreign(dir.path()).unwrap(), Vec::<String>::new());
        std::fs::write(dir.path().join("kid.jpg"), "x").unwrap();
        std::fs::write(dir.path().join("avcodec-62.dll.old"), "x").unwrap();
        assert_eq!(foreign(dir.path()).unwrap(), ["avcodec-62.dll.old", "kid.jpg"]);
    }

    #[test]
    fn a_marker_over_a_mebibyte_isnt_one() {
        let dir = tempfile::tempdir().unwrap();
        crate::layout::complete(dir.path());
        let mut text = marker_listing(dir.path()).unwrap();
        text.push_str(&"x".repeat(1 << 20));
        std::fs::write(dir.path().join(MARKER), text).unwrap();
        assert!(!is_install(dir.path()), "so nothing is replaced or deleted");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_listed_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        crate::layout::complete(dir.path());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o300)).unwrap();
        let listing = std::fs::read_dir(dir.path()).is_ok();
        let result = foreign(dir.path());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        if listing {
            return; // root can list anything: nothing to show here
        }
        assert!(result.unwrap_err().contains("can't be listed"));
    }

    #[test]
    fn a_long_list_is_cut_short() {
        let names: Vec<String> = (1..=8).map(|n| format!("f{n}")).collect();
        assert_eq!(some_of(&names[..2]), "f1, f2");
        assert_eq!(some_of(&names), "f1, f2, f3, f4, f5 and 3 more");
    }

    #[test]
    fn credential_targets_are_the_three_and_their_parts() {
        let all = credential_targets();
        assert_eq!(all.len(), 3 * (1 + 2 * 32));
        assert!(all.iter().all(|t| CREDENTIALS.iter().any(|c| t == c || t.starts_with(&format!("{c}.part-")))));
        assert!(all.contains(&"ghost-tv.twitch-web-session.part-b32".to_owned()));
        assert!(!all.iter().any(|t| t.starts_with("ghost-tv.test")), "never a test's entries");
    }

    #[test]
    fn size_counts_every_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        std::fs::write(dir.path().join("a/b/f"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.path().join("g"), vec![0u8; 2048]).unwrap();
        assert_eq!(size_kb(dir.path()), 6);
    }
}
