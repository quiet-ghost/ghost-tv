//! `ghost-tv-pack`: the release's packing steps for the Windows install (docs/releasing.md,
//! "Windows"). Runs on the build machine; never shipped.
//!
//! ```text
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

use ghost_tv_setup::{archive, layout, payload};
use ghost_update::Version;
use ghost_update::folder::Folder;

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let word = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let result = match (word.as_str(), &args[args.len().min(1)..]) {
        ("check", [folder]) => check(folder),
        ("zip", [folder, out]) => check(folder).and_then(|()| {
            archive::zip_folder(folder, out).map(|n| println!("{}: {n} files", out.display())).map_err(|e| format!("couldn't write {} ({e})", out.display()))
        }),
        ("setup", [stub, zip, out]) => payload::append(stub, zip, out)
            .map(|p| println!("{}: the setup ({} bytes) with a {}-byte payload", out.display(), p.offset, p.len))
            .map_err(|e| format!("couldn't write {} ({e})", out.display())),
        ("stage", [root, zip]) => stage(root, zip),
        _ => Err("usage: ghost-tv-pack check <folder> | zip <folder> <out.zip> | setup <stub.exe> <zip> <out.exe> | stage <install folder> <zip>".to_owned()),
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
/// it, and the staged folder must hold exactly the installed files. The install isn't touched.
fn stage(root: &Path, zip: &Path) -> Result<(), String> {
    let folder = Folder::new(root.to_path_buf());
    let version = Version::parse("999.0.0").map_err(|e| e.to_string())?;
    let staged = folder
        .stage(&version, |dest| std::fs::copy(zip, dest).map(drop).map_err(|e| ghost_update::UpdateError::io("copy", dest, &e)))
        .map_err(|e| format!("the updater couldn't stage {} beside {} ({e})", zip.display(), root.display()))?;
    let result = (|| {
        let (installed, unpacked) = (layout::files(root).map_err(|e| e.to_string())?, layout::files(&staged).map_err(|e| e.to_string())?);
        if installed != unpacked {
            let only = |a: &[String], b: &[String]| a.iter().filter(|f| !b.contains(f)).cloned().collect::<Vec<_>>().join(", ");
            return Err(format!("the staged update and the install differ: only installed [{}], only staged [{}]", only(&installed, &unpacked), only(&unpacked, &installed)));
        }
        println!("{}: the updater staged {} files at {}, the same as the install", zip.display(), unpacked.len(), staged.display());
        Ok(())
    })();
    std::fs::remove_dir_all(&staged).map_err(|e| format!("couldn't remove {} ({e})", staged.display()))?;
    std::fs::remove_dir_all(folder.updates()).ok();
    result
}
