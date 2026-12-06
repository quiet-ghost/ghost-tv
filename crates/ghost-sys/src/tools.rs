//! Finding the programs ghost-tv runs. Each is looked for in this order, first found wins:
//!
//! 1. its environment variable (`GHOST_TV_YTDLP`, …): development, or a copy the person prefers;
//! 2. the managed tools folder (`tools` in [`crate::dirs::data`]), where the tools updater puts
//!    newer yt-dlp and Streamlink versions ([`crate::managed`]); only when that folder is the
//!    user's own ([`crate::dirs::Env::owned`]), never the temp fallback;
//! 3. the copy the package ships: `tools\` next to the executable on Windows,
//!    `usr/lib/ghost-tv/tools/` beside `usr/bin/` in the AppImage, whose `AppRun` names it in
//!    the tool's variable (a value inside `GHOST_TV_APPDIR` counts as the shipped copy, not an
//!    override, so updated versions still win over it);
//! 4. `PATH`'s absolute directories (a relative one would depend on the working directory).
//!
//! In a tools folder a tool is `<name>` or `<name>/<name>` (a tool that ships as a folder), with
//! `.exe` on Windows; Streamlink's portable build keeps its launcher in `streamlink/bin/`.

use crate::dirs::{Env, Kind, Layout};
use crate::managed::{self, Host};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    YtDlp,
    Streamlink,
    /// QuickJS-NG, the JavaScript runtime yt-dlp gets.
    Qjs,
}

impl Tool {
    /// The program's name, without `.exe`.
    pub const fn name(self) -> &'static str {
        match self {
            Tool::YtDlp => "yt-dlp",
            Tool::Streamlink => "streamlink",
            Tool::Qjs => "qjs",
        }
    }

    /// The variable that overrides where it is.
    pub const fn env(self) -> &'static str {
        match self {
            Tool::YtDlp => "GHOST_TV_YTDLP",
            Tool::Streamlink => "GHOST_TV_STREAMLINK",
            Tool::Qjs => "GHOST_TV_QJS",
        }
    }

    /// Where it is on this machine. An override is returned as given, even when it names no
    /// file: running it then fails with an error that shows the path.
    ///
    /// A managed version is checked (`--version`) the first time this process uses it, which can
    /// take a moment: call this off the UI thread first (the app does at start-up).
    pub fn find(self) -> Option<PathBuf> {
        self.find_in(&Probe::of_process(self), Path::is_file, &managed::Live)
    }

    fn find_in(self, probe: &Probe, is_file: impl Fn(&Path) -> bool, host: &dyn Host) -> Option<PathBuf> {
        probe
            .overridden
            .clone()
            .or_else(|| probe.managed.as_deref().filter(|_| self.managed()).and_then(|root| managed::pick(root, self, host)))
            .or_else(|| probe.shipped.clone())
            .or_else(|| probe.installed(self, &is_file))
            .or_else(|| probe.on_path(self.name(), &is_file))
    }

    /// Whether the tools updater keeps it up to date. QuickJS-NG changes only with app releases.
    pub const fn managed(self) -> bool {
        matches!(self, Tool::YtDlp | Tool::Streamlink)
    }

    /// What to tell someone who doesn't have it, after saying what won't work.
    pub fn how_to_get(self) -> String {
        if cfg!(windows) {
            format!("Reinstall ghost-tv, or set {} to the path of {}.exe.", self.env(), self.name())
        } else {
            format!("Install it (pacman -S {}) or set {}.", self.name(), self.env())
        }
    }

    /// Where it may be inside a tools folder, relative to it.
    fn layouts(self, suffix: &str) -> Vec<PathBuf> {
        let file = format!("{}{suffix}", self.name());
        let mut layouts = vec![PathBuf::from(&file), Path::new(self.name()).join(&file)];
        if self == Tool::Streamlink {
            layouts.push(Path::new(self.name()).join("bin").join(&file));
        }
        layouts
    }
}

