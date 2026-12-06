//! The setup's icon and manifest (`win_res`): `asInvoker`, so Windows never asks for an administrator
//! for a program whose name says "setup", the Windows versions it supports, per-monitor DPI, long
//! paths and Common Controls 6 for its message boxes.

fn main() {
    let target = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
    if !(target("CARGO_CFG_TARGET_OS", "windows") && target("CARGO_CFG_TARGET_ENV", "msvc")) {
        return;
    }
    let icon_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/ghost-tv.ico");
    println!("cargo:rerun-if-changed={icon_path}");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    let manifest = win_res::manifest(&win_res::Manifest { name: "QuietGhost.GhostTv.Setup", common_controls: true });
    let res = std::fs::read(icon_path).map_err(|e| format!("{icon_path}: {e}")).and_then(|icon| win_res::write(&out, "setup", Some(&icon), &manifest));
    match res {
        Ok(res) => win_res::link(Some("ghost-tv-setup"), &res),
        Err(e) => panic!("the setup's Windows resources: {e}"),
    }
}
