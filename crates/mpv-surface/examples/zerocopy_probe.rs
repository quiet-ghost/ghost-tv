//! `cargo run -p mpv-surface --example zerocopy_probe`: does the GPU-only frame path work on this
//! machine? GL draws into Vulkan memory, Vulkan blits it into a linear dmabuf, and the dmabuf's
//! pixel is checked, all without mpv or a window.
fn main() {
    match mpv_surface::probe_zero_copy() {
        Ok(report) => println!("zero-copy probe: OK: {report}"),
        Err(e) => println!("zero-copy probe: FAILED: {e}"),
    }
}
