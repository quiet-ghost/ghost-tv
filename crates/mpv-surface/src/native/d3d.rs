//! The render thread on Windows with [`Native`]: libmpv's Direct3D 11 renderer, drawing into a layer under the
//! window while the window asks for one, and otherwise into textures Rune draws. The device, the layer, the
//! textures and mpv's render context are made, used and dropped on this thread.

use std::ffi::{c_int, c_void};
use std::ptr;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use rune::native_surface::windows::adapter_luid;
use rune::native_surface::{ByteFrame, ColorInfo, Format};
use windows::Win32::Graphics::Direct3D11::{ID3D11DeviceContext4, ID3D11Texture2D};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::core::Interface;

use super::present::{Presenter, Target};
use super::{Moment, Native, Place, Refusal, Unusable, swap};
use crate::ffi::*;
use crate::win::d3d::{D3d, Kind};
use crate::win::layer::Layer;
use crate::win::shared_frames::SharedFrames;
use crate::{Ctl, Handle, Phase, Readback, Shared, capped, deliver, drew, error_string, fault, lock, ms, on_update, readback_choice, readback_size, update_flags};

/// How long after the start to look out for Rune saying which adapter it draws with, and how often: moving there
/// before a file plays costs nothing. Later it's noticed with the next frame.
const ADAPTER_WAIT: Duration = Duration::from_secs(10);
const ADAPTER_POLL: Duration = Duration::from_millis(50);
/// Adapters followed before OpenGL takes over.
const MOVES: u32 = 3;
/// How long a layer that failed stays up while the window hasn't taken the video back.
const RETIRE_WAIT: Duration = Duration::from_secs(1);
/// How long the layer stays up once Direct3D has stopped, for the window to draw the video itself.
const HAND_OVER_WAIT: Duration = Duration::from_millis(250);

/// How the renderer ended.
pub(crate) enum Ended {
    /// The player quits.
    Quit,
    /// Native is off, or Direct3D didn't start and native is given up: nothing was drawn.
    Unused,
    /// Native was turned off.
    TurnedOff,
    /// Direct3D stopped while playing: something else has to draw from here on.
    Lost,
}

