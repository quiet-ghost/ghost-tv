//! What the install folder holds. The release checks the folder against it before zipping
//! (`ghost-tv-pack check`); the update zip and the setup carry exactly that folder.
//!
//! ```text
//! .ghost-tv-install              the marker: this folder is a ghost-tv install (`product::MARKER`)
//! ghost-tv.exe                    the viewer
//! ghost-tv-uninstall.exe          this crate's program
//! ghost-tv-youtube-worker.exe     the compiled worker (Bun), found beside ghost-tv.exe
//! libmpv-2.dll, av*.dll, sw*.dll  LGPL, replaceable: never renamed or embedded
//! ghost-tv.ico                    the shortcut's and Apps & features' icon
//! LICENSE, THIRD_PARTY_NOTICES.md Settings › About reads the notices beside the exe
//! bun\LICENSE.md                  Bun's licence, for the runtime in the worker
//! licenses\                       the runtime's licences and manifest, QuickJS-NG's
//! tools\yt-dlp\yt-dlp.exe         yt-dlp's onedir build (`_internal\` beside it)
//! tools\streamlink\bin\streamlink.exe   Streamlink's portable build, without its ffmpeg\
//! tools\qjs.exe                   QuickJS-NG
//! tools\versions.txt              the shipped tools' versions, `<tool> <version>` lines
//! ```
//!
//! The tools are where `ghost_sys::tools` looks: `tools\` beside the executable.

use std::path::{Path, PathBuf};

use crate::product::{EXE, ICON, MARKER, UNINSTALLER};

/// Files that must be there, relative to the install folder.
pub const REQUIRED: &[&str] = &[
    MARKER,
    EXE,
    UNINSTALLER,
    "ghost-tv-youtube-worker.exe",
    "libmpv-2.dll",
    ICON,
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
    "bun/LICENSE.md",
    "licenses/runtime/manifest.json",
    "licenses/quickjs-ng/LICENSE",
    "tools/yt-dlp/yt-dlp.exe",
    "tools/yt-dlp/_internal/THIRD_PARTY_LICENSES.txt",
    "tools/streamlink/bin/streamlink.exe",
    "tools/streamlink/LICENSE.txt",
    "tools/qjs.exe",
    "tools/versions.txt",
];

/// FFmpeg's libraries libmpv loads: one `<name>-<major>.dll` each.
pub const FFMPEG: &[&str] = &["avcodec", "avfilter", "avformat", "avutil", "swresample", "swscale"];

/// Whether `name` is a top-level entry the current layout packs: the first part of a [`REQUIRED`]
/// file, an FFmpeg library, or the Visual C++ runtime `build.ts` adds. For installs whose marker
/// has no listing ([`crate::product::foreign`]).
pub fn is_packed(name: &str) -> bool {
    let lower = name.to_lowercase();
    REQUIRED.iter().any(|f| f.split('/').next().is_some_and(|top| top.to_lowercase() == lower))
        || FFMPEG.iter().any(|lib| lower.strip_prefix(&format!("{lib}-")).and_then(|rest| rest.strip_suffix(".dll")).is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())))
        || matches!(lower.as_str(), "vcruntime140.dll" | "vcruntime140_1.dll" | "msvcp140.dll")
}

/// What must not ship: Streamlink's own FFmpeg (GPL; mpv plays the stream), FFmpeg's programs,
/// debug files (they go to Sentry).
fn forbidden(relative: &str) -> Option<&'static str> {
    let lower = relative.to_ascii_lowercase();
    if lower.starts_with("tools/streamlink/ffmpeg/") {
        return Some("Streamlink's own FFmpeg is left out");
    }
    if lower.ends_with(".pdb") {
        return Some("debug files go to Sentry, not into the install");
    }
    if matches!(lower.as_str(), "ffmpeg.exe" | "ffprobe.exe") {
        return Some("FFmpeg's programs aren't shipped");
    }
    None
}

