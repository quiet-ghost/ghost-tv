//! Windows: the uninstall entry, the Start menu shortcut, running copies, Credential Manager,
//! message boxes and the user's shell folders. Everything is per user: files under the profile,
//! keys under `HKEY_CURRENT_USER`. Adapted from opencode-rune's `crates/win-install` (MIT).

pub mod dialog;
pub mod registry;
pub mod shell;

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, ERROR_NOT_FOUND};
use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{HSTRING, PWSTR};

/// The programs running from under `root` (ghost-tv, its worker, a tool), other than this one,
/// as `(pid, path)`.
pub fn running_under(root: &Path) -> Vec<(u32, String)> {
    let prefix = format!("{}\\", root.to_string_lossy().trim_end_matches('\\').to_lowercase());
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
                && let Some(path) = image(pid).filter(|p| p.to_lowercase().starts_with(&prefix))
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
        let mut buf = [0u16; 1024];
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
