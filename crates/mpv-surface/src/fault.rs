//! Makes one thing in the Direct3D renderer fail, to check by hand what takes over: `MPV_SURFACE_FAULT=<name>`
//! in a build with the `faults` feature, which the app never enables.

/// Whether `name` is the fault asked for.
#[cfg(feature = "faults")]
pub(crate) fn hit(name: &str) -> bool {
    std::env::var_os("MPV_SURFACE_FAULT").is_some_and(|fault| fault == name)
}

/// Without the feature, never.
#[cfg(not(feature = "faults"))]
pub(crate) const fn hit(_name: &str) -> bool {
    false
}

pub(crate) fn note(text: std::fmt::Arguments<'_>) {
    static ON: std::sync::OnceLock<Option<std::time::Instant>> = std::sync::OnceLock::new();
    if let Some(from) = ON.get_or_init(|| std::env::var_os("MPV_SURFACE_NOTES").map(|_| std::time::Instant::now())) {
        eprintln!("note {:.3} {text}", from.elapsed().as_secs_f64());
    }
}
pub(crate) fn settle() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("MPV_SURFACE_SETTLE").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}
