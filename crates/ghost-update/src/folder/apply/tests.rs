use std::cell::{Cell, RefCell};

use super::*;
use crate::folder::tests::{beside, install, read, release, stage_zip, v};
use crate::folder::{BESIDE_PID, EXE};
use crate::marker::Start;

/// The system, with a failure wherever a test asks for one.
struct Fake {
    exits: bool,
    swap_fails: Cell<u32>,
    probe: Result<(), Probe>,
    launch: Result<Launched, String>,
    profile: Option<PathBuf>,
    versions: RefCell<Vec<String>>,
    launched: RefCell<Vec<PathBuf>>,
}

impl Default for Fake {
    fn default() -> Self {
        // The tests' installs are under the temp folder: it stands in for the profile.
        Self {
            exits: true,
            swap_fails: Cell::new(0),
            probe: Ok(()),
            launch: Ok(Launched::Fine),
            profile: Some(std::env::temp_dir()),
            versions: RefCell::default(),
            launched: RefCell::default(),
        }
    }
}

impl Effects for Fake {
    fn wait_for_exit(&self, _pid: u32) -> bool {
        self.exits
    }

    fn profile(&self) -> Option<PathBuf> {
        self.profile.clone()
    }

    fn probe(&self, _exe: &Path, _version: &Version) -> Result<(), Probe> {
        self.probe.clone()
    }

    fn swap(&self, folder: &Folder, incoming: &Path, aside: &Path) -> Result<Swapped, UpdateError> {
        if self.swap_fails.get() > 0 {
            self.swap_fails.set(self.swap_fails.get() - 1);
            return Err(UpdateError::Busy { folder: folder.root().to_owned(), detail: "in use".into() });
        }
        folder.swap_in(incoming, aside, Tries::ONCE)
    }

    fn set_version(&self, _root: &Path, version: &Version) -> Result<bool, String> {
        self.versions.borrow_mut().push(version.to_string());
        Ok(true)
    }

    fn launch(&self, exe: &Path, _relaunch: &Relaunch, _watch: bool) -> Result<Launched, UpdateError> {
        self.launched.borrow_mut().push(exe.to_owned());
        self.launch.clone().map_err(UpdateError::Listing)
    }
}

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

/// 0.1.0 installed, 0.2.0 staged: the arguments its hand-off gives.
fn staged(dir: &Path) -> (Folder, HelperArgs) {
    let f = install(dir, "0.1.0");
    let token = stage_zip(&f, release("0.2.0")).unwrap();
    let args = HelperArgs { job: Job::Update { from: v("0.1.0"), to: v("0.2.0"), token }, wait: 1, relaunch: None };
    (f, args)
}

fn restart(args: HelperArgs) -> HelperArgs {
    HelperArgs { relaunch: Some((PathBuf::from("."), Vec::new())), ..args }
}

fn note(f: &Folder) -> Option<Note> {
    marker::read(&f.note())
}

#[test]
fn an_update_goes_in_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    let fake = Fake::default();
    let outcome = run(&f, &restart(args), "0.2.0", &fake);
    assert!(matches!(outcome, Outcome::Applied(_)), "{outcome:?}");
    assert_eq!(outcome.code(), 0);
    assert_eq!(read(f.exe()), "exe 0.2.0");
    assert_eq!(*fake.versions.borrow(), ["0.2.0"], "the uninstall entry's DisplayVersion");
    assert_eq!(*fake.launched.borrow(), [f.exe()], "the new version is started");
    assert!(!f.manifest().exists() && !f.staged().exists());
    let m: Marker = marker::read(&f.marker()).unwrap();
    assert_eq!((m.stage, m.previous), (Stage::Applied, f.aside(BESIDE_PID[0], std::process::id())));
    assert!(read(f.log_path()).contains("0.2.0 is in place"));
    assert_eq!(f.start(&v("0.2.0")), Start::Trial { from: v("0.1.0"), to: v("0.2.0") });
    f.confirm().unwrap();
    assert_eq!(beside(&f), Vec::<String>::new(), "the old folder, the log and the working folders are gone");
}

