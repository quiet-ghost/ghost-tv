//! The render thread's GPU-only frame path on Windows: mpv renders (GL) into a D3D11 texture
//! through `WGL_NV_DX_interop2`, D3D11 copies it into one of a few textures shared by name
//! ([`SharedFrames`]) and Rune's D3D12 device copies that one GPU to GPU. Any failure here makes
//! the caller fall back to reading frames back through the CPU.

use crate::gl::{GL_COLOR_ATTACHMENT0, GL_COLOR_BUFFER_BIT, GL_FRAMEBUFFER, GL_FRAMEBUFFER_COMPLETE, GL_TEXTURE_2D, Gl, gl_fns};
use crate::win::d3d::{D3d, Kind};
use crate::win::shared_frames::SharedFrames;
use crate::win::wgl::{self, Context, Interop, Shared};
use crate::win_plan::{DX_INTEROP, GpuStart, gpu_start, has_extension};
use rune::NativeSurface;
use rune::native_surface::windows::{SharedTexture, adapter_luid};
use std::ffi::{CStr, c_char};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::core::Interface;

/// The GPU-only path on Rune's adapter. `Ok(None)` while Rune hasn't drawn a window with D3D12
/// yet: frames are read back meanwhile. Once known, also returns which path frames take, for the
/// caller to print.
pub fn start(_gl: &Gl, surface: &NativeSurface) -> Result<Option<(ZeroCopy, String)>, String> {
    let started = match gpu_start(adapter_luid(), &wgl::extensions()) {
        GpuStart::Wait => return Ok(None),
        GpuStart::Unavailable(why) => Err(why),
        GpuStart::Try { luid } => ZeroCopy::new(luid, surface.clone()),
    };
    match started {
        Ok(z) => Ok(Some((z, format!("frames stay on the GPU ({DX_INTEROP} into D3D11 textures shared with Rune's D3D12 device)")))),
        Err(e) => Err(format!("the GPU-only frame path is unavailable, copying frames through the CPU instead: {e}")),
    }
}

/// Shows a frame [`ZeroCopy::present`] returned.
pub fn push(surface: &NativeSurface, frame: SharedTexture, frame_id: u64) -> Result<(), String> {
    surface.push_shared(frame, frame_id)
}

/// The texture mpv renders into, as D3D11 and GL see it.
struct Target {
    texture: ID3D11Texture2D,
    shared: Shared,
    fbo: u32,
}

impl Target {
    /// Registered with GL and locked for it, with a complete framebuffer.
    fn new(gl: &Gl, d3d: &D3d, interop: &Interop, size: [u32; 2]) -> Result<Self, String> {
        let texture = d3d.texture(size, Kind::Render)?;
        let mut tex = 0;
        // SAFETY: a GL call on the current context with an out-pointer to a local.
        unsafe { (gl.glGenTextures)(1, &mut tex) };
        let shared = match interop.register(texture.as_raw(), tex) {
            Ok(shared) => shared,
            Err(e) => {
                // SAFETY: the name made above.
                unsafe { (gl.glDeleteTextures)(1, &tex) };
                return Err(e);
            }
        };
        let mut target = Self { texture, shared, fbo: 0 };
        if let Err(e) = interop.lock(&mut target.shared) {
            target.release(gl, interop);
            return Err(e);
        }
        // SAFETY: GL calls on the current context; the texture is GL's while locked.
        let status = unsafe {
            (gl.glGenFramebuffers)(1, &mut target.fbo);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, target.fbo);
            (gl.glFramebufferTexture2D)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            let status = (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER);
            (gl.glBindFramebuffer)(GL_FRAMEBUFFER, 0);
            status
        };
        if status != GL_FRAMEBUFFER_COMPLETE {
            target.release(gl, interop);
            return Err(format!("GL can't render into the shared D3D11 texture (framebuffer {status:#x})"));
        }
        Ok(target)
    }

    fn release(self, gl: &Gl, interop: &Interop) {
        let tex = self.shared.tex;
        interop.unregister(self.shared);
        // SAFETY: names this target made, on the current context.
        unsafe {
            if self.fbo != 0 {
                (gl.glDeleteFramebuffers)(1, &self.fbo);
            }
            (gl.glDeleteTextures)(1, &tex);
        }
    }
}

pub struct ZeroCopy {
    d3d: D3d,
    interop: Interop,
    frames: SharedFrames,
    /// Sized like `frames`, when they are.
    target: Option<Target>,
}

impl ZeroCopy {
    /// Sets up D3D11 on Rune's adapter and opens it for GL, with the GL context current.
    fn new(luid: (i32, u32), surface: NativeSurface) -> Result<Self, String> {
        let d3d = D3d::new(Some(luid), false)?;
        let interop = Interop::open(d3d.device.as_raw())?;
        let frames = SharedFrames::new(&d3d, surface)?;
        Ok(Self { d3d, interop, frames, target: None })
    }

