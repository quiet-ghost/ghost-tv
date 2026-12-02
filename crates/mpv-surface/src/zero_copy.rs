//! The render thread's GPU-only frame path (see [`crate::vk_bridge`]): mpv renders into a Vulkan
//! image GL imports, Vulkan blits it into one of a few linear dmabufs, and Rune copies that GPU
//! to GPU. Any failure here makes the caller fall back to reading frames back through the CPU.

use crate::gl::{self, Egl, Gl, GlInterop, SharedTarget};
use crate::vk_bridge::{self, Bridge, LinearImage, Semaphores, SharedImage};
use rune::NativeSurface;
use rune::native_surface::linux::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, Dmabuf, DmabufBuffer, DmabufPlane};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The GPU-only path on Rune's GPU. `Ok(None)` while Rune has no GPU that imports dmabufs yet
/// (no window drawn, or a driver without the extensions): frames are read back meanwhile.
pub fn start(gl: &Gl, _surface: &NativeSurface) -> Result<Option<ZeroCopy>, ()> {
    let Some(target) = rune::native_surface::linux::import_target() else { return Ok(None) };
    ZeroCopy::new(gl, target.render_node.as_deref())
        .map(Some)
        .map_err(|e| eprintln!("mpv-surface: the GPU-only frame path is unavailable, copying frames through the CPU instead: {e}"))
}

/// Shows a frame [`ZeroCopy::present`] returned.
pub fn push(surface: &NativeSurface, frame: Dmabuf, frame_id: u64) -> Result<(), String> {
    surface.push_dmabuf(frame, frame_id)
}

/// Linear buffers per size: one Rune may be copying, one pushed and not yet drawn, one to blit
/// into. A frame replaced before it's drawn frees its buffer at once, so two are rarely busy.
const SLOTS: usize = 3;

pub struct ZeroCopy {
    bridge: Bridge,
    interop: GlInterop,
    sems: Semaphores,
    /// GL's names for `sems`: rendered (GL → Vulkan) and blitted (Vulkan → GL).
    rendered: u32,
    blitted: u32,
    frames: Option<Frames>,
    /// Why Rune couldn't read a frame, once it couldn't.
    failed: Arc<Mutex<Option<String>>>,
}

/// Everything sized to the element.
struct Frames {
    shared: SharedImage,
    target: SharedTarget,
    slots: Vec<Slot>,
}

struct Slot {
    image: LinearImage,
    buffer: Arc<DmabufBuffer>,
    /// Pushed to Rune and not yet read or replaced.
    busy: Arc<AtomicBool>,
}

/// Frees its slot when Rune has read the frame or dropped it unread.
struct Release {
    busy: Arc<AtomicBool>,
}

impl Drop for Release {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

impl ZeroCopy {
    /// Sets up the bridge on the GPU at `render_node`, with the GL context current.
    pub fn new(gl: &Gl, render_node: Option<&str>) -> Result<Self, String> {
        let interop = GlInterop::load()?;
        let bridge = Bridge::new(render_node)?;
        let (sems, rendered_fd, blitted_fd) = bridge.semaphores()?;
        let rendered = interop.import_semaphore(rendered_fd);
        let blitted = interop.import_semaphore(blitted_fd);
        // SAFETY: a plain error query on the current context.
        let error = unsafe { (gl.glGetError)() };
        let zero = Self { bridge, interop, sems, rendered, blitted, frames: None, failed: Arc::default() };
        if error != 0 {
            zero.destroy(gl);
            return Err(format!("GL couldn't import Vulkan's semaphores (error {error:#x})"));
        }
        Ok(zero)
    }

