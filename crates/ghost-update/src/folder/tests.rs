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

/// The signed feed's entry for `bytes`.
pub(super) fn target_of(bytes: &[u8]) -> Target {
    Target { size: bytes.len() as u64, sha256: crate::http::Sha256::of(bytes), ..target() }
}

/// Stages `zip` as 0.2.0 over 0.1.0, downloaded as the feed says.
pub(super) fn stage_zip(f: &Folder, zip: Vec<u8>) -> Result<String, UpdateError> {
    f.stage(&v("0.1.0"), &v("0.2.0"), &target_of(&zip), put(zip))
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
    let token = stage_zip(&f, release("0.2.0")).unwrap();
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
        let staged = stage_zip(&f, zip);
        assert!(matches!(staged, Err(UpdateError::Archive { .. })), "{what}: {staged:?}");
        assert!(!f.staged().exists(), "{what}: nothing half-unpacked is kept");
        assert!(!f.manifest().exists());
    }
    let escape = stage_zip(&f, zip_of(&[(EXE, b"x"), ("../evil.exe", b"x")]));
    assert!(matches!(escape, Err(UpdateError::Archive { .. })), "{escape:?}");
    assert!(!f.parent().join("evil.exe").exists());
    let not_zip = stage_zip(&f, b"not a zip".to_vec());
    assert!(matches!(not_zip, Err(UpdateError::Archive { .. })));
    assert_eq!(read(f.exe()), "exe 0.1.0", "the install is untouched");
}

#[test]
fn a_folder_in_the_way_that_isnt_ghost_tvs_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    std::fs::create_dir_all(f.staged()).unwrap();
    std::fs::write(f.staged().join("thesis.docx"), "keep me").unwrap();
    let staged = stage_zip(&f, release("0.2.0"));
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
    stage_zip(&f, release("0.2.0")).unwrap();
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
    stage_zip(&f, release("0.2.0")).unwrap();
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
    stage_zip(&f, release("0.2.0")).unwrap();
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

#[test]
fn a_zip_changed_after_its_download_was_checked_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    let good = release("0.2.0");
    // The file on disk isn't what the feed signed (swapped in after the download's own check).
    let swapped = f.stage(&v("0.1.0"), &v("0.2.0"), &target_of(&good), put(release("6.6.6")));
    assert!(matches!(swapped, Err(UpdateError::Hash | UpdateError::Size { .. })), "{swapped:?}");
    let longer = f.stage(&v("0.1.0"), &v("0.2.0"), &target_of(&good), put([good.clone(), vec![0; 10]].concat()));
    assert!(matches!(longer, Err(UpdateError::Size { .. })), "{longer:?}");
    assert!(!f.staged().exists() && !f.manifest().exists());
    assert!(std::fs::read_dir(f.updates()).unwrap().next().is_none(), "the download is gone");
    assert_eq!(read(f.exe()), "exe 0.1.0");
}

#[test]
fn a_failed_confirm_never_takes_a_working_version_back() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    // A pid no system hands out, so the folder counts as an ended applier's.
    f.apply(&v("0.1.0"), &v("0.2.0"), 4_000_000_000, Tries::ONCE).unwrap();
    assert!(matches!(f.start(&v("0.2.0")), Start::Trial { .. }));
    let old = f.aside("old", 4_000_000_000);
    // Something holds the old folder: here it can't be deleted.
    let stuck = blocked(&old.join("lib"));
    f.confirm().unwrap();
    assert!(!f.marker().exists(), "the trial is over");
    if stuck {
        assert!(old.exists(), "the old folder stayed");
    }
    unblock(&old.join("lib"));
    assert_eq!(f.start(&v("0.2.0")), Start::Normal, "the working version stays");
    assert_eq!(read(f.exe()), "exe 0.2.0");
    assert!(!old.exists(), "a later start removes it: {:?} {:?}", beside(&f), std::fs::read_dir(&old).map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>()));
}

/// Makes `dir`'s entries undeletable where the system enforces it (not for root); says whether.
fn blocked(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let probe = dir.join("probe");
        let enforced = std::fs::write(&probe, "x").is_err();
        std::fs::remove_file(&probe).ok();
        enforced
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        false
    }
}