#[test]
fn every_failure_before_the_swap_leaves_the_old_version() {
    type Setup = fn(&Folder, &mut Fake);
    let cases: [(&str, Setup, &str); 4] = [
        ("the app never exits", |_, fake| fake.exits = false, "still running a minute after"),
        ("a file of the user's appeared", |f, _| std::fs::write(f.root().join("notes.txt"), "mine").unwrap(), "didn't install (notes.txt)"),
        ("the staged copy lost a file", |f, _| std::fs::remove_dir_all(f.staged().join("lib")).unwrap(), "lacks lib"),
        ("a file stays in use (another ghost-tv, a scan)", |_, fake| fake.swap_fails.set(1), "stayed in use"),
    ];
    for (what, setup, says) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (f, args) = staged(dir.path());
        let mut fake = Fake::default();
        setup(&f, &mut fake);
        let outcome = run(&f, &args, "0.2.0", &fake);
        let Outcome::Unchanged(message) = &outcome else { panic!("{what}: {outcome:?}") };
        assert!(message.contains(says), "{what}: {message}");
        assert_eq!(outcome.code(), 1);
        assert_eq!(read(f.exe()), "exe 0.1.0", "{what}: the install is as it was");
        assert!(!f.marker().exists(), "{what}: no trial");
        assert!(fake.versions.borrow().is_empty(), "{what}: the uninstall entry is untouched");
        assert!(!f.staged().exists() && !f.manifest().exists(), "{what}: the update is dropped; the next check offers it again");
        assert!(matches!(note(&f), Some(Note::ApplyFailed { ref version, .. }) if version == "0.2.0"), "{what}: the next start says why");
        assert!(matches!(f.start(&v("0.1.0")), Start::ApplyFailed { .. }), "{what}");
        if what.starts_with("a file of the user's") {
            assert_eq!(read(f.root().join("notes.txt")), "mine", "never moved or deleted");
        }
    }
}

#[test]
fn a_failed_swap_restarts_the_old_version_when_asked_to_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    let fake = Fake { swap_fails: Cell::new(1), ..Fake::default() };
    assert!(matches!(run(&f, &restart(args), "0.2.0", &fake), Outcome::Unchanged(_)));
    assert_eq!(*fake.launched.borrow(), [f.exe()]);
    assert_eq!(read(f.exe()), "exe 0.1.0");
}

#[test]
fn a_new_version_that_fails_to_start_is_rolled_back_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    let fake = Fake { launch: Ok(Launched::Failed("it exited at once (exit code: 0xc0000135)".into())), ..Fake::default() };
    let outcome = run(&f, &restart(args), "0.2.0", &fake);
    assert!(matches!(outcome, Outcome::RolledBack(_)), "{outcome:?}");
    assert_eq!(read(f.exe()), "exe 0.1.0", "the previous version is back");
    assert_eq!(*fake.versions.borrow(), ["0.2.0", "0.1.0"], "and the uninstall entry with it");
    assert_eq!(fake.launched.borrow().len(), 2, "the new version, then the old one");
    assert!(!f.marker().exists());
    assert_eq!(f.start(&v("0.1.0")), Start::RolledBack { bad: v("0.2.0") });
    let failed = f.aside(BESIDE_PID[1], std::process::id());
    assert_eq!(read(failed.join(EXE)), "exe 0.2.0", "kept until the next start, which can't remove it while this process runs");
}

#[test]
fn a_new_version_that_confirmed_before_failing_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    // The app quit cleanly within the watch, so the trial is over; a later exit code is its own.
    struct Confirms(Fake);
    impl Effects for Confirms {
        fn wait_for_exit(&self, pid: u32) -> bool {
            self.0.wait_for_exit(pid)
        }
        fn profile(&self) -> Option<PathBuf> {
            self.0.profile()
        }
        fn probe(&self, exe: &Path, version: &Version) -> Result<(), Probe> {
            self.0.probe(exe, version)
        }
        fn swap(&self, folder: &Folder, incoming: &Path, aside: &Path) -> Result<Swapped, UpdateError> {
            self.0.swap(folder, incoming, aside)
        }
        fn set_version(&self, root: &Path, version: &Version) -> Result<bool, String> {
            self.0.set_version(root, version)
        }
        fn launch(&self, exe: &Path, relaunch: &Relaunch, watch: bool) -> Result<Launched, UpdateError> {
            let folder = Folder::new(exe.parent().unwrap().to_owned());
            folder.start(&v("0.2.0"));
            folder.confirm().unwrap();
            self.0.launch(exe, relaunch, watch)
        }
    }
    let fake = Confirms(Fake { launch: Ok(Launched::Failed("exit 1".into())), ..Fake::default() });
    assert!(matches!(run(&f, &restart(args), "0.2.0", &fake), Outcome::Applied(_)));
    assert_eq!(read(f.exe()), "exe 0.2.0");
}

