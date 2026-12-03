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

    /// The folder for `kind` under `layout`.
    pub fn dir(&self, layout: Layout, kind: Kind) -> PathBuf {
        match layout {
            Layout::Xdg => self.xdg(kind),
            Layout::Windows => self.windows(kind),
        }
    }

    fn xdg(&self, kind: Kind) -> PathBuf {
        let (var, fallback) = match kind {
            Kind::Config => ("XDG_CONFIG_HOME", ".config"),
            Kind::State => ("XDG_STATE_HOME", ".local/state"),
            Kind::Data => ("XDG_DATA_HOME", ".local/share"),
            Kind::Cache => ("XDG_CACHE_HOME", ".cache"),
            // No folder of ghost-tv's own: its files there carry its name.
            Kind::Run => return (self.var)("XDG_RUNTIME_DIR").map_or_else(|| self.temp.to_path_buf(), PathBuf::from),
        };
        // The cache base is taken as given; the others must be absolute, as the XDG spec asks.
        let named = (self.var)(var).map(PathBuf::from).filter(|p| kind == Kind::Cache || p.is_absolute());
        let base = named.or_else(|| (self.var)("HOME").map(|home| PathBuf::from(home).join(fallback)));
        base.unwrap_or_else(|| self.temp.to_path_buf()).join(APP)
    }

    fn windows(&self, kind: Kind) -> PathBuf {
        let (var, fallback) = match kind {
            Kind::Config => ("APPDATA", "Roaming"),
            Kind::State | Kind::Data | Kind::Cache | Kind::Run => ("LOCALAPPDATA", "Local"),
        };
        let base = self.path(var).or_else(|| self.path("USERPROFILE").map(|profile| profile.join("AppData").join(fallback)));
        let app = base.unwrap_or_else(|| self.temp.to_path_buf()).join(APP);
        match kind {
            Kind::Config | Kind::State | Kind::Data => app,
            Kind::Cache => app.join("cache"),
            Kind::Run => app.join("run"),
        }
    }

    /// The person's home folder, if the environment names one.
    pub fn home(&self, layout: Layout) -> Option<PathBuf> {
        match layout {
            Layout::Xdg => (self.var)("HOME").map(PathBuf::from),
            Layout::Windows => self.path("USERPROFILE"),
        }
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