/// What a lookup reads, so tests can supply it.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    /// The tool's environment variable.
    pub overridden: Option<PathBuf>,
    /// The tool's variable when it names the AppImage's own copy (inside `GHOST_TV_APPDIR`).
    pub shipped: Option<PathBuf>,
    /// The managed tools folder.
    pub managed: Option<PathBuf>,
    /// The directory the running executable is in.
    pub exe_dir: Option<PathBuf>,
    /// `PATH`.
    pub path: Option<OsString>,
    /// What executables end in (`.exe` on Windows).
    pub suffix: &'static str,
}

impl Probe {
    /// This process's environment and install location, for `tool`.
    pub fn of_process(tool: Tool) -> Self {
        Self::from_env(tool, &|name| std::env::var_os(name))
    }

    /// `tool`'s lookup in the environment `var` reads, with this process's install location.
    /// An empty override counts as unset.
    fn from_env(tool: Tool, var: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let temp = std::env::temp_dir();
        let named = var(tool.env()).filter(|v| !v.is_empty()).map(PathBuf::from);
        let appdir = var("GHOST_TV_APPDIR").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|d| d.is_absolute());
        let shipped = named.as_ref().is_some_and(|n| appdir.as_ref().is_some_and(|d| n.starts_with(d)));
        Probe {
            overridden: named.clone().filter(|_| !shipped),
            shipped: named.filter(|_| shipped),
            managed: managed_root_in(var, &temp),
            exe_dir: std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)),
            path: var("PATH"),
            suffix: std::env::consts::EXE_SUFFIX,
        }
    }

    /// The copy the package ships, beside the executable.
    pub fn installed(&self, tool: Tool, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let shipped = self.exe_dir.iter().flat_map(|dir| [dir.join("tools"), dir.join("../lib/ghost-tv/tools")]);
        let layouts = tool.layouts(self.suffix);
        shipped.flat_map(|folder| layouts.iter().map(move |layout| folder.join(layout))).find(|p| is_file(p))
    }

    /// The first `name` (with the executable suffix) in `PATH`'s absolute directories.
    pub fn on_path(&self, name: &str, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let file = format!("{name}{}", self.suffix);
        std::env::split_paths(self.path.as_ref()?).filter(|dir| dir.is_absolute()).map(|dir| dir.join(&file)).find(|p| is_file(p))
    }
}

/// The managed tools folder, when this user has one of their own (see [`Env::owned`]).
pub fn managed_root() -> Option<PathBuf> {
    managed_root_in(&|name| std::env::var_os(name), &std::env::temp_dir())
}

fn managed_root_in(var: &dyn Fn(&str) -> Option<OsString>, temp: &Path) -> Option<PathBuf> {
    Env { var, temp }.owned(Layout::HOST, Kind::Data).map(|data| data.join("tools"))
}