#[test]
fn an_applier_acts_only_on_the_update_it_was_started_for() {
    type Spoil = fn(&Folder, &mut HelperArgs) -> String;
    let cases: [(&str, Spoil); 8] = [
        ("another token", |_, a| {
            a.job = match &a.job {
                Job::Update { from, to, .. } => Job::Update { from: from.clone(), to: to.clone(), token: "00".repeat(16) },
                j => j.clone(),
            };
            "0.2.0".into()
        }),
        ("another version than the applier's", |_, _| "0.3.0".into()),
        ("another version than the staged one", |_, a| {
            a.job = match &a.job {
                Job::Update { from, token, .. } => Job::Update { from: from.clone(), to: v("0.3.0"), token: token.clone() },
                j => j.clone(),
            };
            "0.3.0".into()
        }),
        ("staged for another install", |f, _| {
            let mut m: Manifest = marker::read(&f.manifest()).unwrap();
            m.root = f.root().with_file_name("Documents");
            marker::write(&f.manifest(), &m).unwrap();
            "0.2.0".into()
        }),
        ("nothing staged", |f, _| {
            std::fs::remove_file(f.manifest()).unwrap();
            "0.2.0".into()
        }),
        ("the install isn't marked", |f, _| {
            std::fs::remove_file(f.root().join(install_mark::MARKER)).unwrap();
            "0.2.0".into()
        }),
        ("the staged folder isn't marked", |f, _| {
            std::fs::remove_file(f.staged().join(install_mark::MARKER)).unwrap();
            "0.2.0".into()
        }),
        ("a roll-back with no trial", |_, a| {
            a.job = Job::RollBack { bad: v("0.2.0") };
            "0.1.0".into()
        }),
    ];
    for (what, spoil) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (f, mut args) = staged(dir.path());
        let version = spoil(&f, &mut args);
        let fake = Fake::default();
        let outcome = run(&f, &restart(args), &version, &fake);
        assert!(matches!(outcome, Outcome::Refused(_)), "{what}: {outcome:?}");
        assert_eq!(outcome.code(), 2);
        assert_eq!(read(f.exe()), "exe 0.1.0", "{what}");
        assert!(fake.launched.borrow().is_empty() && fake.versions.borrow().is_empty(), "{what}: nothing done");
        assert!(note(&f).is_none(), "{what}: no note for the app");
    }
}

#[test]
fn the_previous_version_takes_a_failed_trial_back() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    assert!(matches!(run(&f, &args, "0.2.0", &Fake::default()), Outcome::Applied(_)));
    assert!(matches!(f.start(&v("0.2.0")), Start::Trial { .. }));
    // 0.2.0 crashed before confirming; its next start hands the roll-back to 0.1.0's exe.
    let back = HelperArgs { job: Job::RollBack { bad: v("0.2.0") }, wait: 1, relaunch: Some((PathBuf::from("."), os(&["--x"]))) };
    let refused = run(&f, &back, "0.2.0", &Fake::default());
    assert!(matches!(refused, Outcome::Refused(_)), "only the previous version's exe takes it back: {refused:?}");
    let fake = Fake::default();
    let outcome = run(&f, &back, "0.1.0", &fake);
    assert!(matches!(outcome, Outcome::RolledBack(_)), "{outcome:?}");
    assert_eq!(read(f.exe()), "exe 0.1.0");
    assert_eq!(*fake.versions.borrow(), ["0.1.0"]);
    assert_eq!(*fake.launched.borrow(), [f.exe()]);
    assert!(!f.marker().exists());
    assert_eq!(f.start(&v("0.1.0")), Start::RolledBack { bad: v("0.2.0") });
}

