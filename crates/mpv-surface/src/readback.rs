//! Reading rendered frames back for Rune, when they can't stay on the GPU.
//!
//! [`Packed`] is the cheap way: a shader pass, in a second GL context sharing objects with mpv's,
//! packs the frame as NV12 (1.5 bytes a pixel, where BGRA is 4), `glReadPixels` copies it into a
//! pixel buffer without waiting for the GPU, and the bytes are collected once a fence says the
//! copy is done. Rune turns NV12 back into RGB on its GPU. A size NV12 can't hold (an odd one)
//! goes through the same buffer as BGRA.
//!
//! [`sync_bgra`] is the plain way, a `glReadPixels` that waits: what the render thread uses when
//! [`Packed`] can't start, fails its self-test or fails later.

use crate::Glance;
use crate::gl::{self, Context, Gl, GlPack, SharedContext, Target};
use rune::native_surface::{ByteFrame, ColorInfo, Format, Matrix, Transfer};
use std::ffi::{c_char, c_void};
use std::ptr;
use std::time::{Duration, Instant};

/// How often the render thread looks in on a copy while no new frame arrives.
pub(crate) const POLL: Duration = Duration::from_millis(1);
/// A copy still not done after this long is collected anyway, waiting for the GPU as the plain
/// readback does: a frame never shows more than about one 60 fps frame late.
const LATEST: Duration = Duration::from_millis(16);

/// BT.709 luma weights.
const KR: f32 = 0.2126;
const KG: f32 = 0.7152;
const KB: f32 = 0.0722;

/// NV12 as Rune reads it back into the same RGB: full range, BT.709, and the transfer of the
/// BGRA frames (so nothing past the matrix differs between the two).
const NV12: (Format, ColorInfo) = (Format::Nv12Full, ColorInfo { matrix: Matrix::Bt709, transfer: Transfer::Srgb });

/// How a frame's bytes are laid out in the pixel buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Packing {
    /// `h` rows of luma, then `h / 2` rows of interleaved Cb and Cr, each `w` bytes.
    Nv12,
    /// `h` rows of BGRA.
    Bgra,
}

impl Packing {
    /// NV12 halves the chroma both ways, so it needs an even size.
    fn of([w, h]: [u32; 2]) -> Self {
        if w.is_multiple_of(2) && h.is_multiple_of(2) { Self::Nv12 } else { Self::Bgra }
    }

    /// Rows of single bytes the NV12 picture takes: luma, then chroma at half height.
    fn rows(h: u32) -> u32 {
        h + h / 2
    }

    fn len(self, [w, h]: [u32; 2]) -> usize {
        match self {
            Self::Nv12 => w as usize * Self::rows(h) as usize,
            Self::Bgra => w as usize * h as usize * 4,
        }
    }

    /// The frame Rune takes, from `bytes` in this packing.
    fn frame(self, [w, h]: [u32; 2], bytes: &[u8]) -> ByteFrame {
        match self {
            Self::Nv12 => {
                let (luma, chroma) = bytes.split_at(w as usize * h as usize);
                ByteFrame { width: w, height: h, format: NV12.0, color: NV12.1, planes: [luma.to_vec(), chroma.to_vec()] }
            }
            Self::Bgra => bgra_frame([w, h], bytes.to_vec()),
        }
    }
}

fn bgra_frame([w, h]: [u32; 2], bytes: Vec<u8>) -> ByteFrame {
    ByteFrame { width: w, height: h, format: Format::Bgra, color: ColorInfo::default(), planes: [bytes, Vec::new()] }
}

/// Full-range BT.709 Y, Cb, Cr of an RGB colour: what the shader below writes.
fn ycbcr(rgb: [u8; 3]) -> [u8; 3] {
    ycbcr_of(rgb.map(f32::from))
}

/// [`ycbcr`] of an RGB colour between code values (0.0 to 255.0 each).
fn ycbcr_of(rgb: [f32; 3]) -> [u8; 3] {
    let [r, g, b] = rgb.map(|c| c / 255.0);
    let y = KR * r + KG * g + KB * b;
    let code = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [code(y), code((b - y) / (2.0 * (1.0 - KB)) + 128.0 / 255.0), code((r - y) / (2.0 * (1.0 - KR)) + 128.0 / 255.0)]
}

