//! ghost-tv's platform seam: what differs between Linux and Windows, in one place.
//!
//! - Child processes: [`spawn_helper`], [`terminate`], [`end_with_parent`].
//! - Per-user folders: [`dirs`]. Files only this user may read: [`create_private_file`].
//! - The tools ghost-tv runs (yt-dlp, Streamlink, QuickJS): [`tools`], and the updated versions
//!   in the managed tools folder: [`managed`].
//! - The default browser: [`open_url`].
//!
//! With `mpv-surface`, this is the only crate allowed `unsafe` code
//! (`scripts/unsafe-allowlist.txt`, checked by `scripts/arch-check.ts`); the app forbids it.
//!
//! The functions here are the whole API. `unix.rs` implements the OS calls for Unix and
//! `windows.rs` for Windows, so callers never change; `dirs` and `tools` are plain logic over the
//! environment, tested for both layouts on either system.

// Allowlisted in scripts/unsafe-allowlist.txt; every block says why it holds.
#![allow(unsafe_code)]

pub mod dirs;
pub mod managed;
pub mod tools;

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(unix, windows)))]
compile_error!(
    "ghost-sys has no backend for this platform yet: add one beside src/unix.rs with the same functions."
);

/// Prints `text` (a line) to stdout, for a run that prints and exits (`--version`). A Windows GUI
/// program started from a terminal (`cmd`, PowerShell) has no console of its own, so it attaches to
/// the terminal's for the print and detaches again. Only for this: a process attached to a console
/// gets its Ctrl+C and close events, which would end the app without its shutdown. Output already
/// sent somewhere (a pipe, a file) stays where it goes; started from the Start menu there's no
/// terminal, and no console window appears.
pub fn print_to_terminal(text: &str) {
    #[cfg(windows)]
    platform::print_to_terminal(text);
    #[cfg(not(windows))]
    println!("{text}");
}

/// Starts a helper process (yt-dlp, Streamlink, the YouTube worker): one with no window of its
/// own that must never outlive ghost-tv.
///
/// On Windows it gets no console window, and a Job Object ends it, and whatever it started, when
/// ghost-tv ends, a crash included. A child that couldn't be put in a job still starts, and that
/// is logged. On Unix this is [`Command::spawn`]: ask for [`end_with_parent`] first where the
/// child must not outlive a crash.
pub fn spawn_helper(command: &mut Command) -> io::Result<Child> {
    platform::spawn_helper(command)
}

/// Asks `child` to exit, without waiting for it. Follow up with [`Child::kill`] after a deadline.
///
/// Unix: SIGTERM, where [`Child::kill`] sends SIGKILL, so the process can clean up first (a
/// browser closes its profile, Streamlink its headless browser).
///
/// Windows has no SIGTERM. A [`spawn_helper`] child has no window to ask either, so its job is
/// ended: the child and everything it started stop at once. Any other child is asked to close
/// its windows, as its close button would, and is killed only if it has none.
///
/// Does nothing if the child has already exited. Errors only if the request couldn't be made.
pub fn terminate(child: &mut Child) -> io::Result<()> {
    // Not yet reaped (and `&mut` keeps anyone else from reaping it): its pid is still this
    // child's, never a reused one.
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    platform::terminate(child)
}

/// Makes the process `command` starts receive SIGKILL when the thread that starts it ends,
/// including when this process dies by SIGKILL or a crash. SIGKILL because the child can't catch
/// it: Streamlink catches SIGTERM and could hang shutting down with nobody left to follow up.
/// A clean exit still goes through [`terminate`] first. Linux only (`PR_SET_PDEATHSIG`); a no-op
/// on other Unix systems. On Windows it does nothing either: start the child with
/// [`spawn_helper`], whose job ends it with this process.
///
/// The signal follows the spawning *thread*: spawn from a thread that lives as long as the child
/// should (the UI thread).
pub fn end_with_parent(command: &mut Command) {
    platform::end_with_parent(command);
}

