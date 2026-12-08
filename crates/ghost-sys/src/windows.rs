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

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION,
    ERROR_TRANSACTIONAL_CONFLICT, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{FOLDERID_Profile, SHGetKnownFolderPath};
use windows_sys::Win32::Storage::FileSystem::{CommitTransaction, CreateTransaction, GetDiskFreeSpaceExW, MoveFileTransactedW};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SE_ERR_NOASSOC, ShellExecuteW};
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
    // Everything that can fail comes before the assignment: once the child is in the job, dropping
    // the job on an error would kill it.
    let process = child.as_handle().try_clone_to_owned()?;
    let job = new_job()?;
    // SAFETY: both handles are open: the job was just made, and `child` owns its process handle.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Helper { pid: child.id(), process, job })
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

pub fn print_to_terminal(text: &str) {
    use std::io::Write as _;
    // SAFETY: takes a plain value and touches no memory of ours. It fails when the parent has no
    // console (a Start menu launch) or this process already has one, which leaves things as they
    // are. Standard handles already set (redirected output) are kept; unset ones get the console's.
    let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
    let mut out = io::stdout().lock();
    writeln!(out, "{text}").and_then(|()| out.flush()).ok();
    drop(out);
    if attached {
        // SAFETY: takes nothing. Detaches the console attached above, after the last write to it, so
        // its Ctrl+C and close events no longer reach this process.
        unsafe { FreeConsole() };
    }
}

/// Whether `pid` names a running process, any user's.
pub fn running(pid: u32) -> bool {
    // SAFETY: OpenProcess takes plain values. A non-null result is a new handle nothing else owns,
    // so the `OwnedHandle` is its only owner and closes it.
    let process = unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid);
        if raw.is_null() { None } else { Some(OwnedHandle::from_raw_handle(raw)) }
    };
    match process {
        Some(process) => !exited(&process),
        // ERROR_INVALID_PARAMETER is "no such process"; any other failure (access denied: a
        // protected or another user's process) means one runs.
        None => io::Error::last_os_error().raw_os_error() != i32::try_from(ERROR_INVALID_PARAMETER).ok(),
    }
}

pub fn wait_for_exit(pid: u32, timeout: std::time::Duration) -> bool {
    // SAFETY: OpenProcess takes plain values; a non-null result is a new handle owned only by the
    // `OwnedHandle`, which closes it.
    let process = unsafe {
        let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if raw.is_null() { None } else { Some(OwnedHandle::from_raw_handle(raw)) }
    };
    let Some(process) = process else {
        // No such process; any other failure (access denied) means one runs that can't be waited on.
        return !running(pid);
    };
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: an open process handle with SYNCHRONIZE access; the wait only reads it.
    unsafe { WaitForSingleObject(process.as_raw_handle(), ms) == WAIT_OBJECT_0 }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub fn available_space(dir: &Path) -> io::Result<u64> {
    // A UNC name must end in a backslash.
    let mut text = dir.as_os_str().to_owned();
    if !text.to_string_lossy().ends_with('\\') {
        text.push("\\");
    }
    let name = wide(Path::new(&text));
    let mut free = 0u64;
    // SAFETY: `name` is NUL-terminated and outlives the call; `free` is a writable u64; the other two
    // outputs may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &raw mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(free) }
}

/// A file in use, access refused or a name taken: worth trying again, and two renames would fail
/// the same way. Any other failure of the transacted moves (a volume without transactions: FAT,
/// exFAT, ReFS, a network share; or one Windows reports otherwise) goes to the two renames.
fn busy(e: &io::Error) -> bool {
    let codes = [ERROR_SHARING_VIOLATION, ERROR_ACCESS_DENIED, ERROR_TRANSACTIONAL_CONFLICT, ERROR_ALREADY_EXISTS];
    e.raw_os_error().and_then(|c| u32::try_from(c).ok()).is_some_and(|c| codes.contains(&c))
}

/// The user's profile folder, where Windows says it is (`FOLDERID_Profile`), not where the
/// environment says.
pub fn profile_dir() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: the folder id is a static GUID; no flags and no token (this user). On success the
    // shell allocates a NUL-terminated string, read up to its NUL and then freed once; on failure
    // `path` may still be set and is freed the same way (freeing null does nothing).
    unsafe {
        let found = SHGetKnownFolderPath(&FOLDERID_Profile, 0, std::ptr::null_mut(), &raw mut path) >= 0;
        let text = (found && !path.is_null()).then(|| {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, len))
        });
        CoTaskMemFree(path.cast());
        text.map(std::path::PathBuf::from)
    }
}

pub fn swap_dirs_atomically(root: &Path, incoming: &Path, aside: &Path) -> Result<(), crate::SwapError> {
    swap_in_transaction(root, incoming, aside, true)
}

