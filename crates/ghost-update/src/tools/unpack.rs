//! Unpacks a tool's zip. Only after its SHA-256 matched the signed list, and even then as if it
//! were hostile: every name must stay inside the folder (no absolute paths, `..`, drive letters
//! or backslashes), no device or other special files, nothing named like the files ghost-tv
//! keeps in a version's folder (its marker and lock), and for Windows no reserved device names
//! (`CON`, `NUL`, `COM1`…) or names ending in a dot or space. Links only on Unix, each pointing
//! down from its own folder (Streamlink's Python needs its `python` link); they are created after
//! every file, so no file is written through one, and a link may be made through an earlier link,
//! but every target only descends, so none can lead out of the folder. Nothing is written over an
//! existing file (the zip reader also keeps only one entry per name); at most [`Limits`] files and
//! bytes. Files are owner-only, and executable only where the zip says so or for the program
//! itself. Zip has no hard links.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use ghost_sys::managed::safe_relative;

use crate::error::UpdateError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub files: usize,
    pub bytes: u64,
    pub file_bytes: u64,
    /// Refuse names Windows can't hold: for a Windows target.
    pub windows_names: bool,
}

/// Streamlink's Linux build is about 4,800 files and 122 MB unpacked; yt-dlp's about 180 and
/// 100 MB.
pub const LIMITS: Limits = Limits { files: 20_000, bytes: 1 << 30, file_bytes: 512 << 20, windows_names: cfg!(windows) };

/// Names the app writes into a version's folder itself.
const RESERVED: [&str; 2] = [ghost_sys::managed::MARKER, ghost_sys::managed::LOCK];

/// A path part Windows treats as a device (`NUL`, `com1.txt`, `COM¹`), or trims (`a.`, `a `).
fn windows_reserved(part: &str) -> bool {
    if part.ends_with('.') || part.ends_with(' ') {
        return true;
    }
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || numbered.is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;

fn bad(detail: String) -> UpdateError {
    UpdateError::Archive { detail }
}

fn make_dirs(path: &Path) -> Result<(), UpdateError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path).map_err(|e| UpdateError::io("create", path, &e))
}

fn create_file(path: &Path, executable: bool) -> Result<std::fs::File, UpdateError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, if executable { 0o700 } else { 0o600 });
    #[cfg(not(unix))]
    let _ = executable;
    options.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => bad(format!("{} is in it twice", path.display())),
        _ => UpdateError::io("create", path, &e),
    })
}

