//! Windows: the uninstall entry, the Start menu shortcut, running copies, Credential Manager,
//! message boxes and the user's shell folders. Everything is per user: files under the profile,
//! keys under `HKEY_CURRENT_USER`.
//!
//! Adapted from opencode-rune's `crates/win-install` (`win/process.rs`; MIT, see
//! `LICENSE.opencode-rune`).

pub mod dialog;
pub mod registry;
pub mod shell;

use std::path::{Path, PathBuf};

pub use shell::{local_app_data, roaming_app_data};

use crate::{paths, product};

/// Everything the setup never installs over or deletes: the user's and the system's folders
/// ([`shell::protected`]), the same named by the environment, the temp folder, and the app's own
/// data folders.
pub fn protected_folders() -> Vec<PathBuf> {
    let names = ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "PUBLIC", "OneDrive", "TEMP", "TMP"];
    let env = names.into_iter().filter_map(|name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()));
    let temp = Some(std::env::temp_dir()).filter(|p| p.is_absolute());
    let data = [roaming_app_data(), local_app_data()].into_iter().flatten().map(|base| base.join(product::NAME));
    shell::protected().into_iter().chain(env).chain(temp).chain(data).collect()
}

/// Deletes `file` (this program's moved copy) once this process has exited: a hidden `cmd`, started
/// last, tries for up to about 30 seconds. It runs in `file`'s folder and names only the file, so no
/// path reaches `cmd`'s `%` expansion; `cmd` is System32's, from the known folder.
pub fn delete_after_exit(file: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else {
        return Err(format!("{} has no folder or name", file.display()));
    };
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        return Err(format!("{name} isn't a plain name"));
    }
    let cmd = shell::system().ok_or("Windows didn't say where System32 is")?.join("cmd.exe");
    let line = format!("/d /q /c for /l %i in (1,1,30) do @(if exist {name} (del /f /q {name} 2>nul & ping -n 2 127.0.0.1 >nul) else exit /b 0)");
    std::process::Command::new(cmd).raw_arg(line).current_dir(dir).creation_flags(CREATE_NO_WINDOW).spawn().map(drop).map_err(|e| e.to_string())
}

use windows::Win32::Foundation::{CloseHandle, ERROR_NOT_FOUND};
use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{HSTRING, PWSTR};

/// The programs running from under `root` (ghost-tv, its worker, a tool), other than this one,
/// as `(pid, path)`.
pub fn running_under(root: &Path) -> Vec<(u32, String)> {
    let root = paths::resolve(root);
    // SAFETY: GetCurrentProcessId has no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let mut found = Vec::new();
    // SAFETY: walks a snapshot this function owns and closes; each entry is read into `entry`,
    // whose size field is set as the API asks.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let pid = entry.th32ProcessID;
            if pid != me
                && let Some(path) = image(pid).filter(|p| paths::within(Path::new(p), &root))
            {
                found.push((pid, path));
            }
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        CloseHandle(snap).ok();
    }
    found
}

fn image(pid: u32) -> Option<String> {
    // SAFETY: a query-only handle, closed once; the buffer outlives the call, which writes at most
    // `len` units and sets `len` to what it wrote.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        CloseHandle(process).ok();
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Deletes the generic credential `target`: `Ok(true)` when there was one, `Ok(false)` when not.
pub fn delete_credential(target: &str) -> Result<bool, String> {
    let name = HSTRING::from(target);
    // SAFETY: the name outlives the call, which only reads it.
    match unsafe { CredDeleteW(&name, CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
        Err(e) => Err(format!("{target}: {}", e.message())),
    }
}
