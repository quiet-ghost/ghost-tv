//! Finding the programs ghost-tv runs. Each is looked for in this order, first found wins:
//!
//! 1. its environment variable (`GHOST_TV_YTDLP`, …): development, or a copy the person prefers;
//! 2. the managed tools folder (`tools` in [`crate::dirs::data`]), where updated tools go;
//! 3. the copy the package ships: `tools\` next to the executable on Windows,
//!    `usr/lib/ghost-tv/tools/` beside `usr/bin/` in the AppImage;
//! 4. `PATH`.
//!
//! In a tools folder a tool is `<name>` or `<name>/<name>` (a tool that ships as a folder), with
//! `.exe` on Windows; Streamlink's portable build keeps its launcher in `streamlink/bin/`.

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
    pub fn find(self) -> Option<PathBuf> {
        let probe = Probe::of_process(self);
        probe.overridden.clone().or_else(|| probe.installed(self, Path::is_file)).or_else(|| probe.on_path(self.name(), Path::is_file))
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
        Probe {
            overridden: std::env::var_os(tool.env()).filter(|v| !v.is_empty()).map(PathBuf::from),
            managed: Some(crate::dirs::data().join("tools")),
            exe_dir: std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)),
            path: std::env::var_os("PATH"),
            suffix: std::env::consts::EXE_SUFFIX,
        }
    }

    /// The managed copy, else the one the package ships.
    pub fn installed(&self, tool: Tool, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let shipped = self.exe_dir.iter().flat_map(|dir| [dir.join("tools"), dir.join("../lib/ghost-tv/tools")]);
        let layouts = tool.layouts(self.suffix);
        self.managed.iter().cloned().chain(shipped).flat_map(|folder| layouts.iter().map(move |layout| folder.join(layout))).find(|p| is_file(p))
    }

    /// The first `name` (with the executable suffix) in `PATH`'s directories.
    pub fn on_path(&self, name: &str, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let file = format!("{name}{}", self.suffix);
        std::env::split_paths(self.path.as_ref()?).map(|dir| dir.join(&file)).find(|p| is_file(p))
    }
}

/// A program on this process's `PATH` (`name`, with `.exe` on Windows).
pub fn on_path(name: &str) -> Option<PathBuf> {
    Probe { path: std::env::var_os("PATH"), suffix: std::env::consts::EXE_SUFFIX, ..Probe::default() }.on_path(name, Path::is_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(suffix: &'static str) -> Probe {
        Probe {
            overridden: None,
            managed: Some(PathBuf::from("/data/tools")),
            exe_dir: Some(PathBuf::from("/app/bin")),
            path: Some(std::env::join_paths(["/usr/bin", "/opt/bin"]).expect("join PATH")),
            suffix,
        }
    }

    /// What `tool` resolves to (without an override) when exactly `files` exist.
    fn found(probe: &Probe, tool: Tool, files: &[&str]) -> Option<PathBuf> {
        let exists = |p: &Path| files.iter().any(|f| Path::new(f) == p);
        probe.installed(tool, exists).or_else(|| probe.on_path(tool.name(), exists))
    }

    #[test]
    fn the_managed_copy_wins_then_the_shipped_one_then_path() {
        let everywhere = ["/usr/bin/yt-dlp", "/app/bin/tools/yt-dlp", "/data/tools/yt-dlp"];
        let p = probe("");
        assert_eq!(found(&p, Tool::YtDlp, &everywhere), Some("/data/tools/yt-dlp".into()));
        assert_eq!(found(&p, Tool::YtDlp, &everywhere[..2]), Some("/app/bin/tools/yt-dlp".into()));
        assert_eq!(found(&p, Tool::YtDlp, &everywhere[..1]), Some("/usr/bin/yt-dlp".into()));
        assert_eq!(found(&p, Tool::YtDlp, &["/opt/bin/yt-dlp"]), Some("/opt/bin/yt-dlp".into()));
        assert_eq!(found(&p, Tool::YtDlp, &["/app/bin/../lib/ghost-tv/tools/yt-dlp"]), Some("/app/bin/../lib/ghost-tv/tools/yt-dlp".into()), "the AppImage's layout");
        assert_eq!(found(&p, Tool::YtDlp, &[]), None);
    }

    #[test]
    fn windows_names_end_in_exe() {
        let p = probe(".exe");
        assert_eq!(found(&p, Tool::YtDlp, &["/usr/bin/yt-dlp"]), None, "a file without .exe isn't the program");
        assert_eq!(found(&p, Tool::YtDlp, &["/usr/bin/yt-dlp.exe"]), Some("/usr/bin/yt-dlp.exe".into()));
        assert_eq!(found(&p, Tool::Qjs, &["/app/bin/tools/qjs.exe"]), Some("/app/bin/tools/qjs.exe".into()));
        assert_eq!(found(&p, Tool::Streamlink, &["/data/tools/streamlink.exe"]), Some("/data/tools/streamlink.exe".into()));
        assert_eq!(p.on_path("chatterino", |f| f == Path::new("/opt/bin/chatterino.exe")), Some("/opt/bin/chatterino.exe".into()));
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
    fn each_tool_has_its_variable_and_says_how_to_get_it() {
        assert_eq!([Tool::YtDlp.env(), Tool::Streamlink.env(), Tool::Qjs.env()], ["GHOST_TV_YTDLP", "GHOST_TV_STREAMLINK", "GHOST_TV_QJS"]);
        let hint = Tool::Streamlink.how_to_get();
        assert!(hint.contains("GHOST_TV_STREAMLINK") && hint.contains("streamlink"), "{hint}");
    }
}