/// The RGB colour of full-range BT.709 Y, Cb, Cr: what Rune's shader shows for them.
fn rgb([y, cb, cr]: [u8; 3]) -> [u8; 3] {
    let y = f32::from(y) / 255.0;
    let [cb, cr] = [cb, cr].map(|c| (f32::from(c) - 128.0) / 255.0);
    let r = y + 2.0 * (1.0 - KR) * cr;
    let b = y + 2.0 * (1.0 - KB) * cb;
    let g = (y - KR * r - KB * b) / KG;
    [r, g, b].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// Whether a copy is collected now: its fence has signalled, or it has waited long enough.
fn due(signalled: bool, waited: Duration) -> bool {
    signalled || waited >= LATEST
}

const VERTEX: &str = "#version 330
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";

// One byte a texel: the picture's luma rows, then a row of Cb, Cr pairs for every two of them,
// each pair the average of the 2x2 pixels it covers (the linear filter's, sampled at their middle).
const FRAGMENT: &str = "#version 330
uniform sampler2D rgb;
out vec4 o;
const vec3 K = vec3(0.2126, 0.7152, 0.0722);
void main() {
    ivec2 size = textureSize(rgb, 0);
    ivec2 at = ivec2(gl_FragCoord.xy);
    float v;
    if (at.y < size.y) {
        v = dot(texelFetch(rgb, at, 0).rgb, K);
    } else {
        vec2 middle = vec2(float(at.x / 2), float(at.y - size.y)) * 2.0 + 1.0;
        vec3 c = textureLod(rgb, middle / vec2(size), 0.0).rgb;
        float y = dot(c, K);
        v = ((at.x & 1) == 0 ? (c.b - y) / (2.0 * (1.0 - K.b)) : (c.r - y) / (2.0 * (1.0 - K.r))) + 128.0 / 255.0;
    }
    o = vec4(v, 0.0, 0.0, 1.0);
}
";

/// A frame collected from the pixel buffer, and what it cost.
pub(crate) struct Collected {
    pub frame: ByteFrame,
    pub frame_id: u64,
    pub render_ms: f32,
    /// Starting the copy and collecting it; not the time it spent in flight.
    pub copy_ms: f32,
}

/// A GL sync object (`GLsync`); sync objects are shared between the two contexts.
type Fence = *const c_void;

/// A copy in flight.
struct Pending {
    /// Signals when the frame is in the pixel buffer.
    copied: Fence,
    since: Instant,
    frame_id: u64,
    render_ms: f32,
    start_ms: f32,
}

/// What frames are read from, in the readback's context.
enum Source {
    /// The single-channel target the shader packs NV12 into.
    Nv12(Target),
    /// A framebuffer the frame's own texture is attached to, read as BGRA. mpv's framebuffer
    /// can't be used: framebuffers aren't shared between contexts.
    Bgra { fbo: u32 },
}

/// Everything sized to the frame, made in the readback's context.
struct Sized {
    size: [u32; 2],
    source: Source,
    buffer: u32,
}

impl Sized {
    fn packing(&self) -> Packing {
        match self.source {
            Source::Nv12(_) => Packing::Nv12,
            Source::Bgra { .. } => Packing::Bgra,
        }
    }
}

/// The conversion pass and its pixel buffer. Every method runs with the readback's context
/// current.
struct Pass {
    pack: GlPack,
    program: u32,
    vao: u32,
    sized: Option<Sized>,
}

impl Pass {
    /// Builds the shader pass in the context, which is ours alone: state set here stays set.
    fn new() -> Result<Self, String> {
        let pack = GlPack::load()?;
        let program = program(&pack)?;
        let mut vao = 0;
        // SAFETY: GL calls on the current context with an out-pointer to a local and a program
        // it just linked.
        unsafe {
            (pack.glGenVertexArrays)(1, &mut vao);
            (pack.glBindVertexArray)(vao);
            (pack.glUseProgram)(program);
            // Dithering is on by default, and could nudge a code value.
            (pack.glDisable)(gl::GL_DITHER);
        }
        Ok(Self { pack, program, vao, sized: None })
    }

    /// Frees what was sized to the last frame.
    fn release(&mut self, gl: &Gl) {
        let Some(sized) = self.sized.take() else { return };
        // SAFETY: a buffer and a framebuffer this context made, each deleted once.
        unsafe {
            (self.pack.glDeleteBuffers)(1, &sized.buffer);
            if let Source::Bgra { fbo } = &sized.source {
                (gl.glDeleteFramebuffers)(1, fbo);
            }
        }
        if let Source::Nv12(target) = sized.source {
            target.delete(gl);
        }
    }

    /// Sizes the pack target (or the framebuffer frames are read through) and the pixel buffer
    /// for frames of `size`.
    fn resize(&mut self, gl: &Gl, size: [u32; 2]) -> Result<(), String> {
        self.release(gl);
        let packing = Packing::of(size);
        let source = match packing {
            Packing::Nv12 => Source::Nv12(Target::with_format(gl, [size[0], Packing::rows(size[1])], gl::GL_R8, gl::GL_RED, gl::GL_NEAREST)?),
            Packing::Bgra => {
                let mut fbo = 0;
                // SAFETY: a GL call on the current context with an out-pointer to a local.
                unsafe { (gl.glGenFramebuffers)(1, &mut fbo) };
                Source::Bgra { fbo }
            }
        };
        let mut buffer = 0;
        // SAFETY: GL calls on the current context; the buffer gets storage for one frame and no
        // data.
        unsafe {
            (self.pack.glGenBuffers)(1, &mut buffer);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, buffer);
            (self.pack.glBufferData)(gl::GL_PIXEL_PACK_BUFFER, packing.len(size) as isize, ptr::null(), gl::GL_STREAM_READ);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
        }
        self.sized = Some(Sized { size, source, buffer });
        Ok(())
    }

    /// Packs texture `tex` (a frame of `size`, from either context) into the pixel buffer, once
    /// `rendered` (mpv's work on it, flushed) is done. Returns a fence for when `tex` has been
    /// read and one for when the copy is done. `rendered` is deleted either way.
    fn copy(&mut self, gl: &Gl, tex: u32, size: [u32; 2], rendered: Option<Fence>) -> Result<(Fence, Fence), String> {
        if let Some(rendered) = rendered {
            // SAFETY: a fence mpv's context made and flushed, deleted once; this context waits
            // for it on the GPU (GL 4.6, 5.3: a change made in one context is seen in another
            // once it's complete and the object is bound again there, as `tex` is below).
            unsafe {
                (self.pack.glWaitSync)(rendered, 0, gl::GL_TIMEOUT_IGNORED);
                (self.pack.glDeleteSync)(rendered);
            }
        }
        if self.sized.as_ref().is_none_or(|s| s.size != size) {
            self.resize(gl, size)?;
        }
        let Some(sized) = &self.sized else { return Err("the pixel buffer wasn't made".into()) };
        let [w, h] = size.map(|v| v as i32);
        // SAFETY: GL calls on the current context with objects it made, and `tex`, a live texture
        // of `size` in the share group. The pixel buffer is bound while glReadPixels runs, so its
        // pointer argument is an offset into the buffer, which holds exactly the rows read at
        // pack alignment 1 (set below, and this context's alone).
        let (sampled, copied, error) = unsafe {
            (gl.glGetError)();
            let (format, rows, sampled) = match &sized.source {
                Source::Nv12(pack) => {
                    (gl.glBindFramebuffer)(gl::GL_FRAMEBUFFER, pack.fbo);
                    (gl.glViewport)(0, 0, w, pack.size[1] as i32);
                    (gl.glBindTexture)(gl::GL_TEXTURE_2D, tex);
                    (self.pack.glDrawArrays)(gl::GL_TRIANGLES, 0, 3);
                    (gl.glBindTexture)(gl::GL_TEXTURE_2D, 0);
                    (gl::GL_RED, pack.size[1] as i32, (self.pack.glFenceSync)(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0))
                }
                Source::Bgra { fbo } => {
                    (gl.glBindFramebuffer)(gl::GL_FRAMEBUFFER, *fbo);
                    (gl.glFramebufferTexture2D)(gl::GL_FRAMEBUFFER, gl::GL_COLOR_ATTACHMENT0, gl::GL_TEXTURE_2D, tex, 0);
                    (gl::GL_BGRA, h, ptr::null())
                }
            };
            (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, 1);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, sized.buffer);
            (gl.glReadPixels)(0, 0, w, rows, format, gl::GL_UNSIGNED_BYTE, ptr::null_mut());
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
            let copied = (self.pack.glFenceSync)(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            // BGRA reads `tex` in the copy itself.
            let sampled = if sampled.is_null() { (self.pack.glFenceSync)(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0) } else { sampled };
            // Without a flush the work, and the fences after it, may sit in this context's queue
            // where mpv's can't see them.
            (gl.glFlush)();
            (sampled, copied, (gl.glGetError)())
        };
        if error != 0 || sampled.is_null() || copied.is_null() {
            // SAFETY: fences this context made, deleted once.
            unsafe {
                for fence in [sampled, copied].into_iter().filter(|f| !f.is_null()) {
                    (self.pack.glDeleteSync)(fence);
                }
            }
            return Err(format!("GL couldn't start copying a {w}x{h} frame into a pixel buffer (error {error:#x})"));
        }
        Ok((sampled, copied))
    }

    fn destroy(mut self, gl: &Gl) {
        self.release(gl);
        // SAFETY: names this context made, deleted once.
        unsafe {
            (self.pack.glDeleteVertexArrays)(1, &self.vao);
            (self.pack.glDeleteProgram)(self.program);
        }
    }
}

