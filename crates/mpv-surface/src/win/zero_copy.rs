//! The render thread's GPU-only frame path on Windows: mpv renders (GL) into a D3D11 texture
//! through `WGL_NV_DX_interop2`, D3D11 copies it into one of a few textures shared by name, and
//! Rune's D3D12 device copies that one GPU to GPU (`NativeSurface::push_shared`), then signals a
//! shared fence so the texture can be written again. Any failure here makes the caller fall back to
//! reading frames back through the CPU.

use crate::gl::{GL_COLOR_ATTACHMENT0, GL_COLOR_BUFFER_BIT, GL_FRAMEBUFFER, GL_FRAMEBUFFER_COMPLETE, GL_TEXTURE_2D, Gl, gl_fns};
use crate::win::wgl::{self, Context, Interop, Shared};
use crate::win_plan::{DX_INTEROP, GpuStart, free_slot, gpu_start, has_extension, shared_name};
use rune::NativeSurface;
use rune::native_surface::windows::{SharedTexture, adapter_luid};
use std::ffi::{CStr, c_char};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Foundation::{GENERIC_ALL, HANDLE, HMODULE, LUID, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_FENCE_FLAG, D3D11_FENCE_FLAG_NONE, D3D11_FENCE_FLAG_SHARED, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Device5, ID3D11DeviceContext,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIAdapter, IDXGIFactory4,
    IDXGIResource1,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{HSTRING, Interface};

/// Shared textures per size: one Rune may be copying, one pushed and not yet drawn, one to copy
/// into. A frame replaced before it's drawn is freed by the next one Rune reads.
const SLOTS: usize = 3;
/// How long D3D11 may take to copy one frame before this path is given up.
const COPY_TIMEOUT_MS: u32 = 1000;

/// Numbers each [`ZeroCopy`] in the process, for the names its shared objects get.
static PLAYERS: AtomicU64 = AtomicU64::new(0);

/// The GPU-only path on Rune's adapter. `Ok(None)` while Rune hasn't drawn a window with D3D12
/// yet: frames are read back meanwhile. Logs which path frames take once that's known.
pub fn start(_gl: &Gl, surface: &NativeSurface) -> Result<Option<ZeroCopy>, ()> {
    let started = match gpu_start(adapter_luid(), &wgl::extensions()) {
        GpuStart::Wait => return Ok(None),
        GpuStart::Unavailable(why) => Err(why),
        GpuStart::Try { luid } => ZeroCopy::new(luid, surface.clone()),
    };
    match started {
        Ok(z) => {
            eprintln!("mpv-surface: frames stay on the GPU ({DX_INTEROP} into D3D11 textures shared with Rune's D3D12 device)");
            Ok(Some(z))
        }
        Err(e) => {
            eprintln!("mpv-surface: the GPU-only frame path is unavailable, copying frames through the CPU instead: {e}");
            Err(())
        }
    }
}

/// Shows a frame [`ZeroCopy::present`] returned.
pub fn push(surface: &NativeSurface, frame: SharedTexture, frame_id: u64) -> Result<(), String> {
    surface.push_shared(frame, frame_id)
}

/// A D3D11 device, on Rune's adapter or the default one.
struct D3d {
    device: ID3D11Device,
    context: ID3D11DeviceContext4,
}

impl D3d {
    /// On the adapter with `luid` (`(HighPart, LowPart)`), or the first one.
    fn new(luid: Option<(i32, u32)>) -> Result<Self, String> {
        // SAFETY: plain D3D11 and DXGI calls with valid arguments and out-pointers to locals.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().map_err(failed("CreateDXGIFactory1"))?;
            let adapter: IDXGIAdapter = match luid {
                Some((high, low)) => factory.EnumAdapterByLuid(LUID { LowPart: low, HighPart: high }).map_err(failed("EnumAdapterByLuid"))?,
                None => factory.EnumAdapters(0).map_err(failed("EnumAdapters"))?,
            };
            let (mut device, mut context): (Option<ID3D11Device>, Option<ID3D11DeviceContext>) = (None, None);
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(failed("D3D11CreateDevice"))?;
            let device = device.ok_or("D3D11CreateDevice returned no device")?;
            let context = context.ok_or("D3D11CreateDevice returned no context")?;
            // ID3D11DeviceContext4 (fences): Windows 10 1703 or later.
            let context = context.cast::<ID3D11DeviceContext4>().map_err(failed("D3D11 fences (ID3D11DeviceContext4)"))?;
            Ok(Self { device, context })
        }
    }

    fn texture(&self, [w, h]: [u32; 2], kind: Kind) -> Result<ID3D11Texture2D, String> {
        let (usage, bind, cpu, misc) = match kind {
            Kind::Render => (D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0, 0, D3D11_RESOURCE_MISC_SHARED.0),
            Kind::Named => (
                D3D11_USAGE_DEFAULT,
                D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0,
                0,
                D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0,
            ),
            Kind::Staging => (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0, 0),
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind as u32,
            CPUAccessFlags: cpu as u32,
            MiscFlags: misc as u32,
        };
        let mut texture = None;
        // SAFETY: a valid description and an out-pointer to a local.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|e| format!("a {w}x{h} D3D11 texture: {}", e.message()))?;
        texture.ok_or_else(|| format!("a {w}x{h} D3D11 texture: none returned"))
    }

    fn fence(&self, flag: D3D11_FENCE_FLAG) -> Result<ID3D11Fence, String> {
        let device = self.device.cast::<ID3D11Device5>().map_err(|e| format!("D3D11 fences (ID3D11Device5): {}", e.message()))?;
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: an out-pointer to a local.
        unsafe { device.CreateFence(0, flag, &mut fence) }.map_err(|e| format!("a D3D11 fence: {}", e.message()))?;
        fence.ok_or_else(|| "a D3D11 fence: none returned".into())
    }
}

fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what} failed: {}", e.message())
}

/// What a D3D11 texture is for.
enum Kind {
    /// GL renders into it (registered with the interop).
    Render,
    /// Rune opens it by name.
    Named,
    /// The CPU reads it (the probe).
    Staging,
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

/// A texture Rune opens by `name`.
struct Slot {
    texture: ID3D11Texture2D,
    /// Keeps the name valid.
    _handle: OwnedHandle,
    name: String,
    /// The release value of the last frame pushed from it.
    pushed: Option<u64>,
}

/// Everything sized to the element.
struct Frames {
    size: [u32; 2],
    target: Target,
    slots: Vec<Slot>,
}

pub struct ZeroCopy {
    d3d: D3d,
    interop: Interop,
    /// D3D11 signals it once a frame's copy is done; the render thread waits for that on `event`.
    copied: ID3D11Fence,
    copied_value: u64,
    event: OwnedHandle,
    /// Rune signals it to a frame's value once it has read the frame.
    release: ID3D11Fence,
    _release_handle: OwnedHandle,
    release_name: String,
    /// The last frame's release value.
    value: u64,
    player: u64,
    /// Counts sizes, so a resize's textures get new names.
    generation: u64,
    /// Where Rune reports a frame it couldn't read.
    surface: NativeSurface,
    frames: Option<Frames>,
}

impl ZeroCopy {
    /// Sets up D3D11 on Rune's adapter and opens it for GL, with the GL context current.
    fn new(luid: (i32, u32), surface: NativeSurface) -> Result<Self, String> {
        let d3d = D3d::new(Some(luid))?;
        let interop = Interop::open(d3d.device.as_raw())?;
        let copied = d3d.fence(D3D11_FENCE_FLAG_NONE)?;
        let release = d3d.fence(D3D11_FENCE_FLAG_SHARED)?;
        let player = PLAYERS.fetch_add(1, Ordering::Relaxed) + 1;
        let release_name = shared_name(std::process::id(), player, "release");
        // SAFETY: shares a live fence by a name unique to this player; the handle is owned below.
        let handle = unsafe { release.CreateSharedHandle(None, GENERIC_ALL.0, &HSTRING::from(&release_name)) }
            .map_err(|e| format!("sharing the release fence: {}", e.message()))?;
        let release_handle = owned(handle);
        // SAFETY: an unnamed auto-reset event, owned below.
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(|e| format!("CreateEvent failed: {}", e.message()))?;
        Ok(Self {
            d3d,
            interop,
            copied,
            copied_value: 0,
            event: owned(event),
            release,
            _release_handle: release_handle,
            release_name,
            value: 0,
            player,
            generation: 0,
            surface,
            frames: None,
        })
    }

    pub fn size(&self) -> [u32; 2] {
        self.frames.as_ref().map_or([0, 0], |f| f.size)
    }

    /// The framebuffer mpv renders into, when sized.
    pub fn fbo(&self) -> Option<u32> {
        self.frames.as_ref().map(|f| f.target.fbo)
    }

    /// Reallocates for `size`; zero frees everything.
    pub fn resize(&mut self, gl: &Gl, size: [u32; 2]) -> Result<(), String> {
        self.free_frames(gl);
        if size.contains(&0) {
            return Ok(());
        }
        self.generation += 1;
        let target = Target::new(gl, &self.d3d, &self.interop, size)?;
        let mut frames = Frames { size, target, slots: Vec::with_capacity(SLOTS) };
        for i in 0..SLOTS {
            match self.slot(size, i) {
                Ok(slot) => frames.slots.push(slot),
                Err(e) => {
                    self.frames = Some(frames);
                    self.free_frames(gl);
                    return Err(e);
                }
            }
        }
        self.frames = Some(frames);
        Ok(())
    }

