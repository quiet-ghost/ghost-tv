use super::*;
use std::io::Write as _;

use crate::install_mark::{APP_ID, MARKER};

pub(super) fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

/// An install as the setup leaves it: the exe, a library folder, the marker listing them.
pub(super) fn install(dir: &Path, version: &str) -> Folder {
    let root = dir.join("Programs").join("ghost-tv");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(root.join(EXE), format!("exe {version}")).unwrap();
    std::fs::write(root.join("lib").join("libmpv-2.dll"), format!("mpv {version}")).unwrap();
    std::fs::write(root.join(MARKER), install_mark::listing(&root).unwrap()).unwrap();
    Folder::new(root)
}

pub(super) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut w = zip::ZipWriter::new(&mut out);
    for (name, bytes) in entries {
        w.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap();
    out.into_inner()
}

/// The update zip of a version: the exe, the library, and a marker listing exactly those.
pub(super) fn release(version: &str) -> Vec<u8> {
    let marker = format!("{APP_ID}\n{MARKER}\n{EXE}\nlib\n");
    let (exe, mpv) = (format!("exe {version}"), format!("mpv {version}"));
    zip_of(&[(MARKER, marker.as_bytes()), (EXE, exe.as_bytes()), ("lib/libmpv-2.dll", mpv.as_bytes())])
}

pub(super) fn target() -> Target {
    Target { url: "https://example.invalid/x.zip".into(), size: 1, sha256: "ab".repeat(32), rollout_percent: 100, required: false }
}

pub(super) fn put(bytes: Vec<u8>) -> impl FnOnce(&Path) -> Result<(), UpdateError> {
    move |dest| std::fs::write(dest, bytes).map_err(|e| UpdateError::io("write", dest, &e))
}

pub(super) fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

pub(super) fn beside(f: &Folder) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(f.parent()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n != "ghost-tv").collect();
    names.sort();
    names
}

#[test]
fn stages_records_swaps_keeps_the_old_folder_and_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    f.writable().unwrap();
    let token = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(release("0.2.0"))).unwrap();
    assert_eq!(read(f.staged().join(EXE)), "exe 0.2.0");
    assert_eq!(read(f.exe()), "exe 0.1.0", "staging doesn't touch the install");
    let m: Manifest = marker::read(&f.manifest()).unwrap();
    assert_eq!((m.root.as_path(), m.from.as_str(), m.to.as_str(), m.token.as_str(), m.sha256.len()), (f.root(), "0.1.0", "0.2.0", token.as_str(), 64));
    assert_eq!(token.len(), 32);
    assert!(!f.updates().join("ghost-tv-0.2.0.zip").exists(), "the download is gone once unpacked");
    // What the applier does once the app has exited:
    let swapped = f.apply(&v("0.1.0"), &v("0.2.0"), 42, Tries::ONCE).unwrap();
    assert_eq!(matches!(swapped, Swapped::Transacted), cfg!(windows), "a transaction on Windows (NTFS), two renames elsewhere: {swapped:?}");
    assert_eq!(read(f.exe()), "exe 0.2.0");
    assert_eq!(read(f.root().join("lib/libmpv-2.dll")), "mpv 0.2.0");
    assert_eq!(install_mark::listed(f.root()).unwrap(), [MARKER, EXE, "lib"], "the install's marker is the new version's listing");
    let old = f.aside("old", 42);
    assert_eq!(read(old.join(EXE)), "exe 0.1.0", "the previous folder is kept");
    assert!(!f.staged().exists());
    assert_eq!(f.start(&v("0.2.0")), Start::Trial { from: v("0.1.0"), to: v("0.2.0") });
    f.confirm().unwrap();
    assert!(!old.exists() && !f.marker().exists(), "confirmed: the old folder is gone");
    assert_eq!(beside(&f), Vec::<String>::new(), "nothing is left beside the install");
}