/// A program on this process's `PATH` (`name`, with `.exe` on Windows).
pub fn on_path(name: &str) -> Option<PathBuf> {
    Probe { path: std::env::var_os("PATH"), suffix: std::env::consts::EXE_SUFFIX, ..Probe::default() }.on_path(name, Path::is_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `path` as an absolute path on this system: Windows wants a drive.
    fn abs(path: &str) -> String {
        if cfg!(windows) { format!("C:{path}") } else { path.to_owned() }
    }

    fn probe(suffix: &'static str) -> Probe {
        Probe {
            overridden: None,
            shipped: None,
            managed: Some(PathBuf::from("/data/tools")),
            exe_dir: Some(PathBuf::from("/app/bin")),
            path: Some(std::env::join_paths([abs("/usr/bin"), abs("/opt/bin")]).expect("join PATH")),
            suffix,
        }
    }

    /// Accepts every managed version: start-up checks are `managed`'s tests.
    struct Accept;

    impl Host for Accept {
        fn self_check(&self, _: &Path) -> Result<(), String> {
            Ok(())
        }
        fn hold(&self, _: &Path) {}
        fn report(&self, _: String) {}
    }

    /// What `tool` resolves to under `probe` when exactly `files` exist.
    fn found(probe: &Probe, tool: Tool, files: &[&str]) -> Option<PathBuf> {
        tool.find_in(probe, |p: &Path| files.iter().any(|f| Path::new(f) == p), &Accept)
    }

    #[test]
    fn the_shipped_copy_wins_then_path() {
        let usr_bin = abs("/usr/bin/yt-dlp");
        let everywhere = [usr_bin.as_str(), "/app/bin/tools/yt-dlp", "/data/tools/yt-dlp"];
        let p = probe("");
        assert_eq!(found(&p, Tool::YtDlp, &everywhere), Some("/app/bin/tools/yt-dlp".into()), "a loose file in the managed folder isn't trusted");
        assert_eq!(found(&p, Tool::YtDlp, &everywhere[..1]), Some(usr_bin.clone().into()));
        assert_eq!(found(&p, Tool::YtDlp, &[&abs("/opt/bin/yt-dlp")]), Some(abs("/opt/bin/yt-dlp").into()));
        assert_eq!(found(&p, Tool::YtDlp, &["/app/bin/../lib/ghost-tv/tools/yt-dlp"]), Some("/app/bin/../lib/ghost-tv/tools/yt-dlp".into()), "the AppImage's layout");
        assert_eq!(found(&p, Tool::YtDlp, &[]), None);
    }

    #[test]
    fn windows_names_end_in_exe() {
        let p = probe(".exe");
        assert_eq!(found(&p, Tool::YtDlp, &[&abs("/usr/bin/yt-dlp")]), None, "a file without .exe isn't the program");
        assert_eq!(found(&p, Tool::YtDlp, &[&abs("/usr/bin/yt-dlp.exe")]), Some(abs("/usr/bin/yt-dlp.exe").into()));
        assert_eq!(found(&p, Tool::Qjs, &["/app/bin/tools/qjs.exe"]), Some("/app/bin/tools/qjs.exe".into()));
        assert_eq!(found(&p, Tool::Streamlink, &["/app/bin/tools/streamlink.exe"]), Some("/app/bin/tools/streamlink.exe".into()));
        let chatterino = abs("/opt/bin/chatterino.exe");
        assert_eq!(p.on_path("chatterino", |f| f == Path::new(&chatterino)), Some(chatterino.clone().into()));
    }

    #[test]
    fn a_tool_can_ship_as_a_folder() {
        let p = probe(".exe");
        assert_eq!(found(&p, Tool::YtDlp, &["/app/bin/tools/yt-dlp/yt-dlp.exe"]), Some("/app/bin/tools/yt-dlp/yt-dlp.exe".into()));
        assert_eq!(found(&p, Tool::Streamlink, &["/app/bin/tools/streamlink/bin/streamlink.exe"]), Some("/app/bin/tools/streamlink/bin/streamlink.exe".into()));
        assert_eq!(found(&p, Tool::YtDlp, &["/app/bin/tools/yt-dlp/bin/yt-dlp.exe"]), None, "only Streamlink keeps its launcher in bin");
    }

    #[test]
    fn nothing_is_found_without_a_path_or_folders() {
        let bare = Probe::default();
        assert_eq!(found(&bare, Tool::Streamlink, &["/usr/bin/streamlink"]), None);
    }

    #[test]
    fn relative_path_entries_are_skipped() {
        let p = Probe { path: Some(std::env::join_paths([".", "bin", "", &abs("/usr/bin")]).expect("join PATH")), ..Probe::default() };
        let everywhere = |f: &Path| f.file_name() == Some("yt-dlp".as_ref());
        assert_eq!(p.on_path("yt-dlp", everywhere), Some(Path::new(&abs("/usr/bin")).join("yt-dlp")));
        let relative_only = Probe { path: Some(OsString::from("bin")), ..Probe::default() };
        assert_eq!(relative_only.on_path("yt-dlp", everywhere), None);
    }

    /// An environment with a data folder and PATH as a person's would have them, then `extra`.
    fn environment(extra: &[(&'static str, String)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let mut vars: Vec<(&'static str, String)> = vec![
            ("XDG_DATA_HOME", "/d".to_owned()),
            ("LOCALAPPDATA", r"C:\d".to_owned()),
            ("PATH", abs("/usr/bin")),
        ];
        vars.extend(extra.iter().cloned());
        move |name: &str| vars.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v))
    }

    /// A managed folder with a verified yt-dlp newer than the shipped one; returns its program.
    fn managed_root(dir: &Path) -> (PathBuf, PathBuf) {
        let root = dir.join("ghost-tv").join("tools");
        let exe = crate::managed::tests::install(&root, Tool::YtDlp, "2099.1.1", "yt-dlp_linux");
        crate::managed::tests::point(&root, Tool::YtDlp, Some("2099.1.1"), None, false);
        (root, exe)
    }

    #[test]
    fn the_override_wins_even_over_a_managed_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, _) = managed_root(dir.path());
        let env = environment(&[("GHOST_TV_YTDLP", "/dev/yt-dlp".to_owned())]);
        let probe = Probe { managed: Some(root), ..Probe::from_env(Tool::YtDlp, &env) };
        assert_eq!(Tool::YtDlp.find_in(&probe, |_| false, &Accept), Some(PathBuf::from("/dev/yt-dlp")), "taken as given, even naming no file");
    }

    #[test]
    fn an_empty_override_counts_as_unset() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, exe) = managed_root(dir.path());
        let env = environment(&[("GHOST_TV_YTDLP", String::new())]);
        let probe = Probe { managed: Some(root), ..Probe::from_env(Tool::YtDlp, &env) };
        assert_eq!(probe.overridden, None);
        assert_eq!(Tool::YtDlp.find_in(&probe, |_| false, &Accept), Some(exe), "the managed version is next");
    }

    #[test]
    fn the_appimage_copy_named_by_apprun_comes_after_a_managed_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, exe) = managed_root(dir.path());
        let appdir = abs("/tmp/.mount_ghost");
        let bundled = format!("{appdir}/usr/lib/ghost-tv/tools/yt-dlp/yt-dlp_linux");
        let env = environment(&[("GHOST_TV_APPDIR", appdir.clone()), ("GHOST_TV_YTDLP", bundled.clone())]);
        let probe = Probe { managed: Some(root.clone()), ..Probe::from_env(Tool::YtDlp, &env) };
        assert_eq!((probe.overridden.as_ref(), probe.shipped.as_ref()), (None, Some(&PathBuf::from(&bundled))));
        assert_eq!(Tool::YtDlp.find_in(&probe, |_| false, &Accept), Some(exe), "the updated version");
        let no_managed = Probe { managed: None, ..probe };
        assert_eq!(Tool::YtDlp.find_in(&no_managed, |_| false, &Accept), Some(PathBuf::from(&bundled)), "else the AppImage's own");
        let own = environment(&[("GHOST_TV_APPDIR", appdir), ("GHOST_TV_YTDLP", "/home/a/yt-dlp".into())]);
        let probe = Probe { managed: Some(root), ..Probe::from_env(Tool::YtDlp, &own) };
        assert_eq!(Tool::YtDlp.find_in(&probe, |_| false, &Accept), Some(PathBuf::from("/home/a/yt-dlp")), "a copy of the person's own still wins");
    }

    #[test]
    fn qjs_is_never_taken_from_the_managed_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("tools");
        crate::managed::tests::install(&root, Tool::Qjs, "2099.1.1", "qjs");
        crate::managed::tests::point(&root, Tool::Qjs, Some("2099.1.1"), None, false);
        let probe = Probe { managed: Some(root), ..Probe::default() };
        assert_eq!(Tool::Qjs.find_in(&probe, |_| false, &Accept), None);
    }

    #[test]
    fn no_managed_folder_without_a_home_of_ones_own() {
        let bare = |name: &str| (name == "PATH").then(|| OsString::from(abs("/usr/bin")));
        assert_eq!(Probe::from_env(Tool::YtDlp, &bare).managed, None, "not under the shared temp folder");
        let empty_home = |name: &str| match name {
            "HOME" | "USERPROFILE" => Some(OsString::new()),
            _ => None,
        };
        assert_eq!(Probe::from_env(Tool::YtDlp, &empty_home).managed, None, "not relative to the working directory");
    }

    #[test]
    fn each_tool_has_its_variable_and_says_how_to_get_it() {
        assert_eq!([Tool::YtDlp.env(), Tool::Streamlink.env(), Tool::Qjs.env()], ["GHOST_TV_YTDLP", "GHOST_TV_STREAMLINK", "GHOST_TV_QJS"]);
        let hint = Tool::Streamlink.how_to_get();
        assert!(hint.contains("GHOST_TV_STREAMLINK") && hint.contains("streamlink"), "{hint}");
    }
}
