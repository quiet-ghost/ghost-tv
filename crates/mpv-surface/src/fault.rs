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