/// The readback through a conversion pass and a pixel buffer, one frame in flight at a time.
///
/// The pass runs in a second GL context sharing objects with mpv's, as render_gl.h suggests for
/// embedders that draw themselves: a draw in mpv's own context left mpv rendering nothing but
/// black for the rest of a session in about one start in a hundred on Mesa's llvmpipe. mpv's
/// context only makes a fence after each frame, waits for the pass to have read the frame before
/// rendering the next, and maps the pixel buffer.
pub(crate) struct Packed {
    side: SharedContext,
    pass: Pass,
    pending: Option<Pending>,
    /// Signals when the pass has read mpv's target: mpv must not render into it before.
    sampled: Option<Fence>,
    watch: Watch,
}

impl Packed {
    /// Makes the second context, builds the shader pass in it and checks it on a small picture.
    /// An error says why this GL can't do it; nothing is left behind.
    pub fn new(gl: &Gl, context: &Context) -> Result<Self, String> {
        let side = context.share()?;
        let pass = run(&side, Pass::new)?;
        let mut packed = Self { side, pass, pending: None, sampled: None, watch: Watch::default() };
        match packed.self_test(gl) {
            Ok(()) => Ok(packed),
            Err(e) => {
                packed.destroy(gl);
                Err(format!("its self-test failed: {e}"))
            }
        }
    }