    fn slot(&self, size: [u32; 2], i: usize) -> Result<Slot, String> {
        let texture = self.d3d.texture(size, Kind::Named)?;
        let name = shared_name(std::process::id(), self.player, &format!("{}-{i}", self.generation));
        let resource = texture.cast::<IDXGIResource1>().map_err(|e| format!("IDXGIResource1: {}", e.message()))?;
        let access = DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0;
        // SAFETY: shares a live texture by a name unique to this player and size; the handle is owned below.
        let handle = unsafe { resource.CreateSharedHandle(None, access, &HSTRING::from(&name)) }
            .map_err(|e| format!("sharing a frame texture: {}", e.message()))?;
        Ok(Slot { texture, _handle: owned(handle), name, pushed: None })
    }

    /// Hands the frame mpv just rendered to Rune: copies it into a free shared texture and returns
    /// that frame to push. None when Rune may still read every one (the frame is dropped).
    pub fn present(&mut self, _gl: &Gl) -> Result<Option<SharedTexture>, String> {
        if self.value > 0
            && let Some(why) = self.surface.last_error()
        {
            return Err(format!("Rune couldn't read the shared frame: {why}"));
        }
        let Some(frames) = self.frames.as_mut() else { return Ok(None) };
        // SAFETY: a plain query on a live fence.
        let completed = unsafe { self.release.GetCompletedValue() };
        let pushed: Vec<Option<u64>> = frames.slots.iter().map(|s| s.pushed).collect();
        let Some(slot) = free_slot(&pushed, completed).and_then(|i| frames.slots.get_mut(i)) else { return Ok(None) };
        self.interop.unlock(&mut frames.target.shared)?;
        self.copied_value += 1;
        // SAFETY: D3D11 calls on live objects of this device; the target is D3D11's while unlocked.
        let copied = unsafe {
            self.d3d.context.CopyResource(&slot.texture, &frames.target.texture);
            let signalled = self.d3d.context.Signal(&self.copied, self.copied_value);
            self.d3d.context.Flush();
            signalled.map_err(|e| format!("signalling the copy fence: {}", e.message()))
        }
        .and_then(|()| wait(&self.copied, self.copied_value, &self.event));
        // Back to GL for the next frame, whatever happened to this one.
        self.interop.lock(&mut frames.target.shared)?;
        copied?;
        self.value += 1;
        slot.pushed = Some(self.value);
        let [w, h] = frames.size;
        Ok(Some(SharedTexture::named(&slot.name, w, h).release_fence(&self.release_name, self.value)))
    }

    fn free_frames(&mut self, gl: &Gl) {
        let Some(frames) = self.frames.take() else { return };
        // Textures Rune still reads stay alive through its own references to them.
        frames.target.release(gl, &self.interop);
    }

    /// Frees everything, with the GL context current.
    pub fn destroy(mut self, gl: &Gl) {
        self.free_frames(gl);
    }
}

/// Waits on the CPU until `fence` reaches `value`.
fn wait(fence: &ID3D11Fence, value: u64, event: &OwnedHandle) -> Result<(), String> {
    let event = HANDLE(event.as_raw_handle());
    // SAFETY: a live fence and event.
    unsafe { fence.SetEventOnCompletion(value, event) }.map_err(|e| format!("waiting for the copy: {}", e.message()))?;
    // SAFETY: a live event.
    match unsafe { WaitForSingleObject(event, COPY_TIMEOUT_MS) } {
        WAIT_OBJECT_0 => Ok(()),
        other => Err(format!("D3D11 didn't finish copying a frame within {COPY_TIMEOUT_MS} ms (wait result {:#x})", other.0)),
    }
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: a handle just created for the caller, owned by nothing else.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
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
    let d3d = D3d::new(None)?;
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
    let read = interop.unlock(&mut target.shared).and_then(|()| read_pixel(&d3d, &target.texture, size));
    target.release(&gl, &interop);
    let pixel = read?;
    report += &format!("; {DX_INTEROP} works: pixel BGRA={pixel:?} (want [0, 128, 255, 255])");
    Ok(report)
}

/// The pixel at (10, 10) of `texture`, as BGRA.
fn read_pixel(d3d: &D3d, texture: &ID3D11Texture2D, size: [u32; 2]) -> Result<[u8; 4], String> {
    let staging = d3d.texture(size, Kind::Staging)?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: D3D11 calls on live textures of one device; the mapping is read within its row
    // pitch, then unmapped.
    unsafe {
        d3d.context.CopyResource(&staging, texture);
        d3d.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(|e| format!("mapping the probe texture: {}", e.message()))?;
        let at = mapped.RowPitch as usize * 10 + 40;
        let px = std::slice::from_raw_parts((mapped.pData as *const u8).add(at), 4);
        let pixel = [px[0], px[1], px[2], px[3]];
        d3d.context.Unmap(&staging, 0);
        Ok(pixel)
    }
}
