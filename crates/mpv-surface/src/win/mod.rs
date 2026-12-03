//! The Windows side: libmpv loaded at run time ([`libmpv`]), its C runtime's descriptors for
//! piped streams ([`crt`]), a hidden WGL context ([`wgl`]) and frames shared with Rune's D3D12
//! device through D3D11 ([`zero_copy`]).

// WGL and GL entry points are declared `extern "C"` (as on Linux): Windows' `APIENTRY` is
// `__stdcall`, which is the C calling convention on x64 only. ghost-tv ships x64 only.
#[cfg(not(target_arch = "x86_64"))]
compile_error!("mpv-surface on Windows is x64 only: its GL and WGL bindings assume the x64 calling convention.");

pub mod crt;
pub mod libmpv;
pub mod wgl;
pub mod zero_copy;