#[test]
fn a_roll_back_needs_a_marked_previous_version() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    run(&f, &args, "0.2.0", &Fake::default());
    f.start(&v("0.2.0"));
    let m: Marker = marker::read(&f.marker()).unwrap();
    std::fs::remove_file(m.previous.join(install_mark::MARKER)).unwrap();
    let back = HelperArgs { job: Job::RollBack { bad: v("0.2.0") }, wait: 1, relaunch: None };
    assert!(matches!(run(&f, &back, "0.1.0", &Fake::default()), Outcome::Refused(_)));
    assert_eq!(read(f.exe()), "exe 0.2.0");
}

#[test]
fn arguments_round_trip_and_anything_else_is_refused() {
    let parsed = HelperArgs::parse(os(&["update", "--from", "0.1.0", "--to", "0.2.0", "--token", "ab12", "--wait", "12", "--relaunch", "--cwd", "C:/", "--", "--scene", "grid"])).unwrap();
    assert_eq!(parsed.job, Job::Update { from: v("0.1.0"), to: v("0.2.0"), token: "ab12".into() });
    assert_eq!(parsed.wait, 12);
    assert_eq!(parsed.relaunch, Some((PathBuf::from("C:/"), os(&["--scene", "grid"]))));
    assert_eq!(HelperArgs::parse(os(&["roll-back", "--bad", "0.2.0", "--wait", "3"])).unwrap().job, Job::RollBack { bad: v("0.2.0") });
    let refused: [&[&str]; 7] = [
        &["update", "--from", "0.1.0", "--to", "0.2.0", "--wait", "1"],
        &["update", "--from", "0.1.0", "--to", "0.2.0", "--token", "ab", "--wait", "1", "--root", "C:/Users/victim/Documents"],
        &["update", "--from", "0.1.0", "--to", "0.2.0", "--token", "../x", "--wait", "1"],
        &["update", "--from", "soon", "--to", "0.2.0", "--token", "ab", "--wait", "1"],
        &["roll-back", "--previous", "C:/x", "--bad", "0.2.0", "--wait", "1"],
        &["roll-back", "--bad", "0.2.0"],
        &["explode"],
    ];
    for args in refused {
        assert!(HelperArgs::parse(os(args)).is_none(), "{args:?}");
    }
}

#[test]
fn an_applier_serves_the_install_its_copy_sits_beside() {
    let at = |p: &str| Folder::of_helper(Path::new(p)).map(|f| f.root().to_owned());
    assert_eq!(at("/u/Programs/.ghost-tv.updates/helper-12/ghost-tv.exe"), Some(PathBuf::from("/u/Programs/ghost-tv")));
    assert_eq!(at("/d/Apps/.TV.updates/helper-1/GHOST-TV.EXE"), Some(PathBuf::from("/d/Apps/TV")), "a custom folder");
    for wrong in [
        "/u/Programs/ghost-tv/ghost-tv.exe",
        "/u/Programs/.ghost-tv.staged/ghost-tv.exe",
        "/u/Programs/.ghost-tv.updates/ghost-tv.exe",
        "/u/Programs/.ghost-tv.updates/helper-x/ghost-tv.exe",
        "/u/Programs/.ghost-tv.updates/helper-1/other.exe",
        "/u/Programs/ghost-tv.updates/helper-1/ghost-tv.exe",
        "/u/Programs/...updates/helper-1/ghost-tv.exe",
        "/u/Programs/.updates/helper-1/ghost-tv.exe",
    ] {
        assert_eq!(at(wrong), None, "{wrong}");
    }
}

#[test]
fn folder_names_compare_as_windows_does() {
    assert!(same_folder(Path::new("C:/Users/A/AppData/Local/Programs/ghost-tv/"), Path::new("c:\\users\\a\\appdata\\local\\programs\\GHOST-TV")));
    assert!(!same_folder(Path::new("C:/A/ghost-tv"), Path::new("C:/A/ghost-tv2")));
}