/// Every file under `root`, relative, with `/` between parts, sorted.
pub fn files(root: &Path) -> std::io::Result<Vec<String>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(&entry.path(), &relative, out)?;
            } else {
                out.push(relative);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// What's wrong with the folder at `root` as an install; empty when nothing is.
pub fn problems(root: &Path) -> Vec<String> {
    let all = match files(root) {
        Ok(all) => all,
        Err(e) => return vec![format!("{} can't be read: {e}", root.display())],
    };
    let mut problems: Vec<String> = REQUIRED.iter().filter(|f| !all.iter().any(|a| a == *f)).map(|f| format!("{f} is missing")).collect();
    for lib in FFMPEG {
        let found = all.iter().any(|a| a.strip_prefix(&format!("{lib}-")).is_some_and(|rest| !rest.contains('/') && rest.ends_with(".dll")));
        if !found {
            problems.push(format!("{lib}-<version>.dll is missing (FFmpeg, from the runtime package)"));
        }
    }
    if all.iter().any(|f| f == MARKER) && !crate::product::is_install(root) {
        problems.push(format!("{MARKER} doesn't name {}", crate::product::APP_ID));
    }
    match crate::product::foreign(root) {
        Ok(unlisted) if !unlisted.is_empty() => problems.push(format!("{MARKER} doesn't list {} (run ghost-tv-pack mark last)", unlisted.join(", "))),
        Ok(_) => {}
        Err(e) => problems.push(e),
    }
    problems.extend(all.iter().filter_map(|f| forbidden(f).map(|why| format!("{f} is in the folder: {why}"))));
    problems
}

/// `root` joined with a relative `a/b` path.
pub fn path(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

/// A folder with every required file and FFmpeg's libraries, as the release stages it.
#[cfg(test)]
pub(crate) fn complete(root: &Path) {
    for f in REQUIRED.iter().copied().chain(FFMPEG.iter().map(|l| match *l {
        "avcodec" => "avcodec-62.dll",
        "avfilter" => "avfilter-11.dll",
        "avformat" => "avformat-62.dll",
        "avutil" => "avutil-60.dll",
        "swresample" => "swresample-6.dll",
        _ => "swscale-9.dll",
    })) {
        let p = path(root, f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, if f == MARKER { crate::product::marker_text() } else { f.to_owned() }).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complete_folder_has_no_problems() {
        let dir = tempfile::tempdir().unwrap();
        complete(dir.path());
        assert_eq!(problems(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn missing_and_forbidden_files_are_named() {
        let dir = tempfile::tempdir().unwrap();
        complete(dir.path());
        std::fs::remove_file(path(dir.path(), "tools/qjs.exe")).unwrap();
        std::fs::remove_file(path(dir.path(), "swscale-9.dll")).unwrap();
        std::fs::create_dir_all(path(dir.path(), "tools/streamlink/ffmpeg")).unwrap();
        std::fs::write(path(dir.path(), "tools/streamlink/ffmpeg/ffmpeg.exe"), "x").unwrap();
        std::fs::write(path(dir.path(), "ghost-tv.pdb"), "x").unwrap();
        let found = problems(dir.path());
        assert_eq!(found.len(), 5, "{found:?}");
        assert!(found.iter().any(|p| p.contains("doesn't list ghost-tv.pdb")), "not in the layout either");
        assert!(found[0].starts_with("tools/qjs.exe is missing"));
        assert!(found[1].starts_with("swscale-<version>.dll is missing"));
        assert!(found.iter().any(|p| p.starts_with("ghost-tv.pdb is in the folder")));
        assert!(found.iter().any(|p| p.starts_with("tools/streamlink/ffmpeg/ffmpeg.exe is in the folder")));
    }

    #[test]
    fn files_are_relative_sorted_and_slashed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("b").join("c")).unwrap();
        std::fs::write(dir.path().join("b").join("c").join("d.txt"), "").unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        assert_eq!(files(dir.path()).unwrap(), ["a.txt", "b/c/d.txt"]);
    }
}

