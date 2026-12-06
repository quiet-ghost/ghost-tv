//! The setup's manifest says `asInvoker`: it installs for the user, so Windows never asks for an
//! administrator, as it may guess for a program whose name says "setup".

fn main() {
    let target = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
    if target("CARGO_CFG_TARGET_OS", "windows") && target("CARGO_CFG_TARGET_ENV", "msvc") {
        println!("cargo:rustc-link-arg-bin=ghost-tv-setup=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=ghost-tv-setup=/MANIFESTUAC:level='asInvoker'");
    }
}