fn unblock(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[test]
fn each_ending_of_a_trial_is_judged() {
    let trial = |dir: &Path| {
        let f = install(dir, "0.1.0");
        stage_zip(&f, release("0.2.0")).unwrap();
        f.apply(&v("0.1.0"), &v("0.2.0"), 4_000_000_000, Tries::ONCE).unwrap();
        assert!(matches!(f.start(&v("0.2.0")), Start::Trial { .. }));
        f
    };
    let stage = |f: &Folder| marker::read::<Marker>(&f.marker()).map(|m| m.stage);

    // The window came up, then the process ended without a quit (killed, a crash outside Rust, a
    // shutdown that outran the quit): kept.
    let dir = tempfile::tempdir().unwrap();
    let f = trial(dir.path());
    f.shown();
    assert_eq!(stage(&f), Some(marker::Stage::Shown));
    assert_eq!(f.start(&v("0.2.0")), Start::Normal);
    assert!(!f.marker().exists() && !f.aside("old", 4_000_000_000).exists(), "kept, and the old folder goes");

    // A clean quit, a logoff or a shutdown the app heard: confirmed at once.
    let dir = tempfile::tempdir().unwrap();
    let f = trial(dir.path());
    f.confirm().unwrap();
    assert_eq!(f.start(&v("0.2.0")), Start::Normal);

    // A panic, before or after the window: taken back.
    for shown_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let f = trial(dir.path());
        if shown_first {
            f.shown();
        }
        f.crashed();
        assert_eq!(stage(&f), Some(marker::Stage::Crashed));
        f.shown();
        assert_eq!(stage(&f), Some(marker::Stage::Crashed), "a crash isn't undone by a window");
        assert_eq!(marker::verdict(marker::read::<Marker>(&f.marker()).as_ref(), &v("0.2.0")), marker::Verdict::Failed { bad: v("0.2.0"), back_to: v("0.1.0") });
    }

    // Ended before its window was up: taken back.
    let dir = tempfile::tempdir().unwrap();
    let f = trial(dir.path());
    assert_eq!(stage(&f), Some(marker::Stage::Started));
    assert_eq!(marker::verdict(marker::read::<Marker>(&f.marker()).as_ref(), &v("0.2.0")), marker::Verdict::Failed { bad: v("0.2.0"), back_to: v("0.1.0") });

    // Before the first start: nothing to record.
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    f.apply(&v("0.1.0"), &v("0.2.0"), 4_000_000_000, Tries::ONCE).unwrap();
    f.shown();
    f.crashed();
    assert_eq!(stage(&f), Some(marker::Stage::Applied));
}

#[cfg(unix)]
#[test]
fn a_planted_link_beside_the_install_is_never_written_through() {
    use std::os::unix::fs::symlink;
    let elsewhere = |dir: &Path| {
        let e = dir.join("Elsewhere");
        std::fs::create_dir_all(&e).unwrap();
        e
    };
    let empty = |e: &Path| std::fs::read_dir(e).unwrap().next().is_none();

    // .updates: the download and the record would land in the link's target.
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    let e = elsewhere(dir.path());
    symlink(&e, f.updates()).unwrap();
    let staged = stage_zip(&f, release("0.2.0"));
    assert!(matches!(staged, Err(UpdateError::Listing(ref m)) if m.contains("is a link")), "{staged:?}");
    assert!(empty(&e), "nothing written through it");

    // .staged: the update would unpack there.
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    let e = elsewhere(dir.path());
    std::fs::write(e.join(crate::install_mark::MARKER), format!("{APP_ID}\n")).unwrap();
    symlink(&e, f.staged()).unwrap();
    assert!(matches!(stage_zip(&f, release("0.2.0")), Err(UpdateError::Listing(ref m)) if m.contains("is a link")));
    assert!(e.join(crate::install_mark::MARKER).exists(), "nothing removed through it");

    // helper-<pid>: the applier's copy would be started from there.
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    let e = elsewhere(dir.path());
    symlink(&e, f.updates().join(format!("helper-{}", std::process::id()))).unwrap();
    let handed = f.hand_off(&v("0.1.0"), &v("0.2.0"), "ab", None);
    assert!(matches!(handed, Err(UpdateError::Listing(ref m)) if m.contains("is a link")), "{handed:?}");
    assert!(empty(&e));

    // The previous version: a roll-back runs its exe, so a link (or any folder but the exact
    // .old-<pid> the trial names) is never taken.
    for planted in ["old-link", "mine"] {
        let dir = tempfile::tempdir().unwrap();
        let f = install(dir.path(), "0.1.0");
        stage_zip(&f, release("0.2.0")).unwrap();
        f.apply(&v("0.1.0"), &v("0.2.0"), 4_000_000_000, Tries::ONCE).unwrap();
        let real_old = f.aside("old", 4_000_000_000);
        let fake = if planted == "old-link" {
            let link = f.aside("old", 4_000_000_001);
            symlink(&real_old, &link).unwrap();
            link
        } else {
            let other = f.parent().join(".ghost-tv.mine");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::copy(real_old.join(EXE), other.join(EXE)).unwrap();
            std::fs::write(other.join(MARKER), format!("{APP_ID}\n")).unwrap();
            other
        };
        let mut m: Marker = marker::read(&f.marker()).unwrap();
        m.previous = fake;
        m.stage = marker::Stage::Started;
        marker::write(&f.marker(), &m).unwrap();
        assert_eq!(f.start(&v("0.2.0")), Start::Normal, "{planted}: not taken as the previous version");
        assert_eq!(read(f.exe()), "exe 0.2.0");
    }
}

