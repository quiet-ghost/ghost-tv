//! The Windows frame path's decisions, kept apart from the FFI so they're tested on every
//! platform: where libmpv-2.dll is looked for, whether a GPU path can start, which shared texture
//! a frame goes into, and the names Rune opens them by.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// libmpv's DLL as mpv's Windows builds name it (client API 2.x).
pub const LIBMPV_DLL: &str = "libmpv-2.dll";
/// Names libmpv's DLL, or the folder holding it, instead of the one beside the executable.
pub const LIBMPV_ENV: &str = "MPV_SURFACE_LIBMPV";
/// The client API major version the bindings in `ffi` are written for.
pub const CLIENT_API_MAJOR: u32 = 2;
/// The WGL extension that lets GL render into a D3D11 texture.
pub const DX_INTEROP: &str = "WGL_NV_DX_interop2";

/// Where to look for libmpv, in order: the path the caller names, then [`LIBMPV_ENV`], then
/// [`LIBMPV_DLL`] beside the executable. Never `PATH` or the system folders: the app ships its
/// own LGPL build, and an mpv installed on the system may be GPL or another version.
/// A path not ending in `.dll` is a folder holding [`LIBMPV_DLL`].
pub fn libmpv_candidates(explicit: Option<&Path>, env: Option<&OsStr>, exe: Option<&Path>) -> Vec<PathBuf> {
    let named = |p: &Path| {
        let is_dll = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll"));
        if is_dll { p.to_path_buf() } else { p.join(LIBMPV_DLL) }
    };
    let mut out: Vec<PathBuf> = Vec::new();
    let beside_exe = exe.and_then(Path::parent).map(|dir| dir.join(LIBMPV_DLL));
    let env = env.filter(|v| !v.is_empty()).map(Path::new);
    for path in [explicit.map(named), env.map(named), beside_exe].into_iter().flatten() {
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Why no libmpv loaded, from each place tried and why it failed there.
pub fn libmpv_load_error(tried: &[(PathBuf, String)]) -> String {
    let fix = format!(
        "Put {LIBMPV_DLL} (an LGPL build; the app bundles one) beside the executable, or name it with {LIBMPV_ENV} or the example's --libmpv <path>."
    );
    if tried.is_empty() {
        return format!("libmpv couldn't be loaded: the executable's folder is unknown and no path was given. {fix}");
    }
    let places: Vec<String> = tried.iter().map(|(path, why)| format!("{} ({why})", path.display())).collect();
    format!("libmpv couldn't be loaded from {}. {fix}", places.join("; "))
}

/// Checks `mpv_client_api_version()` (major in the high 16 bits) against [`CLIENT_API_MAJOR`].
pub fn check_client_api(version: u32) -> Result<(), String> {
    let (major, minor) = (version >> 16, version & 0xffff);
    if major == CLIENT_API_MAJOR {
        Ok(())
    } else {
        Err(format!("this libmpv has client API {major}.{minor}; the player needs {CLIENT_API_MAJOR}.x (mpv 0.35 or later)"))
    }
}

/// Whether `name` is one of the space-separated extensions in `list` (an exact word, so
/// `WGL_NV_DX_interop` doesn't count as `WGL_NV_DX_interop2`).
pub fn has_extension(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|e| e == name)
}

/// Whether the GPU-only path starts now.
#[derive(Debug, PartialEq, Eq)]
pub enum GpuStart {
    /// Rune hasn't drawn a window with D3D12 yet: frames are read back meanwhile; ask again later.
    Wait,
    /// Try it on the adapter Rune draws with (`(HighPart, LowPart)` of its LUID).
    Try { luid: (i32, u32) },
    /// It can't work on this machine: frames are read back from now on.
    Unavailable(String),
}

/// Decides [`GpuStart`] from Rune's adapter (`rune::native_surface::windows::adapter_luid`) and
/// the GL context's WGL extensions.
pub fn gpu_start(rune_adapter: Option<(i32, u32)>, wgl_extensions: &str) -> GpuStart {
    if !has_extension(wgl_extensions, DX_INTEROP) {
        return GpuStart::Unavailable(format!("the GL driver has no {DX_INTEROP}, so GL can't render into a Direct3D texture"));
    }
    match rune_adapter {
        None => GpuStart::Wait,
        Some(luid) => GpuStart::Try { luid },
    }
}

/// A graphics adapter as DXGI lists it: its PCI vendor and device, and whether it carries the software flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    pub ids: (u32, u32),
    pub flagged: bool,
}

