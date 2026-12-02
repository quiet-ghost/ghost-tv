//! Where the service keeps `service.json`. Mirrors `ServiceLayout.dataDirectory` in
//! `apps/service/src/server/service-layout.ts`; the two must agree or the client cannot find its service.

use std::path::{Path, PathBuf};

const DATA_DIRECTORY: &str = "ghost-stream";

/// The platforms whose data-folder rules differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// The per-user data folder, from the environment the service would see.
pub fn data_directory(
    platform: Platform,
    env: impl Fn(&str) -> Option<String>,
    home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if platform == Platform::Windows {
        return match env("LOCALAPPDATA").map(PathBuf::from) {
            Some(local) if local.is_absolute() => Ok(local.join(DATA_DIRECTORY)),
            _ => Err("Could not find the Windows local application data folder (%LOCALAPPDATA%). Sign in to a normal Windows user session and start ghost-stream again.".into()),
        };
    }
    // The XDG specification ignores relative values.
    if platform == Platform::Linux
        && let Some(xdg) = env("XDG_DATA_HOME").map(PathBuf::from)
        && xdg.is_absolute()
    {
        return Ok(xdg.join(DATA_DIRECTORY));
    }
    let home = home.filter(|home| home.is_absolute()).ok_or_else(|| {
        "Could not find the home directory for application data. Set HOME and start ghost-stream again."
            .to_string()
    })?;
    Ok(match platform {
        Platform::MacOs => home
            .join("Library")
            .join("Application Support")
            .join(DATA_DIRECTORY),
        _ => home.join(".local").join("share").join(DATA_DIRECTORY),
    })
}

/// The data folder for this process.
pub fn current_data_directory() -> Result<PathBuf, String> {
    data_directory(
        Platform::current(),
        |key| std::env::var(key).ok(),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

pub fn registration_file(data: &Path) -> PathBuf {
    data.join("service.json")
}

/// Where a service started by this client writes its output.
pub fn service_log(data: &Path) -> PathBuf {
    data.join("service.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `path` (written Unix-style) made absolute on the host: `/data` alone has no drive on Windows.
    fn abs(path: &str) -> String {
        if cfg!(windows) {
            format!("C:{path}")
        } else {
            path.to_string()
        }
    }

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn follows_xdg_then_home_on_linux() {
        let home = Some(PathBuf::from(abs("/home/streamer")));
        assert_eq!(
            data_directory(
                Platform::Linux,
                env(&[("XDG_DATA_HOME", &abs("/data"))]),
                home.clone()
            ),
            Ok(PathBuf::from(abs("/data/ghost-stream")))
        );
        // Relative XDG values are ignored, as the specification requires.
        assert_eq!(
            data_directory(
                Platform::Linux,
                env(&[("XDG_DATA_HOME", "data")]),
                home.clone()
            ),
            Ok(PathBuf::from(abs(
                "/home/streamer/.local/share/ghost-stream"
            )))
        );
        assert!(data_directory(Platform::Linux, env(&[]), None).is_err());
    }

    #[test]
    fn uses_local_app_data_on_windows_and_application_support_on_macos() {
        assert!(data_directory(Platform::Windows, env(&[]), None).is_err());
        assert_eq!(
            data_directory(
                Platform::MacOs,
                env(&[("XDG_DATA_HOME", &abs("/ignored"))]),
                Some(abs("/Users/s").into())
            ),
            Ok(PathBuf::from(abs(
                "/Users/s/Library/Application Support/ghost-stream"
            )))
        );
    }
}
