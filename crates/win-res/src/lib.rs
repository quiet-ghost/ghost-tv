//! A Windows program's resources for build scripts, without the SDK's `rc.exe`: its icon (Explorer,
//! the taskbar, Alt+Tab, shortcuts) and its application manifest, written as a `.res` file the MSVC
//! linker takes as an input.
//!
//! ```ignore
//! // build.rs, for the MSVC target only:
//! let res = win_res::write(&out_dir, "app", Some(&std::fs::read("app.ico")?), &win_res::manifest(&win_res::Manifest::default()))?;
//! win_res::link(Some("app-bin-name"), &res);
//! ```

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
/// `CREATEPROCESS_MANIFEST_RESOURCE_ID`: the manifest Windows reads when it starts the program.
const MANIFEST_ID: u16 = 1;
const LANG_EN_US: u16 = 0x0409;

/// What a program's manifest declares.
#[derive(Clone, Debug)]
pub struct Manifest<'a> {
    /// `assemblyIdentity`'s name, such as `QuietGhost.GhostTv`.
    pub name: &'a str,
    /// Message boxes and common controls drawn in the current style (Common Controls 6).
    pub common_controls: bool,
}

impl Default for Manifest<'_> {
    fn default() -> Self {
        Self { name: "app", common_controls: false }
    }
}

/// The manifest: run as the user who starts it (`asInvoker`: never an elevation prompt, and no
/// installer guessing), Windows 7 to 11 (`supportedOS`, so Windows doesn't apply compatibility shims),
/// per-monitor DPI awareness (`PerMonitorV2`), and paths longer than 260 characters.
pub fn manifest(m: &Manifest) -> String {
    let controls = if m.common_controls {
        r#"
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>"#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="{name}" version="1.0.0.0"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
      <supportedOS Id="{{1f676c76-80e1-4239-95bb-83d0f6d0da78}}"/>
      <supportedOS Id="{{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}}"/>
      <supportedOS Id="{{35138b9a-5d96-4fbd-8e2d-a2440225f93a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>{controls}
</assembly>
"#,
        name = m.name
    )
}

/// One resource of a `.res` file: a 32-byte header with numeric type and name, then the data,
/// padded to four bytes.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) -> Result<(), String> {
    let size = u32::try_from(data.len()).map_err(|_| "a resource over 4 GiB".to_owned())?;
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&[0xff, 0xff]);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0xff, 0xff]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(if kind == 0 { 0 } else { LANG_EN_US }).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
    Ok(())
}

/// The `.res` bytes: the icon's images (`RT_ICON` 1..n) and their group (`RT_GROUP_ICON` 1), and
/// the manifest (`RT_MANIFEST` 1).
pub fn res(icon: Option<&[u8]>, manifest: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    // A `.res` file starts with an empty resource.
    resource(&mut out, 0, 0, 0, &[])?;
    if let Some(ico) = icon {
        let u16_at = |at: usize| ico.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let u32_at = |at: usize| ico.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if u16_at(0) != Some(0) || u16_at(2) != Some(1) {
            return Err("the icon isn't an .ico file".into());
        }
        let count = u16_at(4).ok_or("the .ico file is cut short")?;
        let mut group = Vec::new();
        group.extend_from_slice(&[0, 0, 1, 0]);
        group.extend_from_slice(&count.to_le_bytes());
        for i in 0..count {
            let entry = 6 + 16 * usize::from(i);
            let head = ico.get(entry..entry + 12).ok_or("the .ico file's directory is cut short")?;
            let (size, offset) = (u32_at(entry + 8).ok_or("cut short")?, u32_at(entry + 12).ok_or("cut short")?);
            let start = usize::try_from(offset).map_err(|e| e.to_string())?;
            let end = start.checked_add(usize::try_from(size).map_err(|e| e.to_string())?).ok_or("an image past the end")?;
            let image = ico.get(start..end).ok_or("an image of the .ico file is past its end")?;
            let id = i + 1;
            resource(&mut out, RT_ICON, id, 0x1010, image)?;
            group.extend_from_slice(head);
            group.extend_from_slice(&id.to_le_bytes());
        }
        resource(&mut out, RT_GROUP_ICON, 1, 0x1030, &group)?;
    }
    resource(&mut out, RT_MANIFEST, MANIFEST_ID, 0x0030, manifest.as_bytes())?;
    Ok(out)
}

