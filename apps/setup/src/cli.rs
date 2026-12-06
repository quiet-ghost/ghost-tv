//! What a run of the setup program was asked to do: its arguments, and whether it installs,
//! uninstalls or refuses to run.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use crate::payload::{self, Payload, PayloadError};
use crate::product::UNINSTALLER;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub uninstall: bool,
    pub silent: bool,
    pub launch: bool,
    pub remove_data: bool,
    pub dir: Option<PathBuf>,
    pub log: Option<PathBuf>,
    /// For CI: where a message box would ask, wait this many seconds and take the answer Enter gives
    /// (`question::Question::default_answer`; Cancel when ghost-tv is running), so the interactive
    /// path runs unattended.
    pub test_dialogs: Option<u64>,
}

pub const USAGE: &str = "Usage: ghost-tv-setup.exe [--silent] [--launch] [--dir <folder>] [--log <file>]; \
ghost-tv-uninstall.exe [--silent] [--remove-data] [--dir <folder>] [--log <file>]";

impl Args {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
        let mut a = Args::default();
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            match arg.to_string_lossy().as_ref() {
                "--uninstall" => a.uninstall = true,
                "--silent" | "/S" => a.silent = true,
                "--launch" => a.launch = true,
                "--remove-data" => a.remove_data = true,
                "--dir" => a.dir = Some(folder(it.next().ok_or("--dir needs a folder")?)?),
                "--log" => a.log = Some(it.next().map(PathBuf::from).ok_or("--log needs a file")?),
                "--test-dialogs" => {
                    let secs = it.next().and_then(|s| s.to_str().and_then(|s| s.parse().ok())).ok_or("--test-dialogs needs a number of seconds")?;
                    a.test_dialogs = Some(secs);
                }
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        if a.uninstall && a.launch {
            return Err("--launch is for installing".into());
        }
        Ok(a)
    }
}

/// A `--dir` value that names a folder the plain way: absolute (`C:\…` or `\\server\share\…`) and
/// below the drive or share, no device or `\\?\` namespace, no alternate stream (`:` past the
/// drive), no control characters, and no part Windows would read otherwise: `.`, `..`, a trailing
/// dot or space, a device name (`NUL`, `COM1`, `CONIN$`…). Where it may go is checked later
/// (`paths::refuse`).
pub fn folder(value: OsString) -> Result<PathBuf, String> {
    let text = value.to_string_lossy().into_owned();
    let bad = |why: &str| Err(format!("--dir {text:?} {why}"));
    let normal = text.replace('/', "\\");
    if normal.starts_with(r"\\?\") || normal.starts_with(r"\\.\") {
        return bad("is a device path; give a plain folder such as C:\\Apps\\ghost-tv");
    }
    let drive = normal.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && normal.get(1..3) == Some(":\\");
    let share = normal.starts_with(r"\\") && normal.get(2..).is_some_and(|rest| rest.split('\\').filter(|p| !p.is_empty()).count() >= 2);
    if !drive && !share {
        return bad("isn't a full path (start it with a drive, such as C:\\)");
    }
    // Past `C:` or `\\`: a `:` there names a stream, not a folder.
    if normal.get(2..).is_some_and(|rest| rest.contains(':')) {
        return bad("has a ':' in it");
    }
    if text.chars().any(char::is_control) {
        return bad("has a control character in it");
    }
    let below = if drive { &normal[3..] } else { normal[2..].splitn(3, '\\').nth(2).unwrap_or("") };
    let parts: Vec<&str> = below.split('\\').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return bad("is the top of a drive or share; give a folder in it, such as C:\\Apps\\ghost-tv");
    }
    for part in parts {
        if part == "." || part == ".." {
            return bad("has a '.' or '..' part; give the folder's full path");
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return bad(&format!("has a part ending in a dot or a space ({part:?}), which Windows drops"));
        }
        if part.chars().any(|ch| matches!(ch, '<' | '>' | '"' | '|' | '?' | '*')) {
            return bad(&format!("has a character Windows doesn't allow in a name ({part:?})"));
        }
        if ghost_update::folder::windows_name_problem(part) == Some("names a Windows device") {
            return bad(&format!("has a part that names a Windows device ({part:?}), not a folder"));
        }
    }
    Ok(PathBuf::from(text))
}

/// What a run does.
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Install(Payload),
    Uninstall,
    /// The setup file isn't whole; nothing may run.
    Damaged(String),
}

/// Install with a whole payload; uninstall only when asked by name (`ghost-tv-uninstall.exe`) or by
/// `--uninstall`. A setup whose payload is missing or damaged (cut short, added to, changed) never
/// falls back to uninstalling.
pub fn mode(exe: &Path, uninstall: bool, file: &mut (impl Read + Seek)) -> Mode {
    let by_name = eq_ignore_case(windows_name(exe), UNINSTALLER);
    if by_name || uninstall {
        return Mode::Uninstall;
    }
    match payload::locate(file) {
        Ok(Some(p)) => match payload::verify(file, &p) {
            Ok(()) => Mode::Install(p),
            Err(e) => Mode::Damaged(e.to_string()),
        },
        Ok(None) => Mode::Damaged(PayloadError::Truncated.to_string()),
        Err(e) => Mode::Damaged(e.to_string()),
    }
}

