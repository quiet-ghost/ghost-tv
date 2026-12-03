//! Reading rendered frames back for Rune, when they can't stay on the GPU.
//!
//! [`Packed`] is the cheap way: a shader pass packs the frame as NV12 (1.5 bytes a pixel, where
//! BGRA is 4), `glReadPixels` copies it into a pixel buffer without waiting for the GPU, and the
//! bytes are collected once a fence says the copy is done. Rune turns NV12 back into RGB on its
//! GPU. A size NV12 can't hold (an odd one) goes through the same buffer as BGRA.
//!
//! [`sync_bgra`] is the plain way, a `glReadPixels` that waits: what the render thread uses when
//! [`Packed`] can't start, fails its self-test or fails later.

use crate::gl::{self, Gl, GlPack, Target};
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
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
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

/// A copy in flight.
struct Pending {
    fence: *const c_void,
    since: Instant,
    frame_id: u64,
    render_ms: f32,
    start_ms: f32,
}

/// Everything sized to the frame.
struct Sized {
    size: [u32; 2],
    packing: Packing,
    /// The single-channel target the shader packs NV12 into; BGRA is read from mpv's own.
    pack: Option<Target>,
    buffer: u32,
}

/// The readback through a conversion pass and a pixel buffer, one frame in flight at a time.
pub(crate) struct Packed {
    pack: GlPack,
    program: u32,
    vao: u32,
    sized: Option<Sized>,
    pending: Option<Pending>,
}

impl Packed {
    /// Builds the shader pass and checks it on a small frame of one colour. An error says why
    /// this GL can't do it; nothing is left behind.
    pub fn new(gl: &Gl) -> Result<Self, String> {
        let pack = GlPack::load()?;
        let program = program(&pack)?;
        let mut vao = 0;
        // SAFETY: a GL call on the current context with an out-pointer to a local.
        unsafe { (pack.glGenVertexArrays)(1, &mut vao) };
        let mut packed = Self { pack, program, vao, sized: None, pending: None };
        match packed.self_test(gl) {
            Ok(()) => Ok(packed),
            Err(e) => {
                packed.destroy(gl);
                Err(format!("its self-test failed: {e}"))
            }
        }
    }