    /// Packs and collects [`test_picture`] as frames will be, from a texture the readback's
    /// context uploads, and checks every luma and chroma byte.
    fn self_test(&mut self, gl: &Gl) -> Result<(), String> {
        let picture = test_picture();
        let rgba: Vec<u8> = picture.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        let source = run(&self.side, || Ok(upload(gl, TEST_SIZE, &rgba)))?;
        let collected = self.begin(gl, source, TEST_SIZE, None, 0, 0.0, Instant::now()).and_then(|()| self.collect(gl));
        self.wait_sampled();
        let freed = run(&self.side, || {
            // SAFETY: the texture uploaded above, deleted once; the readback's context ordered
            // its deletion after the pass that read it.
            unsafe { (gl.glDeleteTextures)(1, &source) };
            Ok(())
        });
        self.release(gl);
        freed?;
        check_test_frame(&collected?.ok_or("no frame came back")?.frame, &picture)
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the copy in flight should be collected now.
    pub fn ready(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            // SAFETY: a live fence of the share group; a zero timeout only asks.
            let state = unsafe { (self.pass.pack.glClientWaitSync)(p.copied, 0, 0) };
            due(matches!(state, gl::GL_ALREADY_SIGNALED | gl::GL_CONDITION_SATISFIED), p.since.elapsed())
        })
    }

    /// Makes mpv's context wait (on the GPU, the render thread doesn't) until the pass has read
    /// mpv's target. Called before mpv renders into it again, or it's deleted.
    pub fn wait_sampled(&mut self) {
        let Some(sampled) = self.sampled.take() else { return };
        // SAFETY: a live fence of the share group, flushed by the context that made it, deleted
        // once (GL keeps it until the wait is done).
        unsafe {
            (self.pass.pack.glWaitSync)(sampled, 0, gl::GL_TIMEOUT_IGNORED);
            (self.pass.pack.glDeleteSync)(sampled);
        }
    }

    /// Starts copying the frame mpv rendered into `target`; [`Self::collect`] returns it. A copy
    /// still in flight is dropped. On an error the frame is still in `target`.
    pub fn start(&mut self, gl: &Gl, target: &Target, frame_id: u64, render_ms: f32) -> Result<(), String> {
        let t0 = Instant::now();
        // SAFETY: GL calls on mpv's context, current: a fence after its frame, flushed so the
        // readback's context can wait for it.
        let rendered = unsafe {
            let fence = (self.pass.pack.glFenceSync)(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            (gl.glFlush)();
            fence
        };
        if rendered.is_null() {
            return Err("GL couldn't make a fence after mpv's frame".into());
        }
        self.begin(gl, target.tex, target.size, Some(rendered), frame_id, render_ms, t0)
    }

    /// Runs the pass on `tex` in the readback's context, and comes back to mpv's.
    #[allow(clippy::too_many_arguments)]
    fn begin(&mut self, gl: &Gl, tex: u32, size: [u32; 2], rendered: Option<Fence>, frame_id: u64, render_ms: f32, t0: Instant) -> Result<(), String> {
        self.drop_pending();
        self.wait_sampled();
        let copied = match self.side.enter() {
            Ok(()) => self.pass.copy(gl, tex, size, rendered),
            Err(e) => {
                if let Some(rendered) = rendered {
                    // SAFETY: the fence `start` made, deleted once, on mpv's context, still current.
                    unsafe { (self.pass.pack.glDeleteSync)(rendered) };
                }
                return Err(e);
            }
        };
        let left = self.side.leave();
        let (sampled, copied) = copied?;
        self.sampled = Some(sampled);
        self.pending = Some(Pending { copied, since: Instant::now(), frame_id, render_ms, start_ms: crate::ms(t0.elapsed()) });
        left
    }

    /// The frame whose copy is in flight, waiting for the GPU if it isn't done; `None` without
    /// one. On an error that frame is lost.
    pub fn collect(&mut self, gl: &Gl) -> Result<Option<Collected>, String> {
        let (Some(p), Some(sized)) = (self.pending.take(), &self.pass.sized) else { return Ok(None) };
        let t0 = Instant::now();
        let len = sized.packing().len(sized.size);
        let pack = &self.pass.pack;
        // SAFETY: GL calls on mpv's context with a fence and a buffer of the share group. The
        // wait makes the readback context's copy complete, and binding the buffer here makes it
        // visible (GL 4.6, 5.3). The mapping, when not null, is `len` readable bytes (the
        // buffer's whole storage) until it's unmapped, and the slice doesn't outlive that.
        let (frame, state, error) = unsafe {
            let state = (pack.glClientWaitSync)(p.copied, 0, COPY_TIMEOUT_NS);
            (pack.glDeleteSync)(p.copied);
            if !matches!(state, gl::GL_ALREADY_SIGNALED | gl::GL_CONDITION_SATISFIED) {
                return Err(format!("the GPU didn't finish copying a frame within a second (wait returned {state:#x})"));
            }
            (pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, sized.buffer);
            let map = (pack.glMapBufferRange)(gl::GL_PIXEL_PACK_BUFFER, 0, len as isize, gl::GL_MAP_READ_BIT);
            let frame = (!map.is_null()).then(|| sized.packing().frame(sized.size, std::slice::from_raw_parts(map.cast::<u8>(), len)));
            let intact = map.is_null() || (pack.glUnmapBuffer)(gl::GL_PIXEL_PACK_BUFFER) != 0;
            (pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
            (frame.filter(|_| intact), state, (gl.glGetError)())
        };
        let Some(frame) = frame else {
            return Err(format!("GL couldn't map the pixel buffer holding a frame (error {error:#x}, wait {state:#x})"));
        };
        Ok(Some(Collected { frame, frame_id: p.frame_id, render_ms: p.render_ms, copy_ms: p.start_ms + crate::ms(t0.elapsed()) }))
    }

    /// Looks at a frame the pass delivered, early in playback; an error says the pass has failed.
    pub fn watch(&mut self, glance: Glance) -> Result<(), String> {
        self.watch.check(glance)
    }

    /// Drops a copy in flight, if there is one.
    fn drop_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            // SAFETY: a live fence of the share group, deleted once.
            unsafe { (self.pass.pack.glDeleteSync)(p.copied) };
        }
    }

    /// Frees what was sized to the last frame, with any copy in flight.
    fn release(&mut self, gl: &Gl) {
        self.drop_pending();
        self.wait_sampled();
        if let Err(e) = run(&self.side, || {
            self.pass.release(gl);
            Ok(())
        }) {
            eprintln!("mpv-surface: couldn't free the readback's frame-sized GL objects (playback goes on; they stay in GPU memory until the player closes): {e}");
        }
    }

    pub fn destroy(mut self, gl: &Gl) {
        self.release(gl);
        let Self { side, pass, .. } = self;
        if let Err(e) = run(&side, || {
            pass.destroy(gl);
            Ok(())
        }) {
            eprintln!("mpv-surface: couldn't free the readback's shader pass (playback goes on; it stays in GPU memory until the player closes): {e}");
        }
    }
}