impl Listed {
    /// Draws on the CPU. Microsoft's basic render driver doesn't always carry the flag.
    pub fn software(self) -> bool {
        self.flagged || self.ids == (0x1414, 0x8c)
    }
}

/// The adapter Rune picks for its window, before it has said so: the one driving a display (`displays`, the primary
/// one's first), else Windows' low-power choice, else the first that isn't software. With only software, the first
/// that carries the flag: without a display Windows lists it twice, and D3D12 takes only that entry.
pub fn likely_adapter(listed: &[Listed], displays: &[(u32, u32)], low_power: Option<usize>) -> Option<usize> {
    let hardware = |i: &usize| listed.get(*i).is_some_and(|a| !a.software());
    let first = |fits: &dyn Fn(&Listed) -> bool| listed.iter().position(fits);
    displays
        .iter()
        .find_map(|ids| first(&|a| a.ids == *ids && !a.software()))
        .or(low_power.filter(hardware))
        .or_else(|| first(&|a| !a.software()))
        .or_else(|| first(&|a| a.flagged))
        .or_else(|| first(&|_| true))
}

/// The vendor and device in a display adapter's hardware ID (`PCI\VEN_10DE&DEV_2208&SUBSYS_…`); None for a display
/// that isn't on a PCI graphics card (a remote or virtual one).
pub fn pci_ids(id: &str) -> Option<(u32, u32)> {
    let rest = id.strip_prefix("PCI\\")?;
    let field = |key: &str| rest.split('&').find_map(|part| u32::from_str_radix(part.strip_prefix(key)?, 16).ok());
    Some((field("VEN_")?, field("DEV_")?))
}

/// The shared texture the next frame goes into: one never used, or the first whose last frame Rune
/// has read (its release fence reached `completed`). A frame replaced before Rune drew it signals
/// nothing, but the newer frame Rune does read signals a higher value, which frees it too. None
/// when Rune may still read every one: the frame is dropped.
pub fn free_slot(pushed: &[Option<u64>], completed: u64) -> Option<usize> {
    pushed.iter().position(|v| v.is_none_or(|v| v <= completed))
}