/// Opens a web or mail link in the person's default browser or mail app (`xdg-open`;
/// `ShellExecute` on Windows). Only `http://`, `https://` and `mailto:` links without control
/// characters are opened; anything else is refused with [`io::ErrorKind::InvalidInput`], because
/// both openers would also open a file or run a program the string names, and some links come
/// from outside the app (Twitch's sign-in page, the update feed). `Ok` means the request was
/// handed over, not that a page opened.
pub fn open_url(url: &str) -> io::Result<()> {
    check_link(url)?;
    platform::open_url(url)
}

fn check_link(url: &str) -> io::Result<()> {
    let web_or_mail = ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme));
    if web_or_mail && !url.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "only http, https and mailto links are opened"))
    }
}

/// Why [`swap_dirs_atomically`] didn't swap. Either way nothing was moved.
#[derive(Debug)]
pub enum SwapError {
    /// The transaction failed for any reason but a busy file or a missing folder (not Windows, a volume without NTFS
    /// transactions, a network share, another error): swap with two renames instead. The error
    /// says which.
    Unsupported(io::Error),
    /// A file in either folder is in use (sharing violation, transactional conflict), access is
    /// denied, or a name is taken: try again later.
    Failed(io::Error),
    /// One of the folders isn't there (file or path not found): neither waiting nor two renames
    /// can help.
    Missing(io::Error),
}

/// Renames `root` to `aside`, then `incoming` to `root`, as one change that happens whole or not
/// at all, a crash or a power loss included: a Kernel Transaction Manager transaction on Windows
/// (NTFS). `aside` must not exist. Other systems return [`SwapError::Unsupported`].
pub fn swap_dirs_atomically(root: &Path, incoming: &Path, aside: &Path) -> Result<(), SwapError> {
    #[cfg(windows)]
    return platform::swap_dirs_atomically(root, incoming, aside);
    #[cfg(not(windows))]
    {
        let _ = (root, incoming, aside);
        Err(SwapError::Unsupported(io::Error::new(io::ErrorKind::Unsupported, "only Windows swaps folders in a transaction")))
    }
}

/// The user's profile folder as the system names it (Windows: the `FOLDERID_Profile` known folder,
/// never the environment). `None` elsewhere, and when Windows doesn't say.
pub fn profile_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    return platform::profile_dir();
    #[cfg(not(windows))]
    None
}

/// Waits up to `timeout` for the process `pid` to end; true once it has (or if none runs).
pub fn wait_for_exit(pid: u32, timeout: std::time::Duration) -> bool {
    #[cfg(windows)]
    return platform::wait_for_exit(pid, timeout);
    #[cfg(not(windows))]
    {
        let deadline = std::time::Instant::now() + timeout;
        while platform::running(pid) {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        true
    }
}

/// The bytes this user may still write on the volume that holds `dir`, an existing folder.
pub fn available_space(dir: &Path) -> io::Result<u64> {
    platform::available_space(dir)
}

/// Deletes the files an earlier ghost-tv run left in `dir` (a crash skips their cleanup):
/// names `<prefix><pid>-<n><suffix>`, as the secret files in [`dirs::run`] are named, whose
/// process no longer runs. Files of this process and of any running process (another ghost-tv,
/// such as a development build beside the installed one) are kept, as is anything named
/// otherwise. Returns the files that couldn't be deleted, and why; a missing `dir` has none.
pub fn remove_leftovers(dir: &Path, prefix: &str, suffix: &str) -> Vec<(PathBuf, io::Error)> {
    remove_leftovers_with(dir, prefix, suffix, Leftover::File, platform::running)
}

/// [`remove_leftovers`] for folders named `<prefix><pid>-<n>` (a sign-in browser's profile),
/// deleted with all they hold. Links are never followed.
pub fn remove_leftover_dirs(dir: &Path, prefix: &str) -> Vec<(PathBuf, io::Error)> {
    remove_leftovers_with(dir, prefix, "", Leftover::Dir, platform::running)
}

/// What [`remove_leftovers_with`] removes; other entries are left alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leftover {
    File,
    Dir,
}