/// How long collecting a frame waits for its copy before giving up on the pass.
const COPY_TIMEOUT_NS: u64 = 1_000_000_000;

/// Runs `f` with `side` current, then makes mpv's context current again.
fn run<T>(side: &SharedContext, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    side.enter()?;
    let out = f();
    let left = side.leave();
    let out = out?;
    left.map(|()| out)
}

/// A texture of `size` holding `rgba`, sampled linearly as mpv's target is.
fn upload(gl: &Gl, [w, h]: [u32; 2], rgba: &[u8]) -> u32 {
    let mut tex = 0;
    debug_assert_eq!(rgba.len(), w as usize * h as usize * 4);
    // SAFETY: GL calls on the current context; `rgba` holds w*h RGBA pixels, whose rows are a
    // multiple of the default unpack alignment of 4.
    unsafe {
        (gl.glGenTextures)(1, &mut tex);
        (gl.glBindTexture)(gl::GL_TEXTURE_2D, tex);
        (gl.glTexParameteri)(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MIN_FILTER, gl::GL_LINEAR);
        (gl.glTexParameteri)(gl::GL_TEXTURE_2D, gl::GL_TEXTURE_MAG_FILTER, gl::GL_LINEAR);
        (gl.glTexImage2D)(gl::GL_TEXTURE_2D, 0, gl::GL_RGBA8, w as i32, h as i32, 0, gl::GL_RGBA, gl::GL_UNSIGNED_BYTE, rgba.as_ptr().cast());
        (gl.glBindTexture)(gl::GL_TEXTURE_2D, 0);
    }
    tex
}

/// The self-test's picture size: four 8x4 blocks.
const TEST_SIZE: [u32; 2] = [16, 8];

/// The self-test's picture, row 0 (the top) first: a different colour in each quarter, so a
/// flip either way or chroma rows out of place show, and in the bottom-right one red and blue
/// pixels alternating, so each 2x2 block's chroma is their average only when it's sampled at the
/// block's middle.
fn test_picture() -> Vec<[u8; 3]> {
    let [w, h] = TEST_SIZE;
    let mut picture = Vec::new();
    for y in 0..h {
        for x in 0..w {
            picture.push(match (x < w / 2, y < h / 2) {
                (true, true) => [200, 100, 50],
                (false, true) => [30, 160, 220],
                (true, false) => [240, 240, 20],
                (false, false) if (x + y) % 2 == 0 => [255, 0, 0],
                (false, false) => [0, 0, 255],
            });
        }
    }
    picture
}

/// Checks an NV12 frame packed from `picture` (`TEST_SIZE`) byte by byte, within 2 code values.
fn check_test_frame(frame: &ByteFrame, picture: &[[u8; 3]]) -> Result<(), String> {
    let [w, h] = TEST_SIZE.map(|v| v as usize);
    if frame.format != NV12.0 || [frame.width, frame.height] != TEST_SIZE {
        return Err(format!("a {}x{} {:?} frame came back, not {w}x{h} NV12", frame.width, frame.height, frame.format));
    }
    let [luma, chroma] = &frame.planes;
    for (i, (&got, rgb)) in luma.iter().zip(picture).enumerate() {
        let want = ycbcr(*rgb)[0];
        if got.abs_diff(want) > 2 {
            return Err(format!("pixel ({}, {}) of RGB {rgb:?} came back as Y {got}, not {want}", i % w, i / w));
        }
    }
    for by in 0..h / 2 {
        for bx in 0..w / 2 {
            let at = |dx: usize, dy: usize| picture[(by * 2 + dy) * w + bx * 2 + dx].map(f32::from);
            let corners = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
            let mean = [0, 1, 2].map(|c| corners.iter().map(|p| p[c]).sum::<f32>() / 4.0);
            let [_, cb, cr] = ycbcr_of(mean);
            let got = &chroma[by * w + bx * 2..][..2];
            if got[0].abs_diff(cb) > 2 || got[1].abs_diff(cr) > 2 {
                return Err(format!("the 2x2 block at ({}, {}) came back as CbCr {got:?}, not {:?}", bx * 2, by * 2, [cb, cr]));
            }
        }
    }
    Ok(())
}

/// Watches the frames the pass delivers early in playback for the way it has failed: a picture,
/// then nothing but black (on Mesa's llvmpipe, when the pass drew in mpv's own context).
#[derive(Default)]
struct Watch {
    frames: u32,
    picture: bool,
    black: u32,
}

