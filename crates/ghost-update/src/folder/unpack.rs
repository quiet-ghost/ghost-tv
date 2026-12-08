//! Unpacking the update zip, which is treated as hostile even after its hash matched: every name
//! must stay inside the folder it unpacks into and be one Windows holds as given.

use std::io::{Read, Seek};
use std::path::Path;

use crate::error::UpdateError;

/// Far above the install's ~200 MB: guards against a zip bomb.
pub(crate) const MAX_UNPACKED_BYTES: u64 = 4 << 30;
/// Far above the install's ~2,100 files: an archive of millions of tiny entries is refused too.
const MAX_ENTRIES: usize = 100_000;

/// Refuses entries outside `into` ([`entry_problem`]), links, more than [`MAX_ENTRIES`] entries or
/// [`MAX_UNPACKED_BYTES`] in all, and two entries whose names differ only in case (one would
/// overwrite the other on Windows).
pub fn extract(archive: &Path, into: &Path) -> Result<(), UpdateError> {
    let file = std::fs::File::open(archive).map_err(|e| UpdateError::io("open", archive, &e))?;
    extract_from(file, into)
}

/// [`extract`] from any zip reader: the Windows setup unpacks the same archive from inside itself.
pub fn extract_from(reader: impl Read + Seek, into: &Path) -> Result<(), UpdateError> {
    let bad = |detail: String| UpdateError::Archive { detail };
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| bad(e.to_string()))?;
    if zip.len() > MAX_ENTRIES {
        return Err(bad(format!("it has {} entries, more than {MAX_ENTRIES}", zip.len())));
    }
    std::fs::create_dir_all(into).map_err(|e| UpdateError::io("create", into, &e))?;
    let mut total: u64 = 0;
    let mut seen = std::collections::HashSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        let name = entry.name().map(|n| n.into_owned()).map_err(|e| bad(e.to_string()))?;
        if let Some(why) = entry_problem(&name) {
            return Err(bad(format!("{name:?} {why}")));
        }
        let Some(relative) = entry.enclosed_name() else {
            return Err(bad(format!("{name:?} would unpack outside the folder")));
        };
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(bad(format!("{name:?} differs from another entry only in case")));
        }
        if entry.is_symlink() {
            return Err(bad(format!("{name:?} is a link")));
        }
        let out = into.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| UpdateError::io("create", &out, &e))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| UpdateError::io("create", parent, &e))?;
        }
        let mut file = std::fs::File::create(&out).map_err(|e| UpdateError::io("create", &out, &e))?;
        let left = MAX_UNPACKED_BYTES - total;
        let copied = std::io::copy(&mut (&mut entry).take(left + 1), &mut file).map_err(|e| UpdateError::io("unpack", &out, &e))?;
        total += copied;
        if total > MAX_UNPACKED_BYTES {
            return Err(bad("it unpacks to more than 4 GiB".into()));
        }
    }
    Ok(())
}

/// What the archive's entries add up to unpacked, as its directory says (the unpack itself stops
/// at [`MAX_UNPACKED_BYTES`] whatever it says): for the free-space check before unpacking.
pub(crate) fn unpacked_size(archive: &Path) -> Result<u64, UpdateError> {
    let bad = |detail: String| UpdateError::Archive { detail };
    let file = std::fs::File::open(archive).map_err(|e| UpdateError::io("open", archive, &e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(e.to_string()))?;
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        total = total.saturating_add(zip.by_index(i).map_err(|e| bad(e.to_string()))?.size());
    }
    Ok(total.min(MAX_UNPACKED_BYTES))
}

/// Why an entry named `name` can't be unpacked, the same on every system: an absolute name (a
/// leading `/` or `\`, a drive), a `.` or `..` part, or a part Windows can't hold as given
/// ([`windows_name_problem`]: devices, streams, trailing dots).
pub fn entry_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("has no name");
    }
    if name.starts_with(['/', '\\']) {
        return Some("is an absolute path");
    }
    if name.split(['/', '\\']).any(|part| part == ".." || part == ".") {
        return Some("would unpack outside the folder");
    }
    windows_name_problem(name)
}

