//! Which build of the app this is, for the label in the window's bottom-right corner and Settings → About.

/// The app's version (`Cargo.toml`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether this is a development build: `cargo run`, `bun run app` and `bun run desktop` build without `--release`.
pub fn development() -> bool {
    cfg!(debug_assertions)
}

/// The corner label: `v0.1.0` for a release build, `Dev build` for a development one.
pub fn label(development: bool, version: &str) -> String {
    if development {
        "Dev build".to_string()
    } else {
        format!("v{version}")
    }
}

/// What hovering the label says: the full version and the kind of build.
pub fn describe(development: bool, version: &str) -> String {
    if development {
        format!("ghost-stream {version} · development build (unoptimised, with debug checks)")
    } else {
        format!("ghost-stream {version} · release build")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_builds_show_the_version_and_development_builds_say_so() {
        assert_eq!(label(false, "0.1.0"), "v0.1.0");
        assert_eq!(label(true, "0.1.0"), "Dev build");
        assert!(describe(true, "0.1.0").contains("0.1.0"));
        assert!(describe(false, "0.1.0").ends_with("release build"));
    }
}