fn remove_leftovers_with(dir: &Path, prefix: &str, suffix: &str, kind: Leftover, running: impl Fn(u32) -> bool) -> Vec<(PathBuf, io::Error)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => return vec![(dir.to_path_buf(), e)],
    };
    let mut failed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|name| leftover_pid(name, prefix, suffix)) else { continue };
        if pid == std::process::id() || running(pid) {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let removed = match kind {
            Leftover::File if !is_dir => std::fs::remove_file(entry.path()),
            Leftover::Dir if is_dir => std::fs::remove_dir_all(entry.path()),
            _ => continue,
        };
        match removed {
            Err(e) if e.kind() != io::ErrorKind::NotFound => failed.push((entry.path(), e)),
            _ => {}
        }
    }
    failed
}

/// The pid in `<prefix><pid>-<n><suffix>`, as [`remove_leftovers`] names its files; `None` for any
/// other name.
pub fn leftover_pid(name: &str, prefix: &str, suffix: &str) -> Option<u32> {
    let (pid, n) = name.strip_prefix(prefix)?.strip_suffix(suffix)?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(pid) || !digits(n) {
        return None;
    }
    pid.parse().ok().filter(|&pid| pid != 0)
}

/// Creates the file at `path` for writing, readable by this user only; fails if it exists.
/// For secrets handed to a child process (cookies, an account header). Put it in [`dirs::run`].
///
/// Unix: mode 0600. Windows has no modes: the file is private because [`dirs::run`] is under the
/// user's profile, and its missing parent folders are created.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    platform::create_private_file(path)
}

/// Creates the folder at `path` for this user only (Unix: mode 0700); fails if it exists.
/// See [`create_private_file`].
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    platform::create_private_dir(path)
}

#[cfg(test)]
mod private_tests {
    use super::*;

