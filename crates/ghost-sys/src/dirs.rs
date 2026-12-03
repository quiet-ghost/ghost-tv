//! Where ghost-tv keeps its files, per user.
//!
//! | | Linux | Windows |
//! | --- | --- | --- |
//! | [`config`] | `$XDG_CONFIG_HOME/ghost-tv` | `%APPDATA%\ghost-tv` |
//! | [`state`] | `$XDG_STATE_HOME/ghost-tv` | `%LOCALAPPDATA%\ghost-tv` |
//! | [`data`] | `$XDG_DATA_HOME/ghost-tv` | `%LOCALAPPDATA%\ghost-tv` |
//! | [`cache`] | `$XDG_CACHE_HOME/ghost-tv` | `%LOCALAPPDATA%\ghost-tv\cache` |
//! | [`run`] | `$XDG_RUNTIME_DIR` | `%LOCALAPPDATA%\ghost-tv\run` |
//!
//! On Windows settings roam with the account (`%APPDATA%`) and everything else stays on the
//! machine. The install itself is elsewhere (`%LOCALAPPDATA%\Programs\ghost-tv`), so an update
//! that swaps that folder never touches these. Nothing here creates a folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// ghost-tv's folder name under each base.
pub const APP: &str = "ghost-tv";

/// Which system's conventions to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Xdg,
    Windows,
}

impl Layout {
    /// This build's.
    pub const HOST: Layout = if cfg!(windows) { Layout::Windows } else { Layout::Xdg };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Settings the person chose.
    Config,
    /// What the app remembers between launches (the queue, recent searches).
    State,
    /// Files the app manages for itself (updated tools).
    Data,
    /// Anything that can be fetched again (thumbnails).
    Cache,
    /// Short-lived files only this user may read (secrets handed to a child process).
    Run,
}

/// A process's environment, as much as a lookup reads: passed in so tests choose.
pub struct Env<'a> {
    pub var: &'a dyn Fn(&str) -> Option<OsString>,
    /// Where everything goes when the environment names no home at all.
    pub temp: &'a Path,
}

impl Env<'_> {
    fn path(&self, name: &str) -> Option<PathBuf> {
        (self.var)(name).filter(|v| !v.is_empty()).map(PathBuf::from)
    }

    /// The folder for `kind` under `layout`. When the environment names no base for it, the
    /// folder is under the temp folder, which other users can reach (see [`Env::owned`]).
    pub fn dir(&self, layout: Layout, kind: Kind) -> PathBuf {
        self.named(layout, kind).unwrap_or_else(|| match layout {
            // No folder of ghost-tv's own for run files: their names carry its name.
            Layout::Xdg if kind == Kind::Run => self.temp.to_path_buf(),
            Layout::Xdg => self.temp.join(APP),
            Layout::Windows => windows_folder(self.temp, kind),
        })
    }

    /// The folder for `kind` only when it is this user's own: the environment names its base and
    /// it is absolute. `None` where [`Env::dir`] would give the shared temp folder or a path
    /// relative to the working directory, either of which someone else could have filled.
    pub fn owned(&self, layout: Layout, kind: Kind) -> Option<PathBuf> {
        self.named(layout, kind).filter(|dir| dir.is_absolute())
    }

    /// The folder for `kind`, if the environment names a base for it.
    fn named(&self, layout: Layout, kind: Kind) -> Option<PathBuf> {
        match layout {
            Layout::Xdg => self.xdg(kind),
            Layout::Windows => self.windows(kind),
        }
    }

    fn xdg(&self, kind: Kind) -> Option<PathBuf> {
        let (var, fallback) = match kind {
            Kind::Config => ("XDG_CONFIG_HOME", ".config"),
            Kind::State => ("XDG_STATE_HOME", ".local/state"),
            Kind::Data => ("XDG_DATA_HOME", ".local/share"),
            Kind::Cache => ("XDG_CACHE_HOME", ".cache"),
            Kind::Run => return (self.var)("XDG_RUNTIME_DIR").map(PathBuf::from),
        };
        // The cache base is taken as given; the others must be absolute, as the XDG spec asks.
        let named = (self.var)(var).map(PathBuf::from).filter(|p| kind == Kind::Cache || p.is_absolute());
        let base = named.or_else(|| (self.var)("HOME").map(|home| PathBuf::from(home).join(fallback)));
        base.map(|base| base.join(APP))
    }

    fn windows(&self, kind: Kind) -> Option<PathBuf> {
        let (var, fallback) = match kind {
            Kind::Config => ("APPDATA", "Roaming"),
            Kind::State | Kind::Data | Kind::Cache | Kind::Run => ("LOCALAPPDATA", "Local"),
        };
        let base = self.path(var).or_else(|| self.path("USERPROFILE").map(|profile| profile.join("AppData").join(fallback)));
        base.map(|base| windows_folder(&base, kind))
    }

    /// The person's home folder, if the environment names one.
    pub fn home(&self, layout: Layout) -> Option<PathBuf> {
        match layout {
            Layout::Xdg => (self.var)("HOME").map(PathBuf::from),
            Layout::Windows => self.path("USERPROFILE"),
        }
    }
}

