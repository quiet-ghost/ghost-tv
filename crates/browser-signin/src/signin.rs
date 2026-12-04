//! Signing in in a real browser window. Google refuses sign-in inside embedded web views, and
//! Twitch's login checks trip on them, so the app opens an installed Chromium-family browser on a
//! throwaway profile (private runtime folder, `--password-store=basic`) at the site's login page;
//! the worker reads that profile's cookies for the site until it has signed in, and the profile is
//! deleted. Nothing of the session stays on disk outside the OS keyring.
//!
//! (Importing from a profile the person already uses is the other way in: [`crate::detect`].)

use crate::{CookieKeyField, CookieKeyLoad, Site};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const YOUTUBE_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&passive=true\
&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26app%3Ddesktop%26next%3Dhttps%253A%252F%252Fwww.youtube.com%252F";
const TWITCH_URL: &str = "https://www.twitch.tv/login";

/// How often the worker is asked whether the window has signed in.
pub const POLL: Duration = Duration::from_secs(2);
/// A window left this long is given up on.
pub const TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[cfg(not(windows))]
const BROWSERS: &[&str] = &[
    "helium-browser",
    "helium",
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "brave",
    "brave-browser",
    "vivaldi-stable",
    "vivaldi",
    "microsoft-edge-stable",
    "microsoft-edge",
];

/// How a sign-in window ends. On Windows the running browser keeps its cookie database locked,
/// so the sign-in is read only once the person closes the window; elsewhere it's read while the
/// window is open, and closed for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    ClosesItself,
    PersonCloses,
}

impl Finish {
    /// This build's.
    pub const HOST: Finish = if cfg!(windows) { Finish::PersonCloses } else { Finish::ClosesItself };
}

/// Who to ask for help when no browser is found.
pub const NO_BROWSER: &str = "No Chromium-based browser was found for signing in (Helium, Chromium, Chrome, Brave, Vivaldi or Edge). \
Install one or set GHOST_TV_BROWSER to its path.";

pub struct SignIn {
    child: Child,
    profile: PathBuf,
    /// Its profile's cookie key, read once its browser has written it (Windows only).
    key: Option<CookieKeyLoad>,
    pub started: Instant,
    /// When the window was first seen closed.
    closed_at: Option<Instant>,
}

/// Where the window's sign-in check stands.
pub enum Check {
    Idle { next: Instant },
    /// `last`: the window closed, so this read decides.
    Asking { request: u64, last: bool },
}

impl Check {
    pub fn soon() -> Self {
        Check::Idle { next: Instant::now() + POLL }
    }
}

/// What a sign-in window wants now.
pub enum Due {
    Wait,
    TimedOut,
    /// Ask the worker about `profile` (the `--user-data-dir`) with its `cookie_key` (Windows);
    /// `last`: the window has closed.
    Ask { profile: String, last: bool, cookie_key: Option<CookieKeyField> },
}

/// The Chromium-family browser to use (`GHOST_TV_BROWSER`, then PATH on Unix, the registry's App
/// Paths and the usual install folders on Windows). Streamlink also gets it for Twitch's
/// client-integrity token.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("GHOST_TV_BROWSER") {
        return Some(PathBuf::from(explicit));
    }
    #[cfg(windows)]
    {
        find_windows_browser(&SystemLookup)
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var_os("PATH")?;
        BROWSERS.iter().find_map(|name| std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| p.is_file()))
    }
}

/// Finding a browser on Windows. Compiled for tests everywhere, so they run on Linux too.
#[cfg(any(windows, test))]
mod windows_browsers {
    use std::path::{Path, PathBuf};

    /// A folder browsers install under on Windows, by its environment variable.
    #[derive(Clone, Copy)]
    enum InstallRoot {
        LocalAppData,
        ProgramFiles,
        ProgramFilesX86,
    }

