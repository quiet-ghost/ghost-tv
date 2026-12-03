//! The render thread's GPU-only frame path (see [`crate::vk_bridge`]): mpv renders into a Vulkan
//! image GL imports, Vulkan blits it into one of a few linear dmabufs, and Rune copies that GPU
//! to GPU. Any failure here makes the caller fall back to reading frames back through the CPU.

use crate::gl::{Egl, Gl, GlInterop, SharedTarget};
use crate::vk_bridge::{Bridge, LinearImage, Semaphores, SharedImage};
use ash::vk;
use rune::NativeSurface;
use rune::native_surface::linux::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, Dmabuf, DmabufBuffer, DmabufPlane};
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The GPU-only path on Rune's GPU, once it has passed [`ZeroCopy::self_test`]. `Ok(None)` while
/// Rune has no GPU that imports dmabufs yet (no window drawn, or a driver without the
/// extensions): frames are read back meanwhile. `Err` says why on stderr; frames are then read
/// back for good.
pub fn start(gl: &Gl, _surface: &NativeSurface) -> Result<Option<ZeroCopy>, ()> {
    let Some(target) = rune::native_surface::linux::import_target() else { return Ok(None) };
    let mut zero = ZeroCopy::new(gl, target.render_node.as_deref())
        .map_err(|e| eprintln!("mpv-surface: the GPU-only frame path is unavailable, copying frames through the CPU instead: {e}"))?;
    let forced = crate::readback_choice() == crate::Readback::Never;
    if let Some(why) = readback_reason(zero.bridge.driver()).filter(|_| !forced) {
        eprintln!("mpv-surface: copying frames through the CPU on this GPU: {why} (MPV_SURFACE_READBACK=0 tries the GPU-only path anyway)");
        zero.destroy(gl);
        return Err(());
    }
    let t0 = Instant::now();
    match zero.self_test(gl) {
        Ok(()) => {
            eprintln!("mpv-surface: frames stay on the GPU (self-test passed in {:.0?})", t0.elapsed());
            Ok(Some(zero))
        }
        Err(e) => {
            eprintln!("mpv-surface: the GPU-only frame path failed its self-test, copying frames through the CPU instead: {e}");
            zero.destroy(gl);
            Err(())
        }
    }
}

