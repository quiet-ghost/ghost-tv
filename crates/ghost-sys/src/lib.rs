//! The OS calls ghost-tv makes that the standard library has no safe API for, each behind a safe
//! function. With `mpv-surface`, this is the only crate allowed `unsafe` code
//! (`scripts/unsafe-allowlist.txt`, checked by `scripts/arch-check.ts`); the app forbids it.
//!
//! Platform seam: the functions below are the whole API. `unix.rs` implements them for Unix and
//! `windows.rs` for Windows, so callers never change. The Windows backend is a stopgap until its
//! port (Job Objects): `terminate` kills the child and logs that, and `end_with_parent`
//! does nothing.

// Allowlisted in scripts/unsafe-allowlist.txt; every block says why it holds.
#![allow(unsafe_code)]

use std::io;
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

/// Asks `child` to exit cleanly, without waiting for it: SIGTERM on Unix, where
/// [`Child::kill`] sends SIGKILL. On Windows, for now, it kills the child
/// ([`Child::kill`]) and logs that it did. The process can clean up first (a browser closes its profile,
/// Streamlink its headless browser).
///
/// Does nothing if the child has already exited. Errors only if the signal (on Windows, the kill)
/// couldn't be sent.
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
/// on other Unix systems, and on Windows until it gets a Job Object, where such a child can
/// outlive a crash.
///
/// The signal follows the spawning *thread*: spawn from a thread that lives as long as the child
/// should (the UI thread).
pub fn end_with_parent(command: &mut Command) {
    platform::end_with_parent(command);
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