    impl InstallRoot {
        fn var(self) -> &'static str {
            match self {
                InstallRoot::LocalAppData => "LOCALAPPDATA",
                InstallRoot::ProgramFiles => "ProgramFiles",
                InstallRoot::ProgramFilesX86 => "ProgramFiles(x86)",
            }
        }
    }

    /// A browser as installed on Windows: the name it registers in App Paths (None when it registers
    /// none of its own) and its `/`-separated executable path under each install folder.
    struct WindowsBrowser {
        app_paths: Option<&'static str>,
        installs: &'static [(InstallRoot, &'static str)],
    }

    /// In order of preference. Google Chrome comes last: it encrypts cookies with app-bound
    /// encryption, which the worker can't read, so the sign-in window prefers any other.
    const WINDOWS_BROWSERS: &[WindowsBrowser] = &[
        // Helium's folder is assumed to follow Chromium's layout (not checked on a real install).
        WindowsBrowser {
        app_paths: None,
        installs: &[(InstallRoot::LocalAppData, "imput/Helium/Application/chrome.exe"), (InstallRoot::ProgramFiles, "imput/Helium/Application/chrome.exe")],
    },
        // Chromium's `chrome.exe` App Paths entry would usually be Chrome's.
        WindowsBrowser { app_paths: None, installs: &[(InstallRoot::LocalAppData, "Chromium/Application/chrome.exe")] },
        WindowsBrowser {
            app_paths: Some("brave.exe"),
            installs: &[
                (InstallRoot::ProgramFiles, "BraveSoftware/Brave-Browser/Application/brave.exe"),
                (InstallRoot::LocalAppData, "BraveSoftware/Brave-Browser/Application/brave.exe"),
            ],
        },
        WindowsBrowser {
            app_paths: Some("vivaldi.exe"),
            installs: &[(InstallRoot::LocalAppData, "Vivaldi/Application/vivaldi.exe"), (InstallRoot::ProgramFiles, "Vivaldi/Application/vivaldi.exe")],
        },
        WindowsBrowser {
            app_paths: Some("msedge.exe"),
            installs: &[
                (InstallRoot::ProgramFilesX86, "Microsoft/Edge/Application/msedge.exe"),
                (InstallRoot::ProgramFiles, "Microsoft/Edge/Application/msedge.exe"),
            ],
        },
        WindowsBrowser {
            app_paths: Some("chrome.exe"),
            installs: &[
                (InstallRoot::ProgramFiles, "Google/Chrome/Application/chrome.exe"),
                (InstallRoot::ProgramFilesX86, "Google/Chrome/Application/chrome.exe"),
                (InstallRoot::LocalAppData, "Google/Chrome/Application/chrome.exe"),
            ],
        },
    ];

    /// What finding a browser on Windows looks at; tests stand in for the registry and the disk.
    pub(crate) trait WindowsLookup {
        /// An environment variable naming an absolute folder.
        fn folder(&self, var: &str) -> Option<PathBuf>;
        /// The registry's App Paths entry for `exe`.
        fn app_path(&self, exe: &str) -> Option<PathBuf>;
        fn is_file(&self, path: &Path) -> bool;
    }

    #[cfg(windows)]
    pub(crate) struct SystemLookup;

    #[cfg(windows)]
    impl WindowsLookup for SystemLookup {
        fn folder(&self, var: &str) -> Option<PathBuf> {
            std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute())
        }
        fn app_path(&self, exe: &str) -> Option<PathBuf> {
            crate::win::app_path(exe)
        }
        fn is_file(&self, path: &Path) -> bool {
            path.is_file()
        }
    }

    /// The first browser of [`WINDOWS_BROWSERS`] installed: its App Paths entry, else its folders.
    pub(crate) fn find_windows_browser(lookup: &impl WindowsLookup) -> Option<PathBuf> {
        WINDOWS_BROWSERS.iter().find_map(|browser| {
            let registered = browser.app_paths.and_then(|exe| lookup.app_path(exe));
            let installed = browser.installs.iter().filter_map(|&(root, rel)| {
                let base = lookup.folder(root.var())?;
                Some(rel.split('/').fold(base, |dir, part| dir.join(part)))
            });
            registered.into_iter().chain(installed).find(|p| lookup.is_file(p))
        })
    }
}