#[cfg(unix)]
#[test]
fn an_applier_still_running_keeps_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("helper-7");
    std::fs::create_dir_all(&helper).unwrap();
    std::fs::write(helper.join(EXE), "x").unwrap();
    // As Windows refuses to delete a running program's file:
    if blocked(&helper) {
        assert!(remove_helper(&helper, EXE).is_err());
        assert!(helper.join(EXE).exists());
    }
    unblock(&helper);
    remove_helper(&helper, EXE).unwrap();
    assert!(!helper.exists());
}

#[test]
fn a_staged_folder_gone_before_the_swap_ends_it_with_the_install_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    // A second instance's tidy (or anything else) removed it while the applier waited.
    std::fs::remove_dir_all(f.staged()).unwrap();
    let many = Tries { count: 168, quick: 168, quick_wait: Duration::ZERO, slow_wait: Duration::ZERO };
    let result = f.apply(&v("0.1.0"), &v("0.2.0"), 4_000_000_000, many);
    assert!(matches!(result, Err(UpdateError::Archive { .. })), "{result:?}");
    assert_eq!(read(f.exe()), "exe 0.1.0");
    assert!(!f.aside("old", 4_000_000_000).exists(), "the install was never moved aside");
    // And gone between the check of the staged version and the swap itself:
    stage_zip(&f, release("0.2.0")).unwrap();
    let staged = f.staged();
    let gone = f.swap_in(&f.parent().join(".ghost-tv.elsewhere"), &f.aside("old", 9), many);
    assert!(gone.is_err());
    assert_eq!(read(f.exe()), "exe 0.1.0");
    std::fs::remove_file(staged.join(MARKER)).unwrap();
    assert!(matches!(f.swap_in(&staged, &f.aside("old", 9), many), Err(UpdateError::Archive { .. })), "an unmarked folder isn't swapped in");
    assert_eq!(read(f.exe()), "exe 0.1.0");
}

#[test]
fn only_errors_waiting_can_clear_are_tried_again() {
    use std::io::{Error, ErrorKind};
    assert_eq!(retry(&Error::from(ErrorKind::PermissionDenied)), Retry::Wait);
    assert_eq!(retry(&Error::from(ErrorKind::AlreadyExists)), Retry::Clear);
    assert_eq!(retry(&Error::from(ErrorKind::DirectoryNotEmpty)), Retry::Clear);
    assert_eq!(retry(&Error::from(ErrorKind::NotFound)), Retry::Stop);
    assert_eq!(retry(&Error::from(ErrorKind::InvalidInput)), Retry::Stop);
    assert_eq!(retry(&Error::from(ErrorKind::StorageFull)), Retry::Stop);
    if cfg!(windows) {
        assert_eq!(retry(&Error::from_raw_os_error(32)), Retry::Wait, "sharing violation");
        assert_eq!(retry(&Error::from_raw_os_error(6800)), Retry::Wait, "transactional conflict");
        assert_eq!(retry(&Error::from_raw_os_error(183)), Retry::Clear, "already exists");
        assert_eq!(retry(&Error::from_raw_os_error(2)), Retry::Stop, "file not found");
        assert_eq!(retry(&Error::from_raw_os_error(3)), Retry::Stop, "path not found");
    }
}

