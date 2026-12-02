//! How this copy takes an update: in place (AppImage, Windows folder), or only a download link.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::appimage::AppImage;
use crate::decide::Method;
use crate::error::UpdateError;
use crate::folder::Folder;
use crate::marker::Start;
use crate::version::Version;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    AppImage(AppImage),
    Folder(Folder),
    Manual(Manual),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manual {
    /// `cargo run`, a bare binary, a folder outside the per-user install.
    NotPackaged,
    Flatpak,
    Snap,
    ReadOnly,
    Unsupported,
}

impl Manual {
    /// Completes "This copy of ghost-tv can't update itself: …".
    pub fn reason(self) -> &'static str {
        match self {
            Manual::NotPackaged => "it isn't the AppImage or the Windows install",
            Manual::Flatpak => "Flatpak updates it",
            Manual::Snap => "Snap updates it",
            Manual::ReadOnly => "its folder can't be written",
            Manual::Unsupported => "there's no updater for this system yet",
        }
    }
}

/// Passed in so tests choose.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub exe: Option<PathBuf>,
    pub appimage: Option<PathBuf>,
    pub flatpak: bool,
    pub snap: bool,
    pub local_app_data: Option<PathBuf>,
}

impl Facts {
    pub fn of_process() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self {
            exe: std::env::current_exe().ok(),
            appimage: var("APPIMAGE"),
            flatpak: var("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists(),
            snap: var("SNAP").is_some(),
            local_app_data: var("LOCALAPPDATA"),
        }
    }
}

impl Install {
    pub fn detect() -> Self {
        Self::detect_from(&Facts::of_process(), std::env::consts::OS)
    }

    pub fn detect_from(facts: &Facts, os: &str) -> Self {
        match os {
            "linux" => {
                if facts.flatpak {
                    return Install::Manual(Manual::Flatpak);
                }
                if facts.snap {
                    return Install::Manual(Manual::Snap);
                }
                let Some(path) = facts.appimage.as_ref().filter(|p| p.is_absolute() && p.is_file()) else {
                    return Install::Manual(Manual::NotPackaged);
                };
                let image = AppImage::new(path.clone());
                match image.writable() {
                    Ok(()) => Install::AppImage(image),
                    Err(_) => Install::Manual(Manual::ReadOnly),
                }
            }
            "windows" => {
                let root = facts.exe.as_ref().and_then(|e| e.parent()).map(Path::to_path_buf);
                let per_user = root.as_ref().zip(facts.local_app_data.as_ref()).is_some_and(|(r, l)| starts_with_ignore_case(r, l));
                let Some(root) = root.filter(|_| per_user) else {
                    return Install::Manual(Manual::NotPackaged);
                };
                let folder = Folder::new(root);
                match folder.writable() {
                    Ok(()) => Install::Folder(folder),
                    Err(_) => Install::Manual(Manual::ReadOnly),
                }
            }
            _ => Install::Manual(Manual::Unsupported),
        }
    }

    pub fn method(&self) -> Method {
        match self {
            Install::Manual(_) => Method::Link,
            Install::AppImage(_) | Install::Folder(_) => Method::InPlace,
        }
    }

    pub fn start(&self, running: &Version) -> Start {
        match self {
            Install::AppImage(a) => a.start(running),
            Install::Folder(f) => f.start(running),
            Install::Manual(_) => Start::Normal,
        }
    }

    pub fn confirm(&self) -> Result<(), UpdateError> {
        match self {
            Install::AppImage(a) => a.confirm(),
            Install::Folder(f) => f.confirm(),
            Install::Manual(_) => Ok(()),
        }
    }

    /// What can't happen while the app runs is left to the [`Restart`].
    pub fn put_in_place(&self, from: &Version, to: &Version, fetch: impl FnOnce(&Path) -> Result<(), UpdateError>) -> Result<Restart, UpdateError> {
        match self {
            Install::AppImage(a) => a.install(from, to, fetch).map(|()| Restart::Exec(a.path().to_owned())),
            Install::Folder(f) => f.stage(to, fetch).map(|_| Restart::HandOff { folder: f.clone(), from: from.clone(), to: to.clone() }),
            Install::Manual(_) => Err(UpdateError::NothingToInstall),
        }
    }
}