#[test]
fn only_a_marked_install_without_strangers_is_updated() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    std::fs::create_dir(f.root().join("Photos")).unwrap();
    std::fs::write(f.root().join("Photos").join("kid.jpg"), "keep me").unwrap();
    let mut fetched = false;
    let staged = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), |_| {
        fetched = true;
        Ok(())
    });
    assert_eq!(staged, Err(UpdateError::Foreign { folder: f.root().to_owned(), names: vec!["Photos".into()] }));
    assert!(!fetched, "nothing downloaded");
    assert!(staged.unwrap_err().to_string().contains("holds files ghost-tv didn't install (Photos)"));
    assert_eq!(read(f.root().join("Photos").join("kid.jpg")), "keep me");

    std::fs::remove_file(f.root().join(MARKER)).unwrap();
    let unmarked = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), |_| Ok(()));
    assert_eq!(unmarked, Err(UpdateError::NotInstalled { folder: f.root().to_owned() }));
    assert_eq!(beside(&f), Vec::<String>::new(), "nothing beside it either");
}

#[test]
fn a_download_that_fails_its_checks_stages_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    // What http::Client::download does on a hash mismatch: the file is gone, the error says why.
    let err = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), |dest| {
        std::fs::write(dest, release("0.2.0")).unwrap();
        std::fs::remove_file(dest).unwrap();
        Err(UpdateError::Hash)
    });
    assert_eq!(err, Err(UpdateError::Hash));
    assert!(!f.staged().exists() && !f.manifest().exists());
    assert_eq!(read(f.exe()), "exe 0.1.0");
}

#[test]
fn a_staged_version_must_be_whole_and_listed() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    let listed = |extra: &str| format!("{APP_ID}\n{MARKER}\n{EXE}\n{extra}");
    let cases: [(&str, Vec<u8>); 5] = [
        ("no marker", zip_of(&[(EXE, b"x")])),
        ("a marker without a listing", zip_of(&[(MARKER, format!("{APP_ID}\n").as_bytes()), (EXE, b"x")])),
        ("an entry it doesn't list", zip_of(&[(MARKER, listed("").as_bytes()), (EXE, b"x"), ("surprise.dll", b"x")])),
        ("an entry it lists, missing", zip_of(&[(MARKER, listed("lib\n").as_bytes()), (EXE, b"x")])),
        ("no exe", zip_of(&[(MARKER, format!("{APP_ID}\n{MARKER}\nreadme.txt\n").as_bytes()), ("readme.txt", b"x")])),
    ];
    for (what, zip) in cases {
        let staged = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(zip));
        assert!(matches!(staged, Err(UpdateError::Archive { .. })), "{what}: {staged:?}");
        assert!(!f.staged().exists(), "{what}: nothing half-unpacked is kept");
        assert!(!f.manifest().exists());
    }
    let escape = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(zip_of(&[(EXE, b"x"), ("../evil.exe", b"x")])));
    assert!(matches!(escape, Err(UpdateError::Archive { .. })), "{escape:?}");
    assert!(!f.parent().join("evil.exe").exists());
    let not_zip = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(b"not a zip".to_vec()));
    assert!(matches!(not_zip, Err(UpdateError::Archive { .. })));
    assert_eq!(read(f.exe()), "exe 0.1.0", "the install is untouched");
}

#[test]
fn a_folder_in_the_way_that_isnt_ghost_tvs_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    std::fs::create_dir_all(f.staged()).unwrap();
    std::fs::write(f.staged().join("thesis.docx"), "keep me").unwrap();
    let staged = f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(release("0.2.0")));
    assert!(matches!(staged, Err(UpdateError::Listing(ref m)) if m.contains("isn't ghost-tv's")), "{staged:?}");
    assert_eq!(read(f.staged().join("thesis.docx")), "keep me");
    f.start(&v("0.1.0"));
    assert_eq!(read(f.staged().join("thesis.docx")), "keep me", "nor removed by the next start's tidy");
}

#[test]
fn space_is_checked_with_some_to_spare() {
    let folder = Path::new("/x");
    assert_eq!(enough_space(folder, 100, SPARE_BYTES + 100), Ok(()));
    let short = enough_space(folder, 300 << 20, 400 << 20).unwrap_err();
    assert_eq!(short, UpdateError::Space { folder: folder.into(), needed: 556 << 20, available: 400 << 20 });
    assert!(short.to_string().contains("needs 556 MB and 400 MB are free"), "{short}");
    assert!(enough_space(folder, u64::MAX, u64::MAX).is_ok(), "no overflow");
}