impl Watch {
    /// Frames watched after the pass starts: about two seconds at 60 fps.
    const FRAMES: u32 = 120;
    /// Black frames in a row after a picture that count as the failure: about a sixth of a
    /// second at 60 fps. Video that really fades to black this early only costs the CPU the
    /// plain readback costs.
    const BLACK: u32 = 10;

    fn check(&mut self, glance: Glance) -> Result<(), String> {
        if self.frames >= Self::FRAMES {
            return Ok(());
        }
        self.frames += 1;
        if !glance.black() {
            self.picture = true;
            self.black = 0;
        } else if self.picture {
            self.black += 1;
            if self.black >= Self::BLACK {
                return Err(format!("{} frames in a row came back black after a picture, early in playback", self.black));
            }
        }
        Ok(())
    }
}

/// How many points [`glance`] samples, across and down.
const GLANCE_GRID: [usize; 2] = [16, 9];

/// A frame at a glance: a grid of samples of its luma (NV12) or of its brightest channel (BGRA).
pub(crate) fn glance(frame: &ByteFrame) -> Glance {
    let [w, h] = [frame.width as usize, frame.height as usize];
    let [gw, gh] = GLANCE_GRID;
    let plane = &frame.planes[0];
    let (mut brightest, mut digest) = (0u8, 0xcbf2_9ce4_8422_2325u64);
    for gy in 0..gh {
        for gx in 0..gw {
            let i = (gy * 2 + 1) * h / (gh * 2) * w + (gx * 2 + 1) * w / (gw * 2);
            let v = match frame.format {
                Format::Bgra => plane.get(i * 4..i * 4 + 3).map_or(0, |p| p[0].max(p[1]).max(p[2])),
                _ => plane.get(i).copied().unwrap_or(0),
            };
            brightest = brightest.max(v);
            // FNV-1a.
            digest = (digest ^ u64::from(v)).wrapping_mul(0x100_0000_01b3);
        }
    }
    Glance { brightest, digest }
}

/// The conversion pass's program, or the driver's reason it won't build.
fn program(pack: &GlPack) -> Result<u32, String> {
    // SAFETY: GL calls on the current context with the names it returns. Each source is passed
    // with its length and each log buffer with its size. A shader deleted while attached lives as
    // long as the program. The sampler stays at its initial unit 0, where the frame is bound.
    unsafe {
        let program = (pack.glCreateProgram)();
        let mut failed = None;
        for (kind, source) in [(gl::GL_VERTEX_SHADER, VERTEX), (gl::GL_FRAGMENT_SHADER, FRAGMENT)] {
            let (text, len) = (source.as_ptr().cast::<c_char>(), source.len() as i32);
            let shader = (pack.glCreateShader)(kind);
            (pack.glShaderSource)(shader, 1, &text, &len);
            (pack.glCompileShader)(shader);
            let mut ok = 0;
            (pack.glGetShaderiv)(shader, gl::GL_COMPILE_STATUS, &mut ok);
            if ok == 0 && failed.is_none() {
                let log = info_log(|size, len, log| (pack.glGetShaderInfoLog)(shader, size, len, log));
                failed = Some(format!("the driver won't compile the NV12 conversion shader: {log}"));
            }
            (pack.glAttachShader)(program, shader);
            (pack.glDeleteShader)(shader);
        }
        if failed.is_none() {
            (pack.glLinkProgram)(program);
            let mut ok = 0;
            (pack.glGetProgramiv)(program, gl::GL_LINK_STATUS, &mut ok);
            if ok == 0 {
                let log = info_log(|size, len, log| (pack.glGetProgramInfoLog)(program, size, len, log));
                failed = Some(format!("the driver won't link the NV12 conversion shader: {log}"));
            }
        }
        match failed {
            None => Ok(program),
            Some(e) => {
                (pack.glDeleteProgram)(program);
                Err(e)
            }
        }
    }
}

/// A shader's or program's log, through `read(size, written, buffer)`.
fn info_log(read: impl Fn(i32, *mut i32, *mut c_char)) -> String {
    let mut log = [0u8; 512];
    let mut len = 0;
    read(log.len() as i32, &mut len, log.as_mut_ptr().cast());
    String::from_utf8_lossy(&log[..(len.max(0) as usize).min(log.len())]).trim().to_owned()
}

/// The frame in `fbo` as tightly packed BGRA rows, top first, read at once: the render thread
/// waits for the GPU.
pub(crate) fn sync_bgra(gl: &Gl, fbo: u32, [w, h]: [u32; 2]) -> ByteFrame {
    let len = Packing::Bgra.len([w, h]);
    // Not zero-filled first: glReadPixels writes every byte, and a frame-sized memset is as much
    // work again as the copy itself.
    let mut bytes: Vec<u8> = Vec::with_capacity(len);
    // SAFETY: `bytes` has room for exactly w*h BGRA pixels at pack alignment 1, which
    // glReadPixels writes in full before `set_len` exposes them.
    unsafe {
        (gl.glBindFramebuffer)(gl::GL_READ_FRAMEBUFFER, fbo);
        (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, 1);
        (gl.glReadPixels)(0, 0, w as i32, h as i32, gl::GL_BGRA, gl::GL_UNSIGNED_BYTE, bytes.as_mut_ptr().cast());
        bytes.set_len(len);
    }
    bgra_frame([w, h], bytes)
}

