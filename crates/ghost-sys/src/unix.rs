//! The Unix backend (Linux and, for `terminate`, any Unix).

use std::io;
use std::process::{Child, Command};

pub fn terminate(child: &mut Child) -> io::Result<()> {
    let pid = child.id();
    let pid = libc::pid_t::try_from(pid).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("pid {pid} doesn't fit a pid_t")))?;
    // SAFETY: kill(2) takes plain integers and touches no memory of ours; `pid` is a live child's
    // (the caller checked it isn't reaped).
    if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(target_os = "linux")]
pub fn end_with_parent(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: the hook runs in the child between fork and exec, where only async-signal-safe
    // calls are allowed: prctl(2) is one, and the hook allocates nothing and takes no locks.
    unsafe {
        command.pre_exec(|| {
            // A failure leaves the child as it would be without the hook, so it still starts.
            // SIGKILL, not SIGTERM: a child that catches SIGTERM to shut down gracefully
            // (Streamlink does) can hang doing so once its reader is gone, and nothing is left to
            // follow up with SIGKILL.
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn end_with_parent(_command: &mut Command) {}