#[cfg(unix)]
#[test]
fn the_real_launch_tells_a_failed_start_from_a_good_one() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let system = Retrying(System { tries: Tries::ONCE, probe_wait: Duration::from_secs(1) });
    let script = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let relaunch = Relaunch { cwd: dir.path().to_owned(), ..Relaunch::default() };
    let crashes = system.launch(&script("crashes", "exit 3"), &relaunch, true).unwrap();
    assert!(matches!(crashes, Launched::Failed(ref why) if why.contains('3')), "{crashes:?}");
    assert_eq!(system.launch(&script("quits", "exit 0"), &relaunch, true).unwrap(), Launched::Fine);
    assert_eq!(system.launch(&script("unwatched", "exit 3"), &relaunch, false).unwrap(), Launched::Fine, "not watched");
    assert!(system.launch(&dir.path().join("missing"), &relaunch, true).is_err());
}

#[test]
fn a_new_version_that_cant_answer_its_version_is_rolled_back() {
    for (what, fake) in [
        ("--version fails", Fake { probe: Err(Probe::Failed("--version failed (exit code: 0xc000007b)".into())), ..Fake::default() }),
        ("it can't be started at all", Fake { launch: Err("not a program".into()), ..Fake::default() }),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (f, args) = staged(dir.path());
        let outcome = run(&f, &restart(args), "0.2.0", &fake);
        assert!(matches!(outcome, Outcome::RolledBack(_)), "{what}: {outcome:?}");
        assert_eq!(read(f.exe()), "exe 0.1.0", "{what}");
        assert!(!f.marker().exists(), "{what}");
        assert_eq!(f.start(&v("0.1.0")), Start::RolledBack { bad: v("0.2.0") }, "{what}");
        assert!(read(f.log_path()).contains("0.1.0 is back"), "{what}");
    }
    // Without Restart the probe runs all the same.
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    let fake = Fake { probe: Err(Probe::Failed("it named 0.3.0".into())), ..Fake::default() };
    assert!(matches!(run(&f, &args, "0.2.0", &fake), Outcome::RolledBack(_)));
    assert!(fake.launched.borrow().is_empty(), "nothing started: the person had quit");
    assert_eq!(read(f.exe()), "exe 0.1.0");
}

#[test]
fn a_new_version_too_slow_to_answer_is_taken_back_but_offered_again() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    let fake = Fake { probe: Err(Probe::TimedOut("it didn't answer --version within 60 s".into())), ..Fake::default() };
    assert!(matches!(run(&f, &restart(args), "0.2.0", &fake), Outcome::RolledBack(_)));
    assert_eq!(read(f.exe()), "exe 0.1.0", "taken back all the same");
    assert_eq!(f.start(&v("0.1.0")), Start::NoAnswer { version: v("0.2.0") }, "not a refusal");
    assert!(read(f.log_path()).contains("didn't answer in time"));
}

#[test]
fn the_profile_is_judged_again_after_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    // As if the folders changed while the app was closing: the profile no longer holds the install.
    struct Moves(Fake, std::cell::Cell<u32>);
    impl Effects for Moves {
        fn wait_for_exit(&self, pid: u32) -> bool {
            self.0.wait_for_exit(pid)
        }
        fn profile(&self) -> Option<PathBuf> {
            self.1.set(self.1.get() + 1);
            if self.1.get() == 1 { self.0.profile() } else { Some(PathBuf::from("/nowhere")) }
        }
        fn probe(&self, exe: &Path, version: &Version) -> Result<(), Probe> {
            self.0.probe(exe, version)
        }
        fn swap(&self, folder: &Folder, incoming: &Path, aside: &Path) -> Result<Swapped, UpdateError> {
            self.0.swap(folder, incoming, aside)
        }
        fn set_version(&self, root: &Path, version: &Version) -> Result<bool, String> {
            self.0.set_version(root, version)
        }
        fn launch(&self, exe: &Path, relaunch: &Relaunch, watch: bool) -> Result<Launched, UpdateError> {
            self.0.launch(exe, relaunch, watch)
        }
    }
    let outcome = run(&f, &args, "0.2.0", &Moves(Fake::default(), std::cell::Cell::new(0)));
    assert!(matches!(outcome, Outcome::Unchanged(ref m) if m.contains("profile")), "{outcome:?}");
    assert_eq!(read(f.exe()), "exe 0.1.0");
}