/// Writes `<out_dir>/<name>.res` and returns its path.
pub fn write(out_dir: &Path, name: &str, icon: Option<&[u8]>, manifest: &str) -> Result<PathBuf, String> {
    let path = out_dir.join(format!("{name}.res"));
    std::fs::write(&path, res(icon, manifest)?).map_err(|e| format!("couldn't write {}: {e}", path.display()))?;
    Ok(path)
}

/// Tells Cargo to link `res` into `bin` (or every binary), with the linker's own manifest off: the
/// `.res` carries the one manifest.
pub fn link(bin: Option<&str>, res: &Path) {
    let arg = |a: &str| match bin {
        Some(bin) => println!("cargo:rustc-link-arg-bin={bin}={a}"),
        None => println!("cargo:rustc-link-arg-bins={a}"),
    };
    arg(&res.display().to_string());
    arg("/MANIFEST:NO");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A two-image .ico: 16 px and 32 px, a few bytes each.
    fn ico() -> Vec<u8> {
        let images: [&[u8]; 2] = [b"PNG-16", b"PNG-32-image"];
        let mut out = vec![0, 0, 1, 0, 2, 0];
        let mut offset = 6 + 16 * images.len();
        for (i, img) in images.iter().enumerate() {
            let px = if i == 0 { 16u8 } else { 32 };
            out.extend_from_slice(&[px, px, 0, 0, 1, 0, 32, 0]);
            out.extend_from_slice(&(img.len() as u32).to_le_bytes());
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += img.len();
        }
        for img in images {
            out.extend_from_slice(img);
        }
        out
    }

    /// The (type, id, data) of each resource in a .res file.
    fn read(res: &[u8]) -> Vec<(u16, u16, Vec<u8>)> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < res.len() {
            let size = u32::from_le_bytes(res[at..at + 4].try_into().unwrap()) as usize;
            let header = u32::from_le_bytes(res[at + 4..at + 8].try_into().unwrap()) as usize;
            let kind = u16::from_le_bytes(res[at + 10..at + 12].try_into().unwrap());
            let id = u16::from_le_bytes(res[at + 14..at + 16].try_into().unwrap());
            out.push((kind, id, res[at + header..at + header + size].to_vec()));
            at = (at + header + size).next_multiple_of(4);
        }
        out
    }

    #[test]
    fn icons_and_the_manifest_become_resources() {
        let text = manifest(&Manifest { name: "QuietGhost.GhostTv", common_controls: true });
        let all = read(&res(Some(&ico()), &text).unwrap());
        assert_eq!(all.iter().map(|(k, id, _)| (*k, *id)).collect::<Vec<_>>(), [(0, 0), (RT_ICON, 1), (RT_ICON, 2), (RT_GROUP_ICON, 1), (RT_MANIFEST, 1)]);
        assert_eq!(all[1].2, b"PNG-16");
        assert_eq!(all[2].2, b"PNG-32-image");
        let group = &all[3].2;
        assert_eq!(&group[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(group.len(), 6 + 14 * 2);
        assert_eq!(&group[6 + 12..6 + 14], &1u16.to_le_bytes(), "the first entry names RT_ICON 1");
        assert_eq!(&group[6 + 14 + 12..6 + 28], &2u16.to_le_bytes());
        assert_eq!(String::from_utf8(all[4].2.clone()).unwrap(), text);
    }

    #[test]
    fn the_manifest_says_what_windows_reads() {
        let text = manifest(&Manifest::default());
        for needle in ["level=\"asInvoker\"", "8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a", "35138b9a-5d96-4fbd-8e2d-a2440225f93a", "PerMonitorV2", "<longPathAware", "true</longPathAware>"] {
            assert!(text.contains(needle), "{needle}");
        }
        assert!(!text.contains("Common-Controls"));
        assert!(manifest(&Manifest { name: "x", common_controls: true }).contains("Common-Controls"));
    }

    #[test]
    fn a_broken_icon_is_refused() {
        assert!(res(Some(b"not an icon"), "").is_err());
        let mut cut = ico();
        cut.truncate(30);
        assert!(res(Some(&cut), "").is_err());
    }

    #[test]
    fn the_repository_icon_converts() {
        let ico = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/ghost-tv.ico")).unwrap();
        let all = read(&res(Some(&ico), "").unwrap());
        assert!(all.iter().filter(|(k, _, _)| *k == RT_ICON).count() >= 4, "every size the shell asks for");
    }
}
