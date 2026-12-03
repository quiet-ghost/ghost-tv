//! `cargo run -p mpv-surface --example zerocopy_probe`: does the GPU-only frame path work on this
//! machine, and will the player use it? Linux: the player's start-up self-test (GL draws frames of
//! known colours into Vulkan memory, Vulkan blits them into linear dmabufs, and each is imported
//! again as Rune imports it and checked), and whether the GPU is one that reads frames back anyway.
//! Windows: GL clears a D3D11 texture and D3D11 reads its pixel. All without mpv or a window.
fn main() {
    match mpv_surface::probe_zero_copy() {
        Ok(report) => println!("zero-copy probe: OK: {report}"),
        Err(e) => println!("zero-copy probe: FAILED: {e}"),
    }
}
