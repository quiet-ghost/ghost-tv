//! Reading rendered frames back for Rune, as BGRA, when they can't stay on the GPU.
//!
//! [`Buffered`] is the cheaper way: `glReadPixels` copies the frame into a pixel buffer without
//! waiting for the GPU, and the bytes are collected once a fence says the copy is done.
//! [`sync_bgra`] is the plain way, a `glReadPixels` that waits: what the render thread uses when
//! [`Buffered`] can't start or fails.
//!
//! Both only copy, in mpv's own context. Drawing anything near mpv's first video frame, in its
//! context or in one sharing its objects, makes mpv render black for a whole session in about one
//! start in 130 on Mesa's llvmpipe, so frames aren't converted on the GPU first
//! (`docs/development.md`, "Black playback on llvmpipe").

use crate::Glance;
use crate::gl::{self, Gl, GlBuffer, Target};
use rune::native_surface::{ByteFrame, ColorInfo, Format};
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

/// How often the render thread looks in on a copy while no new frame arrives.
pub(crate) const POLL: Duration = Duration::from_millis(1);
/// A copy still not done after this long is collected anyway, waiting for the GPU as the plain
/// readback does: a frame never shows more than about one 60 fps frame late.
const LATEST: Duration = Duration::from_millis(16);
/// GL's initial `GL_PACK_ALIGNMENT`, put back after each copy: render_gl.h asks for GL state at
/// its defaults around mpv's calls.
const DEFAULT_PACK_ALIGNMENT: i32 = 4;

/// Bytes of a BGRA frame of `size`, rows tightly packed.
fn bgra_len([w, h]: [u32; 2]) -> usize {
    w as usize * h as usize * 4
}

fn bgra_frame([w, h]: [u32; 2], bytes: Vec<u8>) -> ByteFrame {
    ByteFrame { width: w, height: h, format: Format::Bgra, color: ColorInfo::default(), planes: [bytes, Vec::new()] }
}

/// Whether a copy is collected now: its fence has signalled, or it has waited long enough.
fn due(signalled: bool, waited: Duration) -> bool {
    signalled || waited >= LATEST
}

/// A frame collected from the pixel buffer, and what it cost.
pub(crate) struct Collected {
    pub frame: ByteFrame,
    pub frame_id: u64,
    pub render_ms: f32,
    /// Starting the copy and collecting it; not the time it spent in flight.
    pub copy_ms: f32,
}

/// A copy in flight.
struct Pending {
    fence: *const c_void,
    since: Instant,
    frame_id: u64,
    render_ms: f32,
    start_ms: f32,
}

/// The pixel buffer, sized to the frame.
struct Sized {
    size: [u32; 2],
    buffer: u32,
}

/// The readback through a pixel buffer, one frame in flight at a time.
pub(crate) struct Buffered {
    fns: GlBuffer,
    sized: Option<Sized>,
    pending: Option<Pending>,
}