fn eq_ignore_case(name: &OsStr, expected: &str) -> bool {
    name.to_string_lossy().eq_ignore_ascii_case(expected)
}

/// The last part of `path` split at `\` or `/`, as Windows names a file (and on any system, so tests see it).
pub fn windows_name(path: &Path) -> &OsStr {
    let text = path.as_os_str();
    match text.to_str().and_then(|t| t.rsplit(['\\', '/']).next()) {
        Some(last) => OsStr::new(last),
        None => path.file_name().unwrap_or(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn arguments() {
        let a = parse(&["/S", "--dir", r"C:\x", "--log", "l.txt"]).unwrap();
        assert!(a.silent && !a.uninstall && a.dir == Some(PathBuf::from(r"C:\x")) && a.log == Some(PathBuf::from("l.txt")));
        let u = parse(&["--uninstall", "--silent", "--remove-data", "--test-dialogs", "5"]).unwrap();
        assert!(u.uninstall && u.silent && u.remove_data && u.test_dialogs == Some(5));
        assert!(parse(&["--dir"]).is_err());
        assert!(parse(&["--surprise"]).is_err());
        assert!(parse(&["--test-dialogs", "soon"]).is_err());
        assert!(parse(&["--uninstall", "--launch"]).is_err());
    }

    #[test]
    fn hostile_folders_are_refused() {
        for ok in [r"C:\Apps\ghost-tv", "D:/Apps", r"\\server\share\ghost-tv", r"C:\Apps\ghost.tv", r"C:\Apps\console", r"C:\Apps\com10"] {
            assert!(folder(ok.into()).is_ok(), "{ok}");
        }
        let said = |value: &str| folder(value.into()).unwrap_err();
        assert!(said(r"C:\").contains("top of a drive"));
        assert!(said("D:/").contains("top of a drive"));
        assert!(said(r"\\server\share\").contains("top of a drive or share"));
        assert!(said(r"C:\Apps.\ghost-tv").contains("ending in a dot or a space"));
        assert!(said(r"C:\Apps\ghost-tv ").contains("ending in a dot or a space"));
        assert!(said(r"C:\A\..\B").contains("'..'"));
        for device in [r"C:\NUL\ghost-tv", r"C:\Apps\com1", r"C:\Apps\CONIN$", "C:\\Apps\\lpt\u{b9}.x", r"\\server\share\aux"] {
            assert!(said(device).contains("names a Windows device"), "{device}");
        }
        assert!(said(r"C:\Apps\a?b").contains("doesn't allow"));
        for bad in ["Apps", r"..\Apps", r"\Apps", r"\\?\C:\Apps", r"\\.\PhysicalDrive0", r"C:\Apps:stream", "C:Apps", r"\\server", "C:\\A\nB", ""] {
            assert!(folder(bad.into()).is_err(), "{bad:?}");
        }
    }

    fn setup(zip: &[u8]) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let (s, z, o) = (dir.path().join("stub"), dir.path().join("zip"), dir.path().join("out"));
        std::fs::write(&s, b"MZ the program").unwrap();
        std::fs::write(&z, zip).unwrap();
        payload::append(&s, &z, &o).unwrap();
        std::fs::read(o).unwrap()
    }

    const SETUP: &str = r"C:\Users\A\Downloads\ghost-tv-0.1.0-windows-x86_64-setup.exe";

    #[test]
    fn a_whole_setup_installs() {
        let bytes = setup(b"the zip, a few hundred bytes long in a real one");
        assert!(matches!(mode(Path::new(SETUP), false, &mut Cursor::new(bytes)), Mode::Install(_)));
    }

    #[test]
    fn a_damaged_setup_never_uninstalls() {
        let bytes = setup(&[7u8; 300]);
        let truncated = bytes[..bytes.len() - 100].to_vec();
        let mut appended = bytes.clone();
        appended.extend_from_slice(b"12345");
        let mut flipped = bytes.clone();
        flipped[40] ^= 0x01;
        for (what, damaged) in [("truncated", truncated), ("appended to", appended), ("bit-flipped", flipped), ("a bare program", b"MZ".to_vec())] {
            let m = mode(Path::new(SETUP), false, &mut Cursor::new(damaged));
            assert!(matches!(m, Mode::Damaged(_)), "{what}: {m:?}");
        }
    }

    #[test]
    fn uninstalling_is_chosen_by_name_or_flag_only() {
        let program = b"MZ the program with no payload".to_vec();
        let installed = r"C:\Users\A\AppData\Local\Programs\ghost-tv\ghost-tv-uninstall.exe";
        assert_eq!(mode(Path::new(installed), false, &mut Cursor::new(program.clone())), Mode::Uninstall);
        assert_eq!(mode(Path::new(&installed.to_uppercase()), false, &mut Cursor::new(program.clone())), Mode::Uninstall, "any case");
        assert_eq!(mode(Path::new(SETUP), true, &mut Cursor::new(setup(b"zip"))), Mode::Uninstall, "--uninstall from the setup");
        assert!(matches!(mode(Path::new(r"C:\x\ghost-tv-uninstall (1).exe"), false, &mut Cursor::new(program)), Mode::Damaged(_)), "a renamed copy");
    }
}
