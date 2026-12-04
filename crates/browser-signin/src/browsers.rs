//! The browsers installed for this user and their profiles, for "Import from <browser>": the
//! Chromium family (Helium, Chrome, Chromium, Brave, Vivaldi, Edge, Opera) and Firefox's
//! (Firefox, LibreWolf, Zen, Floorp, Waterfox), in their usual folders, Flatpak's
//! (`~/.var/app/<id>/…`) and Snap's on Linux, `%LOCALAPPDATA%` and `%APPDATA%` on Windows.
//! Finding them reads only each browser's profile list
//! (`Local State`, `profiles.ini`) and whether a profile has a cookie database; the cookies are
//! read by the worker, once, when the person picks a profile.

use std::path::{Path, PathBuf};

/// How a browser keeps its cookies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// `<profile>/Cookies` (or `Network/Cookies`), values encrypted with a key in the keyring.
    Chromium,
    /// `<profile>/cookies.sqlite`, values in the clear.
    Firefox,
}

impl Engine {
    pub fn wire(self) -> &'static str {
        match self {
            Engine::Chromium => "chromium",
            Engine::Firefox => "firefox",
        }
    }
}

/// How far an import (the worker reading a profile's session) has come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportWait {
    /// Reading the profile's cookies.
    #[default]
    Reading,
    /// Waiting on the keyring's unlock prompt for the browser's cookie key (the worker gives up
    /// after a minute).
    Keyring,
}

