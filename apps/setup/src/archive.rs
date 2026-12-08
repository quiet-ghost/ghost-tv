//! The update zip: the install folder's contents, `ghost-tv.exe` at the top, as
//! `ghost_update::folder::extract` unpacks it (docs/releasing.md, "The feed").

use std::io::{self, Write as _};
use std::path::Path;

use zip::write::SimpleFileOptions;

use crate::layout;

/// Zips every file under `folder` into `out`, entries named `a/b` relative to it, in sorted
/// order with a fixed timestamp, so the same folder always gives the same zip. Refuses links: the
/// updater does.
pub fn zip_folder(folder: &Path, out: &Path) -> io::Result<u64> {
    let mut zip = zip::ZipWriter::new(io::BufWriter::new(std::fs::File::create(out)?));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(false);
    let mut count = 0;
    for relative in layout::files(folder)? {
        let path = layout::path(folder, &relative);
        if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
            return Err(io::Error::other(format!("{} is a link; the updater refuses links", path.display())));
        }
        zip.start_file(relative.as_str(), options).map_err(io::Error::other)?;
        io::copy(&mut std::fs::File::open(&path)?, &mut zip)?;
        count += 1;
    }
    zip.finish().map_err(io::Error::other)?.flush()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghost_update::Version;
    use ghost_update::folder::{Folder, Tries};

    #[test]
    fn the_updater_unpacks_the_zip_into_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("stage");
        layout::complete(&package);
        std::fs::write(package.join(crate::product::MARKER), crate::product::marker_listing(&package).unwrap()).unwrap();
        let zip = dir.path().join("ghost-tv-0.2.0-windows-x86_64.zip");
        assert_eq!(zip_folder(&package, &zip).unwrap() as usize, layout::files(&package).unwrap().len());

        // An installed 0.1.0, updated the way the app does it.
        let root = dir.path().join("Local").join("Programs").join("ghost-tv");
        layout::complete(&root);
        std::fs::write(root.join(crate::product::MARKER), crate::product::marker_listing(&root).unwrap()).unwrap();
        std::fs::write(root.join("ghost-tv.exe"), "0.1.0").unwrap();
        let folder = Folder::new(root.clone());
        let v = |s: &str| Version::parse(s).unwrap();
        let bytes = std::fs::read(&zip).unwrap();
        let target = ghost_update::Target { url: String::new(), size: bytes.len() as u64, sha256: ghost_update::http::Sha256::of(&bytes), rollout_percent: 100, required: false };
        let fetch = |dest: &std::path::Path| std::fs::copy(&zip, dest).map(drop).map_err(|e| ghost_update::UpdateError::io("copy", dest, &e));
        folder.stage(&v("0.1.0"), &v("0.2.0"), &target, fetch).unwrap();
        let staged = folder.staged();
        assert_eq!(layout::files(&staged).unwrap(), layout::files(&package).unwrap());
        folder.apply(&v("0.1.0"), &v("0.2.0"), 1, Tries::ONCE).unwrap();
        assert_eq!(layout::files(&root).unwrap(), layout::files(&package).unwrap());
        assert_eq!(layout::problems(&root), Vec::<String>::new());
    }

    #[test]
    fn the_same_folder_gives_the_same_zip() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("stage");
        layout::complete(&package);
        let (a, b) = (dir.path().join("a.zip"), dir.path().join("b.zip"));
        zip_folder(&package, &a).unwrap();
        zip_folder(&package, &b).unwrap();
        assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    }
}