    pub fn size(&self) -> [u32; 2] {
        self.frames.size()
    }

    /// The framebuffer mpv renders into, when sized.
    pub fn fbo(&self) -> Option<u32> {
        self.target.as_ref().map(|t| t.fbo)
    }

    /// Reallocates for `size`; zero frees everything.
    pub fn resize(&mut self, gl: &Gl, size: [u32; 2]) -> Result<(), String> {
        self.free_frames(gl);
        if size.contains(&0) {
            return Ok(());
        }
        let target = Target::new(gl, &self.d3d, &self.interop, size)?;
        match self.frames.resize(&self.d3d, size) {
            Ok(()) => {
                self.target = Some(target);
                Ok(())
            }
            Err(e) => {
                target.release(gl, &self.interop);
                Err(e)
            }
        }
    }

    /// Hands the frame mpv just rendered to Rune: copies it into a free shared texture and returns
    /// that frame to push. None when Rune may still read every one (the frame is dropped).
    pub fn present(&mut self, _gl: &Gl) -> Result<Option<SharedTexture>, String> {
        let free = self.frames.free()?;
        let (Some(slot), Some(target)) = (free, self.target.as_mut()) else { return Ok(None) };
        let Some(texture) = self.frames.texture(slot) else { return Ok(None) };
        self.interop.unlock(&mut target.shared)?;
        // SAFETY: a copy between live textures of one device and size; the target is D3D11's
        // while unlocked.
        unsafe { self.d3d.context.CopyResource(texture, &target.texture) };
        let frame = self.frames.finish(&self.d3d, slot);
        // Back to GL for the next frame, whatever happened to this one.
        self.interop.lock(&mut target.shared)?;
        frame.map(Some)
    }

    fn free_frames(&mut self, gl: &Gl) {
        if let Some(target) = self.target.take() {
            target.release(gl, &self.interop);
        }
        // Freeing can't fail.
        self.frames.resize(&self.d3d, [0, 0]).ok();
    }

    /// Frees everything, with the GL context current.
    pub fn destroy(mut self, gl: &Gl) {
        self.free_frames(gl);
    }
}

gl_fns! { GlInfo {
    glGetString: fn(u32) -> *const c_char;
} }

const GL_VENDOR: u32 = 0x1F00;
const GL_RENDERER: u32 = 0x1F01;
const GL_VERSION: u32 = 0x1F02;

/// Checks the GPU-only path on this machine without mpv or Rune: GL clears a D3D11 texture through
/// `WGL_NV_DX_interop2`, and D3D11 reads its pixel back. Returns what it found; a machine without
/// the extension is a finding (its frames are read back), not an error.
pub fn probe() -> Result<String, String> {
    let _context = Context::surfaceless()?;
    let gl = Gl::load()?;
    let info = GlInfo::load()?;
    let string = |name| {
        // SAFETY: a query on the current context; GL owns the returned string.
        let p = unsafe { (info.glGetString)(name) };
        // SAFETY: a NUL-terminated string GL keeps for the context's life.
        if p.is_null() { "?".to_owned() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    };
    let mut report = format!("GL {} on {} ({})", string(GL_VERSION), string(GL_RENDERER), string(GL_VENDOR));
    if !has_extension(&wgl::extensions(), DX_INTEROP) {
        return Ok(report + &format!("; no {DX_INTEROP}: frames would be copied through the CPU"));
    }
    let d3d = D3d::new(None, false)?;
    let interop = Interop::open(d3d.device.as_raw())?;
    let size = [64u32, 64u32];
    let mut target = Target::new(&gl, &d3d, &interop, size)?;
    // SAFETY: GL calls on the current context; the target is GL's while locked.
    let error = unsafe {
        (gl.glBindFramebuffer)(GL_FRAMEBUFFER, target.fbo);
        (gl.glViewport)(0, 0, size[0] as i32, size[1] as i32);
        (gl.glClearColor)(1.0, 0.5, 0.0, 1.0);
        (gl.glClear)(GL_COLOR_BUFFER_BIT);
        (gl.glBindFramebuffer)(GL_FRAMEBUFFER, 0);
        (gl.glFlush)();
        (gl.glGetError)()
    };
    report += &format!("; GL error {error:#x}");
    let read = interop.unlock(&mut target.shared).and_then(|()| d3d.read_bgra(&target.texture, size));
    target.release(&gl, &interop);
    let pixels = read?;
    // The pixel at (10, 10).
    let pixel = &pixels[(size[0] as usize * 10 + 10) * 4..][..4];
    report += &format!("; {DX_INTEROP} works: pixel BGRA={pixel:?} (want [0, 128, 255, 255])");
    Ok(report)
}