    /// Converts and collects one known colour, as frames will be.
    fn self_test(&mut self, gl: &Gl) -> Result<(), String> {
        const SIZE: [u32; 2] = [16, 8];
        const COLOUR: [u8; 3] = [200, 100, 50];
        let target = Target::new(gl, SIZE)?;
        gl.clear(target.fbo, SIZE, [COLOUR[0], COLOUR[1], COLOUR[2], 255]);
        let collected = self.start(gl, &target, 0, 0.0).and_then(|()| self.collect(gl));
        target.delete(gl);
        self.release(gl);
        let frame = collected?.ok_or("no frame came back")?.frame;
        let [y, cb, cr] = ycbcr(COLOUR);
        let [luma, chroma] = &frame.planes;
        let near = |got: &[u8], want: u8| got.iter().all(|g| g.abs_diff(want) <= 2);
        if frame.format != NV12.0 || !near(luma, y) || !chroma.as_chunks::<2>().0.iter().all(|c| near(&c[..1], cb) && near(&c[1..], cr)) {
            return Err(format!("RGB {COLOUR:?} came back as Y {:?}, CbCr {:?}, not {:?}", luma.first(), chroma.get(..2), [y, cb, cr]));
        }
        Ok(())
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the copy in flight should be collected now.
    pub fn ready(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            // SAFETY: a fence this context made and hasn't deleted; a zero timeout only asks.
            let state = unsafe { (self.pack.glClientWaitSync)(p.fence, 0, 0) };
            due(matches!(state, gl::GL_ALREADY_SIGNALED | gl::GL_CONDITION_SATISFIED), p.since.elapsed())
        })
    }

    /// Frees what was sized to the last frame, with any copy in flight.
    fn release(&mut self, gl: &Gl) {
        let (pending, sized) = (self.pending.take(), self.sized.take());
        // SAFETY: a fence and a buffer this context made, each deleted once.
        unsafe {
            if let Some(p) = &pending {
                (self.pack.glDeleteSync)(p.fence);
            }
            if let Some(s) = &sized {
                (self.pack.glDeleteBuffers)(1, &s.buffer);
            }
        }
        if let Some(t) = sized.and_then(|s| s.pack) {
            t.delete(gl);
        }
    }

    /// Sizes the pack target and the pixel buffer for frames of `size`.
    fn resize(&mut self, gl: &Gl, size: [u32; 2]) -> Result<(), String> {
        self.release(gl);
        let packing = Packing::of(size);
        let pack = match packing {
            Packing::Nv12 => Some(Target::with_format(gl, [size[0], Packing::rows(size[1])], gl::GL_R8, gl::GL_RED, gl::GL_NEAREST)?),
            Packing::Bgra => None,
        };
        let mut buffer = 0;
        // SAFETY: GL calls on the current context; the buffer gets storage for one frame and no
        // data, and the binding is put back.
        unsafe {
            (self.pack.glGenBuffers)(1, &mut buffer);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, buffer);
            (self.pack.glBufferData)(gl::GL_PIXEL_PACK_BUFFER, packing.len(size) as isize, ptr::null(), gl::GL_STREAM_READ);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
        }
        self.sized = Some(Sized { size, packing, pack, buffer });
        Ok(())
    }

    /// Starts copying the frame mpv rendered into `target`; [`Self::collect`] returns it. A copy
    /// still in flight is dropped. On an error the frame is still in `target`.
    pub fn start(&mut self, gl: &Gl, target: &Target, frame_id: u64, render_ms: f32) -> Result<(), String> {
        let t0 = Instant::now();
        if self.sized.as_ref().is_none_or(|s| s.size != target.size) || self.pending.is_some() {
            self.resize(gl, target.size)?;
        }
        let Some(sized) = &self.sized else { return Err("the pixel buffer wasn't made".into()) };
        let [w, h] = sized.size.map(|v| v as i32);
        // SAFETY: GL calls on the current context with objects it made. The pixel buffer is bound
        // while glReadPixels runs, so its pointer argument is an offset into the buffer, which
        // holds exactly the rows read at pack alignment 1. State mpv expects at its defaults is
        // put back.
        let (fence, error) = unsafe {
            (gl.glGetError)();
            let (from, format, rows) = match &sized.pack {
                Some(pack) => {
                    // mpv leaves these off, but a frame packed wrongly would only show as colour.
                    for state in [gl::GL_BLEND, gl::GL_SCISSOR_TEST, gl::GL_DEPTH_TEST, gl::GL_STENCIL_TEST, gl::GL_CULL_FACE] {
                        (self.pack.glDisable)(state);
                    }
                    (self.pack.glColorMask)(1, 1, 1, 1);
                    (gl.glBindFramebuffer)(gl::GL_FRAMEBUFFER, pack.fbo);
                    (gl.glViewport)(0, 0, w, pack.size[1] as i32);
                    (self.pack.glUseProgram)(self.program);
                    (self.pack.glBindVertexArray)(self.vao);
                    (self.pack.glActiveTexture)(gl::GL_TEXTURE0);
                    (gl.glBindTexture)(gl::GL_TEXTURE_2D, target.tex);
                    (self.pack.glDrawArrays)(gl::GL_TRIANGLES, 0, 3);
                    (gl.glBindTexture)(gl::GL_TEXTURE_2D, 0);
                    (self.pack.glBindVertexArray)(0);
                    (self.pack.glUseProgram)(0);
                    (pack.fbo, gl::GL_RED, pack.size[1] as i32)
                }
                None => (target.fbo, gl::GL_BGRA, h),
            };
            (gl.glBindFramebuffer)(gl::GL_READ_FRAMEBUFFER, from);
            (gl.glPixelStorei)(gl::GL_PACK_ALIGNMENT, 1);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, sized.buffer);
            (gl.glReadPixels)(0, 0, w, rows, format, gl::GL_UNSIGNED_BYTE, ptr::null_mut());
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
            (gl.glBindFramebuffer)(gl::GL_FRAMEBUFFER, 0);
            let fence = (self.pack.glFenceSync)(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            // Without a flush the copy, and the fence after it, may sit in GL's queue.
            (gl.glFlush)();
            let error = (gl.glGetError)();
            if error != 0 && !fence.is_null() {
                (self.pack.glDeleteSync)(fence);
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
        let len = sized.packing.len(sized.size);
        // SAFETY: GL calls on the current context with a fence and a buffer it made. The mapping,
        // when not null, is `len` readable bytes (the buffer's whole storage) until it's unmapped,
        // and the slice doesn't outlive that.
        let (frame, error) = unsafe {
            (self.pack.glDeleteSync)(p.fence);
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, sized.buffer);
            let map = (self.pack.glMapBufferRange)(gl::GL_PIXEL_PACK_BUFFER, 0, len as isize, gl::GL_MAP_READ_BIT);
            let frame = (!map.is_null()).then(|| sized.packing.frame(sized.size, std::slice::from_raw_parts(map.cast::<u8>(), len)));
            let intact = map.is_null() || (self.pack.glUnmapBuffer)(gl::GL_PIXEL_PACK_BUFFER) != 0;
            (self.pack.glBindBuffer)(gl::GL_PIXEL_PACK_BUFFER, 0);
            (frame.filter(|_| intact), (gl.glGetError)())
        };
        let Some(frame) = frame else {
            return Err(format!("GL couldn't map the pixel buffer holding a frame (error {error:#x})"));
        };
        Ok(Some(Collected { frame, frame_id: p.frame_id, render_ms: p.render_ms, copy_ms: p.start_ms + crate::ms(t0.elapsed()) }))
    }

    pub fn destroy(mut self, gl: &Gl) {
        self.release(gl);
        // SAFETY: names this context made, deleted once.
        unsafe {
            (self.pack.glDeleteVertexArrays)(1, &self.vao);
            (self.pack.glDeleteProgram)(self.program);
        }
    }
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

    #[test]
    fn rune_shows_the_rgb_the_conversion_was_given() {
        for want in colours() {
            let [y, cb, cr] = ycbcr(want);
            let shown = nv12_reference(y, cb, cr, NV12.0, NV12.1);
            for (got, want) in shown.into_iter().zip(want) {
                // What Rune draws for the BGRA frame of the same colour.
                let bgra = linear(f32::from(want) / 255.0, Transfer::Srgb);
                // Within a code value or two: Cb and Cr top out at 127/255 above their middle, so
                // pure blue and pure red come back as 254.
                assert!((got - bgra).abs() < 0.02, "{want:?}: Rune shows {shown:?}");
            }
        }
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
