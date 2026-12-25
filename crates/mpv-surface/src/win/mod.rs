//! The Windows side: libmpv loaded at run time ([`libmpv`]), its C runtime's descriptors for
//! piped streams ([`crt`]), a hidden WGL context ([`wgl`]) whose frames are shared with Rune's
//! D3D12 device through D3D11 ([`zero_copy`]), and the D3D11 pieces both renderers use: the device
//! ([`d3d`]), those shared textures ([`shared_frames`]) and the video's layer ([`layer`]).

// WGL and GL entry points are declared `extern "C"` (as on Linux): Windows' `APIENTRY` is
// `__stdcall`, which is the C calling convention on x64 only. ghost-tv ships x64 only.
#[cfg(not(target_arch = "x86_64"))]
compile_error!("mpv-surface on Windows is x64 only: its GL and WGL bindings assume the x64 calling convention.");

pub mod crt;
pub(crate) mod d3d;
pub(crate) mod layer;
pub mod libmpv;
pub(crate) mod shared_frames;
pub mod wgl;
pub mod zero_copy;