/// Why frames from a GPU on `driver` are read back rather than shared, when they are.
fn readback_reason(driver: vk::DriverId) -> Option<&'static str> {
    // Rune copies each shared frame into a texture of its own and draws that; on Intel's driver
    // the draw sometimes sees the texture blank, and the video flickers. The frames themselves are
    // right (the self-test checks them), so the fault is past them, in Rune's copy.
    (driver == vk::DriverId::INTEL_OPEN_SOURCE_MESA).then_some("Rune's copy of a shared frame sometimes draws blank on Intel's Vulkan driver, which makes the video flicker")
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
    /// A second handle on the dmabuf, for [`ZeroCopy::self_test`] to import it as Rune does.
    export: OwnedFd,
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
                let export = match fd.try_clone() {
                    Ok(e) => e,
                    Err(e) => {
                        self.bridge.free_linear(image);
                        return Err(format!("couldn't duplicate the dmabuf's descriptor ({e})"));
                    }
                };
                let plane = DmabufPlane { fd, offset: image.offset, stride: image.pitch, modifier: DRM_FORMAT_MOD_LINEAR };
                match DmabufBuffer::new(plane, size, DRM_FORMAT_ARGB8888) {
                    Ok(buffer) => Ok(Slot { image, buffer: Arc::new(buffer), export, busy: Arc::default() }),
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
        let Some((index, release)) = self.blit(gl)? else { return Ok(None) };
        let Some(slot) = self.frames.as_ref().and_then(|f| f.slots.get(index)) else { return Ok(None) };
        let failed = self.failed.clone();
        Ok(Some(Dmabuf::new(slot.buffer.clone()).on_read(move |read| {
            if let Err(why) = read {
                *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Rune couldn't read the shared frame: {why}"));
            }
            drop(release);
        })))
    }

    /// Blits the frame mpv just rendered into a free slot: its index, and what frees it again.
    fn blit(&self, gl: &Gl) -> Result<Option<(usize, Release)>, String> {
        let Some(frames) = self.frames.as_ref() else { return Ok(None) };
        let Some((index, slot)) = frames.slots.iter().enumerate().find(|(_, s)| !s.busy.load(Ordering::Acquire)) else { return Ok(None) };
        self.interop.signal(gl, self.rendered, &frames.target);
        let blitted = self.bridge.blit(&slot.image, &self.sems);
        // Always taken back, so the semaphore is unsignalled for the next frame. The blit is
        // already done (`blit` waited for it), so this costs GL nothing.
        self.interop.wait(self.blitted, &frames.target);
        blitted?;
        slot.busy.store(true, Ordering::Release);
        Ok(Some((index, Release { busy: slot.busy.clone() })))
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

impl ZeroCopy {
    /// Sends a few frames of known colours through every slot and reads each back from the dmabuf,
    /// imported again the way Rune imports it. Catches a driver that shares memory between GL and
    /// Vulkan, or exports dmabufs, wrongly; costs a few milliseconds, once. (Reading on a second
    /// device, as Rune does, would cost a device's start-up, enough to drop the first frames.)
    pub fn self_test(&mut self, gl: &Gl) -> Result<(), String> {
        // Odd sizes catch a row pitch either side gets wrong.
        let size = [130, 66];
        let checked = self.resize(gl, size).and_then(|()| self.check_frames(gl, size));
        self.resize(gl, [0, 0]).and(checked)
    }

    fn check_frames(&self, gl: &Gl, size: [u32; 2]) -> Result<(), String> {
        let (Some(frames), Some(fbo)) = (self.frames.as_ref(), self.fbo()) else { return Err("the test frames weren't allocated".into()) };
        // Every slot once, then the first again, as playback reuses them.
        for n in 1..=frames.slots.len() as u8 + 1 {
            let want = [n, 0x80 ^ n, 0xff - n, 0xff];
            gl.clear(fbo, size, [want[2], want[1], want[0], want[3]]);
            let Some((index, release)) = self.blit(gl)? else { return Err("no slot was free".into()) };
            let slot = &frames.slots[index];
            let fd = slot.export.try_clone().map_err(|e| format!("couldn't duplicate a dmabuf's descriptor ({e})"))?;
            let bytes = self.bridge.read_dmabuf(fd, slot.image.offset, slot.image.pitch, size)?;
            if let Some((i, px)) = bytes.as_chunks::<4>().0.iter().enumerate().find(|(_, p)| **p != want) {
                let w = size[0] as usize;
                return Err(format!("frame {n} read back BGRA {px:?} at ({}, {}) from slot {index}, expected {want:?}", i % w, i / w));
            }
            drop(release);
        }
        Ok(())
    }
}

/// Checks the GPU-only path on this machine without mpv or a window ([`ZeroCopy::self_test`]),
/// on the first GPU that can, and says what it found.
pub fn probe() -> Result<String, String> {
    let _egl = Egl::surfaceless()?;
    let gl = Gl::load()?;
    let mut zero = ZeroCopy::new(&gl, None)?;
    let driver = zero.bridge.driver();
    let t0 = Instant::now();
    let tested = zero.self_test(&gl);
    let took = t0.elapsed();
    zero.destroy(&gl);
    tested?;
    Ok(match readback_reason(driver) {
        None => format!("self-test passed in {took:.0?} (driver {driver:?}); frames stay on the GPU"),
        Some(why) => format!("self-test passed in {took:.0?} (driver {driver:?}), but frames are read back: {why}"),
    })
}

#[cfg(test)]
mod tests {
    use super::readback_reason;
    use ash::vk::DriverId;

    #[test]
    fn intel_reads_frames_back_and_others_share_them() {
        assert!(readback_reason(DriverId::INTEL_OPEN_SOURCE_MESA).is_some());
        for driver in [DriverId::NVIDIA_PROPRIETARY, DriverId::MESA_RADV, DriverId::AMD_PROPRIETARY, DriverId::MESA_NVK] {
            assert!(readback_reason(driver).is_none(), "{driver:?}");
        }
    }
}