/// Where a browser's folder is. Paths are `/`-separated and joined part by part.
#[derive(Clone, Copy)]
enum Root {
    /// Under `$XDG_CONFIG_HOME` (`~/.config`).
    Config(&'static str),
    /// Under the home folder.
    Home(&'static str),
    /// Under `%LOCALAPPDATA%` (Windows).
    Local(&'static str),
    /// Under `%APPDATA%` (Windows).
    Roaming(&'static str),
}

/// The folders browsers keep their profiles under; a root whose folder is unknown is skipped.
#[derive(Clone, Debug, Default)]
pub struct Folders {
    pub home: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub local: Option<PathBuf>,
    pub roaming: Option<PathBuf>,
}

struct Kind {
    name: &'static str,
    engine: Engine,
    roots: &'static [Root],
    /// The Secret Service `application` names Chromium keeps its cookie key under ("<Name> Safe
    /// Storage"), in the order to try. Empty for Firefox.
    keyring: &'static [&'static str],
}

use Root::{Config, Home, Local, Roaming};

/// The browsers looked for, in the order the chooser lists them.
const KINDS: &[Kind] = &[
    Kind {
        name: "Helium",
        engine: Engine::Chromium,
        // Its Windows folder is assumed to follow Chromium's layout (not checked on a real install).
        roots: &[Config("net.imput.helium"), Home(".var/app/net.imput.helium/config/net.imput.helium"), Local("imput/Helium/User Data")],
        // Helium keeps its key as "Chromium Safe Storage" (checked with Helium on Chromium 158).
        keyring: &["chromium", "helium"],
    },
    Kind {
        name: "Google Chrome",
        engine: Engine::Chromium,
        roots: &[Config("google-chrome"), Home(".var/app/com.google.Chrome/config/google-chrome"), Local("Google/Chrome/User Data")],
        keyring: &["chrome"],
    },
    Kind { name: "Chrome Beta", engine: Engine::Chromium, roots: &[Config("google-chrome-beta"), Local("Google/Chrome Beta/User Data")], keyring: &["chrome"] },
    Kind { name: "Chrome Dev", engine: Engine::Chromium, roots: &[Config("google-chrome-unstable"), Local("Google/Chrome Dev/User Data")], keyring: &["chrome"] },
    Kind {
        name: "Chromium",
        engine: Engine::Chromium,
        roots: &[
            Config("chromium"),
            Home(".var/app/org.chromium.Chromium/config/chromium"),
            Home(".var/app/io.github.ungoogled_software.ungoogled_chromium/config/chromium"),
            Home("snap/chromium/common/chromium"),
            Local("Chromium/User Data"),
        ],
        keyring: &["chromium"],
    },
    Kind {
        name: "Brave",
        engine: Engine::Chromium,
        roots: &[
            Config("BraveSoftware/Brave-Browser"),
            Home(".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser"),
            Local("BraveSoftware/Brave-Browser/User Data"),
        ],
        keyring: &["brave"],
    },
    Kind { name: "Brave Beta", engine: Engine::Chromium, roots: &[Config("BraveSoftware/Brave-Browser-Beta"), Local("BraveSoftware/Brave-Browser-Beta/User Data")], keyring: &["brave"] },
    Kind { name: "Brave Nightly", engine: Engine::Chromium, roots: &[Config("BraveSoftware/Brave-Browser-Nightly"), Local("BraveSoftware/Brave-Browser-Nightly/User Data")], keyring: &["brave"] },
    Kind {
        name: "Vivaldi",
        engine: Engine::Chromium,
        roots: &[Config("vivaldi"), Config("vivaldi-snapshot"), Home(".var/app/com.vivaldi.Vivaldi/config/vivaldi"), Local("Vivaldi/User Data")],
        // Vivaldi uses Chrome's entry on Linux (as yt-dlp's table has it).
        keyring: &["chrome", "vivaldi"],
    },
    Kind {
        name: "Microsoft Edge",
        engine: Engine::Chromium,
        roots: &[
            Config("microsoft-edge"),
            Config("microsoft-edge-beta"),
            Config("microsoft-edge-dev"),
            Home(".var/app/com.microsoft.Edge/config/microsoft-edge"),
            Local("Microsoft/Edge/User Data"),
            Local("Microsoft/Edge Beta/User Data"),
            Local("Microsoft/Edge Dev/User Data"),
        ],
        keyring: &["chromium", "microsoft-edge"],
    },
    Kind {
        name: "Opera",
        engine: Engine::Chromium,
        roots: &[
            Config("opera"),
            Config("opera-beta"),
            Config("opera-developer"),
            Home(".var/app/com.opera.Opera/config/opera"),
            Roaming("Opera Software/Opera Stable"),
            Roaming("Opera Software/Opera Beta"),
            Roaming("Opera Software/Opera Developer"),
        ],
        keyring: &["chromium", "opera"],
    },
    Kind {
        name: "Firefox",
        engine: Engine::Firefox,
        roots: &[
            Home(".mozilla/firefox"),
            Config("mozilla/firefox"),
            Home(".var/app/org.mozilla.firefox/.mozilla/firefox"),
            Home(".var/app/org.mozilla.firefox/config/mozilla/firefox"),
            Home("snap/firefox/common/.mozilla/firefox"),
            Roaming("Mozilla/Firefox"),
        ],
        keyring: &[],
    },
    Kind {
        name: "LibreWolf",
        engine: Engine::Firefox,
        roots: &[Home(".librewolf"), Config("librewolf/librewolf"), Home(".var/app/io.gitlab.librewolf-community/.librewolf"), Roaming("librewolf")],
        keyring: &[],
    },
    Kind { name: "Zen", engine: Engine::Firefox, roots: &[Home(".zen"), Config("zen"), Home(".var/app/app.zen_browser.zen/.zen"), Roaming("zen")], keyring: &[] },
    Kind { name: "Floorp", engine: Engine::Firefox, roots: &[Home(".floorp"), Home(".var/app/one.ablaze.floorp/.floorp"), Roaming("Floorp")], keyring: &[] },
    Kind { name: "Waterfox", engine: Engine::Firefox, roots: &[Home(".waterfox"), Roaming("Waterfox")], keyring: &[] },
];

/// A browser profile with a cookie database.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub browser: &'static str,
    /// The profile's own name ("You", "Work", "default-release").
    pub name: String,
    pub engine: Engine,
    /// The profile's folder (the one holding the cookie database).
    pub dir: PathBuf,
    /// Keyring names to try for its cookie key (Chromium).
    pub keyring: &'static [&'static str],
    /// The browser has more than one profile, so the label names this one.
    pub one_of_many: bool,
}

impl Profile {
    /// "Helium" alone, or "Helium — Work" when Helium has several profiles.
    pub fn label(&self) -> String {
        if self.one_of_many { format!("{} \u{2014} {}", self.browser, self.name) } else { self.browser.to_owned() }
    }

