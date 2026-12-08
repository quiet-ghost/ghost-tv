//! The running ghost-tv program's entry in a report's list of loaded images: what lets Sentry
//! match a native frame to the debug files a release uploads (docs/releasing.md, "Sentry").
//!
//! Only this one entry ever leaves, named by its file name alone (`ghost-tv.exe`, `ghost-tv`), so
//! a report says nothing about the folder ghost-tv runs from or the other software loaded into it.
//! The list is read once, when reports are on, on a thread of its own and under `catch_unwind`:
//! never at every launch, never while a panic is being reported (a panic inside the panic hook
//! would abort), and a failure only means reports go without it. Reports sent before it's read go
//! without it too.

use sentry::protocol::{DebugImage, DebugMeta, Event};
use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// ghost-tv's own image once read: `None` inside when it wasn't found.
static OWN: OnceLock<Option<DebugImage>> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);

/// Reads the image list on a thread of its own, the first time only.
pub fn find_in_background() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let spawned = std::thread::Builder::new().name("ghost-tv report images".into()).spawn(|| {
        let found = std::env::current_exe().ok().and_then(|exe| own(sentry_debug_images::debug_images, &exe, cfg!(windows)));
        OWN.set(found).ok();
    });
    if let Err(e) = spawned {
        eprintln!("ghost-tv: couldn't start reading the loaded images for crash reports ({e}); reports go without them.");
        OWN.set(None).ok();
    }
}

/// ghost-tv's image, once read and found.
pub fn found() -> Option<&'static DebugImage> {
    OWN.get().and_then(Option::as_ref)
}

/// The image of `exe` (the running program's path) among what `list` returns, with its path and its
/// PDB's cut to their file names; `None` when `list` panics or doesn't have it. `windows`: paths
/// compare in any case, and the size is the whole loaded image's.
pub fn own(list: impl FnOnce() -> Vec<DebugImage> + std::panic::UnwindSafe, exe: &Path, windows: bool) -> Option<DebugImage> {
    let images = std::panic::catch_unwind(list).ok()?;
    let exe = exe.to_string_lossy();
    images.into_iter().find_map(|image| match image {
        DebugImage::Symbolic(mut image) if same_path(&image.name, &exe, windows) => {
            image.name = file_name(&image.name).to_owned();
            image.debug_file = image.debug_file.as_deref().map(|pdb| file_name(pdb).to_owned());
            // The SDK sends the module's base with a size counted from its first code section, so
            // the end of the code would fall outside; the code ID ends with `SizeOfImage`.
            if windows && let Some(size) = image.code_id.as_ref().and_then(|id| size_of_image(id.as_ref())) {
                image.image_size = size;
            }
            Some(DebugImage::Symbolic(image))
        }
        _ => None,
    })
}

/// `SizeOfImage` from a PE code ID (`<TimeDateStamp, 8 hex digits><SizeOfImage in hex>`).
fn size_of_image(code_id: &str) -> Option<u64> {
    code_id.get(8..).filter(|size| !size.is_empty()).and_then(|size| u64::from_str_radix(size, 16).ok())
}