    pub fn size(&self) -> [u32; 2] {
        self.frames.as_ref().map_or([0, 0], |f| f.shared.size)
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
        let (shared, fd) = self.bridge.shared_image(size)?;
        let target = match self.interop.import_image(gl, fd, shared.bytes, size) {
            Ok(t) => t,
            Err(e) => {
                self.bridge.free_shared(shared);
                return Err(e);
            }
        };
        let mut frames = Frames { shared, target, slots: Vec::with_capacity(SLOTS) };
        for _ in 0..SLOTS {
            let made = self.bridge.linear_image(&frames.shared).and_then(|(image, fd)| {
                let plane = DmabufPlane { fd, offset: image.offset, stride: image.pitch, modifier: DRM_FORMAT_MOD_LINEAR };
                match DmabufBuffer::new(plane, size, DRM_FORMAT_ARGB8888) {
                    Ok(buffer) => Ok(Slot { image, buffer: Arc::new(buffer), busy: Arc::default() }),
                    Err(e) => {
                        self.bridge.free_linear(image);
                        Err(e)
                    }
                }
            });
            match made {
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

    /// Hands the frame mpv just rendered to Rune: blits it into a free dmabuf and returns that
    /// frame to push. None when every buffer is still Rune's (the frame is dropped).
    pub fn present(&mut self, gl: &Gl) -> Result<Option<Dmabuf>, String> {
        if let Some(why) = self.failed.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(why);
        }
        let Some(frames) = self.frames.as_ref() else { return Ok(None) };
        let Some(slot) = frames.slots.iter().find(|s| !s.busy.load(Ordering::Acquire)) else { return Ok(None) };
        self.interop.signal(gl, self.rendered, &frames.target);
        let blitted = self.bridge.blit(&slot.image, &self.sems);
        // Always taken back, so the semaphore is unsignalled for the next frame. The blit is
        // already done (`blit` waited for it), so this costs GL nothing.
        self.interop.wait(self.blitted, &frames.target);
        blitted?;
        slot.busy.store(true, Ordering::Release);
        let release = Release { busy: slot.busy.clone() };
        let failed = self.failed.clone();
        Ok(Some(Dmabuf::new(slot.buffer.clone()).on_read(move |read| {
            if let Err(why) = read {
                *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Rune couldn't read the shared frame: {why}"));
            }
            drop(release);
        })))
    }

    fn free_frames(&mut self, gl: &Gl) {
        let Some(frames) = self.frames.take() else { return };
        // Buffers Rune still reads stay alive through its own import of the dmabuf.
        self.bridge.idle();
        self.interop.release(gl, frames.target);
        for slot in frames.slots {
            self.bridge.free_linear(slot.image);
        }
        self.bridge.free_shared(frames.shared);
    }

    /// Frees everything, with the GL context current.
    pub fn destroy(mut self, gl: &Gl) {
        self.free_frames(gl);
        self.bridge.idle();
        self.interop.delete_semaphore(self.rendered);
        self.interop.delete_semaphore(self.blitted);
        self.bridge.free_semaphores(self.sems);
    }
}

/// Checks the zero-copy path on this machine without mpv: GL clears a Vulkan image, Vulkan
/// blits it into a linear dmabuf, and the dmabuf is mapped to check the pixel. Returns what it
/// found.
pub fn probe() -> Result<String, String> {
    use std::os::fd::AsRawFd;
    let _egl = Egl::surfaceless()?;
    let gl = Gl::load()?;
    let interop = GlInterop::load()?;
    let vk = vk_bridge::Bridge::new(None)?;
    let size = [640u32, 360u32];
    let (shared, shared_fd) = vk.shared_image(size)?;
    let target = interop.import_image(&gl, shared_fd, shared.bytes, size)?;
    let (linear, dmabuf) = vk.linear_image(&shared)?;
    let (sems, rendered_fd, blitted_fd) = vk.semaphores()?;
    let rendered = interop.import_semaphore(rendered_fd);
    let blitted = interop.import_semaphore(blitted_fd);
    let mut report = format!("linear {}x{} pitch {} offset {}", size[0], size[1], linear.pitch, linear.offset);
    let t0 = Instant::now();
    for round in 0..3 {
        // SAFETY: GL on the current context; names made above.
        unsafe {
            if round > 0 {
                interop.wait(blitted, &target);
            }
            (gl.glBindFramebuffer)(gl::GL_FRAMEBUFFER, target.fbo);
            (gl.glViewport)(0, 0, size[0] as i32, size[1] as i32);
            (gl.glClearColor)(1.0, 0.5, 0.0, 1.0);
            (gl.glClear)(0x4000);
        }
        interop.signal(&gl, rendered, &target);
        vk.blit(&linear, &sems)?;
    }
    interop.wait(blitted, &target);
    // SAFETY: GL on the current context.
    let error = unsafe { (gl.glGetError)() };
    report += &format!("; 3 frames in {:?}; GL error {error:#x}", t0.elapsed());
    let len = linear.offset as usize + linear.pitch as usize * size[1] as usize;
    // SAFETY: a read-only map of the whole dmabuf, unmapped below.
    unsafe {
        let p = libc::mmap(ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, dmabuf.as_raw_fd(), 0);
        if p == libc::MAP_FAILED {
            report += &format!("; mmap failed ({})", std::io::Error::last_os_error());
        } else {
            let px = std::slice::from_raw_parts((p as *const u8).add(linear.offset as usize + linear.pitch as usize * 10 + 40), 4);
            report += &format!("; pixel BGRA={px:?} (want [0, 128, 255, 255])");
            libc::munmap(p, len);
        }
    }
    vk.idle();
    interop.delete_semaphore(rendered);
    interop.delete_semaphore(blitted);
    interop.release(&gl, target);
    vk.free_linear(linear);
    vk.free_shared(shared);
    vk.free_semaphores(sems);
    Ok(report)
}