#[test]
fn a_late_panic_never_brings_a_confirmed_trial_back() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    f.apply(&v("0.1.0"), &v("0.2.0"), 4_000_000_000, Tries::ONCE).unwrap();
    assert!(matches!(f.start(&v("0.2.0")), Start::Trial { .. }));
    f.confirm().unwrap();
    // The hook ran after the confirmation (or raced it): nothing is written.
    f.crashed();
    f.shown();
    assert!(!f.marker().exists());
    assert!(std::fs::read_dir(f.parent()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")), "no temporary file left");
    assert_eq!(f.start(&v("0.2.0")), Start::Normal);
}

#[cfg(unix)]
#[test]
fn a_start_while_an_applier_runs_leaves_its_folders_alone() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    // An applier: a running program from .updates\helper-<pid> (sleep, standing in for the exe).
    let helper = f.updates().join("helper-4000000000");
    std::fs::create_dir_all(&helper).unwrap();
    let exe = helper.join(EXE);
    std::fs::copy("/bin/sleep", &exe).unwrap();
    let mut running = None;
    for _ in 0..50 {
        match std::process::Command::new(&exe).arg("30").spawn() {
            Ok(child) => {
                running = Some(child);
                break;
            }
            // "Text file busy" while another test thread forks: try again.
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let mut child = running.expect("the stand-in applier starts");
    assert!(f.applier_running());
    // A stale trial marker and a staged folder, as mid-apply: neither is touched.
    let m = Marker { from: "0.0.9".into(), to: "0.1.5".into(), previous: f.aside("old", 1), stage: marker::Stage::Applied };
    marker::write(&f.marker(), &m).unwrap();
    assert_eq!(f.start(&v("0.1.0")), Start::Normal);
    assert!(f.staged().exists() && f.marker().exists() && exe.exists());
    // The version the applier relaunches still hears what it did.
    marker::remove(&f.marker()).unwrap();
    marker::write(&f.note(), &marker::Note::RolledBack { bad: "0.2.0".into() }).unwrap();
    assert_eq!(f.start(&v("0.1.0")), Start::RolledBack { bad: v("0.2.0") });
    assert!(f.staged().exists(), "and still leaves the folders alone");
    marker::write(&f.marker(), &m).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!f.applier_running());
    assert_eq!(f.start(&v("0.1.0")), Start::Normal);
    assert!(!f.staged().exists() && !f.marker().exists(), "tidied once it has ended");
}

#[test]
fn only_a_program_running_from_it_makes_a_helper_live() {
    use std::io::{Error, ErrorKind};
    let running = if cfg!(windows) { 32 } else { 26 };
    assert!(in_use(&Error::from_raw_os_error(running)), "a sharing violation / text file busy");
    for other in [Error::from(ErrorKind::PermissionDenied), Error::from_raw_os_error(5), Error::from_raw_os_error(13), Error::from(ErrorKind::NotFound)] {
        assert!(!in_use(&other), "{other}: a read-only or locked stale helper isn't a running one");
    }
}

#[test]
fn a_busy_staged_folder_moves_the_install_aside_once_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let f = install(dir.path(), "0.1.0");
    stage_zip(&f, release("0.2.0")).unwrap();
    let many = Tries { count: 168, quick: 168, quick_wait: Duration::ZERO, slow_wait: Duration::ZERO };
    let asides = std::cell::Cell::new(0);
    // A scanner holds a file in the staged folder: moving it into place is refused every time.
    let held = |from: &Path, to: &Path| {
        if from == f.staged() {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        if from == f.root() {
            asides.set(asides.get() + 1);
        }
        std::fs::rename(from, to)
    };
    let result = f.swap_in_with(&f.staged(), &f.aside("old", 3), many, held);
    if cfg!(windows) {
        return; // the transaction swaps first there; this is the fallback's rule
    }
    assert!(matches!(result, Err(UpdateError::Io { action: "move into place", .. })), "{result:?}");
    assert_eq!(asides.get(), 1, "moved aside once, put back, then stopped");
    assert_eq!(read(f.exe()), "exe 0.1.0");
    assert_eq!(read(f.staged().join(EXE)), "exe 0.2.0", "the staged update stays for a later try");
    // The install itself busy: nothing moved, so that is tried again.
    let calls = std::cell::Cell::new(0);
    let busy_root = |from: &Path, to: &Path| {
        calls.set(calls.get() + 1);
        if from == f.root() && calls.get() < 3 {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        std::fs::rename(from, to)
    };
    assert!(matches!(f.swap_in_with(&f.staged(), &f.aside("old", 4), many, busy_root), Ok(Swapped::Renamed { .. })));
    assert_eq!(read(f.exe()), "exe 0.2.0");
}