/// Debugging aid: `MPV_SURFACE_DUMP=<path>` writes one pushed frame as a binary PPM, an NV12
/// one as the RGB Rune shows for it (each pixel with its block's chroma, unfiltered).
pub(crate) fn dump_if_asked(frame: &ByteFrame) {
    let Some(path) = std::env::var_os("MPV_SURFACE_DUMP") else { return };
    let mut out = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
    out.extend(rgb_rows(frame));
    if let Err(e) = std::fs::write(&path, out) {
        eprintln!("mpv-surface: couldn't write {}: {e}", path.to_string_lossy());
    }
}

/// A frame's pixels as RGB bytes, top row first.
fn rgb_rows(frame: &ByteFrame) -> Vec<u8> {
    let [luma, chroma] = &frame.planes;
    if frame.format == Format::Bgra {
        return luma.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    }
    let w = frame.width as usize;
    let pixel = |i: usize| {
        let pair = (i / w / 2) * w + (i % w / 2) * 2;
        rgb([luma[i], chroma[pair], chroma[pair + 1]])
    };
    (0..luma.len()).flat_map(pixel).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::native_surface::{linear, nv12_reference};

    #[test]
    fn even_sizes_pack_as_nv12_at_three_bytes_for_two_pixels() {
        assert_eq!(Packing::of([1920, 1080]), Packing::Nv12);
        assert_eq!(Packing::Nv12.len([1920, 1080]), 1920 * 1080 * 3 / 2);
        assert_eq!(Packing::rows(1080), 1620, "luma rows, then chroma rows at half height");
        assert_eq!(Packing::Nv12.len([2, 2]), 6);
        for odd in [[563, 1000], [1280, 719], [1, 1]] {
            assert_eq!(Packing::of(odd), Packing::Bgra, "{odd:?}: NV12 can't halve it");
            assert_eq!(Packing::Bgra.len(odd), odd[0] as usize * odd[1] as usize * 4);
        }
    }

    #[test]
    fn packed_bytes_split_into_the_planes_rune_checks() {
        // 4x2: eight luma bytes, then one row of two Cb, Cr pairs.
        let bytes: Vec<u8> = (0..12).collect();
        let frame = Packing::Nv12.frame([4, 2], &bytes);
        assert_eq!((frame.width, frame.height, frame.format), (4, 2, Format::Nv12Full));
        assert_eq!(frame.planes, [bytes[..8].to_vec(), bytes[8..].to_vec()]);
        let surface = rune::NativeSurface::new();
        surface.push_bytes(frame, 1).expect("Rune takes the NV12 frame");
        let bgra = Packing::Bgra.frame([1, 3], &bytes);
        assert_eq!((bgra.format, bgra.planes[0].len(), bgra.planes[1].len()), (Format::Bgra, 12, 0));
        surface.push_bytes(bgra, 2).expect("Rune takes the BGRA frame");
    }

    /// The colours that show a wrong matrix or range: the primaries, their mixes, black, white
    /// and greys.
    fn colours() -> Vec<[u8; 3]> {
        let mut all = vec![[200, 100, 50], [16, 16, 16], [128, 128, 128], [235, 235, 235]];
        for bits in 0..8u8 {
            all.push([bits & 1, bits >> 1 & 1, bits >> 2].map(|on| on * 255));
        }
        all
    }

    /// The code value (0 to 255) whose light under `transfer` is nearest `light`.
    fn encoded(light: f32, transfer: Transfer) -> u8 {
        (0..=255u8).min_by(|a, b| {
            let off = |c: &u8| (linear(f32::from(*c) / 255.0, transfer) - light).abs();
            off(a).total_cmp(&off(b))
        }).unwrap_or(0)
    }

    #[test]
    fn rune_shows_the_rgb_the_conversion_was_given() {
        for want in colours() {
            let [y, cb, cr] = ycbcr(want);
            // Rune's reference decoder gives light; compared in code values, as a BGRA frame of
            // the same colour would be.
            let shown = nv12_reference(y, cb, cr, NV12.0, NV12.1).map(|light| encoded(light, NV12.1.transfer));
            // Within 2: Cb and Cr top out at 127/255 above their middle, so pure blue and pure red
            // come back as 254.
            assert!(shown.iter().zip(want).all(|(got, want)| got.abs_diff(want) <= 2), "{want:?}: Rune shows {shown:?}");
        }
    }

    #[test]
    fn code_values_near_black_are_told_apart() {
        // In light, 16 and 22 differ by under 0.003: a tolerance there hides several code values.
        assert_eq!(encoded(linear(16.0 / 255.0, Transfer::Srgb), Transfer::Srgb), 16);
        assert_eq!(encoded(linear(22.0 / 255.0, Transfer::Srgb), Transfer::Srgb), 22);
    }

    /// The NV12 frame a correct pass makes of [`test_picture`], `chroma` choosing each block's
    /// CbCr from its four pixels.
    fn packed_test_frame(chroma: impl Fn([[f32; 3]; 4]) -> [f32; 3], flip: bool) -> ByteFrame {
        let picture = test_picture();
        let [w, h] = TEST_SIZE.map(|v| v as usize);
        let row = |y: usize| if flip { h - 1 - y } else { y };
        let mut bytes: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| ycbcr(picture[row(y) * w + x])[0]).collect();
        for by in 0..h / 2 {
            for bx in 0..w / 2 {
                let at = |dx: usize, dy: usize| picture[row(by * 2 + dy) * w + bx * 2 + dx].map(f32::from);
                let [_, cb, cr] = ycbcr_of(chroma([at(0, 0), at(1, 0), at(0, 1), at(1, 1)]));
                bytes.extend([cb, cr]);
            }
        }
        Packing::Nv12.frame(TEST_SIZE, &bytes)
    }

    #[test]
    fn the_self_test_catches_a_flip_misplaced_chroma_and_wrong_averaging() {
        let mean = |p: [[f32; 3]; 4]| [0, 1, 2].map(|c| p.iter().map(|q| q[c]).sum::<f32>() / 4.0);
        let picture = test_picture();
        assert_eq!(check_test_frame(&packed_test_frame(mean, false), &picture), Ok(()));
        assert!(check_test_frame(&packed_test_frame(mean, true), &picture).is_err(), "upside down");
        assert!(check_test_frame(&packed_test_frame(|p| p[0], false), &picture).is_err(), "chroma from one pixel, not four");
        let mut rows_swapped = packed_test_frame(mean, false);
        let w = TEST_SIZE[0] as usize;
        rows_swapped.planes[1].rotate_left(w);
        assert!(check_test_frame(&rows_swapped, &picture).is_err(), "chroma rows out of place");
        let mut mirrored = packed_test_frame(mean, false);
        mirrored.planes[0].chunks_mut(w).for_each(<[u8]>::reverse);
        assert!(check_test_frame(&mirrored, &picture).is_err(), "left and right swapped");
    }

    #[test]
    fn the_watch_falls_back_on_black_after_a_picture_early_on() {
        let (picture, black) = (Glance { brightest: 200, digest: 1 }, Glance { brightest: 0, digest: 0 });
        let mut watch = Watch::default();
        for _ in 0..30 {
            assert_eq!(watch.check(black), Ok(()), "black before any picture: mpv starting up");
        }
        let mut watch = Watch::default();
        assert_eq!(watch.check(picture), Ok(()));
        let failed = (0..Watch::BLACK).map(|_| watch.check(black)).collect::<Vec<_>>();
        assert!(failed[..failed.len() - 1].iter().all(Result::is_ok) && failed[failed.len() - 1].is_err(), "{failed:?}");
        let mut watch = Watch::default();
        for _ in 0..Watch::FRAMES {
            assert_eq!(watch.check(picture), Ok(()));
        }
        assert!((0..Watch::BLACK * 2).all(|_| watch.check(black).is_ok()), "past the first frames it stops watching");
    }

    #[test]
    fn a_glance_sees_black_light_and_change_in_both_packings() {
        let nv12 = |y: u8| Packing::Nv12.frame([64, 36], &vec![y; 64 * 36 * 3 / 2]);
        assert!(glance(&nv12(0)).black() && !glance(&nv12(200)).black());
        assert_ne!(glance(&nv12(100)).digest, glance(&nv12(101)).digest);
        let bgra = |p: [u8; 4]| bgra_frame([63, 35], p.repeat(63 * 35));
        assert!(glance(&bgra([0, 0, 0, 255])).black() && !glance(&bgra([0, 0, 90, 255])).black(), "red alone counts");
        assert!(glance(&ByteFrame { width: 1, height: 1, ..bgra_frame([1, 1], vec![9, 9, 9, 255]) }).brightest == 9);
    }

    #[test]
    fn greys_carry_no_colour_and_the_range_is_full() {
        assert_eq!(ycbcr([0, 0, 0]), [0, 128, 128]);
        assert_eq!(ycbcr([255, 255, 255]), [255, 128, 128]);
        assert_eq!(ycbcr([128, 128, 128]), [128, 128, 128]);
        assert_eq!(ycbcr([255, 0, 0])[2], 255, "red is the top of Cr");
        assert_eq!(ycbcr([0, 0, 255])[1], 255, "blue is the top of Cb");
    }

    #[test]
    fn a_dumped_nv12_frame_is_the_picture_it_was_packed_from() {
        for want in colours() {
            let got = rgb(ycbcr(want));
            assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2), "{want:?} dumps as {got:?}");
        }
        // 4x2 with a different colour in each 2x2 block.
        let [left, right] = [ycbcr([255, 0, 0]), ycbcr([0, 0, 255])];
        let luma = [left[0], left[0], right[0], right[0]].repeat(2);
        let frame = Packing::Nv12.frame([4, 2], &[luma, vec![left[1], left[2], right[1], right[2]]].concat());
        let rows = rgb_rows(&frame);
        assert_eq!(rows.len(), 4 * 2 * 3);
        for (i, pixel) in rows.as_chunks::<3>().0.iter().enumerate() {
            let want = if i % 4 < 2 { [255, 0, 0] } else { [0, 0, 255] };
            assert!(pixel.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2), "pixel {i}: {pixel:?}");
        }
        let bgra = Packing::Bgra.frame([1, 1], &[1, 2, 3, 255]);
        assert_eq!(rgb_rows(&bgra), [3, 2, 1]);
    }

    #[test]
    fn a_copy_is_collected_when_done_or_a_frame_late() {
        assert!(due(true, Duration::ZERO), "done: at once");
        assert!(!due(false, Duration::from_millis(3)), "in flight: the render thread looks again");
        assert!(due(false, LATEST), "the GPU is slow: waited for, as the plain readback does");
        assert!(LATEST <= Duration::from_millis(17) && POLL < LATEST, "never more than a 60 fps frame late");
    }
}