/// ghost-tv's folder for `kind` under a Windows base.
fn windows_folder(base: &Path, kind: Kind) -> PathBuf {
    let app = base.join(APP);
    match kind {
        Kind::Config | Kind::State | Kind::Data => app,
        Kind::Cache => app.join("cache"),
        Kind::Run => app.join("run"),
    }
}

fn of_process(kind: Kind) -> PathBuf {
    Env { var: &|name| std::env::var_os(name), temp: &std::env::temp_dir() }.dir(Layout::HOST, kind)
}

pub fn config() -> PathBuf {
    of_process(Kind::Config)
}

pub fn state() -> PathBuf {
    of_process(Kind::State)
}

pub fn data() -> PathBuf {
    of_process(Kind::Data)
}

pub fn cache() -> PathBuf {
    of_process(Kind::Cache)
}

/// For [`crate::create_private_file`]: on Windows this is what makes such a file private.
pub fn run() -> PathBuf {
    of_process(Kind::Run)
}

/// The person's home folder (`$HOME`; `%USERPROFILE%` on Windows).
pub fn home() -> Option<PathBuf> {
    Env { var: &|name| std::env::var_os(name), temp: Path::new("") }.home(Layout::HOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [Kind; 5] = [Kind::Config, Kind::State, Kind::Data, Kind::Cache, Kind::Run];

    /// Every kind's folder under `layout` when the environment is exactly `vars`.
    fn dirs(layout: Layout, vars: &[(&str, &str)]) -> [PathBuf; 5] {
        let var = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v));
        let env = Env { var: &var, temp: Path::new("/tmp") };
        KINDS.map(|kind| env.dir(layout, kind))
    }

    #[cfg(unix)]
    fn paths<const N: usize>(paths: [&str; N]) -> [PathBuf; N] {
        paths.map(PathBuf::from)
    }

    // The XDG layout is only followed on Unix, where `/c` is an absolute path.
    #[cfg(unix)]
    #[test]
    fn xdg_folders_come_from_their_variables() {
        let vars = [
            ("HOME", "/home/a"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_STATE_HOME", "/s"),
            ("XDG_DATA_HOME", "/d"),
            ("XDG_CACHE_HOME", "/k"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ];
        assert_eq!(dirs(Layout::Xdg, &vars), paths(["/c/ghost-tv", "/s/ghost-tv", "/d/ghost-tv", "/k/ghost-tv", "/run/user/1000"]));
    }

    #[cfg(unix)]
    #[test]
    fn xdg_folders_fall_back_to_home_then_to_the_temp_folder() {
        assert_eq!(
            dirs(Layout::Xdg, &[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "relative"), ("XDG_STATE_HOME", "")]),
            paths(["/home/a/.config/ghost-tv", "/home/a/.local/state/ghost-tv", "/home/a/.local/share/ghost-tv", "/home/a/.cache/ghost-tv", "/tmp"])
        );
        assert_eq!(dirs(Layout::Xdg, &[]), paths(["/tmp/ghost-tv", "/tmp/ghost-tv", "/tmp/ghost-tv", "/tmp/ghost-tv", "/tmp"]));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_folder_under_an_absolute_named_base_is_owned() {
        let owned = |vars: &[(&str, &str)]| {
            let var = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v));
            Env { var: &var, temp: Path::new("/tmp") }.owned(Layout::Xdg, Kind::Data)
        };
        assert_eq!(owned(&[("XDG_DATA_HOME", "/d")]), Some(PathBuf::from("/d/ghost-tv")));
        assert_eq!(owned(&[("HOME", "/home/a")]), Some(PathBuf::from("/home/a/.local/share/ghost-tv")));
        assert_eq!(owned(&[]), None, "not the shared temp folder");
        assert_eq!(owned(&[("HOME", "")]), None, "not relative to the working directory");
        assert_eq!(owned(&[("HOME", "home/a"), ("XDG_DATA_HOME", "d")]), None);
    }

    #[test]
    fn a_windows_folder_from_the_temp_fallback_is_not_owned() {
        let none = |_: &str| None;
        let env = Env { var: &none, temp: Path::new("/tmp") };
        for kind in KINDS {
            assert_eq!(env.owned(Layout::Windows, kind), None, "{kind:?}");
            assert_eq!(env.owned(Layout::Xdg, kind), None, "{kind:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_folder_under_the_profile_is_owned() {
        let var = |name: &str| (name == "LOCALAPPDATA").then(|| OsString::from(r"C:\Users\A\AppData\Local"));
        let env = Env { var: &var, temp: Path::new(r"C:\Temp") };
        assert_eq!(env.owned(Layout::Windows, Kind::Data), Some(PathBuf::from(r"C:\Users\A\AppData\Local\ghost-tv")));
        let relative = |name: &str| (name == "LOCALAPPDATA").then(|| OsString::from(r"AppData\Local"));
        assert_eq!(Env { var: &relative, temp: Path::new(r"C:\Temp") }.owned(Layout::Windows, Kind::Data), None);
    }

    #[test]
    fn windows_keeps_settings_roaming_and_the_rest_on_the_machine() {
        let roaming = PathBuf::from(r"C:\Users\A\AppData\Roaming");
        let local = PathBuf::from(r"C:\Users\A\AppData\Local");
        let vars = [("APPDATA", r"C:\Users\A\AppData\Roaming"), ("LOCALAPPDATA", r"C:\Users\A\AppData\Local"), ("XDG_CONFIG_HOME", "/c"), ("HOME", "/home/a")];
        let app = local.join("ghost-tv");
        assert_eq!(dirs(Layout::Windows, &vars), [roaming.join("ghost-tv"), app.clone(), app.clone(), app.join("cache"), app.join("run")]);
    }

    #[test]
    fn windows_falls_back_to_the_profile_then_to_the_temp_folder() {
        let profile = PathBuf::from(r"C:\Users\A");
        let local = profile.join("AppData").join("Local").join("ghost-tv");
        let from_profile = dirs(Layout::Windows, &[("USERPROFILE", r"C:\Users\A"), ("APPDATA", ""), ("LOCALAPPDATA", "")]);
        assert_eq!(from_profile, [profile.join("AppData").join("Roaming").join("ghost-tv"), local.clone(), local.clone(), local.join("cache"), local.join("run")]);
        let temp = PathBuf::from("/tmp").join("ghost-tv");
        assert_eq!(dirs(Layout::Windows, &[]), [temp.clone(), temp.clone(), temp.clone(), temp.join("cache"), temp.join("run")]);
    }

    #[test]
    fn secrets_on_windows_stay_under_the_local_profile() {
        let [.., run] = dirs(Layout::Windows, &[("LOCALAPPDATA", r"C:\Users\A\AppData\Local"), ("TEMP", r"C:\Temp"), ("XDG_RUNTIME_DIR", r"C:\Shared")]);
        assert!(run.starts_with(r"C:\Users\A\AppData\Local"), "{}", run.display());
    }

    #[test]
    fn home_is_the_profile_on_windows() {
        let var = |name: &str| match name {
            "HOME" => Some(OsString::from("/home/a")),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\A")),
            _ => None,
        };
        let env = Env { var: &var, temp: Path::new("/tmp") };
        assert_eq!(env.home(Layout::Xdg), Some(PathBuf::from("/home/a")));
        assert_eq!(env.home(Layout::Windows), Some(PathBuf::from(r"C:\Users\A")));
    }
}