/// Draws with Direct3D until the player quits, native is turned off or Direct3D stops. `ready` hears that it
/// started; when it doesn't start, `ready` is left for what starts instead. None: it takes over while playing.
pub(crate) fn run(shared: &Arc<Shared>, ready: Option<&mpsc::Sender<Result<(), String>>>) -> Ended {
    let Some(native) = shared.native.clone() else { return Ended::Unused };
    if !native.0.usable() {
        // Nothing starts, so nothing can go wrong with it.
        native.tell(Moment::Started);
        return Ended::Unused;
    }
    if fault::hit("hang") {
        loop {
            std::thread::park();
        }
    }
    let mut moves = 0;
    loop {
        // Never waited for: Rune says it once its window has a GPU, which on the window's own thread, or with
        // only a software adapter, is after this has answered.
        let (d3d, rctx) = match start(&shared.mpv, native.asked(), adapter_luid()) {
            Ok(started) => started,
            Err(refusal) => {
                native.give_up(refusal);
                native.tell(Moment::Started);
                (shared.notify)();
                return if moves == 0 { Ended::Unused } else { Ended::Lost };
            }
        };
        native.tell(Moment::Started);
        // SAFETY: `shared` outlives the callback, which is cleared before this function returns or starts over.
        unsafe { mpv_render_context_set_update_callback(rctx, Some(on_update), Arc::as_ptr(shared) as *mut c_void) };
        native.connect(shared);
        if moves == 0 {
            shared.surface.set_app_layer(Some(Arc::new(native.clone())));
        }
        let starting = ready.filter(|_| moves == 0);
        match starting {
            Some(ready) => {
                ready.send(Ok(())).ok();
            }
            None => swap::finish(shared),
        }

        let mut renderer = Renderer::new(shared, native.clone(), d3d, rctx, moves, starting.is_none());
        match renderer.draw() {
            Ok(()) => {
                renderer.close(false);
                return Ended::Quit;
            }
            Err(Stop::TurnedOff) => {
                renderer.hand_over(None);
                renderer.close(true);
                return Ended::TurnedOff;
            }
            Err(Stop::Moved) if moves < MOVES => {
                renderer.hand_over(None);
                renderer.close(true);
                moves += 1;
                if fault::hit("early") {
                    // Long enough for a file to start loading with no renderer there.
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Err(stop) => {
                renderer.hand_over(Some(&stop.why()));
                renderer.close(true);
                return Ended::Lost;
            }
        }
    }
}

/// Why drawing stops while the player goes on.
enum Stop {
    TurnedOff,
    /// Rune draws with another adapter than this device's.
    Moved,
    Failed(String),
}

impl Stop {
    fn why(self) -> String {
        match self {
            Self::TurnedOff => "it was turned off".into(),
            Self::Moved => "the window keeps moving to other graphics adapters".into(),
            Self::Failed(why) => why,
        }
    }
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// The device and mpv's renderer on it. `asked`: native was asked for by name.
fn start(mpv: &Handle, asked: bool, luid: Option<(i32, u32)>) -> Result<(D3d, *mut mpv_render_context), Refusal> {
    if fault::hit("device") {
        return Err("making the Direct3D device failed (MPV_SURFACE_FAULT)".into());
    }
    let d3d = D3d::new(luid, true)?;
    if !asked {
        // Both work, but cost more than drawing through OpenGL.
        if d3d.software {
            return Err(Refusal::new(Unusable::GraphicsCard, "there's only a software graphics adapter here"));
        }
        // SAFETY: a plain query with no preconditions.
        if unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0 {
            return Err(Refusal::new(Unusable::RemoteDesktop, "this is a Remote Desktop session"));
        }
    }
    if fault::hit("renderer") {
        return Err("mpv's Direct3D renderer failed to start (MPV_SURFACE_FAULT)".into());
    }
    let mut init = mpv_d3d11_init_params { device: d3d.device.as_raw() };
    let mut advanced: c_int = 1;
    let mut params = [
        mpv_render_param { kind: MPV_RENDER_PARAM_API_TYPE, data: MPV_RENDER_API_TYPE_D3D11.as_ptr() as *mut c_void },
        mpv_render_param { kind: MPV_RENDER_PARAM_D3D11_INIT_PARAMS, data: (&raw mut init).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_ADVANCED_CONTROL, data: (&raw mut advanced).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    let mut rctx: *mut mpv_render_context = ptr::null_mut();
    // SAFETY: a live handle and device; params end with INVALID. mpv takes its own reference to the device.
    let rc = unsafe { mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr()) };
    match rc {
        MPV_ERROR_NOT_IMPLEMENTED => Err("this libmpv has no Direct3D 11 renderer".into()),
        rc if rc < 0 => Err(format!("mpv's Direct3D renderer failed to start: {}", error_string(rc)).into()),
        _ => Ok((d3d, rctx)),
    }
}

/// mpv draws its frame into `texture`, the first row the top. `block`: mpv waits for the frame's time.
fn render(rctx: *mut mpv_render_context, texture: &ID3D11Texture2D, block: bool) -> Result<(), String> {
    let mut fbo = mpv_d3d11_fbo { tex: texture.as_raw() };
    let mut flip: c_int = 0;
    let mut block = c_int::from(block);
    let mut params = [
        mpv_render_param { kind: MPV_RENDER_PARAM_D3D11_FBO, data: (&raw mut fbo).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    // SAFETY: the render context on its own thread; the texture is a render target of its device, alive for
    // the call, and the params end with INVALID.
    let rc = unsafe { mpv_render_context_render(rctx, params.as_mut_ptr()) };
    if rc < 0 { Err(format!("mpv couldn't draw the video with Direct3D: {}", error_string(rc))) } else { Ok(()) }
}

/// Answers the frame mpv has without drawing it, so its video output doesn't wait on it.
fn skip(rctx: *mut mpv_render_context) {
    let mut skip: c_int = 1;
    let mut params = [
        mpv_render_param { kind: MPV_RENDER_PARAM_SKIP_RENDERING, data: (&raw mut skip).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    // SAFETY: the render context on its own thread; params end with INVALID.
    unsafe { mpv_render_context_render(rctx, params.as_mut_ptr()) };
}

/// The layer as a [`Presenter`]'s target.
struct LayerTarget {
    layer: Layer,
    context: ID3D11DeviceContext4,
    size: [u32; 2],
    presents: u32,
    /// mpv failed to render, which is the renderer's failure and not the layer's.
    render_failed: bool,
}

impl LayerTarget {
    fn new(d3d: &D3d, size: [u32; 2]) -> Result<Self, String> {
        if fault::hit("layer") {
            return Err("making the video layer failed (MPV_SURFACE_FAULT)".into());
        }
        Ok(Self { layer: Layer::new(d3d, size)?, context: d3d.context.clone(), size, presents: 0, render_failed: false })
    }
}

impl Target for LayerTarget {
    const SURFACE: &'static str = "a DirectComposition layer under the window";

    fn fit(&mut self, place: Place) -> Result<(), String> {
        if place.pixels == self.size {
            return Ok(());
        }
        // mpv leaves its last buffer bound, and DXGI can't resize while it is.
        // SAFETY: the render thread's own context; nothing relies on what is bound.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
        self.layer.fit(place.pixels)?;
        self.size = place.pixels;
        Ok(())
    }

    fn render(&mut self, rctx: *mut mpv_render_context, _place: Place) -> Result<(), String> {
        let buffer = self.layer.buffer()?;
        render(rctx, &buffer, false).inspect_err(|_| self.render_failed = true)
    }

    fn swap(&mut self) -> Result<(), String> {
        self.presents = self.presents.saturating_add(1);
        if self.presents == 40 && fault::hit("present") {
            return Err("presenting the video layer failed (MPV_SURFACE_FAULT)".into());
        }
        self.layer.present()
    }
}

/// Where frames Rune draws are rendered.
enum Path {
    /// Read back until Rune says which adapter it draws with.
    Untried,
    Shared(SharedFrames),
    /// Read back: `MPV_SURFACE_READBACK` asked, or sharing failed.
    Copied,
}

/// The size to render a frame for Rune at.
fn wanted(shared_textures: bool, element: [u32; 2], video: [u32; 2]) -> [u32; 2] {
    if shared_textures { element } else { readback_size(element, video) }
}

struct Renderer<'a> {
    shared: &'a Shared,
    native: Native,
    d3d: D3d,
    rctx: *mut mpv_render_context,
    presenter: Option<Presenter<LayerTarget>>,
    /// A layer that failed, still up until the window has the video back.
    retiring: Option<(Layer, Instant)>,
    path: Path,
    /// The texture read back from, when not shared, and the size it was last asked at.
    plain: Option<ID3D11Texture2D>,
    plain_size: [u32; 2],
    /// The newest picture went to the layer: Rune hasn't had it.
    window_only: bool,
    /// The size of the picture last read back and pushed, which the window places the layer by.
    pushed: [u32; 2],
    /// A new frame came that a blank surface hasn't had yet.
    owed: bool,
    /// Taking over in the middle of a file: mpv draws black until its first frame, so nothing is drawn before.
    pictureless: bool,
    /// How many devices there were before this one, and since when there has been this one.
    moves: u32,
    since: Instant,
    /// When the last frame drawn under a frame-rate cap shows (`mpv_get_time_us` microseconds).
    last_shown: Option<i64>,
    frame_id: u64,
    rendered: u64,
}

impl<'a> Renderer<'a> {
    fn new(shared: &'a Shared, native: Native, d3d: D3d, rctx: *mut mpv_render_context, moves: u32, pictureless: bool) -> Self {
        let path = if readback_choice() == Readback::Always {
            eprintln!("mpv-surface: copying frames through the CPU (MPV_SURFACE_READBACK is set)");
            Path::Copied
        } else {
            Path::Untried
        };
        Self {
            shared,
            native,
            d3d,
            rctx,
            presenter: None,
            retiring: None,
            path,
            plain: None,
            plain_size: [0, 0],
            window_only: false,
            pushed: [0, 0],
            owed: false,
            pictureless,
            moves,
            since: Instant::now(),
            last_shown: None,
            frame_id: 0,
            rendered: 0,
        }
    }

    /// The render loop. Ok: the player quits. Err: why Direct3D can't go on.
    fn draw(&mut self) -> Result<(), Stop> {
        let shared = self.shared;
        loop {
            let usable = self.native.0.usable();
            if !usable && let Some(presenter) = self.presenter.take() {
                self.retiring = Some((presenter.target.layer, Instant::now()));
            }
            self.retire();
            let (update, asked, turn, element, video, max_fps, place) = {
                let current = self.drawn_size();
                let shown = self.presenter.as_ref().and_then(Presenter::shown);
                let (shared_textures, window_only, pushed) = (matches!(self.path, Path::Shared(_)), self.window_only, self.pushed);
                let pictureless = self.pictureless;
                let idle = |ctl: &Ctl| match ctl.native {
                    _ if pictureless => true,
                    Some(place) if usable => shown == Some(place) && (shared_textures || reshaped(pushed, ctl.size, ctl.video).is_none()),
                    _ => !window_only && wanted(shared_textures, ctl.size, ctl.video) == current,
                };
                let mut ctl = lock(&shared.ctl);
                while !ctl.update && !ctl.asked && !ctl.quit && super::turned(shared, &ctl).is_none() && idle(&ctl) && !self.moved() {
                    let left = match &self.retiring {
                        Some((_, since)) => RETIRE_WAIT.saturating_sub(since.elapsed()),
                        None if adapter_luid().is_none() && self.since.elapsed() < ADAPTER_WAIT => ADAPTER_POLL,
                        None => {
                            ctl = shared.wake.wait(ctl).unwrap_or_else(|e| e.into_inner());
                            continue;
                        }
                    };
                    if left.is_zero() {
                        break;
                    }
                    ctl = shared.wake.wait_timeout(ctl, left).unwrap_or_else(|e| e.into_inner()).0;
                }
                if ctl.quit {
                    return Ok(());
                }
                let turn = super::turned(shared, &ctl);
                ctl.turn = ctl.turn.filter(|_| turn.is_none());
                (std::mem::take(&mut ctl.update), std::mem::take(&mut ctl.asked), turn, ctl.size, ctl.video, ctl.max_fps, ctl.native)
            };
            match turn {
                Some(false) => return Err(Stop::TurnedOff),
                // Off and on again before this thread looked: it goes on, and the app counts from the start.
                Some(true) => {
                    self.native.tell(Moment::Started);
                    if let Some(presenter) = self.presenter.as_mut() {
                        presenter.count_again();
                    }
                }
                None => {}
            }
            if self.moved() {
                return Err(Stop::Moved);
            }
            // A new ask: what is on the layer may not be what the window last heard.
            if asked && let Some(presenter) = self.presenter.as_mut() {
                presenter.rest();
            }
            match place.filter(|_| usable) {
                Some(place) => {
                    self.on_layer(place, update, max_fps)?;
                    self.follow_shape(element, video)?;
                }
                None => self.for_window(update, element, video, max_fps, false)?,
            }
        }
    }

    /// Whether Rune is known to draw with another adapter than this device's: it couldn't open textures shared from it.
    fn moved(&self) -> bool {
        if swap::under_way(self.shared) {
            return false;
        }
        let forced = self.moves == 0 && (fault::hit("early") || self.rendered >= 60 && fault::hit("moved"));
        forced || adapter_luid().is_some_and(|luid| luid != self.d3d.luid)
    }

    fn on_layer(&mut self, place: Place, update: bool, max_fps: Option<u32>) -> Result<(), String> {
        let shared = self.shared;
        // Before anything that can fail: every update is answered.
        let fresh = update_flags(self.rctx, update) & MPV_RENDER_UPDATE_FRAME != 0;
        self.pictureless &= !fresh;
        if self.pictureless {
            return Ok(());
        }
        if self.presenter.is_none() {
            match LayerTarget::new(&self.d3d, place.pixels) {
                Ok(target) => {
                    let surface = target.layer.surface();
                    lock(&self.native.0.layers).set(surface);
                    self.presenter = Some(Presenter::new(self.native.clone(), target));
                }
                Err(why) => return self.layer_failed(&why),
            }
        }
        let Some(presenter) = self.presenter.as_mut() else { return Ok(()) };
        let moved = presenter.shown() != Some(place);
        if (!fresh && !moved) || capped(self.rctx, shared, max_fps.filter(|_| !moved), &mut self.last_shown) {
            return Ok(());
        }
        self.window_only = true;
        if let Err(why) = presenter.present(shared, self.rctx, place, fresh) {
            return if presenter.target.render_failed { Err(why) } else { self.layer_failed(&why) };
        }
        // The layer has the picture: Rune's way needs no textures until it draws again.
        if moved && presenter.shown() == Some(place) {
            self.free_drawn();
        }
        self.check_device()
    }

    /// While layered the window places the layer by the last picture pushed: when the video's shape has changed
    /// since, on the read-back path, pushes one at the new size.
    fn follow_shape(&mut self, element: [u32; 2], video: [u32; 2]) -> Result<(), String> {
        if self.presenter.is_none() || matches!(self.path, Path::Shared(_)) {
            return Ok(());
        }
        let Some(size) = reshaped(self.pushed, element, video) else { return Ok(()) };
        // Whether or not a picture can be made, so that this size isn't tried again and again.
        self.pushed = size;
        if self.shared.surface.latest().is_none() {
            return Ok(());
        }
        self.window_only = true;
        self.for_window(false, element, video, None, true)?;
        // The surface still hasn't had whatever the layer shows next.
        self.window_only = true;
        self.free_drawn();
        // The redraw may have taken a frame the layer hasn't had, so it's drawn there again.
        if let Some(presenter) = self.presenter.as_mut() {
            presenter.rest();
        }
        Ok(())
    }

    /// Drawing stops. A picture only the layer has is pushed first, and the layer stays until the window has
    /// stopped asking for it, so the video's place is never empty or showing an old frame. `why`: Direct3D can't go
    /// on; none when it starts again on another adapter, or was turned off.
    fn hand_over(&mut self, why: Option<&str>) {
        let shared = self.shared;
        let layer = self.presenter.as_ref().map(|presenter| &presenter.target.layer).or(self.retiring.as_ref().map(|(layer, _)| layer));
        let layered = layer.is_some();
        if let Some(layer) = layer
            && !self.native.holds_newest()
            && shared.surface.latest().is_some()
        {
            let [width, height] = layer.size();
            let pixels = last_picture(&self.d3d, layer);
            self.frame_id += 1;
            let frame = ByteFrame { width, height, format: Format::Bgra, color: ColorInfo::default(), planes: [pixels, Vec::new()] };
            match shared.surface.push_bytes(frame, self.frame_id) {
                Ok(()) => drew(shared),
                Err(e) => eprintln!("mpv-surface: the window keeps an older picture until the next frame: {e}"),
            }
        }
        if let Some(why) = why {
            self.native.give_up(why);
        }
        (shared.notify)();
        if layered {
            drop(shared.wake.wait_timeout_while(lock(&shared.ctl), HAND_OVER_WAIT, |ctl| !ctl.quit && ctl.native.is_some()));
        }
    }

    /// The layer can't be used: native is given up and the window draws the frames, unless the device itself
    /// is gone.
    fn layer_failed(&mut self, why: &str) -> Result<(), String> {
        if let Some(gone) = self.d3d.removed() {
            return Err(gone);
        }
        if let Some(presenter) = self.presenter.take() {
            self.retiring = Some((presenter.target.layer, Instant::now()));
        }
        self.native.give_up(why);
        self.window_only = true;
        (self.shared.notify)();
        Ok(())
    }

    /// Lets a failed layer go once the window has the video back, or has had long enough to take it.
    fn retire(&mut self) {
        let Some((_, since)) = &self.retiring else { return };
        if since.elapsed() < RETIRE_WAIT && lock(&self.shared.ctl).native.is_some() {
            return;
        }
        if let Some((layer, _)) = self.retiring.take() {
            self.park(layer);
        }
    }

    /// The layer goes; its handle is the window's thread's to close.
    fn park(&self, layer: Layer) {
        let handle = layer.into_handle();
        lock(&self.native.0.layers).park(handle);
    }

    fn drawn_size(&self) -> [u32; 2] {
        match &self.path {
            Path::Shared(frames) => frames.size(),
            Path::Untried | Path::Copied => self.plain_size,
        }
    }

    /// Shares textures with Rune once it says which adapter it draws with.
    fn try_sharing(&mut self, element: [u32; 2]) {
        if !matches!(self.path, Path::Untried) || element.contains(&0) || adapter_luid().is_none() {
            return;
        }
        let made = if fault::hit("share") {
            Err("sharing textures failed (MPV_SURFACE_FAULT)".into())
        } else {
            SharedFrames::new(&self.d3d, self.shared.surface.clone())
        };
        match made {
            Ok(frames) => {
                if self.native.announces() {
                    eprintln!("mpv-surface: frames the window draws stay on the GPU (D3D11 textures shared with Rune's D3D12 device)");
                }
                self.path = Path::Shared(frames);
            }
            Err(e) => self.copy_instead(&e),
        }
    }

    fn copy_instead(&mut self, why: &str) {
        eprintln!("mpv-surface: sharing frames with the window failed, copying them through the CPU from now on: {why}");
        self.path = Path::Copied;
        self.plain = None;
        self.plain_size = [0, 0];
    }

    /// Frees what frames for Rune are rendered into.
    fn free_drawn(&mut self) {
        self.plain = None;
        self.plain_size = [0, 0];
        if let Path::Shared(frames) = &mut self.path
            && let Err(e) = frames.resize(&self.d3d, [0, 0])
        {
            self.copy_instead(&e);
        }
    }

    /// One frame for Rune to draw, when there is one to make. `under`: the layer goes on showing the video, and
    /// the window only needs a read-back picture's new shape.
    fn for_window(&mut self, update: bool, element: [u32; 2], video: [u32; 2], max_fps: Option<u32>, under: bool) -> Result<(), String> {
        let shared = self.shared;
        if !under {
            if let Some(presenter) = self.presenter.as_mut() {
                presenter.rest();
            }
            self.try_sharing(element);
        }
        let mut size = wanted(matches!(self.path, Path::Shared(_)), element, video);
        let resized = self.drawn_size() != size;
        if resized {
            if let Path::Shared(frames) = &mut self.path {
                self.plain = None;
                if let Err(e) = frames.resize(&self.d3d, size) {
                    self.copy_instead(&e);
                    size = readback_size(element, video);
                }
            }
            if !matches!(self.path, Path::Shared(_)) {
                // Kept even if the texture can't be made, so that size isn't tried again and again.
                self.plain_size = size;
                self.plain = None;
                if !size.contains(&0) {
                    match self.d3d.texture(size, Kind::Plain) {
                        Ok(texture) => self.plain = Some(texture),
                        Err(e) => self.failed(e)?,
                    }
                }
            }
        }
        let flags = update_flags(self.rctx, update);
        self.pictureless &= flags & MPV_RENDER_UPDATE_FRAME == 0;
        if self.pictureless {
            return Ok(());
        }
        // A picture only the layer had is drawn again for Rune, at once: the window's frame waits for it.
        let redraw = std::mem::take(&mut self.window_only);
        if lock(&shared.ctl).stopped {
            if flags & MPV_RENDER_UPDATE_FRAME != 0 {
                skip(self.rctx);
            }
            return Ok(());
        }
        // A cleared surface stays blank until mpv has a new frame: a redraw could bring back the last video's.
        let blank = shared.surface.latest().is_none();
        let fresh = std::mem::take(&mut self.owed) || flags & MPV_RENDER_UPDATE_FRAME != 0;
        if size.contains(&0) {
            self.owed = blank && fresh;
            return Ok(());
        }
        if !fresh && (blank || (!resized && !redraw)) {
            return Ok(());
        }
        if capped(self.rctx, shared, max_fps.filter(|_| !resized && !redraw), &mut self.last_shown) {
            return Ok(());
        }
        let t0 = Instant::now();
        match &mut self.path {
            Path::Shared(frames) => {
                {
                    let mut stats = lock(&shared.stats);
                    stats.zero_copy = true;
                    stats.native = false;
                    stats.size = size;
                }
                let slot = match frames.free() {
                    Ok(slot) => slot,
                    Err(e) => {
                        self.copy_instead(&e);
                        self.window_only = true;
                        self.owed = blank;
                        return Ok(());
                    }
                };
                let Some((slot, texture)) = slot.and_then(|slot| frames.texture(slot).map(|texture| (slot, texture))) else {
                    skip(self.rctx);
                    lock(&shared.stats).skipped += 1;
                    return Ok(());
                };
                render(self.rctx, texture, !redraw)?;
                let t1 = Instant::now();
                self.frame_id += 1;
                let frame = match frames.finish(&self.d3d, slot) {
                    Ok(frame) => frame,
                    Err(e) => {
                        if let Some(gone) = self.d3d.removed() {
                            return Err(gone);
                        }
                        self.copy_instead(&e);
                        self.window_only = true;
                        self.owed = blank;
                        return Ok(());
                    }
                };
                match shared.surface.push_shared(frame, self.frame_id) {
                    Ok(()) => {
                        drew(shared);
                        let mut stats = lock(&shared.stats);
                        stats.frames += 1;
                        stats.render_ms.push(ms(t1 - t0));
                        stats.readback_ms.push(ms(t1.elapsed()));
                    }
                    Err(e) => self.failed(e)?,
                }
            }
            Path::Untried | Path::Copied => {
                let Some(texture) = &self.plain else { return Ok(()) };
                render(self.rctx, texture, !redraw)?;
                let t1 = Instant::now();
                self.frame_id += 1;
                self.pushed = size;
                match self.d3d.read_bgra(texture, size) {
                    Ok(pixels) => {
                        let [width, height] = size;
                        let frame = ByteFrame { width, height, format: Format::Bgra, color: ColorInfo::default(), planes: [pixels, Vec::new()] };
                        if under {
                            // Not `drew`: that would say the layer no longer shows the video.
                            if let Err(e) = shared.surface.push_bytes(frame, self.frame_id) {
                                self.failed(e)?;
                            }
                        } else {
                            {
                                let mut stats = lock(&shared.stats);
                                stats.zero_copy = false;
                                stats.native = false;
                                stats.size = size;
                            }
                            deliver(shared, frame, self.frame_id, ms(t1 - t0), ms(t1.elapsed()));
                        }
                    }
                    Err(e) => self.failed(e)?,
                }
            }
        }
        self.check_device()
    }

    /// A frame couldn't be made. Err when that's because the device is gone.
    fn failed(&self, why: String) -> Result<(), String> {
        if let Some(gone) = self.d3d.removed() {
            return Err(gone);
        }
        lock(&self.shared.status).phase = Phase::Failed(why);
        (self.shared.notify)();
        Ok(())
    }

    /// After a frame: Err when the device is gone.
    fn check_device(&mut self) -> Result<(), String> {
        self.rendered += 1;
        if self.rendered == 60 && fault::hit("lost") {
            return Err("the Direct3D device is gone (MPV_SURFACE_FAULT)".into());
        }
        self.d3d.removed().map_or(Ok(()), Err)
    }

    /// Frees everything. `lost`: playback goes on without this renderer.
    fn close(mut self, lost: bool) {
        // The window hears that nothing runs before the layer goes.
        self.native.renderer_gone();
        // SAFETY: the render context on its own thread.
        unsafe { mpv_render_context_set_update_callback(self.rctx, None, ptr::null_mut()) };
        if lost {
            swap::begin(self.shared);
        }
        // SAFETY: freed once, before the mpv handle is destroyed (render.h).
        unsafe { mpv_render_context_free(self.rctx) };
        self.free_drawn();
        if let Some(presenter) = self.presenter.take() {
            self.park(presenter.target.layer);
        }
        if let Some((layer, _)) = self.retiring.take() {
            self.park(layer);
        }
        if lost {
            (self.shared.notify)();
        }
    }
}

/// The size to push a picture at while layered, when the video's differs from that of the last one pushed.
/// None while mpv doesn't say the video's size.
fn reshaped(pushed: [u32; 2], element: [u32; 2], video: [u32; 2]) -> Option<[u32; 2]> {
    let size = readback_size(element, video);
    (!video.contains(&0) && !size.contains(&0) && size != pushed).then_some(size)
}

/// The layer's last picture as BGRA, or black of the same size when it can't be read, so the shape stays.
fn last_picture(d3d: &D3d, layer: &Layer) -> Vec<u8> {
    let size = layer.size();
    let read = match d3d.removed() {
        Some(gone) => Err(gone),
        None => layer.last_presented().and_then(|texture| d3d.read_bgra(&texture, size)),
    };
    read.unwrap_or_else(|why| {
        eprintln!("mpv-surface: the video's last picture couldn't be read back, so it's black until the next frame: {why}");
        [0, 0, 0, 255].repeat(size[0] as usize * size[1] as usize)
    })
}

#[cfg(test)]
mod tests {
    use super::reshaped;

    #[test]
    fn a_layered_video_of_a_new_shape_needs_one_picture() {
        let element = [800, 800];
        assert_eq!(reshaped([800, 450], element, [1920, 1080]), None);
        assert_eq!(reshaped([800, 450], element, [1440, 1080]), Some([800, 600]));
        assert_eq!(reshaped([800, 600], element, [1440, 1080]), None, "once pushed");
        assert_eq!(reshaped([800, 450], element, [0, 0]), None, "between files");
        assert_eq!(reshaped([800, 450], [0, 0], [1440, 1080]), None, "no place for it");
    }
}
