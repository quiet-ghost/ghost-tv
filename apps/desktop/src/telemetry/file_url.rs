//! `node --import` takes a module specifier. A Unix path is one; on Windows `C:\…` reads as a
//! URL with the scheme `c:`, so Node wants a `file:` URL there.

use std::ffi::OsString;
use std::path::Path;

/// `path` as `node --import` takes it on this system.
pub fn import_specifier(path: &Path) -> OsString {
    match path.to_str().and_then(windows_file_url) {
        Some(url) if cfg!(windows) => url.into(),
        _ => path.into(),
    }
}

/// A `file:` URL for an absolute Windows path (`C:\a b\x.js` → `file:///C:/a%20b/x.js`,
/// `\\host\share\x.js` → `file://host/share/x.js`); `None` for anything else.
pub fn windows_file_url(path: &str) -> Option<String> {
    // The verbatim forms std returns from `canonicalize`.
    let (path, unc) = match path.strip_prefix(r"\\?\UNC\") {
        Some(rest) => (rest, true),
        None => match path.strip_prefix(r"\\?\") {
            Some(rest) => (rest, false),
            None => path.strip_prefix(r"\\").map_or((path, false), |rest| (rest, true)),
        },
    };
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/');
    if unc == drive || path.is_empty() {
        return None;
    }
    let mut url = String::from(if unc { "file://" } else { "file:///" });
    for (at, &byte) in bytes.iter().enumerate() {
        match byte {
            b'\\' => url.push('/'),
            // The drive's colon stays; any other is escaped with the rest.
            b':' if !unc && at == 1 => url.push(':'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => url.push(char::from(byte)),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_path_becomes_a_file_url() {
        assert_eq!(windows_file_url(r"C:\Users\A\ghost-tv\instrument.js").as_deref(), Some("file:///C:/Users/A/ghost-tv/instrument.js"));
        assert_eq!(windows_file_url("D:/a/ghost-tv/apps/desktop/../../sidecars/dist/instrument.js").as_deref(), Some("file:///D:/a/ghost-tv/apps/desktop/../../sidecars/dist/instrument.js"));
        assert_eq!(windows_file_url(r"\\?\C:\x\instrument.js").as_deref(), Some("file:///C:/x/instrument.js"));
    }

    #[test]
    fn spaces_and_other_characters_are_escaped() {
        assert_eq!(windows_file_url(r"C:\Program Files\a#b%c?d\é.js").as_deref(), Some("file:///C:/Program%20Files/a%23b%25c%3Fd/%C3%A9.js"));
        assert_eq!(windows_file_url(r"C:\a:b.js").as_deref(), Some("file:///C:/a%3Ab.js"), "only the drive's colon stays");
    }

    #[test]
    fn a_network_path_keeps_its_host() {
        assert_eq!(windows_file_url(r"\\server\share\dist\instrument.js").as_deref(), Some("file://server/share/dist/instrument.js"));
        assert_eq!(windows_file_url(r"\\?\UNC\server\share\x.js").as_deref(), Some("file://server/share/x.js"));
    }

    #[test]
    fn anything_else_is_left_alone() {
        for path in ["", "instrument.js", r"dist\instrument.js", "/usr/lib/ghost-tv/instrument.js", "C:instrument.js", r"\\"] {
            assert_eq!(windows_file_url(path), None, "{path}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_the_path_is_the_specifier() {
        assert_eq!(import_specifier(Path::new("/usr/lib/ghost-tv/instrument.js")), OsString::from("/usr/lib/ghost-tv/instrument.js"));
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_the_specifier_is_a_file_url() {
        assert_eq!(import_specifier(Path::new(r"C:\ghost-tv\instrument.js")), OsString::from("file:///C:/ghost-tv/instrument.js"));
    }
}
