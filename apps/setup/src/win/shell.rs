//! The user's shell folders and the Start menu shortcut (`.lnk`, a COM object).
//!
//! Adapted from opencode-rune's `crates/win-install` (`win/folders.rs`, `win/shortcut.rs`; MIT, see
//! `LICENSE.opencode-rune`).
//!
//! The shortcut carries no AppUserModelID: ghost-tv sets none, so Windows identifies its window
//! by the executable's path, which the shortcut starts; a pin and the running window share one
//! taskbar button.

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Programs, FOLDERID_Public, FOLDERID_RoamingAppData, FOLDERID_SkyDrive,
    FOLDERID_System, FOLDERID_UserProgramFiles, FOLDERID_Videos, FOLDERID_Windows, IShellLinkW, KF_FLAG_DONT_VERIFY,
    SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface};

/// A known folder, where Windows says it is (a policy or OneDrive may move it); not read from the
/// environment, which the caller controls.
fn known(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the shell allocates the path, which is copied out and then freed once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let out = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as *const _));
        out
    }
}

/// The Start menu's Programs folder.
pub fn start_menu() -> Option<PathBuf> {
    known(&FOLDERID_Programs)
}

pub fn profile() -> Option<PathBuf> {
    known(&FOLDERID_Profile)
}

pub fn local_app_data() -> Option<PathBuf> {
    known(&FOLDERID_LocalAppData)
}

pub fn roaming_app_data() -> Option<PathBuf> {
    known(&FOLDERID_RoamingAppData)
}

/// `System32`.
pub fn system() -> Option<PathBuf> {
    known(&FOLDERID_System)
}

/// The folders that hold the user's and the system's files, never installed over or deleted (the
/// marker rule already keeps them safe; this is a second guard). OneDrive's is there when it's set up.
pub fn protected() -> Vec<PathBuf> {
    [
        &FOLDERID_Profile,
        &FOLDERID_LocalAppData,
        &FOLDERID_RoamingAppData,
        &FOLDERID_UserProgramFiles,
        &FOLDERID_Desktop,
        &FOLDERID_Documents,
        &FOLDERID_Downloads,
        &FOLDERID_Pictures,
        &FOLDERID_Music,
        &FOLDERID_Videos,
        &FOLDERID_SkyDrive,
        &FOLDERID_Public,
        &FOLDERID_ProgramData,
        &FOLDERID_Programs,
        &FOLDERID_Windows,
        &FOLDERID_ProgramFiles,
        &FOLDERID_ProgramFilesX86,
    ]
    .into_iter()
    .filter_map(known)
    .collect()
}

fn com() {
    // SAFETY: joins this thread to COM; a thread already in it keeps its mode, and shell links
    // work in either.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().ok();
}

/// Writes a shortcut at `link` that starts `target` in `workdir`, with `icon` and `description`.
pub fn create_shortcut(link: &Path, target: &Path, icon: &Path, workdir: &Path, description: &str) -> Result<(), String> {
    com();
    let err = |what: &'static str| move |e: windows::core::Error| format!("the shortcut {} ({what}: {})", link.display(), e.message());
    if let Some(dir) = link.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
    }
    // SAFETY: COM calls on an object this function made, with strings that outlive each call.
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(err("create"))?;
        shortcut.SetPath(&HSTRING::from(target.as_os_str())).map_err(err("target"))?;
        shortcut.SetWorkingDirectory(&HSTRING::from(workdir.as_os_str())).map_err(err("working folder"))?;
        shortcut.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0).map_err(err("icon"))?;
        shortcut.SetDescription(&HSTRING::from(description)).map_err(err("description"))?;
        let file: IPersistFile = shortcut.cast().map_err(err("file"))?;
        file.Save(&HSTRING::from(link.as_os_str()), true).map_err(err("save"))?;
    }
    Ok(())
}

/// The program the shortcut at `link` starts.
pub fn shortcut_target(link: &Path) -> Option<PathBuf> {
    if !link.is_file() {
        return None;
    }
    com();
    // SAFETY: COM calls on an object this function made; the buffer outlives `GetPath`, which
    // writes at most its length.
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shortcut.cast().ok()?;
        file.Load(&HSTRING::from(link.as_os_str()), STGM_READ).ok()?;
        let mut buf = vec![0u16; 32_768];
        shortcut.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }
}