    #[test]
    fn a_private_file_is_new_and_a_private_folder_holds_it() {
        let dir = std::env::temp_dir().join(format!("ghost-sys-private-{}", std::process::id()));
        create_private_dir(&dir).expect("create the folder");
        assert_eq!(create_private_dir(&dir).expect_err("it exists").kind(), io::ErrorKind::AlreadyExists);
        let path = dir.join("secret.txt");
        drop(create_private_file(&path).expect("create the file"));
        assert_eq!(create_private_file(&path).expect_err("it exists").kind(), io::ErrorKind::AlreadyExists);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).expect("metadata").permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&path)), (0o700, 0o600));
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn only_web_and_mail_links_are_opened() {
        for accepted in ["https://www.twitch.tv/activate?public=true", "http://example.com/", "mailto:someone@example.com"] {
            check_link(accepted).expect(accepted);
        }
        let refused = [
            "file:///etc/passwd",
            "file:///C:/x.exe",
            "/usr/bin/calc",
            r"C:\Windows\System32\calc.exe",
            "calc",
            "javascript:alert(1)",
            "",
            "https://a.example/\nb",
            "https://a.example/\0b",
            "https://a.example/\tb",
        ];
        for url in refused {
            // Refused before anything is started, so this opens nothing.
            assert_eq!(open_url(url).expect_err(url).kind(), io::ErrorKind::InvalidInput, "{url:?}");
        }
    }

    #[test]
    fn leftover_names_carry_their_pid() {
        let (prefix, suffix) = ("ghost-tv-cookies-", ".txt");
        assert_eq!(leftover_pid("ghost-tv-cookies-123-4.txt", prefix, suffix), Some(123));
        for other in ["ghost-tv-cookies-123.txt", "ghost-tv-cookies-x-4.txt", "ghost-tv-cookies-123-4.conf", "ghost-tv-cookies--4.txt", "ghost-tv-cookies-0-1.txt", "ghost-tv-streamlink-home", "cookies-1-2.txt"] {
            assert_eq!(leftover_pid(other, prefix, suffix), None, "{other}");
        }
    }

    #[test]
    fn leftovers_of_ended_processes_are_removed_and_the_rest_kept() {
        let dir = std::env::temp_dir().join(format!("ghost-sys-leftovers-{}", std::process::id()));
        create_private_dir(&dir).expect("create the folder");
        let own = format!("x-{}-0.conf", std::process::id());
        let names = ["x-111-0.conf", "x-111-1.conf", "x-222-0.conf", &own, "x-111-0.txt", "x-home", "y-111-0.conf"];
        for name in names {
            drop(create_private_file(&dir.join(name)).expect("create a file"));
        }
        let failed = remove_leftovers_with(&dir, "x-", ".conf", Leftover::File, |pid| pid == 222);
        assert!(failed.is_empty(), "{failed:?}");
        let mut left: Vec<String> = std::fs::read_dir(&dir).expect("list").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut kept = vec!["x-222-0.conf", own.as_str(), "x-111-0.txt", "x-home", "y-111-0.conf"];
        kept.sort_unstable();
        assert_eq!(left, kept, "only the ended process's files go");
        std::fs::remove_dir_all(&dir).expect("clean up");
        assert!(remove_leftovers(&dir, "x-", ".conf").is_empty(), "a missing folder has nothing to remove");
    }

    #[test]
    fn leftover_folders_of_ended_processes_are_removed_with_what_they_hold() {
        let dir = std::env::temp_dir().join(format!("ghost-sys-leftover-dirs-{}", std::process::id()));
        create_private_dir(&dir).expect("create the folder");
        let own = format!("signin-{}-5", std::process::id());
        for name in ["signin-111-1", "signin-222-2", own.as_str(), "signin-home"] {
            std::fs::create_dir_all(dir.join(name).join("Default")).expect("create a profile");
            drop(create_private_file(&dir.join(name).join("Default").join("Cookies")).expect("create a file"));
        }
        // A file named like a profile isn't one.
        drop(create_private_file(&dir.join("signin-111-9")).expect("create a file"));
        let failed = remove_leftovers_with(&dir, "signin-", "", Leftover::Dir, |pid| pid == 222);
        assert!(failed.is_empty(), "{failed:?}");
        let mut left: Vec<String> = std::fs::read_dir(&dir).expect("list").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut kept = vec!["signin-222-2", own.as_str(), "signin-home", "signin-111-9"];
        kept.sort_unstable();
        assert_eq!(left, kept, "only the ended process's folders go; a running one's stays");
        std::fs::remove_dir_all(&dir).expect("clean up");
        assert!(remove_leftover_dirs(&dir, "signin-").is_empty(), "a missing folder has nothing to remove");
    }

    #[test]
    fn a_folder_has_some_space_and_an_ended_process_is_waited_for() {
        let dir = tempfile::tempdir().expect("a temp folder");
        assert!(available_space(dir.path()).expect("free space") > 0);
        assert!(!wait_for_exit(std::process::id(), std::time::Duration::from_millis(100)), "this process runs");
        let mut command = if cfg!(windows) { Command::new("cmd") } else { Command::new("true") };
        if cfg!(windows) {
            command.args(["/C", "exit 0"]);
        }
        let mut child = command.spawn().expect("spawn");
        let pid = child.id();
        child.wait().expect("wait");
        assert!(wait_for_exit(pid, std::time::Duration::from_secs(5)));
    }

    #[test]
    fn this_process_runs_and_an_ended_one_does_not() {
        assert!(platform::running(std::process::id()));
        let mut command = if cfg!(windows) { Command::new("cmd") } else { Command::new("true") };
        if cfg!(windows) {
            command.args(["/C", "exit 0"]);
        }
        let mut child = command.spawn().expect("spawn");
        let pid = child.id();
        child.wait().expect("wait");
        // Reaped, so the pid names no process until the system reuses it.
        assert!(!platform::running(pid), "{pid}");
    }
}