    /// A sample for scenes and tests (nothing on disk).
    pub fn sample(browser: &'static str, name: &str, engine: Engine, one_of_many: bool) -> Self {
        Self { browser, name: name.to_owned(), engine, dir: PathBuf::from("/nonexistent"), keyring: &[], one_of_many }
    }
}

/// The profiles on this machine: under `$HOME` and `$XDG_CONFIG_HOME` on Unix, `%LOCALAPPDATA%`
/// and `%APPDATA%` on Windows. Blocking file reads: call it off the UI thread.
pub fn detect() -> Vec<Profile> {
    detect_in_folders(&this_users_folders())
}

#[cfg(not(windows))]
fn this_users_folders() -> Folders {
    let Some(home) = ghost_sys::dirs::home() else { return Folders::default() };
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
    Folders { home: Some(home), config: Some(config), ..Folders::default() }
}

/// The browsers' own folders, not ghost-tv's (`ghost_sys::dirs`), so the variables as set.
#[cfg(windows)]
fn this_users_folders() -> Folders {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    Folders { local: var("LOCALAPPDATA"), roaming: var("APPDATA"), ..Folders::default() }
}

pub fn detect_in(home: &Path, config: &Path) -> Vec<Profile> {
    detect_in_folders(&Folders { home: Some(home.to_path_buf()), config: Some(config.to_path_buf()), ..Folders::default() })
}

/// `base` joined with the `/`-separated `rel`, part by part (so it's a native path on Windows too).
fn under(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |dir, part| dir.join(part))
}

pub fn detect_in_folders(folders: &Folders) -> Vec<Profile> {
    let mut out: Vec<Profile> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for kind in KINDS {
        let start = out.len();
        for root in kind.roots {
            let (base, rel) = match *root {
                Config(rel) => (&folders.config, rel),
                Home(rel) => (&folders.home, rel),
                Local(rel) => (&folders.local, rel),
                Roaming(rel) => (&folders.roaming, rel),
            };
            let Some(base) = base else { continue };
            let dir = under(base, rel);
            // `XDG_CONFIG_HOME` can be ~/.config, and Flatpak folders can be links: a folder
            // lists once.
            let real = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if !real.is_dir() || seen.contains(&real) {
                continue;
            }
            seen.push(real);
            let found = match kind.engine {
                Engine::Chromium => chromium_profiles(&dir),
                Engine::Firefox => firefox_profiles(&dir),
            };
            out.extend(found.into_iter().map(|(name, dir)| Profile {
                browser: kind.name,
                name,
                engine: kind.engine,
                dir,
                keyring: kind.keyring,
                one_of_many: false,
            }));
        }
        let many = out.len() - start > 1;
        for p in &mut out[start..] {
            p.one_of_many = many;
        }
    }
    out
}

/// A Chromium profile folder's cookie database (newer builds keep it under `Network/`).
fn chromium_cookies(profile: &Path) -> Option<PathBuf> {
    [profile.join("Network").join("Cookies"), profile.join("Cookies")].into_iter().find(|p| p.is_file())
}

