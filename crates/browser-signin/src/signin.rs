//! Signing in in a real browser window. Google refuses sign-in inside embedded web views, and
//! Twitch's login checks trip on them, so the app opens an installed Chromium-family browser on a
//! throwaway profile (private runtime folder, `--password-store=basic`) at the site's login page;
//! the worker reads that profile's cookies for the site until it has signed in, and the profile is
//! deleted. Nothing of the session stays on disk outside the OS keyring.
//!
//! (Importing from a profile the person already uses is the other way in: [`crate::detect`].)

use crate::Site;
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

/// Who to ask for help when no browser is found.
pub const NO_BROWSER: &str = "No Chromium-based browser was found for signing in (Helium, Chromium, Chrome, Brave, Vivaldi or Edge). \
Install one or set GHOST_TV_BROWSER to its path.";

pub struct SignIn {
    child: Child,
    profile: PathBuf,
    pub started: Instant,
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
    /// Ask the worker about `profile` (the `--user-data-dir`); `last`: the window has closed.
    Ask { profile: String, last: bool },
}

/// The Chromium-family browser to use (`GHOST_TV_BROWSER`, then PATH). Streamlink also gets it
/// for Twitch's client-integrity token.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("GHOST_TV_BROWSER") {
        return Some(PathBuf::from(explicit));
    }
    let path = std::env::var_os("PATH")?;
    BROWSERS.iter().find_map(|name| std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| p.is_file()))
}

/// A folder only this user can read (0700 on Unix; on Windows the profile folder's ACL already is).
fn private_dir() -> std::fs::DirBuilder {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

impl SignIn {
    /// Opens the window on `site`'s login page, its throwaway profile in `app_id`'s runtime folder.
    pub fn start(site: Site, app_id: &str) -> Result<Self, String> {
        let browser = find_browser().ok_or(NO_BROWSER)?;
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let profile = runtime_dir().join(app_id).join(format!("signin-{}-{nonce}", std::process::id()));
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
        Ok(Self { child, profile, started: Instant::now() })
    }

    /// Whether the person closed the sign-in window.
    pub fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Whether it's time to ask the worker again, or to give up.
    pub fn due(&mut self, check: &Check) -> Due {
        if self.started.elapsed() > TIMEOUT {
            return Due::TimedOut;
        }
        match check {
            Check::Idle { next } if Instant::now() >= *next => {
                Due::Ask { profile: self.profile.to_string_lossy().into_owned(), last: self.exited() }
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