impl Buffered {
    /// An error says this GL lacks pixel buffers or fences.
    pub fn new() -> Result<Self, String> {
        Ok(Self { fns: GlBuffer::load()?, sized: None, pending: None })
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the copy in flight should be collected now.
    pub fn ready(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            // SAFETY: a fence this context made and hasn't deleted; a zero timeout only asks.
            let state = unsafe { (self.fns.glClientWaitSync)(p.fence, 0, 0) };
            due(matches!(state, gl::GL_ALREADY_SIGNALED | gl::GL_CONDITION_SATISFIED), p.since.elapsed())
        })
    }

    /// Frees the pixel buffer, with any copy in flight.
    fn release(&mut self) {
        let (pending, sized) = (self.pending.take(), self.sized.take());
        // SAFETY: a fence and a buffer this context made, each deleted once.
        unsafe {
            if let Some(p) = &pending {
                (self.fns.glDeleteSync)(p.fence);
            }
            if let Some(s) = &sized {
                (self.fns.glDeleteBuffers)(1, &s.buffer);
            }
        }
    }

    /// Sizes the pixel buffer for frames of `size`.
    fn resize(&mut self, size: [u32; 2]) {
        self.release();
        let mut buffer = 0;
        // SAFETY: GL calls on the current context; the buffer gets storage for one frame and no
        // data, and the binding is put back.
        unsafe {
            (self.fns.glGenBuffers)(1, &mut buffer);
            (self.fns.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, buffer);
            (self.fns.glBufferData)(gl::GL_PIXEL_PACK_BUFFER, bgra_len(size) as isize, ptr::null(), gl::GL_STREAM_READ);
            (self.fns.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
        }
        self.sized = Some(Sized { size, buffer });
    }

    /// Starts copying the frame mpv rendered into `target`; [`Self::collect`] returns it. A copy
    /// still in flight is dropped. On an error the frame is still in `target`.
    pub fn start(&mut self, gl: &Gl, target: &Target, frame_id: u64, render_ms: f32) -> Result<(), String> {
        let t0 = Instant::now();
        if self.sized.as_ref().is_none_or(|s| s.size != target.size) || self.pending.is_some() {
            self.resize(target.size);
        }
        let Some(sized) = &self.sized else { return Err("the pixel buffer wasn't made".into()) };
        let [w, h] = sized.size.map(|v| v as i32);
        // SAFETY: GL calls on the current context with objects it made. The pixel buffer is bound
        // while glReadPixels runs, so its pointer argument is an offset into the buffer, which
        // holds exactly the rows read at pack alignment 1. The bindings and the pack alignment
        // are put back to GL's defaults.
        let (fence, error) = unsafe {
            (gl.glGetError)();
            (gl.glBindFramebuffer)(gl::GL_READ_FRAMEBUFFER, target.fbo);
            (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, 1);
            (self.fns.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, sized.buffer);
            (gl.glReadPixels)(0, 0, w, h, gl::GL_BGRA, gl::GL_UNSIGNED_BYTE, ptr::null_mut());
            (self.fns.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
            (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, DEFAULT_PACK_ALIGNMENT);
            (gl.glBindFramebuffer)(gl::GL_READ_FRAMEBUFFER, 0);
            let fence = (self.fns.glFenceSync)(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            // Without a flush the copy, and the fence after it, may sit in GL's queue.
            (gl.glFlush)();
            let error = (gl.glGetError)();
            if error != 0 && !fence.is_null() {
                (self.fns.glDeleteSync)(fence);
            }
            (fence, error)
        };
        if error != 0 || fence.is_null() {
            return Err(format!("GL couldn't start copying a {w}x{h} frame into a pixel buffer (error {error:#x})"));
        }
        self.pending = Some(Pending { fence, since: Instant::now(), frame_id, render_ms, start_ms: crate::ms(t0.elapsed()) });
        Ok(())
    }

    /// The frame whose copy is in flight, waiting for the GPU if it isn't done; `None` without
    /// one. On an error that frame is lost.
    pub fn collect(&mut self, gl: &Gl) -> Result<Option<Collected>, String> {
        let (Some(p), Some(sized)) = (self.pending.take(), &self.sized) else { return Ok(None) };
        let t0 = Instant::now();
        let len = bgra_len(sized.size);
        // SAFETY: GL calls on the current context with a fence and a buffer it made; mapping
        // waits for the copy, which this context queued. The mapping, when not null, is `len`
        // readable bytes (the buffer's whole storage) until it's unmapped, and the slice doesn't
        // outlive that.
        let (frame, error) = unsafe {
            (self.fns.glDeleteSync)(p.fence);
            (self.fns.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, sized.buffer);
            let map = (self.fns.glMapBufferRange)(gl::GL_PIXEL_PACK_BUFFER, 0, len as isize, gl::GL_MAP_READ_BIT);
            let frame = (!map.is_null()).then(|| bgra_frame(sized.size, std::slice::from_raw_parts(map.cast::<u8>(), len).to_vec()));
            let intact = map.is_null() || (self.fns.glUnmapBuffer)(gl::GL_PIXEL_PACK_BUFFER) != 0;
            (self.fns.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
            (frame.filter(|_| intact), (gl.glGetError)())
        };
        let Some(frame) = frame else {
            return Err(format!("GL couldn't map the pixel buffer holding a frame (error {error:#x})"));
        };
        Ok(Some(Collected { frame, frame_id: p.frame_id, render_ms: p.render_ms, copy_ms: p.start_ms + crate::ms(t0.elapsed()) }))
    }

    pub fn destroy(mut self) {
        self.release();
    }
}

/// The frame in `fbo` as tightly packed BGRA rows, top first, read at once: the render thread
/// waits for the GPU.
pub(crate) fn sync_bgra(gl: &Gl, fbo: u32, [w, h]: [u32; 2]) -> ByteFrame {
    let len = bgra_len([w, h]);
    // Not zero-filled first: glReadPixels writes every byte, and a frame-sized memset is as much
    // work again as the copy itself.
    let mut bytes: Vec<u8> = Vec::with_capacity(len);
    // SAFETY: `bytes` has room for exactly w*h BGRA pixels at pack alignment 1, which
    // glReadPixels writes in full before `set_len` exposes them. The binding and the pack
    // alignment are put back to GL's defaults.
    unsafe {
        (gl.glBindFramebuffer)(gl::GL_READ_FRAMEBUFFER, fbo);
        (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, 1);
        (gl.glReadPixels)(0, 0, w as i32, h as i32, gl::GL_BGRA, gl::GL_UNSIGNED_BYTE, bytes.as_mut_ptr().cast());
        bytes.set_len(len);
        (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, DEFAULT_PACK_ALIGNMENT);
        (gl.glBindFramebuffer)(gl::GL_READ_FRAMEBUFFER, 0);
    }
    bgra_frame([w, h], bytes)
}

/// Debugging aid: `MPV_SURFACE_DUMP=<path>` writes one pushed BGRA frame as a binary PPM.
pub(crate) fn dump_if_asked(frame: &ByteFrame) {
    let Some(path) = std::env::var_os("MPV_SURFACE_DUMP") else { return };
    let mut out = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
    out.extend(frame.planes[0].as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
    if let Err(e) = std::fs::write(&path, out) {
        eprintln!("mpv-surface: couldn't write {}: {e}", path.to_string_lossy());
    }
}

/// How many points [`glance`] samples, across and down.
const GLANCE_GRID: [usize; 2] = [16, 9];

/// A BGRA frame at a glance: the brightest channel at a grid of points.
pub(crate) fn glance(frame: &ByteFrame) -> Glance {
    let [w, h] = [frame.width as usize, frame.height as usize];
    let [gw, gh] = GLANCE_GRID;
    let (mut brightest, mut digest) = (0u8, 0xcbf2_9ce4_8422_2325u64);
    for gy in 0..gh {
        for gx in 0..gw {
            let i = (gy * 2 + 1) * h / (gh * 2) * w + (gx * 2 + 1) * w / (gw * 2);
            let v = frame.planes[0].get(i * 4..i * 4 + 3).map_or(0, |p| p[0].max(p[1]).max(p[2]));
            brightest = brightest.max(v);
            // FNV-1a.
            digest = (digest ^ u64::from(v)).wrapping_mul(0x100_0000_01b3);
        }
    }
    Glance { brightest, digest }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_collected_when_done_or_a_frame_late() {
        assert!(due(true, Duration::ZERO), "done: at once");
        assert!(!due(false, Duration::from_millis(3)), "in flight: the render thread looks again");
        assert!(due(false, LATEST), "the GPU is slow: waited for, as the plain readback does");
        assert!(LATEST <= Duration::from_millis(17) && POLL < LATEST, "never more than a 60 fps frame late");
    }

    #[test]
    fn a_glance_sees_black_light_and_change() {
        let frame = |p: [u8; 4]| bgra_frame([63, 35], p.repeat(63 * 35));
        assert!(glance(&frame([0, 0, 0, 255])).black());
        assert!(!glance(&frame([0, 0, 90, 255])).black(), "red alone is a picture");
        assert_ne!(glance(&frame([100, 100, 100, 255])).digest, glance(&frame([101, 100, 100, 255])).digest);
        let mut half = frame([0, 0, 0, 255]);
        half.planes[0][..63 * 18 * 4].fill(200);
        assert!(!glance(&half).black(), "a picture in the top half");
        assert_eq!(glance(&bgra_frame([1, 1], vec![9, 9, 9, 255])).brightest, 9, "a frame smaller than the grid");
    }
}