/// Unpacks `archive` into `into`, which must not exist yet; `exe` must be a regular file in it.
/// On an error `into` may hold part of the zip: the caller removes it.
pub fn unpack(archive: &Path, into: &Path, exe: &str, limits: Limits) -> Result<(), UpdateError> {
    let file = std::fs::File::open(archive).map_err(|e| UpdateError::io("open", archive, &e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(e.to_string()))?;
    if zip.len() > limits.files {
        return Err(bad(format!("it has {} entries, more than {}", zip.len(), limits.files)));
    }
    ghost_sys::create_private_dir(into).map_err(|e| UpdateError::io("create", into, &e))?;
    let mut total: u64 = 0;
    let mut links: Vec<(PathBuf, String)> = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        let name = entry.name().map_err(|e| bad(e.to_string()))?.into_owned();
        let relative = name.strip_suffix('/').unwrap_or(&name);
        if !safe_relative(relative) {
            return Err(bad(format!("{name:?} would unpack outside the folder")));
        }
        let top = relative.split('/').next().unwrap_or_default();
        if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(top)) {
            return Err(bad(format!("{name:?} has the name of a file ghost-tv keeps beside the tool")));
        }
        if limits.windows_names && relative.split('/').any(windows_reserved) {
            return Err(bad(format!("{name:?} isn't a name Windows can hold")));
        }
        let mode = entry.unix_mode().unwrap_or(0);
        let kind = mode & S_IFMT;
        if kind != 0 && kind != S_IFREG && kind != S_IFDIR && kind != S_IFLNK {
            return Err(bad(format!("{name:?} is a device or another special file")));
        }
        let out = into.join(relative);
        if entry.is_symlink() {
            if !cfg!(unix) {
                return Err(bad(format!("{name:?} is a link")));
            }
            let mut target = String::new();
            entry.by_ref().take(1025).read_to_string(&mut target).map_err(|e| bad(format!("{name:?}: {e}")))?;
            if !safe_relative(&target) {
                return Err(bad(format!("{name:?} links to {target:?}, outside its folder")));
            }
            links.push((out, target));
            continue;
        }
        if entry.is_dir() {
            make_dirs(&out)?;
            continue;
        }
        if entry.size() > limits.file_bytes {
            return Err(bad(format!("{name:?} is larger than {} bytes", limits.file_bytes)));
        }
        if let Some(parent) = out.parent() {
            make_dirs(parent)?;
        }
        let executable = relative == exe || mode & 0o111 != 0;
        let mut file = create_file(&out, executable)?;
        let left = limits.file_bytes.min(limits.bytes - total);
        let mut buf = vec![0u8; 64 * 1024];
        let mut written: u64 = 0;
        let mut reader = entry.by_ref().take(left + 1);
        loop {
            let n = reader.read(&mut buf).map_err(|e| bad(format!("{name:?}: {e}")))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > left {
                return Err(bad(format!("it unpacks to more than {} bytes", limits.bytes.min(total + limits.file_bytes))));
            }
            file.write_all(buf.get(..n).unwrap_or_default()).map_err(|e| UpdateError::io("write", &out, &e))?;
        }
        total += written;
    }
    #[cfg(unix)]
    for (link, target) in &links {
        if let Some(parent) = link.parent() {
            make_dirs(parent)?;
        }
        std::os::unix::fs::symlink(target, link).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => bad(format!("{} is in it twice", link.display())),
            _ => UpdateError::io("link", link, &e),
        })?;
    }
    let program = into.join(exe);
    match std::fs::symlink_metadata(&program) {
        Ok(m) if m.is_file() => {}
        _ => return Err(bad(format!("it has no program {exe}"))),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).map_err(|e| UpdateError::io("make executable", &program, &e))?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    pub enum Item<'a> {
        File(&'a str, &'a [u8]),
        Exec(&'a str, &'a [u8]),
        Dir(&'a str),
        Link(&'a str, &'a str),
        Mode(&'a str, u32),
    }

    pub fn zip_of(items: &[Item]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut w = zip::ZipWriter::new(&mut out);
        let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for item in items {
            match item {
                Item::File(name, bytes) => {
                    w.start_file(*name, stored.unix_permissions(0o644)).unwrap();
                    w.write_all(bytes).unwrap();
                }
                Item::Exec(name, bytes) => {
                    w.start_file(*name, stored.unix_permissions(0o755)).unwrap();
                    w.write_all(bytes).unwrap();
                }
                Item::Dir(name) => w.add_directory(*name, stored).unwrap(),
                Item::Link(name, target) => w.add_symlink(*name, *target, stored).unwrap(),
                Item::Mode(name, _) => {
                    w.start_file(*name, stored.unix_permissions(0o644)).unwrap();
                    w.write_all(b"x").unwrap();
                }
            }
        }
        w.finish().unwrap();
        let mut bytes = out.into_inner();
        for item in items {
            if let Item::Mode(name, mode) = item {
                set_mode(&mut bytes, name, *mode);
            }
        }
        bytes
    }

    /// Rewrites an entry's Unix mode in the central directory (the writer only sets permissions),
    /// marking it made on Unix, as the writer on Windows doesn't.
    fn set_mode(zip: &mut [u8], name: &str, mode: u32) {
        let mut i = 0;
        while i + 46 <= zip.len() {
            if zip[i..i + 4] == [0x50, 0x4b, 0x01, 0x02] {
                let len = usize::from(u16::from_le_bytes([zip[i + 28], zip[i + 29]]));
                if zip.get(i + 46..i + 46 + len) == Some(name.as_bytes()) {
                    let attrs = (mode << 16).to_le_bytes();
                    zip[i + 38..i + 42].copy_from_slice(&attrs);
                    zip[i + 5] = 3;
                    return;
                }
            }
            i += 1;
        }
        panic!("{name} isn't in the zip");
    }

    fn try_unpack(items: &[Item], exe: &str, limits: Limits) -> (tempfile::TempDir, Result<(), UpdateError>) {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        std::fs::write(&archive, zip_of(items)).unwrap();
        let result = unpack(&archive, &dir.path().join("out"), exe, limits);
        (dir, result)
    }

    #[test]
    fn unpacks_a_tool_with_its_program_executable() {
        let (dir, result) = try_unpack(&[Item::Exec("yt-dlp_linux", b"elf"), Item::Dir("_internal/"), Item::File("_internal/lib.so", b"so")], "yt-dlp_linux", LIMITS);
        result.unwrap();
        let out = dir.path().join("out");
        assert_eq!(std::fs::read(out.join("_internal/lib.so")).unwrap(), b"so");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &str| std::fs::metadata(out.join(p)).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode("yt-dlp_linux"), mode("_internal/lib.so"), mode("_internal"), mode("")), (0o700, 0o600, 0o700, 0o700), "owner-only");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_inside_their_folder_are_kept() {
        let items = [Item::Exec("AppRun", b"#!/bin/sh"), Item::Exec("usr/bin/python3.15", b"elf"), Item::Link("usr/bin/python", "python3.15"), Item::Link(".DirIcon", "usr/share/icon.svg")];
        let (dir, result) = try_unpack(&items, "AppRun", LIMITS);
        result.unwrap();
        let link = dir.path().join("out/usr/bin/python");
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("python3.15"));
        assert_eq!(std::fs::read(&link).unwrap(), b"elf");
    }

    #[test]
    fn refuses_hostile_archives() {
        let tiny = Limits { files: 3, bytes: 100, file_bytes: 60, windows_names: false };
        let big = vec![0u8; 61];
        let half = vec![0u8; 55];
        let cases: Vec<(&str, Vec<Item>, Limits)> = vec![
            ("parent dir", vec![Item::Exec("x", b"x"), Item::File("../evil", b"x")], LIMITS),
            ("deep parent dir", vec![Item::Exec("x", b"x"), Item::File("a/../../evil", b"x")], LIMITS),
            ("absolute", vec![Item::Exec("x", b"x"), Item::File("/tmp/evil", b"x")], LIMITS),
            ("drive letter", vec![Item::Exec("x", b"x"), Item::File("C:/evil", b"x")], LIMITS),
            ("backslash", vec![Item::Exec("x", b"x"), Item::File("a\\..\\..\\evil", b"x")], LIMITS),
            ("link out", vec![Item::Exec("x", b"x"), Item::Link("l", "../../etc/passwd")], LIMITS),
            ("absolute link", vec![Item::Exec("x", b"x"), Item::Link("l", "/etc/passwd")], LIMITS),
            ("write through a link", vec![Item::Exec("x", b"x"), Item::Link("d", "e"), Item::File("d/f", b"x")], LIMITS),
            ("device", vec![Item::Exec("x", b"x"), Item::Mode("dev", 0o020_644)], LIMITS),
            ("fifo", vec![Item::Exec("x", b"x"), Item::Mode("fifo", 0o010_644)], LIMITS),
            ("too many files", vec![Item::Exec("x", b"x"), Item::File("a", b"1"), Item::File("b", b"2"), Item::File("c", b"3")], tiny),
            ("one file too large", vec![Item::Exec("x", b"x"), Item::File("a", &big)], tiny),
            ("too large in all", vec![Item::Exec("x", b"x"), Item::File("a", &half), Item::File("b", &half)], tiny),
            ("no program", vec![Item::File("readme", b"x")], LIMITS),
            ("program is a folder", vec![Item::Dir("x/"), Item::File("x/y", b"y")], LIMITS),
            ("program is a link", vec![Item::File("real", b"y"), Item::Link("x", "real")], LIMITS),
        ];
        for (name, items, limits) in cases {
            let (dir, result) = try_unpack(&items, "x", limits);
            assert!(matches!(result, Err(UpdateError::Archive { .. })), "{name}: {result:?}");
            assert!(!dir.path().join("evil").exists() && !Path::new("/tmp/evil").exists(), "{name}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), b"not a zip").unwrap();
        assert!(matches!(unpack(&dir.path().join("a.zip"), &dir.path().join("out"), "x", LIMITS), Err(UpdateError::Archive { .. })));
    }

    #[test]
    fn an_entry_twice_unpacks_once() {
        let mut bytes = zip_of(&[Item::Exec("x", b"x"), Item::File("one", b"1"), Item::File("two", b"2")]);
        // The writer won't make one: rename "two" to "one" everywhere.
        for i in 0..bytes.len().saturating_sub(2) {
            if &bytes[i..i + 3] == b"two" {
                bytes[i..i + 3].copy_from_slice(b"one");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), bytes).unwrap();
        let result = unpack(&dir.path().join("a.zip"), &dir.path().join("out"), "x", LIMITS);
        // The reader keeps one entry per name, so nothing is written over another.
        result.unwrap();
        assert_eq!(std::fs::read(dir.path().join("out/one")).unwrap(), b"2");
        assert_eq!(std::fs::read_dir(dir.path().join("out")).unwrap().count(), 2);
    }

    #[test]
    fn a_zip_bomb_stops_at_the_limit() {
        // 64 MiB of zeros compresses to about 64 KiB.
        let zeros = vec![0u8; 64 << 20];
        let (_dir, result) = try_unpack(&[Item::Exec("x", b"x"), Item::File("bomb", &zeros)], "x", Limits { files: 10, bytes: 1 << 20, file_bytes: 1 << 20, windows_names: false });
        assert!(matches!(result, Err(UpdateError::Archive { .. })), "{result:?}");
    }

    #[test]
    fn never_into_an_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), zip_of(&[Item::Exec("x", b"x")])).unwrap();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        assert!(unpack(&dir.path().join("a.zip"), &dir.path().join("out"), "x", LIMITS).is_err());
    }

    #[test]
    fn names_the_app_keeps_beside_a_tool_are_refused() {
        for items in [
            vec![Item::Exec("x", b"#!/bin/sh"), Item::Link(".lock", "x")],
            vec![Item::Exec("x", b"#!/bin/sh"), Item::Link(".ghost-tv-tool", "x")],
            vec![Item::Exec("x", b"#!/bin/sh"), Item::File(".ghost-tv-tool", b"ghost-tv tool 1")],
            vec![Item::Exec("x", b"#!/bin/sh"), Item::File(".LOCK", b"")],
        ] {
            let (dir, result) = try_unpack(&items, "x", LIMITS);
            assert!(matches!(&result, Err(UpdateError::Archive { detail }) if detail.contains("ghost-tv keeps")), "{result:?}");
            assert_eq!(std::fs::read(dir.path().join("out/x")).unwrap(), b"#!/bin/sh", "the program is untouched");
        }
        let (_dir, nested) = try_unpack(&[Item::Exec("x", b"x"), Item::File("sub/.lock", b"")], "x", LIMITS);
        nested.unwrap();
    }

    #[test]
    fn names_windows_cannot_hold_are_refused_for_windows() {
        let windows = Limits { windows_names: true, ..LIMITS };
        for name in ["NUL", "nul.txt", "a/CON", "COM1", "lpt9.dll", "aux.tar.gz", "a.", "b /c", "conin$", "COM¹", "com².txt", "LPT³", "lpt¹.dll"] {
            let (_dir, result) = try_unpack(&[Item::Exec("x.exe", b"MZ"), Item::File(name, b"1")], "x.exe", windows);
            assert!(matches!(&result, Err(UpdateError::Archive { detail }) if detail.contains("Windows")), "{name}: {result:?}");
        }
        for name in ["console.txt", "COM10", "nullable", "com.txt", "a.b", "COM⁴", "COM0"] {
            let (_dir, result) = try_unpack(&[Item::Exec("x.exe", b"MZ"), Item::File(name, b"1")], "x.exe", windows);
            assert!(result.is_ok(), "{name}: {result:?}");
        }
        let (_dir, linux) = try_unpack(&[Item::Exec("x", b"x"), Item::File("aux.c", b"1")], "x", Limits { windows_names: false, ..LIMITS });
        linux.unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_through_a_link_stays_inside() {
        let items = [Item::Exec("x", b"x"), Item::Dir("e/"), Item::Link("d", "e"), Item::Link("d/l", "f")];
        let (dir, result) = try_unpack(&items, "x", LIMITS);
        result.unwrap();
        assert_eq!(std::fs::read_link(dir.path().join("out/e/l")).unwrap(), Path::new("f"), "made through d, inside e");
    }
}