#[cfg(windows)]
use windows_browsers::{SystemLookup, find_windows_browser};

/// A folder only this user can read (0700 on Unix; on Windows the profile folder's ACL already is).
fn private_dir() -> std::fs::DirBuilder {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b
}

/// The sign-in profiles' folder name prefix: `signin-<pid>-<nonce>`.
const PROFILE_PREFIX: &str = "signin-";

/// How long the window's last ask, once it has closed, waits for a key still being read: the
/// browser may have written `Local State` just before it exited.
const CLOSED_GRACE: Duration = Duration::from_millis(1500);

/// Where the sign-in profiles go: `$XDG_RUNTIME_DIR/<app_id>`, `%LOCALAPPDATA%\ghost-tv\run`
/// (already ghost-tv's own), else `<app_id>` in the temp folder. Absolute, as the worker requires
/// of the profile folder it's asked about.
fn profiles_dir(app_id: &str) -> PathBuf {
    profiles_dir_in(&|name| std::env::var_os(name), std::env::temp_dir(), app_id)
}

fn profiles_dir_in(var: &dyn Fn(&str) -> Option<std::ffi::OsString>, temp: PathBuf, app_id: &str) -> PathBuf {
    use ghost_sys::dirs::{Env, Kind, Layout};
    let run = Env { var, temp: &temp }.owned(Layout::HOST, Kind::Run);
    match run {
        Some(run) if Layout::HOST == Layout::Windows => run,
        Some(run) => run.join(app_id),
        None => temp.join(app_id),
    }
}

/// Deletes the profiles of sign-ins whose ghost-tv no longer runs (a crash, a kill, or quitting
/// with the window open skips `finish`). On Windows they'd otherwise stay on disk, signed in.
fn remove_leftover_profiles(dir: &std::path::Path) {
    for (path, e) in ghost_sys::remove_leftover_dirs(dir, PROFILE_PREFIX) {
        eprintln!("ghost-tv: couldn't delete the leftover sign-in profile {}: {e}", path.display());
    }
}

/// The key to send with an ask, or None to wait. Once the window has been closed for
/// `CLOSED_GRACE` (`closed_for`), what's known is sent, read or not.
fn key_to_send(key: &mut CookieKeyLoad, closed_for: Option<Duration>) -> Option<CookieKeyField> {
    match (key.get(), closed_for) {
        (Some(field), _) => Some(field),
        (None, Some(closed)) if closed >= CLOSED_GRACE => Some(key.now()),
        (None, _) => None,
    }
}