#[test]
fn files_added_after_staging_stop_the_swap() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(release("0.2.0"))).unwrap();
    std::fs::write(f.root().join("notes.txt"), "mine").unwrap();
    let err = f.apply(&v("0.1.0"), &v("0.2.0"), 9, Tries::ONCE).unwrap_err();
    assert!(matches!(err, UpdateError::Foreign { ref names, .. } if names == &["notes.txt"]), "{err:?}");
    assert_eq!((read(f.exe()), read(f.root().join("notes.txt"))), ("exe 0.1.0".into(), "mine".into()));
    assert!(!f.marker().exists(), "no trial of a swap that didn't happen");
}

#[test]
fn an_early_marker_without_a_listing_is_held_to_the_new_version() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    std::fs::write(f.root().join(MARKER), format!("{APP_ID}\n")).unwrap();
    f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(release("0.2.0"))).unwrap();
    std::fs::write(f.root().join("notes.txt"), "mine").unwrap();
    assert!(matches!(f.apply(&v("0.1.0"), &v("0.2.0"), 9, Tries::ONCE), Err(UpdateError::Foreign { .. })));
    std::fs::remove_file(f.root().join("notes.txt")).unwrap();
    f.apply(&v("0.1.0"), &v("0.2.0"), 9, Tries::ONCE).unwrap();
}

#[test]
fn the_next_start_tidies_only_what_is_ghost_tvs() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    let marked = |name: &str| {
        let p = f.parent().join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join(MARKER), format!("{APP_ID}\n")).unwrap();
    };
    // Pids no system hands out: those processes have ended.
    marked(".ghost-tv.old-4000000000");
    marked(".ghost-tv.failed-4000000001");
    marked(".ghost-tv.staged");
    std::fs::create_dir_all(f.parent().join(".ghost-tv.old-4000000002").join("Taxes")).unwrap();
    std::fs::write(f.parent().join(".ghost-tv.mine.txt"), "mine").unwrap();
    let mine = format!(".ghost-tv.old-{}", std::process::id());
    marked(&mine);
    let helper = f.updates().join("helper-4000000003");
    std::fs::create_dir_all(&helper).unwrap();
    std::fs::write(helper.join(EXE), "x").unwrap();
    std::fs::write(f.updates().join("ghost-tv-0.2.0.zip"), "x").unwrap();
    std::fs::write(f.updates().join("staged.json"), "{}").unwrap();
    std::fs::write(f.log_path(), "an earlier failure").unwrap();
    assert_eq!(f.start(&v("0.1.0")), Start::Normal);
    let mut kept = vec![".ghost-tv.mine.txt".to_owned(), ".ghost-tv.old-4000000002".to_owned(), mine, ".ghost-tv.updates".to_owned()];
    kept.sort();
    assert_eq!(beside(&f), kept, "an unmarked folder, a user's file and a running process's folder stay");
    let updates: Vec<_> = std::fs::read_dir(f.updates()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(updates, ["apply.log"], "the log stays until an update succeeds");
}

#[cfg(unix)]
#[test]
fn a_folder_that_stays_busy_gives_up_unchanged() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    f.stage(&v("0.1.0"), &v("0.2.0"), &target(), put(release("0.2.0"))).unwrap();
    std::fs::set_permissions(f.parent(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let probe = std::fs::create_dir(f.parent().join("probe")).is_err();
    let tries = Tries { count: 3, quick: 3, quick_wait: Duration::ZERO, slow_wait: Duration::ZERO };
    let result = f.swap_in(&f.staged(), &f.aside("old", 5), tries);
    std::fs::set_permissions(f.parent(), std::fs::Permissions::from_mode(0o700)).unwrap();
    if !probe {
        return; // root ignores modes (some CI containers): nothing to show here
    }
    assert!(matches!(result, Err(UpdateError::Busy { .. })), "{result:?}");
    assert_eq!(read(f.exe()), "exe 0.1.0");
    assert_eq!(read(f.staged().join(EXE)), "exe 0.2.0");
}