fn starts_with_ignore_case(path: &Path, prefix: &Path) -> bool {
    let (p, pre) = (path.to_string_lossy().to_lowercase().replace('/', "\\"), prefix.to_string_lossy().to_lowercase().replace('/', "\\"));
    let pre = pre.trim_end_matches('\\');
    p == pre || p.starts_with(&format!("{pre}\\"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restart {
    /// Linux: already in place.
    Exec(PathBuf),
    /// Windows: staged; the helper swaps it in once the app has exited.
    HandOff { folder: Folder, from: Version, to: Version },
}

impl Restart {
    pub fn run(&self, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        match self {
            Restart::Exec(path) => relaunch.map_or(Ok(()), |r| r.spawn(path)),
            Restart::HandOff { folder, from, to } => folder.hand_off(from, to, relaunch),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Relaunch {
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub env_remove: Vec<OsString>,
}

impl Relaunch {
    pub fn this_process() -> Self {
        Self { args: std::env::args_os().skip(1).collect(), cwd: std::env::current_dir().unwrap_or_default(), env: Vec::new(), env_remove: Vec::new() }
    }

    pub fn spawn(&self, exe: &Path) -> Result<(), UpdateError> {
        let mut command = Command::new(exe);
        command.args(&self.args);
        if self.cwd.is_dir() {
            command.current_dir(&self.cwd);
        }
        for name in &self.env_remove {
            command.env_remove(name);
        }
        command.envs(self.env.iter().map(|(k, v)| (k, v)));
        detach(&mut command);
        command.spawn().map(drop).map_err(|e| UpdateError::io("start", exe, &e))
    }
}

/// So the started process outlives this one.
pub(crate) fn detach(command: &mut Command) {
    use std::process::Stdio;
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_takes_a_writable_appimage_only() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("ghost-tv.AppImage");
        std::fs::write(&image, b"x").unwrap();
        let facts = Facts { appimage: Some(image.clone()), ..Facts::default() };
        assert_eq!(Install::detect_from(&facts, "linux"), Install::AppImage(AppImage::new(image.clone())));
        assert_eq!(Install::detect_from(&facts, "linux").method(), Method::InPlace);
        let cargo = Facts::default();
        assert_eq!(Install::detect_from(&cargo, "linux"), Install::Manual(Manual::NotPackaged), "a cargo build");
        let relative = Facts { appimage: Some(PathBuf::from("ghost-tv.AppImage")), ..Facts::default() };
        assert_eq!(Install::detect_from(&relative, "linux"), Install::Manual(Manual::NotPackaged));
        let flatpak = Facts { flatpak: true, ..facts.clone() };
        assert_eq!(Install::detect_from(&flatpak, "linux"), Install::Manual(Manual::Flatpak));
        let snap = Facts { snap: true, ..facts };
        assert_eq!(Install::detect_from(&snap, "linux"), Install::Manual(Manual::Snap));
        assert_eq!(Install::detect_from(&snap, "linux").method(), Method::Link);
    }

    #[test]
    fn windows_takes_the_per_user_folder_only() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("AppData").join("Local");
        let root = local.join("Programs").join("ghost-tv");
        std::fs::create_dir_all(&root).unwrap();
        let facts = Facts { exe: Some(root.join("ghost-tv.exe")), local_app_data: Some(local.clone()), ..Facts::default() };
        assert_eq!(Install::detect_from(&facts, "windows"), Install::Folder(Folder::new(root)));
        let elsewhere = Facts { exe: Some(dir.path().join("target/debug/ghost-tv.exe")), local_app_data: Some(local), ..Facts::default() };
        assert_eq!(Install::detect_from(&elsewhere, "windows"), Install::Manual(Manual::NotPackaged), "a cargo build");
        assert_eq!(Install::detect_from(&Facts::default(), "macos"), Install::Manual(Manual::Unsupported));
    }

    #[test]
    fn per_user_prefix_ignores_case_and_separators() {
        assert!(starts_with_ignore_case(Path::new("C:/Users/A/AppData/Local/Programs/ghost-tv"), Path::new("c:\\users\\a\\appdata\\local")));
        assert!(!starts_with_ignore_case(Path::new("C:/Users/A/AppData/LocalLow/x"), Path::new("C:/Users/A/AppData/Local")));
    }

    #[test]
    fn manual_installs_say_why() {
        for m in [Manual::NotPackaged, Manual::Flatpak, Manual::Snap, Manual::ReadOnly, Manual::Unsupported] {
            assert!(!m.reason().is_empty());
        }
        assert_eq!(Install::Manual(Manual::Snap).put_in_place(&Version::parse("0.1.0").unwrap(), &Version::parse("0.2.0").unwrap(), |_| Ok(())), Err(UpdateError::NothingToInstall));
    }
}