/// `commit` false stops before the commit, as a crash would: the tests' interrupted swap.
pub(crate) fn swap_in_transaction(root: &Path, incoming: &Path, aside: &Path, commit: bool) -> Result<(), crate::SwapError> {
    use crate::SwapError::{Failed, Unsupported};
    let (root, incoming, aside) = (wide(root), wide(incoming), wide(aside));
    // SAFETY: every pointer may be null (default security, no unit of work, no description), and
    // the other arguments are plain values; a timeout of 0 means none.
    let raw = unsafe { CreateTransaction(std::ptr::null_mut(), std::ptr::null_mut(), 0, 0, 0, 0, std::ptr::null()) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(Unsupported(io::Error::last_os_error()));
    }
    // SAFETY: a handle CreateTransaction just returned, owned by nothing else. Closing it before the
    // commit rolls the transaction back, so every return below that skips the commit (and a crash)
    // undoes the moves.
    let transaction = unsafe { OwnedHandle::from_raw_handle(raw) };
    let moved = |from: &[u16], to: &[u16]| {
        // SAFETY: both names are NUL-terminated and outlive the call; no progress routine, so its data
        // is null; the transaction handle is open.
        let ok = unsafe { MoveFileTransactedW(from.as_ptr(), to.as_ptr(), None, std::ptr::null(), 0, transaction.as_raw_handle()) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    };
    let sort = |e: io::Error| {
        let code = e.raw_os_error().and_then(|c| u32::try_from(c).ok());
        if matches!(code, Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)) {
            crate::SwapError::Missing(e)
        } else if busy(&e) {
            Failed(e)
        } else {
            Unsupported(e)
        }
    };
    moved(&root, &aside).map_err(sort)?;
    moved(&incoming, &root).map_err(sort)?;
    if !commit {
        return Ok(());
    }
    // SAFETY: the transaction handle is open; committing only reads it.
    if unsafe { CommitTransaction(transaction.as_raw_handle()) } == 0 {
        return Err(sort(io::Error::last_os_error()));
    }
    Ok(())
}

fn exited(process: &OwnedHandle) -> bool {
    // SAFETY: an open process handle with SYNCHRONIZE access (a duplicate of a `Child`'s, or one
    // `running` opened with it); a zero timeout only asks.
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

/// Hands a link to the shell. `url` is already checked: ShellExecute would also run a program or
/// open a file the string names.
pub fn open_url(url: &str) -> io::Result<()> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, target) = (wide("open"), wide(url));
    // SAFETY: both strings are NUL-terminated and outlive the call; the other pointers may be null.
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // ShellExecute reports success as a value above 32.
    match result as usize {
        code if code > 32 => Ok(()),
        code if code == SE_ERR_NOASSOC as usize => Err(io::Error::other(
            "Windows has no default browser set; choose one in Settings › Apps › Default apps, then try again",
        )),
        code => Err(io::Error::other(format!("ShellExecute returned {code}"))),
    }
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

/// A second handle on the job of the helper `pid`, if it is one.
#[cfg(test)]
pub fn job_of(pid: u32) -> io::Result<OwnedHandle> {
    let helpers = helpers();
    let helper = helpers.iter().find(|h| h.pid == pid).ok_or_else(|| io::Error::other(format!("process {pid} is no helper")))?;
    helper.job.try_clone()
}

/// How many processes run in `job`.
#[cfg(test)]
pub fn active_processes(job: &OwnedHandle) -> io::Result<u32> {
    use windows_sys::Win32::System::JobObjects::{
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation, QueryInformationJobObject,
    };
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    let size = u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>()).map_err(io::Error::other)?;
    // SAFETY: `job` is an open job handle; `info` is the struct this information class fills,
    // writable and alive for the call, and `size` is its size. The returned length may be null.
    let ok = unsafe {
        QueryInformationJobObject(job.as_raw_handle(), JobObjectBasicAccountingInformation, (&raw mut info).cast(), size, std::ptr::null_mut())
    };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(info.ActiveProcesses) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt as _;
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

    fn folders(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let (root, incoming, aside) = (dir.join("app"), dir.join(".app.staged"), dir.join(".app.old-1"));
        for (folder, text) in [(&root, "old"), (&incoming, "new")] {
            std::fs::create_dir_all(folder.join("lib")).expect("create a folder");
            std::fs::write(folder.join("lib").join("x.dll"), text).expect("write a file");
        }
        (root, incoming, aside)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path.join("lib").join("x.dll")).expect("read")
    }

    #[test]
    fn the_profile_is_the_known_folder() {
        let profile = profile_dir().expect("Windows names the profile folder");
        assert!(profile.is_absolute() && profile.is_dir(), "{}", profile.display());
        assert!(available_space(&profile).expect("free space") > 0);
    }

    #[test]
    fn a_transaction_swaps_both_folders_or_neither() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let (root, incoming, aside) = folders(dir.path());
        swap_dirs_atomically(&root, &incoming, &aside).expect("the runner's NTFS volume takes transactions");
        assert_eq!((read(&root), read(&aside)), ("new".to_owned(), "old".to_owned()));
        assert!(!incoming.exists());

        // Stopped before the commit, as a crash would: closing the transaction undoes both moves.
        let dir = tempfile::tempdir().expect("a temp folder");
        let (root, incoming, aside) = folders(dir.path());
        swap_in_transaction(&root, &incoming, &aside, false).expect("both moves inside the transaction");
        assert_eq!((read(&root), read(&incoming)), ("old".to_owned(), "new".to_owned()), "rolled back");
        assert!(!aside.exists());

        // A file held open without delete sharing stops the swap; nothing moved.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(root.join("lib").join("x.dll")).expect("hold a file");
        let err = swap_dirs_atomically(&root, &incoming, &aside).expect_err("a file in use");
        assert!(matches!(err, crate::SwapError::Failed(_)), "{err:?}");
        drop(held);
        assert_eq!((read(&root), read(&incoming)), ("old".to_owned(), "new".to_owned()));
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
}