/// Why Windows can't create an entry named `name` (parts split at `/` or `\`) as given, if it
/// can't: a device name (`CON`, `NUL`, `COM1`, … with any extension), a part ending in a dot or a
/// space, or a character Windows doesn't allow in names (`:` names a stream or a drive; `<>"|?*`
/// and control characters).
pub fn windows_name_problem(name: &str) -> Option<&'static str> {
    // With the superscript digits Windows also reads as COM and LPT ports.
    const DEVICES: [&str; 31] = [
        "con", "prn", "aux", "nul", "conin$", "conout$", "clock$", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "com\u{b9}",
        "com\u{b2}", "com\u{b3}", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "lpt\u{b9}", "lpt\u{b2}", "lpt\u{b3}",
    ];
    for part in name.split(['/', '\\']).filter(|p| !p.is_empty()) {
        if part.chars().any(|c| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')) {
            return Some("has a character Windows doesn't allow in a name");
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Some("has a part ending in a dot or a space");
        }
        let stem = part.split('.').next().unwrap_or(part).trim_end().to_lowercase();
        if DEVICES.contains(&stem.as_str()) {
            return Some("names a Windows device");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    pub(crate) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut w = zip::ZipWriter::new(&mut out);
        for (name, bytes) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap();
        out.into_inner()
    }

    fn unpack(entries: &[(&str, &[u8])]) -> (tempfile::TempDir, Result<(), UpdateError>) {
        let dir = tempfile::tempdir().unwrap();
        let into = dir.path().join("a").join("staged");
        let result = extract_from(std::io::Cursor::new(zip_of(entries)), &into);
        (dir, result)
    }

    #[test]
    fn hostile_names_are_refused_and_nothing_lands_outside() {
        let hostile = [
            "../evil.exe",
            "..\\evil.exe",
            "lib/../../evil.exe",
            "lib\\..\\..\\evil.exe",
            "/etc/evil",
            "\\evil.exe",
            "\\\\server\\share\\evil.exe",
            "C:\\Windows\\evil.exe",
            "C:evil.exe",
            "D:/evil.exe",
            "ghost-tv.exe:stream",
            "ghost-tv.exe::$DATA",
            "\\\\?\\C:\\evil.exe",
            "./ghost-tv.exe",
            "lib/./x.dll",
            "tools/aux.txt",
            "CON",
            "x/LPT\u{b3}",
            "evil.",
            "evil /x",
            "tab\there",
        ];
        for name in hostile {
            let (dir, result) = unpack(&[("ghost-tv.exe", b"x"), (name, b"x")]);
            assert!(matches!(result, Err(UpdateError::Archive { .. })), "{name}: {result:?}");
            let escaped: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n != "a").collect();
            assert!(escaped.is_empty(), "{name} wrote {escaped:?}");
            assert!(!dir.path().join("a").join("evil.exe").exists(), "{name}");
        }
    }

    #[test]
    fn names_windows_cant_hold_are_refused() {
        let devices = ["CONIN$", "conout$.txt", "x/CLOCK$", "COM\u{b9}", "com\u{b2}.log", "lpt\u{b9}.dll", "NUL", "lpt1.dll", "x/com9", "a./b", "a /b", "q?.txt", "pipe|"];
        for name in devices {
            assert!(entry_problem(name).is_some(), "{name}");
        }
        for fine in ["auxiliary.txt", "console/x", "com10", "a.b/c.d", "con-figure", "conin", "clock", "com\u{b9}0", "lpt\u{b2}x", ".ghost-tv-install", "tools/yt-dlp/_internal/x.pyd", "a..b"] {
            assert_eq!(entry_problem(fine), None, "{fine}");
        }
        let (_dir, twins) = unpack(&[("tools/QJS.exe", b"x"), ("tools/qjs.exe", b"y")]);
        assert!(matches!(twins, Err(UpdateError::Archive { ref detail }) if detail.contains("only in case")), "{twins:?}");
    }

    #[test]
    fn links_and_bombs_are_refused() {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut w = zip::ZipWriter::new(&mut out);
        w.add_symlink("lib", "C:/Windows", zip::write::SimpleFileOptions::default()).unwrap();
        w.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let link = extract_from(std::io::Cursor::new(out.into_inner()), &dir.path().join("s"));
        assert!(matches!(link, Err(UpdateError::Archive { ref detail }) if detail.contains("link")), "{link:?}");

        let (dir, fine) = unpack(&[("ghost-tv.exe", b"exe"), ("lib/x.dll", b"dll")]);
        fine.unwrap();
        let zip = dir.path().join("u.zip");
        std::fs::write(&zip, zip_of(&[("a", &[0u8; 1000]), ("b", &[0u8; 24])])).unwrap();
        assert_eq!(unpacked_size(&zip).unwrap(), 1024);
    }
}