#[test]
fn an_install_outside_the_profile_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (f, args) = staged(dir.path());
    let elsewhere = tempfile::tempdir().unwrap();
    for profile in [Some(elsewhere.path().to_owned()), None] {
        let fake = Fake { profile, ..Fake::default() };
        let outcome = run(&f, &args, "0.2.0", &fake);
        assert!(matches!(outcome, Outcome::Refused(ref m) if m.contains("profile")), "{outcome:?}");
        assert_eq!(read(f.exe()), "exe 0.1.0");
    }
}

#[test]
fn version_answers_are_read_strictly() {
    assert_eq!(answers("ghost-tv 0.2.0\r\n", &v("0.2.0")), Ok(()));
    assert_eq!(answers("ghost-tv 0.2.0 (dev)", &v("0.2.0")), Ok(()));
    for wrong in ["ghost-tv 0.1.0", "", "0.2.0", "something 0.2.0", "ghost-tv soon"] {
        assert!(answers(wrong, &v("0.2.0")).is_err(), "{wrong:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_real_probe_runs_the_exe_and_waits_for_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let system = Retrying(System { tries: Tries::ONCE, probe_wait: Duration::from_secs(1) });
    let script = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    assert_eq!(system.probe(&script("good", "echo 'ghost-tv 0.2.0 (dev)'"), &v("0.2.0")), Ok(()));
    assert!(matches!(system.probe(&script("old", "echo 'ghost-tv 0.1.0'"), &v("0.2.0")), Err(Probe::Failed(m)) if m.contains("not ghost-tv 0.2.0")));
    assert!(matches!(system.probe(&script("fails", "echo 'ghost-tv 0.2.0'; exit 3"), &v("0.2.0")), Err(Probe::Failed(m)) if m.contains("failed")));
    let started = std::time::Instant::now();
    assert!(matches!(system.probe(&script("hangs", "exec sleep 30"), &v("0.2.0")), Err(Probe::TimedOut(_))), "slow, not broken");
    assert!(started.elapsed() < Duration::from_secs(10), "it's stopped at the limit");
    assert!(matches!(system.probe(&dir.path().join("missing"), &v("0.2.0")), Err(Probe::Failed(m)) if m.contains("couldn't be started")));
}

/// The real system, trying again while a script just written is "text file busy" (another test
/// thread forked while it was open for writing).
#[cfg(unix)]
struct Retrying(System);

#[cfg(unix)]
impl Retrying {
    fn probe(&self, exe: &Path, version: &Version) -> Result<(), Probe> {
        for _ in 0..50 {
            match self.0.probe(exe, version) {
                Err(Probe::Failed(m)) if m.contains("Text file busy") => std::thread::sleep(Duration::from_millis(20)),
                other => return other,
            }
        }
        self.0.probe(exe, version)
    }

    fn launch(&self, exe: &Path, relaunch: &Relaunch, watch: bool) -> Result<Launched, UpdateError> {
        for _ in 0..50 {
            match self.0.launch(exe, relaunch, watch) {
                Err(e) if e.to_string().contains("Text file busy") => std::thread::sleep(Duration::from_millis(20)),
                other => return other,
            }
        }
        self.0.launch(exe, relaunch, watch)
    }
}

#[test]
fn a_trial_that_panicked_is_taken_back_and_one_that_drew_isnt() {
    for (stage, taken_back) in [(Stage::Crashed, true), (Stage::Shown, false), (Stage::Applied, false)] {
        let dir = tempfile::tempdir().unwrap();
        let (f, args) = staged(dir.path());
        assert!(matches!(run(&f, &args, "0.2.0", &Fake::default()), Outcome::Applied(_)));
        let mut m: Marker = marker::read(&f.marker()).unwrap();
        m.stage = stage;
        marker::write(&f.marker(), &m).unwrap();
        let back = HelperArgs { job: Job::RollBack { bad: v("0.2.0") }, wait: 1, relaunch: None };
        let outcome = run(&f, &back, "0.1.0", &Fake::default());
        assert_eq!(matches!(outcome, Outcome::RolledBack(_)), taken_back, "{stage:?}: {outcome:?}");
        assert_eq!(read(f.exe()), if taken_back { "exe 0.1.0" } else { "exe 0.2.0" }, "{stage:?}");
    }
}