/// The name a shared object is opened by: unique to this process, player and use, in the session's
/// local namespace.
pub fn shared_name(pid: u32, player: u64, what: &str) -> String {
    format!("Local\\ghost-tv-mpv-{pid}-{player}-{what}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_likely_adapter_is_the_one_rune_picks() {
        let card = |device| Listed { ids: (0x10de, device), flagged: false };
        let inside = Listed { ids: (0x8086, 0x9a49), flagged: false };
        let [basic, warp] = [false, true].map(|flagged| Listed { ids: (0x1414, 0x8c), flagged });
        let laptop = [card(1), inside, warp];
        assert_eq!(likely_adapter(&laptop, &[inside.ids], Some(0)), Some(1), "the primary display's");
        assert_eq!(likely_adapter(&laptop, &[(0x1002, 5), (0x10de, 1)], Some(1)), Some(0), "the first listed that drives one");
        assert_eq!(likely_adapter(&laptop, &[], Some(1)), Some(1), "only a remote display: the low-power one");
        assert_eq!(likely_adapter(&laptop, &[], Some(2)), Some(0), "never software beside a card");
        assert_eq!(likely_adapter(&[basic, warp], &[], None), Some(1), "the entry D3D12 takes");
        assert_eq!(likely_adapter(&[basic], &[], None), Some(0));
        assert_eq!(likely_adapter(&[], &[], None), None);
    }

    #[test]
    fn a_display_s_hardware_id_names_its_card() {
        assert_eq!(pci_ids("PCI\\VEN_10DE&DEV_2208&SUBSYS_38971462&REV_A1"), Some((0x10de, 0x2208)));
        assert_eq!(pci_ids("Root\\Parsec\\VDA"), None);
        assert_eq!(pci_ids("PCI\\VEN_10DE"), None);
    }

    fn paths(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn libmpv_is_looked_for_where_named_then_beside_the_executable_never_on_path() {
        let exe = Path::new("app/ghost-tv.exe");
        assert_eq!(libmpv_candidates(None, None, Some(exe)), paths(&["app/libmpv-2.dll"]));
        assert_eq!(
            libmpv_candidates(Some(Path::new("x/libmpv-2.dll")), Some(OsStr::new("y/my.DLL")), Some(exe)),
            paths(&["x/libmpv-2.dll", "y/my.DLL", "app/libmpv-2.dll"]),
        );
        assert_eq!(libmpv_candidates(Some(Path::new("mpv")), None, None), paths(&["mpv/libmpv-2.dll"]), "a folder");
        assert_eq!(libmpv_candidates(None, Some(OsStr::new("")), Some(exe)), paths(&["app/libmpv-2.dll"]), "an empty variable is unset");
        assert_eq!(libmpv_candidates(Some(Path::new("app")), None, Some(exe)), paths(&["app/libmpv-2.dll"]), "no place twice");
        assert!(libmpv_candidates(None, None, None).is_empty());
    }

    #[test]
    fn a_failed_load_names_every_place_tried_and_how_to_fix_it() {
        let e = libmpv_load_error(&[(PathBuf::from("app/libmpv-2.dll"), "not found".into())]);
        assert!(e.contains("app/libmpv-2.dll (not found)"), "{e}");
        assert!(e.contains("MPV_SURFACE_LIBMPV") && e.contains("--libmpv") && e.contains("LGPL"), "{e}");
        assert!(libmpv_load_error(&[]).contains("no path was given"));
    }

    #[test]
    fn only_client_api_2_is_accepted() {
        assert_eq!(check_client_api((2 << 16) | 5), Ok(()));
        let e = check_client_api((1 << 16) | 109).unwrap_err();
        assert!(e.contains("1.109"), "{e}");
    }

    #[test]
    fn extensions_match_whole_words() {
        let list = "WGL_ARB_extensions_string WGL_NV_DX_interop WGL_EXT_swap_control";
        assert!(!has_extension(list, DX_INTEROP), "interop (1) is not interop2");
        assert!(has_extension(&format!("{list} {DX_INTEROP}"), DX_INTEROP));
        assert!(!has_extension("", DX_INTEROP));
    }

    #[test]
    fn the_gpu_path_waits_for_rune_and_needs_the_interop_extension() {
        let ext = "WGL_ARB_pixel_format WGL_NV_DX_interop2";
        assert_eq!(gpu_start(None, ext), GpuStart::Wait);
        assert_eq!(gpu_start(Some((0, 42)), ext), GpuStart::Try { luid: (0, 42) });
        assert!(matches!(gpu_start(Some((0, 42)), "WGL_ARB_pixel_format"), GpuStart::Unavailable(why) if why.contains(DX_INTEROP)));
        assert!(matches!(gpu_start(None, ""), GpuStart::Unavailable(_)), "no point waiting without the extension");
    }

    #[test]
    fn a_slot_is_reused_once_rune_has_read_it_or_a_newer_frame() {
        assert_eq!(free_slot(&[None, None, None], 0), Some(0));
        assert_eq!(free_slot(&[Some(1), None, None], 0), Some(1), "an unused slot while Rune holds 1");
        assert_eq!(free_slot(&[Some(1), Some(2), Some(3)], 0), None, "Rune may still read every one");
        assert_eq!(free_slot(&[Some(4), Some(2), Some(3)], 2), Some(1));
        assert_eq!(free_slot(&[Some(4), Some(5), Some(3)], 4), Some(0), "3 was replaced unread; 4's read covers it");
        assert_eq!(free_slot(&[], 9), None);
    }

    #[test]
    fn shared_names_are_local_and_unique_per_player_and_use() {
        let a = shared_name(7, 1, "release");
        assert_eq!(a, "Local\\ghost-tv-mpv-7-1-release");
        assert_ne!(a, shared_name(7, 2, "release"));
        assert_ne!(shared_name(7, 1, "0-0"), shared_name(7, 1, "1-0"));
    }
}
