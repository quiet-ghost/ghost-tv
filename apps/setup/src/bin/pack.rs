//! `ghost-tv-pack`: the release's packing steps for the Windows install (docs/releasing.md,
//! "Windows"). Runs on the build machine; never shipped.
//!
//! ```text
//! ghost-tv-pack mark <folder>                        writes the install marker (`product::MARKER`),
//!                                                    listing the folder's top-level entries
//! ghost-tv-pack check <folder>                       the folder is a complete install (`layout`)
//! ghost-tv-pack zip <folder> <out.zip>               the update zip of that folder
//! ghost-tv-pack setup <stub.exe> <zip> <out.exe>     the setup: the stub with the zip appended
//! ghost-tv-pack stage <install folder> <zip>         unpacks the zip beside an install as the
//!                                                    updater does, compares, and cleans up
//! ```
// Allowlisted crate (scripts/unsafe-allowlist.txt); nothing here is unsafe.
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ghost_tv_setup::{archive, layout, payload, product};
use ghost_update::Version;
use ghost_update::folder::Folder;

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let word = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let result = match (word.as_str(), &args[args.len().min(1)..]) {
        ("mark", [folder]) => {
            let marker = folder.join(product::MARKER);
            product::marker_listing(folder).and_then(|text| std::fs::write(&marker, text)).map_err(|e| format!("couldn't write {} ({e})", marker.display()))
        }
        ("check", [folder]) => check(folder),
        ("zip", [folder, out]) => check(folder).and_then(|()| {
            archive::zip_folder(folder, out).map(|n| println!("{}: {n} files", out.display())).map_err(|e| format!("couldn't write {} ({e})", out.display()))
        }),
        ("setup", [stub, zip, out]) => payload::append(stub, zip, out)
            .map(|p| println!("{}: the setup ({} bytes) with a {}-byte payload", out.display(), p.offset, p.len))
            .map_err(|e| format!("couldn't write {} ({e})", out.display())),
        ("stage", [root, zip]) => stage(root, zip),
        _ => Err("usage: ghost-tv-pack mark <folder> | check <folder> | zip <folder> <out.zip> | setup <stub.exe> <zip> <out.exe> | stage <install folder> <zip>".to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ghost-tv-pack: {e}");
            ExitCode::FAILURE
        }
    }
}

fn check(folder: &Path) -> Result<(), String> {
    let problems = layout::problems(folder);
    if problems.is_empty() {
        println!("{}: a complete install", folder.display());
        Ok(())
    } else {
        Err(format!("{} isn't a complete install:\n  {}", folder.display(), problems.join("\n  ")))
    }
}

/// The updater's half of the contract, on a real install: `Folder::stage` unpacks the zip beside
/// it, and the staged folder must hold exactly the zip's files, every one of them also in the
/// install. (The install may hold more: Streamlink's Python writes `__pycache__` there when it runs.)
/// The install isn't touched.
fn stage(root: &Path, zip: &Path) -> Result<(), String> {
    let folder = Folder::new(root.to_path_buf());
    let version = Version::parse("999.0.0").map_err(|e| e.to_string())?;
    let mut entries: Vec<String> = {
        let file = std::fs::File::open(zip).map_err(|e| format!("couldn't open {} ({e})", zip.display()))?;
        let archive = zip::ZipArchive::new(file).map_err(|e| format!("{} isn't a zip ({e})", zip.display()))?;
        let names = archive.file_names().collect::<Result<Vec<_>, _>>().map_err(|e| format!("{} has a bad entry name ({e})", zip.display()))?;
        names.into_iter().filter(|n| !n.ends_with('/')).map(|n| n.into_owned()).collect()
    };
    entries.sort();
    let bytes = std::fs::read(zip).map_err(|e| format!("couldn't read {} ({e})", zip.display()))?;
    let target = ghost_update::Target { url: String::new(), size: bytes.len() as u64, sha256: ghost_update::http::Sha256::of(&bytes), rollout_percent: 100, required: false };
    drop(bytes);
    folder
        .stage(&version, &version, &target, |dest| std::fs::copy(zip, dest).map(drop).map_err(|e| ghost_update::UpdateError::io("copy", dest, &e)))
        .map_err(|e| format!("the updater couldn't stage {} beside {} ({e})", zip.display(), root.display()))?;
    let staged = folder.staged();
    let result = (|| {
        let (installed, unpacked) = (layout::files(root).map_err(|e| e.to_string())?, layout::files(&staged).map_err(|e| e.to_string())?);
        if unpacked != entries {
            return Err(format!("the staged update isn't the zip: {} files staged, {} in the zip", unpacked.len(), entries.len()));
        }
        let missing: Vec<&String> = entries.iter().filter(|f| !installed.contains(f)).collect();
        if !missing.is_empty() {
            return Err(format!("the install lacks files the update has: {missing:?}"));
        }
        let extra = installed.len() - entries.len();
        println!("{}: the updater staged its {} files at {}; the install has all of them ({extra} more, written since)", zip.display(), unpacked.len(), staged.display());
        Ok(())
    })();
    std::fs::remove_dir_all(&staged).map_err(|e| format!("couldn't remove {} ({e})", staged.display()))?;
    std::fs::remove_dir_all(folder.updates()).ok();
    result
}