fn same_path(a: &str, b: &str, windows: bool) -> bool {
    if windows { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// The last part of a path, with either slash (a Windows path is read the same on any machine).
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// `event` listing `image` as its only loaded image, or none: anything else listed is dropped.
pub fn attach(mut event: Event<'static>, image: Option<&DebugImage>) -> Event<'static> {
    let images = image.cloned().into_iter().collect();
    event.debug_meta = Cow::Owned(DebugMeta { images, ..event.debug_meta.into_owned() });
    event
}

#[cfg(test)]
mod tests {
    use super::*;
    use sentry::protocol::SymbolicDebugImage;

    const ID: &str = "68c5c829-d5d5-4595-b98e-ec6e00660016-1";

    /// An image as `sentry_debug_images::debug_images` makes one.
    fn image(name: &str, id: &str, pdb: Option<&str>) -> DebugImage {
        SymbolicDebugImage {
            name: name.into(),
            arch: None,
            image_addr: 0x7ff6_1234_0000_u64.into(),
            image_size: 0x1b7_e078,
            image_vmaddr: 0_u64.into(),
            id: id.parse().expect("a debug ID"),
            code_id: Some("6b1596ca277a000".parse().expect("a code ID")),
            debug_file: pdb.map(Into::into),
        }
        .into()
    }

    fn json(image: Option<&DebugImage>) -> String {
        serde_json::to_string(&attach(Event::default(), image)).expect("an event serializes")
    }

    #[test]
    fn only_the_running_program_is_kept_by_its_file_name_from_any_windows_folder() {
        for exe in [r"D:\Sample Person\Apps\ghost-tv\ghost-tv.exe", r"\\fileserver\share\Sample\ghost-tv\ghost-tv.exe"] {
            let list = || {
                vec![
                    image(r"C:\Windows\System32\KERNEL32.DLL", "11111111-2222-3333-4444-555555555555-1", Some("kernel32.pdb")),
                    image(r"C:\Program Files\Sample Antivirus\hook64.dll", "22222222-2222-3333-4444-555555555555-1", Some(r"E:\build\hook64.pdb")),
                    image(r"E:\Downloads\ghost-tv\ghost-tv.exe", "33333333-2222-3333-4444-555555555555-1", Some("ghost_tv.pdb")),
                    image(exe, ID, Some(r"D:\a\ghost-tv\ghost-tv\target\release\deps\ghost_tv.pdb")),
                ]
            };
            let Some(DebugImage::Symbolic(kept)) = own(list, Path::new(exe), true) else { panic!("{exe}: its image is found") };
            assert_eq!((kept.name.as_str(), kept.id.to_string(), kept.debug_file.as_deref()), ("ghost-tv.exe", ID.to_owned(), Some("ghost_tv.pdb")));
            assert_eq!(kept.image_addr, 0x7ff6_1234_0000_u64.into(), "the address Sentry symbolicates with stays");
            assert_eq!(kept.image_size, 0x277_a000, "the whole image from its base, from the code ID: SizeOfImage");
            let sent = json(Some(&DebugImage::Symbolic(kept)));
            for leak in ["Sample", "fileserver", "Antivirus", "KERNEL32", "Downloads", "target"] {
                assert!(!sent.contains(leak), "{leak} in {sent}");
            }
        }
    }

    #[test]
    fn windows_paths_match_in_any_case_and_others_exactly() {
        let list = || vec![image(r"c:\users\sample\appdata\local\programs\ghost-tv\GHOST-TV.EXE", ID, Some("ghost_tv.pdb"))];
        assert!(own(list, Path::new(r"C:\Users\Sample\AppData\Local\Programs\ghost-tv\ghost-tv.exe"), true).is_some());
        let list = || vec![image("/tmp/.mount_ghost-AbC123/usr/bin/GHOST-TV", ID, None)];
        assert!(own(list, Path::new("/tmp/.mount_ghost-AbC123/usr/bin/ghost-tv"), false).is_none());
    }

    #[test]
    fn in_an_appimage_only_the_mounted_program_is_kept() {
        let exe = "/tmp/.mount_ghost-AbC123/usr/bin/ghost-tv";
        let list = || {
            vec![
                image("/opt/sample/libinject.so", "44444444-2222-3333-4444-555555555555", None),
                image("/tmp/.mount_ghost-AbC123/usr/lib/libmpv.so.2", "55555555-2222-3333-4444-555555555555", None),
                image("/home/sample/bin/ghost-tv", "66666666-2222-3333-4444-555555555555", None),
                image(exe, "77777777-2222-3333-4444-555555555555", None),
            ]
        };
        let Some(DebugImage::Symbolic(kept)) = own(list, Path::new(exe), false) else { panic!("its image is found") };
        assert_eq!((kept.name.as_str(), kept.id.to_string(), kept.debug_file), ("ghost-tv", "77777777-2222-3333-4444-555555555555".to_owned(), None));
        assert_eq!(kept.image_size, 0x1b7_e078, "an ELF image keeps the SDK's size");
    }

    #[test]
    fn size_of_image_is_the_code_ids_tail() {
        assert_eq!(size_of_image("6b1596ca277a000"), Some(0x277_a000));
        assert_eq!(size_of_image("6b1596ca"), None);
        assert_eq!(size_of_image("6b1596caxyz"), None);
    }

    #[test]
    fn a_list_that_panics_or_lacks_the_program_gives_nothing() {
        assert!(own(|| panic!("the loader's list couldn't be read"), Path::new("/x/ghost-tv"), false).is_none());
        assert!(own(|| vec![image("/x/other", ID, None)], Path::new("/x/ghost-tv"), false).is_none());
    }

    #[test]
    fn the_running_test_program_is_found_among_the_real_loaded_images() {
        let exe = std::env::current_exe().expect("the test's own path");
        let Some(DebugImage::Symbolic(kept)) = own(sentry_debug_images::debug_images, &exe, cfg!(windows)) else {
            panic!("{} isn't among the loaded images", exe.display())
        };
        assert_eq!(Some(kept.name.as_str()), exe.file_name().and_then(|n| n.to_str()));
    }

    #[test]
    fn an_event_lists_only_the_found_image_or_none() {
        let own_image = image("ghost-tv.exe", ID, Some("ghost_tv.pdb"));
        let listed = DebugMeta { images: vec![image(r"C:\Program Files\Sample\hook.dll", ID, None)], ..Default::default() };
        let event = Event { debug_meta: Cow::Owned(listed), ..Default::default() };
        assert_eq!(attach(event.clone(), Some(&own_image)).debug_meta.images, vec![own_image.clone()]);
        assert!(attach(event, None).debug_meta.images.is_empty(), "not read yet, or not found: nothing listed");
        assert!(!json(None).contains("debug_meta"), "an event without images has no debug_meta");
    }
}