#[cfg(test)]
#[cfg(windows)]
mod windows_tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn terminate_stops_a_running_child_and_is_a_no_op_once_it_has_exited() {
        let mut child = Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd");
        terminate(&mut child).expect("the child is killed");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("try_wait") {
                break status;
            }
            assert!(std::time::Instant::now() < deadline, "the child still runs 10 s after terminate");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(!status.success(), "killed, not exited on its own: {status:?}");
        terminate(&mut child).expect("an exited child is left alone");
    }

    #[test]
    fn terminate_ends_a_helper_and_what_it_started() {
        // `cmd` starts `ping`: both are in the helper's job.
        let mut command = Command::new("cmd");
        command.args(["/C", "ping -n 30 127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = spawn_helper(&mut command).expect("spawn cmd");
        // A second handle on the job, so it can be looked at after `terminate` closes its own.
        let job = platform::job_of(child.id()).expect("the helper is in a job");
        let wait_for = |what: &str, ok: &dyn Fn(u32) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let now = platform::active_processes(&job).expect("query the job");
                if ok(now) {
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "after 10 s the job has {now} processes, expected {what}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        // `cmd` and `ping` (and the console host, if Windows puts it in the job too).
        wait_for("cmd and ping", &|n| n >= 2);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(child.try_wait().expect("try_wait").is_none(), "the helper runs until it is stopped");
        terminate(&mut child).expect("the helper's job is ended");
        let status = child.wait().expect("wait");
        assert!(!status.success(), "ended, not exited on its own: {status:?}");
        wait_for("none: ping ended with cmd", &|n| n == 0);
        terminate(&mut child).expect("an exited helper is left alone");
    }

    #[test]
    fn a_helper_runs_to_its_end_and_its_output_is_read() {
        let mut command = Command::new("cmd");
        command.args(["/C", "echo hello"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let output = spawn_helper(&mut command).and_then(Child::wait_with_output).expect("run cmd");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello");
    }

    #[test]
    fn end_with_parent_leaves_the_command_able_to_start() {
        let mut command = Command::new("cmd");
        command.args(["/C", "exit 0"]).stdout(Stdio::null());
        end_with_parent(&mut command);
        assert!(command.status().expect("run cmd").success());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    fn sleeper() -> Command {
        let mut command = Command::new("sleep");
        command.arg("30").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        command
    }

    /// Waits up to 10 s for `child` to exit; None if it is still running.
    fn exit_within(child: &mut Child) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().expect("try_wait") {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn terminate_sends_sigterm_and_is_a_no_op_once_the_child_has_exited() {
        let mut child = sleeper().spawn().expect("spawn sleep");
        terminate(&mut child).expect("signal the child");
        let status = exit_within(&mut child).expect("the child exits on SIGTERM");
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        terminate(&mut child).expect("an exited child is left alone");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_ends_with_the_thread_that_started_it_only_when_asked() {
        let spawn_on_a_thread = |ask: bool| {
            std::thread::spawn(move || {
                let mut command = sleeper();
                if ask {
                    end_with_parent(&mut command);
                }
                command.spawn().expect("spawn sleep")
            })
            .join()
            .expect("the spawning thread")
        };

        let mut asked = spawn_on_a_thread(true);
        let status = exit_within(&mut asked).expect("the child ends with its thread");
        assert_eq!(status.signal(), Some(libc::SIGKILL));

        // A child that ignores SIGTERM (as a stuck graceful shutdown effectively does) still ends.
        let mut stubborn = std::thread::spawn(|| {
            let mut command = Command::new("sh");
            command.args(["-c", "trap '' TERM; sleep 30"]).stdin(Stdio::null()).stdout(Stdio::null());
            end_with_parent(&mut command);
            command.spawn().expect("spawn sh")
        })
        .join()
        .expect("the spawning thread");
        let status = exit_within(&mut stubborn).expect("a child ignoring SIGTERM still ends with its thread");
        assert_eq!(status.signal(), Some(libc::SIGKILL));

        let mut left = spawn_on_a_thread(false);
        std::thread::sleep(Duration::from_millis(200));
        assert!(left.try_wait().expect("try_wait").is_none(), "without it, the child outlives the thread");
        terminate(&mut left).expect("signal the child");
        assert!(exit_within(&mut left).is_some());
    }
}
