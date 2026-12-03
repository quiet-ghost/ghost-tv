//! ghost-tv's platform seam: what differs between Linux and Windows, in one place.
//!
//! - Child processes: [`spawn_helper`], [`terminate`], [`end_with_parent`].
//! - Per-user folders: [`dirs`]. Files only this user may read: [`create_private_file`].
//! - The tools ghost-tv runs (yt-dlp, Streamlink, QuickJS): [`tools`].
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
pub mod tools;

use std::fs::File;
use std::io;
use std::path::Path;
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

/// Opens a web page in the person's default browser (`xdg-open`; `ShellExecute` on Windows, which
/// takes only `http`, `https` and `mailto` links here). `Ok` means the request was handed over,
/// not that a page opened.
pub fn open_url(url: &str) -> io::Result<()> {
    platform::open_url(url)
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
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(child.try_wait().expect("try_wait").is_none(), "the helper runs until it is stopped");
        terminate(&mut child).expect("the helper's job is ended");
        let status = child.wait().expect("wait");
        assert!(!status.success(), "ended, not exited on its own: {status:?}");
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
