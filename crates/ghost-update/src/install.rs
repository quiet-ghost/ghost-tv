//! How this copy takes an update: in place (AppImage, Windows folder), or only a download link.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::appimage::AppImage;
use crate::decide::Method;
use crate::error::UpdateError;
use crate::feed::Target;
use crate::folder::Folder;
use crate::marker::Start;
use crate::version::Version;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    AppImage(AppImage),
    Folder(Folder),
    Manual(Manual),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Manual {
    /// Linux: `cargo run`, a bare binary.
    NotPackaged,
    /// Windows: a folder the setup didn't make (no `.ghost-tv-install`): an unzipped copy, a build.
    NotInstalled,
    /// Windows: the install folder holds top-level entries the setup didn't put there. An update
    /// replaces the folder whole, so it would take them with it.
    Foreign(Vec<String>),
    Flatpak,
    Snap,
    ReadOnly,
    Unsupported,
}

impl Manual {
    /// Completes "This copy of ghost-tv can't update itself (…)".
    pub fn reason(&self) -> String {
        match self {
            Manual::NotPackaged => "it isn't the AppImage or the Windows install".into(),
            Manual::NotInstalled => format!("ghost-tv's setup didn't install it: its folder has no {}; the setup installs a copy that updates itself", crate::install_mark::MARKER),
            Manual::Foreign(names) => {
                format!("its folder holds files ghost-tv didn't install ({}); move them out of the folder, or update with the setup", crate::install_mark::some_of(names))
            }
            Manual::Flatpak => "Flatpak updates it".into(),
            Manual::Snap => "Snap updates it".into(),
            Manual::ReadOnly => "its folder can't be written".into(),
            Manual::Unsupported => "there's no updater for this system yet".into(),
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
}

impl Facts {
    pub fn of_process() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self {
            exe: std::env::current_exe().ok(),
            appimage: var("APPIMAGE"),
            flatpak: var("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists(),
            snap: var("SNAP").is_some(),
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
            // Any folder the setup made, the default one or one chosen with --dir.
            "windows" => {
                let Some(root) = facts.exe.as_ref().filter(|e| e.is_absolute()).and_then(|e| e.parent()).map(Path::to_path_buf) else {
                    return Install::Manual(Manual::NotInstalled);
                };
                let folder = Folder::new(root);
                match folder.check_install(None) {
                    Ok(()) => {}
                    Err(UpdateError::NotInstalled { .. }) => return Install::Manual(Manual::NotInstalled),
                    Err(UpdateError::Foreign { names, .. }) => return Install::Manual(Manual::Foreign(names)),
                    Err(_) => return Install::Manual(Manual::ReadOnly),
                }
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
    /// `target` is the signed feed's entry `fetch` downloads and verifies.
    pub fn put_in_place(&self, from: &Version, to: &Version, target: &Target, fetch: impl FnOnce(&Path) -> Result<(), UpdateError>) -> Result<Restart, UpdateError> {
        match self {
            Install::AppImage(a) => a.install(from, to, fetch).map(|()| Restart::Exec(a.path().to_owned())),
            Install::Folder(f) => f.stage(from, to, target, fetch).map(|token| Restart::HandOff { folder: f.clone(), from: from.clone(), to: to.clone(), token }),
            Install::Manual(_) => Err(UpdateError::NothingToInstall),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restart {
    /// Linux: already in place.
    Exec(PathBuf),
    /// Windows: staged; the applier swaps it in once the app has exited. `token` pairs them.
    HandOff { folder: Folder, from: Version, to: Version, token: String },
}

impl Restart {
    pub fn run(&self, relaunch: Option<&Relaunch>) -> Result<(), UpdateError> {
        match self {
            Restart::Exec(path) => relaunch.map_or(Ok(()), |r| r.spawn(path)),
            Restart::HandOff { folder, from, to, token } => folder.hand_off(from, to, token, relaunch),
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
        self.spawn_child(exe).map(drop)
    }

    pub fn spawn_child(&self, exe: &Path) -> Result<std::process::Child, UpdateError> {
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
        command.spawn().map_err(|e| UpdateError::io("start", exe, &e))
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

    fn marked(root: &Path, entries: &[&str]) {
        std::fs::create_dir_all(root).unwrap();
        for e in entries {
            std::fs::write(root.join(e), "x").unwrap();
        }
        std::fs::write(root.join(crate::install_mark::MARKER), crate::install_mark::listing(root).unwrap()).unwrap();
    }

    #[test]
    fn windows_takes_a_marked_folder_wherever_the_setup_put_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("AppData").join("Local").join("Programs").join("ghost-tv");
        marked(&root, &["ghost-tv.exe", "LICENSE"]);
        let facts = Facts { exe: Some(root.join("ghost-tv.exe")), ..Facts::default() };
        assert_eq!(Install::detect_from(&facts, "windows"), Install::Folder(Folder::new(root.clone())));
        let custom = dir.path().join("D").join("Apps").join("TV");
        marked(&custom, &["ghost-tv.exe"]);
        let facts = Facts { exe: Some(custom.join("ghost-tv.exe")), ..Facts::default() };
        assert_eq!(Install::detect_from(&facts, "windows"), Install::Folder(Folder::new(custom)), "a folder chosen with --dir");
        assert_eq!(Install::detect_from(&facts, "windows").method(), Method::InPlace);
    }

    #[test]
    fn windows_links_anything_else_to_the_setup_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let unzipped = dir.path().join("Downloads").join("ghost-tv");
        std::fs::create_dir_all(&unzipped).unwrap();
        std::fs::write(unzipped.join("ghost-tv.exe"), "x").unwrap();
        let portable = Facts { exe: Some(unzipped.join("ghost-tv.exe")), ..Facts::default() };
        assert_eq!(Install::detect_from(&portable, "windows"), Install::Manual(Manual::NotInstalled), "an unzipped copy");
        let build = Facts { exe: Some(dir.path().join("target/debug/ghost-tv.exe")), ..Facts::default() };
        assert_eq!(Install::detect_from(&build, "windows"), Install::Manual(Manual::NotInstalled), "a cargo build");
        let relative = Facts { exe: Some(PathBuf::from("ghost-tv.exe")), ..Facts::default() };
        assert_eq!(Install::detect_from(&relative, "windows"), Install::Manual(Manual::NotInstalled));

        let root = dir.path().join("Programs").join("ghost-tv");
        marked(&root, &["ghost-tv.exe"]);
        std::fs::create_dir(root.join("Photos")).unwrap();
        std::fs::write(root.join("notes.txt"), "mine").unwrap();
        let facts = Facts { exe: Some(root.join("ghost-tv.exe")), ..Facts::default() };
        let found = Install::detect_from(&facts, "windows");
        assert_eq!(found, Install::Manual(Manual::Foreign(vec!["Photos".into(), "notes.txt".into()])));
        assert_eq!(found.method(), Method::Link, "the setup's download instead");
        let Install::Manual(m) = found else { panic!() };
        assert!(m.reason().contains("files ghost-tv didn't install (Photos, notes.txt)"), "{}", m.reason());
        assert_eq!(std::fs::read_to_string(root.join("notes.txt")).unwrap(), "mine", "only read");
        assert_eq!(Install::detect_from(&Facts::default(), "macos"), Install::Manual(Manual::Unsupported));
    }

    #[test]
    fn manual_installs_say_why() {
        for m in [Manual::NotPackaged, Manual::NotInstalled, Manual::Foreign(vec!["x".into()]), Manual::Flatpak, Manual::Snap, Manual::ReadOnly, Manual::Unsupported] {
            assert!(!m.reason().is_empty());
        }
        let target = Target { url: String::new(), size: 1, sha256: String::new(), rollout_percent: 100, required: false };
        assert_eq!(
            Install::Manual(Manual::Snap).put_in_place(&Version::parse("0.1.0").unwrap(), &Version::parse("0.2.0").unwrap(), &target, |_| Ok(())),
            Err(UpdateError::NothingToInstall)
        );
    }
}
