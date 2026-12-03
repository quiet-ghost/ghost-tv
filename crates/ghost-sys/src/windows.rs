//! The Windows backend.
//!
//! Helpers run in Job Objects, one each, made with `KILL_ON_JOB_CLOSE`: Windows closes the job's
//! handle when ghost-tv ends, however it ends, and that ends the helper and everything it
//! started. The same job is how a helper is stopped: it has no window to ask and no signal to
//! catch, so `terminate` ends the job, which takes Streamlink's headless browser with it.

use std::fs::File;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard};

use windows_sys::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SW_SHOWNORMAL, WM_CLOSE,
};
use windows_sys::core::BOOL;

/// A helper `spawn_helper` started, and the job that holds it.
struct Helper {
    pid: u32,
    /// Keeps `pid` from being reused while this entry exists, and tells when the helper has exited.
    process: OwnedHandle,
    job: OwnedHandle,
}

static HELPERS: Mutex<Vec<Helper>> = Mutex::new(Vec::new());

fn helpers() -> MutexGuard<'static, Vec<Helper>> {
    // The list stays usable after a panic elsewhere: every change to it is a single push or remove.
    HELPERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stops `child`. A helper's whole job ends at once. Any other child is asked to close its
/// windows (a browser then closes its profile cleanly), and one with no window is killed.
pub fn terminate(child: &mut Child) -> io::Result<()> {
    let pid = child.id();
    let helper = {
        let mut helpers = helpers();
        helpers.iter().position(|h| h.pid == pid).map(|at| helpers.swap_remove(at))
    };
    if let Some(helper) = helper {
        // SAFETY: `helper.job` is an open job handle this module made, with full access.
        if unsafe { TerminateJobObject(helper.job.as_raw_handle(), 1) } != 0 {
            return Ok(());
        }
        return child.kill();
    }
    if ask_windows_to_close(pid) { Ok(()) } else { child.kill() }
}

/// Nothing to set before the start: `spawn_helper`'s job is what ends a child with the app.
pub fn end_with_parent(_command: &mut Command) {}

/// Starts `command` without a console window and puts it in a job of its own. A child that
/// couldn't be put in a job still runs: playback matters more than the cleanup after a crash.
pub fn spawn_helper(command: &mut Command) -> io::Result<Child> {
    command.creation_flags(CREATE_NO_WINDOW);
    let child = command.spawn()?;
    match contain(&child) {
        Ok(helper) => {
            let mut helpers = helpers();
            // Dropping an exited helper's job ends whatever it left running.
            helpers.retain(|h| !exited(&h.process));
            helpers.push(helper);
        }
        Err(e) => eprintln!(
            "ghost-sys: process {} couldn't be put in a job ({e}). It runs as usual, but would be left running if ghost-tv crashed; end it in Task Manager if that happens.",
            child.id()
        ),
    }
    Ok(child)
}

fn contain(child: &Child) -> io::Result<Helper> {
    let job = new_job()?;
    // SAFETY: both handles are open: the job was just made, and `child` owns its process handle.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Helper { pid: child.id(), process: child.as_handle().try_clone_to_owned()?, job })
}

/// A job that ends its processes when its last handle closes.
fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: no security attributes and no name, both allowed to be null.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a handle CreateJobObjectW just returned, owned by nothing else.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).map_err(io::Error::other)?;
    // SAFETY: `limits` is the struct this information class takes, alive for the call, and `size`
    // is its size.
    if unsafe { SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

fn exited(process: &OwnedHandle) -> bool {
    // SAFETY: an open process handle (a duplicate of a `Child`'s, which can be waited on); a zero
    // timeout only asks.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

/// What `close_window` looks for and what it found.
struct Closing {
    pid: u32,
    asked: bool,
}

/// Posts WM_CLOSE to `pid`'s visible top-level windows; false when it has none.
fn ask_windows_to_close(pid: u32) -> bool {
    let mut closing = Closing { pid, asked: false };
    // SAFETY: the callback gets `closing`'s address back as its LPARAM, and EnumWindows returns
    // before `closing` goes out of scope.
    unsafe { EnumWindows(Some(close_window), (&raw mut closing) as LPARAM) };
    closing.asked
}

unsafe extern "system" fn close_window(window: HWND, closing: LPARAM) -> BOOL {
    // SAFETY: `closing` is the `&mut Closing` that `ask_windows_to_close` passed and nothing else
    // reads during the enumeration; `window` is a handle EnumWindows supplies, and a stale one
    // only makes these calls fail.
    unsafe {
        let closing = &mut *(closing as *mut Closing);
        let mut owner = 0;
        // Zero is a failed lookup, which leaves `owner` unset: never a match.
        let found = GetWindowThreadProcessId(window, &raw mut owner) != 0;
        if found && owner == closing.pid && IsWindowVisible(window) != 0 && PostMessageW(window, WM_CLOSE, 0, 0) != 0 {
            closing.asked = true;
        }
    }
    // Keep going: a process can have several windows.
    1
}

/// Hands a web or mail link to the shell. Anything else is refused: ShellExecute would run a
/// program or open a file named by the string.
pub fn open_url(url: &str) -> io::Result<()> {
    if !["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme)) || url.chars().any(char::is_control) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "only http, https and mailto links are opened"));
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, target) = (wide("open"), wide(url));
    // SAFETY: both strings are NUL-terminated and outlive the call; the other pointers may be null.
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // ShellExecute reports success as a value above 32.
    if result as usize > 32 { Ok(()) } else { Err(io::Error::other(format!("ShellExecute returned {}", result as usize))) }
}

// No mode bits on Windows. What keeps these private is where they are: `dirs::run` is under
// %LOCALAPPDATA%, whose access list (inherited by everything made inside) admits only this user,
// SYSTEM and administrators.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    make_parent(path)?;
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    make_parent(path)?;
    std::fs::create_dir(path)
}

/// `dirs::run` is ghost-tv's own folder, which nothing else creates.
fn make_parent(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), std::fs::create_dir_all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    #[test]
    fn a_job_ends_its_process_when_its_last_handle_closes() {
        let mut child = Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd");
        let helper = contain(&child).expect("put the child in a job");
        assert!(!exited(&helper.process), "the child runs while the job is held");
        // What Windows does with the handle when ghost-tv ends.
        drop(helper);
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().expect("try_wait").is_none() {
            assert!(Instant::now() < deadline, "the child still runs 10 s after its job closed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_child_with_no_window_has_none_to_ask() {
        let mut command = Command::new("cmd");
        command.args(["/C", "ping -n 30 127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = spawn_helper(&mut command).expect("spawn cmd");
        assert!(!ask_windows_to_close(child.id()), "a helper is started without a window");
        terminate(&mut child).expect("end the helper");
        child.wait().expect("wait");
        assert!(helpers().iter().all(|h| h.pid != child.id()), "a stopped helper's job is closed");
    }

    #[test]
    fn only_web_and_mail_links_are_opened() {
        for refused in ["C:\\Windows\\System32\\calc.exe", "file:///C:/x.exe", "calc", "", "https://a.example/\nb"] {
            assert_eq!(open_url(refused).expect_err(refused).kind(), io::ErrorKind::InvalidInput, "{refused}");
        }
    }
}