impl SignIn {
    /// Opens the window on `site`'s login page, its throwaway profile in `app_id`'s runtime folder.
    pub fn start(site: Site, app_id: &str) -> Result<Self, String> {
        let browser = find_browser().ok_or(NO_BROWSER)?;
        let dir = profiles_dir(app_id);
        static SWEPT: std::sync::Once = std::sync::Once::new();
        let swept = dir.clone();
        SWEPT.call_once(|| {
            std::thread::spawn(move || remove_leftover_profiles(&swept));
        });
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let profile = dir.join(format!("{PROFILE_PREFIX}{}-{nonce}", std::process::id()));
        private_dir()
            .create(&profile)
            .map_err(|e| format!("Couldn't create the sign-in profile folder {}: {e}", profile.display()))?;
        let url = match site {
            Site::YouTube => YOUTUBE_URL,
            Site::Twitch => TWITCH_URL,
        };
        let child = Command::new(&browser)
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--password-store=basic",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--new-window",
                &format!("--app={url}"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                std::fs::remove_dir_all(&profile).ok();
                format!("Couldn't open {} for signing in: {e}", browser.display())
            })?;
        let key = CookieKeyLoad::sign_in(&profile);
        Ok(Self { child, profile, key, started: Instant::now(), closed_at: None })
    }

    /// Whether the person closed the sign-in window.
    pub fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Whether it's time to ask the worker again, or to give up. Where the app reads the key
    /// (Windows), the open window isn't asked about until it's read: its cookies need it.
    pub fn due(&mut self, check: &Check) -> Due {
        if self.started.elapsed() > TIMEOUT {
            return Due::TimedOut;
        }
        match check {
            Check::Idle { next } if Instant::now() >= *next => {
                let last = self.exited();
                if last {
                    self.closed_at.get_or_insert_with(Instant::now);
                }
                let closed_for = self.closed_at.map(|at| at.elapsed());
                let cookie_key = match &mut self.key {
                    None => None,
                    Some(key) => match key_to_send(key, closed_for) {
                        Some(field) => Some(field),
                        None => return Due::Wait,
                    },
                };
                Due::Ask { profile: self.profile.to_string_lossy().into_owned(), last, cookie_key }
            }
            _ => Due::Wait,
        }
    }

    /// Closes the browser (SIGTERM, so it exits cleanly) and deletes the profile, on a thread.
    pub fn finish(self) {
        let Self { mut child, profile, .. } = self;
        std::thread::spawn(move || {
            if matches!(child.try_wait(), Ok(None)) {
                // Best effort: the deadline below ends it either way.
                ghost_sys::terminate(&mut child).ok();
                let deadline = Instant::now() + Duration::from_secs(5);
                while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(100));
                }
                child.kill().ok();
            }
            child.wait().ok();
            if let Err(e) = std::fs::remove_dir_all(&profile) {
                eprintln!("ghost-tv: couldn't delete the sign-in profile {}: {e}", profile.display());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::windows_browsers::{WindowsLookup, find_windows_browser};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// A Windows machine on paper: folders by variable, App Paths entries, and the files there.
    #[derive(Default)]
    struct FakeWindows {
        folders: Vec<(&'static str, PathBuf)>,
        app_paths: Vec<(&'static str, PathBuf)>,
        files: Vec<PathBuf>,
    }

    impl WindowsLookup for FakeWindows {
        fn folder(&self, var: &str) -> Option<PathBuf> {
            self.folders.iter().find(|(v, _)| *v == var).map(|(_, p)| p.clone())
        }
        fn app_path(&self, exe: &str) -> Option<PathBuf> {
            self.app_paths.iter().find(|(e, _)| *e == exe).map(|(_, p)| p.clone())
        }
        fn is_file(&self, path: &Path) -> bool {
            self.files.iter().any(|f| f == path)
        }
    }

    fn path(parts: &[&str]) -> PathBuf {
        parts.iter().collect()
    }

    fn machine() -> FakeWindows {
        FakeWindows {
            folders: vec![("LOCALAPPDATA", path(&["L"])), ("ProgramFiles", path(&["PF"])), ("ProgramFiles(x86)", path(&["PF86"]))],
            ..FakeWindows::default()
        }
    }

    #[test]
    fn prefers_other_browsers_to_chrome_and_edge_is_found_in_its_folder() {
        let mut m = machine();
        let chrome = path(&["PF", "Google", "Chrome", "Application", "chrome.exe"]);
        let edge = path(&["PF86", "Microsoft", "Edge", "Application", "msedge.exe"]);
        m.files = vec![chrome.clone(), edge.clone()];
        assert_eq!(find_windows_browser(&m), Some(edge));
        m.files = vec![chrome.clone()];
        assert_eq!(find_windows_browser(&m), Some(chrome));
        let brave = path(&["L", "BraveSoftware", "Brave-Browser", "Application", "brave.exe"]);
        m.files.push(brave.clone());
        assert_eq!(find_windows_browser(&m), Some(brave));
    }

    #[test]
    fn an_app_paths_entry_wins_when_its_file_exists() {
        let mut m = machine();
        let registered = path(&["D", "Apps", "Vivaldi", "vivaldi.exe"]);
        let folder = path(&["L", "Vivaldi", "Application", "vivaldi.exe"]);
        m.app_paths = vec![("vivaldi.exe", registered.clone())];
        m.files = vec![registered.clone(), folder.clone()];
        assert_eq!(find_windows_browser(&m), Some(registered));
        // A stale entry (uninstalled) falls back to the folders.
        m.files = vec![folder.clone()];
        assert_eq!(find_windows_browser(&m), Some(folder));
    }

    #[test]
    fn chromium_is_not_taken_from_chrome_s_app_paths_entry() {
        let mut m = machine();
        let chrome = path(&["PF", "Google", "Chrome", "Application", "chrome.exe"]);
        let chromium = path(&["L", "Chromium", "Application", "chrome.exe"]);
        m.app_paths = vec![("chrome.exe", chrome.clone())];
        m.files = vec![chrome.clone(), chromium.clone()];
        assert_eq!(find_windows_browser(&m), Some(chromium));
    }

    /// The sign-in profile stays where it always was on Linux: the runtime folder, else temp.
    #[cfg(unix)]
    #[test]
    fn the_sign_in_profile_goes_to_the_runtime_folder_else_temp() {
        let temp = PathBuf::from("/tmp");
        let with = |value: &'static str| move |name: &str| (name == "XDG_RUNTIME_DIR").then(|| std::ffi::OsString::from(value));
        let dir = |var: &dyn Fn(&str) -> Option<std::ffi::OsString>| super::profiles_dir_in(var, temp.clone(), "ghost-tv");
        assert_eq!(dir(&with("/run/user/1000")), PathBuf::from("/run/user/1000/ghost-tv"));
        assert_eq!(dir(&with("relative")), PathBuf::from("/tmp/ghost-tv"));
        assert_eq!(dir(&with("")), PathBuf::from("/tmp/ghost-tv"));
        assert_eq!(dir(&|_| None), PathBuf::from("/tmp/ghost-tv"));
    }

    #[cfg(windows)]
    #[test]
    fn the_sign_in_profile_goes_under_ghost_tv_s_local_folder_on_windows() {
        let temp = PathBuf::from(r"C:\Temp");
        let local = |name: &str| (name == "LOCALAPPDATA").then(|| std::ffi::OsString::from(r"C:\Users\A\AppData\Local"));
        assert_eq!(super::profiles_dir_in(&local, temp.clone(), "ghost-tv"), PathBuf::from(r"C:\Users\A\AppData\Local\ghost-tv\run"));
        assert_eq!(super::profiles_dir_in(&|_| None, temp.clone(), "ghost-tv"), PathBuf::from(r"C:\Temp\ghost-tv"));
    }

    /// A key read that finds the key only once `written` is set (the browser wrote it).
    fn load(written: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> crate::CookieKeyLoad {
        let written = written.clone();
        let read = move |_: &Path| {
            if written.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(crate::CookieKey::from([7; 32]))
            } else {
                Err(crate::CookieKeyError::NoLocalState)
            }
        };
        crate::CookieKeyLoad::spawn(PathBuf::from("unused"), read, Some(Duration::from_millis(5)), || {})
    }

    #[test]
    fn a_closed_window_waits_briefly_for_a_key_still_being_read() {
        use super::{CLOSED_GRACE, key_to_send};
        use crate::{CookieKeyError, CookieKeyField};
        let written = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut key = load(&written);
        // Open, or only just closed: not asked about yet.
        assert!(key_to_send(&mut key, None).is_none());
        assert!(key_to_send(&mut key, Some(Duration::ZERO)).is_none());
        // The browser wrote it as it exited: the key goes with the last ask.
        written.store(true, std::sync::atomic::Ordering::SeqCst);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut sent = None;
        while sent.is_none() && std::time::Instant::now() < deadline {
            sent = key_to_send(&mut key, Some(Duration::from_millis(500)));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(sent, Some(CookieKeyField::Key(_))));
        // A key that never comes: past the grace period, the last ask says why.
        let mut never = load(&std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        assert!(key_to_send(&mut never, Some(CLOSED_GRACE - Duration::from_millis(1))).is_none());
        assert!(matches!(key_to_send(&mut never, Some(CLOSED_GRACE)), Some(CookieKeyField::Unavailable(CookieKeyError::NoLocalState))));
    }

    #[test]
    fn nothing_without_folders_or_installs() {
        assert_eq!(find_windows_browser(&FakeWindows::default()), None);
        assert_eq!(find_windows_browser(&machine()), None);
    }
}