/// A Chromium user-data folder's profiles: `Local State`'s list (folder → name), in its order,
/// else `Default` and `Profile N` as found. Opera keeps its one profile in the folder itself.
fn chromium_profiles(root: &Path) -> Vec<(String, PathBuf)> {
    if chromium_cookies(root).is_some() {
        return vec![("Default".to_owned(), root.to_path_buf())];
    }
    let listed = std::fs::read_to_string(root.join("Local State")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let cache = listed.as_ref().and_then(|v| v.pointer("/profile/info_cache")).and_then(serde_json::Value::as_object);
    let mut dirs: Vec<String> = match cache {
        Some(cache) => {
            let order: Vec<String> = listed
                .as_ref()
                .and_then(|v| v.pointer("/profile/profiles_order"))
                .and_then(serde_json::Value::as_array)
                .map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            let mut dirs: Vec<String> = order.into_iter().filter(|d| cache.contains_key(d)).collect();
            let mut rest: Vec<String> = cache.keys().filter(|d| !dirs.contains(d)).cloned().collect();
            rest.sort();
            dirs.extend(rest);
            dirs
        }
        None => {
            let mut dirs: Vec<String> = std::fs::read_dir(root)
                .map(|it| it.filter_map(Result::ok).filter_map(|e| e.file_name().into_string().ok()).collect())
                .unwrap_or_default();
            dirs.retain(|d| d == "Default" || d.starts_with("Profile "));
            dirs.sort();
            dirs
        }
    };
    // A folder name from the file must stay a plain child of the root (on Windows, no `\` or
    // drive prefix either).
    dirs.retain(|d| !d.is_empty() && !d.chars().any(std::path::is_separator) && !(cfg!(windows) && d.contains(':')) && d != "." && d != "..");
    dirs.into_iter()
        .filter(|d| chromium_cookies(&root.join(d)).is_some())
        .map(|d| {
            let name = cache.and_then(|c| c.get(&d)).and_then(|p| p.get("name")).and_then(serde_json::Value::as_str).filter(|n| !n.trim().is_empty());
            (name.map_or_else(|| d.clone(), str::to_owned), root.join(&d))
        })
        .collect()
}

/// One `[ProfileN]` section of `profiles.ini`.
#[derive(Default)]
struct IniProfile {
    name: Option<String>,
    path: Option<String>,
    absolute: bool,
}

/// A Firefox folder's profiles from `profiles.ini` (`Name`, `Path`, `IsRelative`), those with a
/// cookie database.
fn firefox_profiles(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(ini) = std::fs::read_to_string(root.join("profiles.ini")) else { return Vec::new() };
    let mut sections: Vec<IniProfile> = Vec::new();
    let mut in_profile = false;
    for line in ini.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_profile = header.starts_with("Profile");
            if in_profile {
                sections.push(IniProfile::default());
            }
            continue;
        }
        let (Some(p), Some((key, value))) = (sections.last_mut().filter(|_| in_profile), line.split_once('=')) else { continue };
        let value = value.trim().to_owned();
        match key.trim() {
            "Name" => p.name = Some(value),
            "Path" => p.path = Some(value),
            "IsRelative" => p.absolute = value == "0",
            _ => {}
        }
    }
    sections
        .into_iter()
        .filter_map(|p| {
            let path = p.path?;
            let dir = if p.absolute { PathBuf::from(&path) } else { under(root, &path) };
            dir.join("cookies.sqlite").is_file().then(|| (p.name.unwrap_or(path), dir))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, b"").expect("write");
    }

    fn fake_home() -> PathBuf {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let home = std::env::temp_dir().join(format!("ghost-tv-browsers-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&home).expect("mkdir");
        home
    }

    #[test]
    fn finds_chromium_and_firefox_profiles_with_cookies_in_a_fake_home() {
        let home = fake_home();
        let config = home.join(".config");
        // Helium: three profiles listed, one without cookies yet, and a name that tries to leave.
        let helium = config.join("net.imput.helium");
        touch(&helium.join("Default/Cookies"));
        touch(&helium.join("Profile 2/Network/Cookies"));
        std::fs::create_dir_all(helium.join("Profile 3")).expect("mkdir");
        std::fs::write(
            helium.join("Local State"),
            r#"{"profile":{"info_cache":{"Default":{"name":"You"},"Profile 2":{"name":"Work"},"Profile 3":{"name":"Empty"},"../x":{"name":"Bad"}},"profiles_order":["Profile 2","Default"]}}"#,
        )
        .expect("write");
        // Brave in Flatpak, no Local State.
        touch(&home.join(".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser/Default/Cookies"));
        // Opera: the folder is the profile.
        touch(&config.join("opera/Cookies"));
        // Chrome installed but never run: nothing to list.
        std::fs::create_dir_all(config.join("google-chrome")).expect("mkdir");
        // Firefox: one relative profile with cookies, one absolute without.
        let ff = home.join(".mozilla/firefox");
        touch(&ff.join("abcd.default-release/cookies.sqlite"));
        std::fs::write(
            ff.join("profiles.ini"),
            "[Install4F96D1932A9F858E]\nDefault=abcd.default-release\n\n[Profile1]\nName=old\nIsRelative=0\nPath=/nonexistent/old\n\n[Profile0]\nName=default-release\nIsRelative=1\nPath=abcd.default-release\nDefault=1\n\n[General]\nVersion=2\n",
        )
        .expect("write");
        let found = detect_in(&home, &config);
        let labels: Vec<String> = found.iter().map(Profile::label).collect();
        assert_eq!(labels, ["Helium \u{2014} Work", "Helium \u{2014} You", "Brave", "Opera", "Firefox"]);
        assert_eq!(found[0].dir, helium.join("Profile 2"));
        assert_eq!(found[0].engine, Engine::Chromium);
        assert_eq!(found[0].keyring, ["chromium", "helium"]);
        assert_eq!(found[2].keyring, ["brave"]);
        assert_eq!(found[3].dir, config.join("opera"));
        assert_eq!(found[4].engine, Engine::Firefox);
        assert_eq!(found[4].dir, ff.join("abcd.default-release"));
        assert!(found[4].keyring.is_empty());
        std::fs::remove_dir_all(&home).expect("cleanup");
    }

    #[test]
    fn finds_profiles_under_windows_app_data_folders() {
        let home = fake_home();
        let (local, roaming) = (home.join("AppData").join("Local"), home.join("AppData").join("Roaming"));
        let chrome = local.join("Google").join("Chrome").join("User Data");
        touch(&chrome.join("Default").join("Network").join("Cookies"));
        touch(&chrome.join("Profile 1").join("Network").join("Cookies"));
        std::fs::write(
            chrome.join("Local State"),
            r#"{"os_crypt":{"encrypted_key":"x"},"profile":{"info_cache":{"Default":{"name":"Person 1"},"Profile 1":{"name":"Work"}}}}"#,
        )
        .expect("write");
        touch(&local.join("Microsoft").join("Edge").join("User Data").join("Default").join("Network").join("Cookies"));
        touch(&roaming.join("Opera Software").join("Opera Stable").join("Network").join("Cookies"));
        let firefox = roaming.join("Mozilla").join("Firefox");
        touch(&firefox.join("Profiles").join("abcd.default-release").join("cookies.sqlite"));
        std::fs::write(firefox.join("profiles.ini"), "[Profile0]\r\nName=default-release\r\nIsRelative=1\r\nPath=Profiles/abcd.default-release\r\n")
            .expect("write");
        let folders = Folders { local: Some(local.clone()), roaming: Some(roaming.clone()), ..Folders::default() };
        let found = detect_in_folders(&folders);
        let labels: Vec<String> = found.iter().map(Profile::label).collect();
        assert_eq!(labels, ["Google Chrome \u{2014} Person 1", "Google Chrome \u{2014} Work", "Microsoft Edge", "Opera", "Firefox"]);
        assert_eq!(found[1].dir, chrome.join("Profile 1"));
        assert_eq!(found[3].dir, roaming.join("Opera Software").join("Opera Stable"));
        assert_eq!(found[4].dir, firefox.join("Profiles").join("abcd.default-release"));
        // The Unix roots aren't looked at without a home folder, and vice versa.
        assert!(detect_in(&home, &home.join(".config")).is_empty());
        std::fs::remove_dir_all(&home).expect("cleanup");
    }

    #[test]
    fn an_empty_home_has_no_profiles() {
        let home = fake_home();
        assert!(detect_in(&home, &home.join(".config")).is_empty());
        std::fs::remove_dir_all(&home).expect("cleanup");
    }
}
