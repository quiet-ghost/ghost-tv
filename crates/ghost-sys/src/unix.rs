//! The Unix backend (Linux and, for everything but `end_with_parent`, any Unix).

use std::fs::File;
use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};

pub fn terminate(child: &mut Child) -> io::Result<()> {
    let pid = child.id();
    let pid = libc::pid_t::try_from(pid).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("pid {pid} doesn't fit a pid_t")))?;
    // SAFETY: kill(2) takes plain integers and touches no memory of ours; `pid` is a live child's
    // (the caller checked it isn't reaped).
    if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

pub fn available_space(dir: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path with a NUL byte"))?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` is NUL-terminated and outlives the call; `stats` is writable memory of the
    // struct's size, read only after the call succeeded and filled it.
    let stats = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        stats.assume_init()
    };
    // The block counts' integer types differ between systems.
    #[allow(clippy::useless_conversion)]
    let free = u64::from(stats.f_bavail).saturating_mul(u64::from(stats.f_frsize));
    Ok(free)
}

/// Whether `pid` names a process, any user's. A pid that doesn't fit a `pid_t` names none.
pub fn running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: kill(2) with signal 0 only checks that `pid` exists and may be signalled; it takes
    // plain integers and touches no memory of ours.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    // EPERM: it runs, as someone this user may not signal.
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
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

/// A helper needs nothing more here: no console window to hide, and a child that must end with
/// the app asks for it with `end_with_parent`.
pub fn spawn_helper(command: &mut Command) -> io::Result<Child> {
    command.spawn()
}

/// `url` is already checked: `xdg-open` would also open a file or a `file:` link.
pub fn open_url(url: &str) -> io::Result<()> {
    let mut child = Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    // Reap it on a thread: xdg-open exits once the browser has the page.
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn create_private_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}
