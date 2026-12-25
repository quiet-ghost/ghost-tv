//! libmpv playing into a Rune [`NativeSurface`].
//!
//! Rune draws video on Linux and Windows only from frames pushed into a `NativeSurface`. A
//! dedicated render thread owns a GL context nobody sees (surfaceless EGL; on Windows a hidden WGL
//! one) and libmpv's OpenGL render context. For every frame mpv says is due, it renders at the size
//! the app gives it (the element's device pixels, so a 4K stream in a 720p card costs a 720p frame)
//! and pushes it, by one of two paths:
//!
//! - GPU only (`zero_copy`). Linux: into Vulkan memory GL imports, blitted into a linear dmabuf
//!   Rune imports. Windows: into a D3D11 texture GL renders to through `WGL_NV_DX_interop2`,
//!   copied into a texture Rune's D3D12 device opens by name. No pixel crosses the CPU.
//! - Readback (`readback`): into a GL framebuffer, read back and pushed as bytes. Used when the
//!   GPU-only path can't start, fails its start-up self-test or later, on a GPU where Rune shows
//!   shared frames wrongly (Intel's Vulkan driver), or when `MPV_SURFACE_READBACK` asks for it.
//!   Frames are copied as BGRA into a pixel buffer without waiting for the GPU; where that can't
//!   start or fails, `glReadPixels` waits.
//!
//! `MPV_SURFACE_READBACK=1` (any value but `0`) always reads back; `MPV_SURFACE_READBACK=0` tries
//! the GPU-only path even on a GPU where it's off by default.
//!
//! On Windows libmpv is `libmpv-2.dll`, loaded at run time from beside the executable (or where
//! [`load_libmpv`] or `MPV_SURFACE_LIBMPV` say); on Linux it's linked.
//!
//! Those two paths are "offscreen". Given a [`Native`] ([`Player::with_native`]), mpv draws under
//! the app's window instead ("native") while the video holds still: on Linux Wayland its context is
//! on a surface there, on Windows its Direct3D 11 renderer draws into a composition layer. Offscreen
//! takes over whenever the video moves or native can't be used. On Windows the Direct3D renderer
//! draws those frames too, and the OpenGL one takes over, without restarting playback, if Direct3D
//! fails.
//!
//! mpv keeps doing everything else: yt-dlp resolution, demuxing, hardware decode, A/V sync,
//! subtitles and scaling. A second thread drains mpv's events into a [`Status`] snapshot.

// Allowlisted in scripts/unsafe-allowlist.txt: libmpv, EGL, Vulkan, WGL and D3D11 FFI. Every block says why it holds.
#![allow(unsafe_code)]

mod cache;
mod check;
#[cfg(windows)]
mod fault;
mod ffi;
mod gl;
mod native;
mod readback;
#[cfg(not(windows))]
mod vk_bridge;
#[cfg(windows)]
mod win;
#[cfg(any(windows, test))]
mod win_plan;
#[cfg(not(windows))]
mod zero_copy;
#[cfg(windows)]
use win::zero_copy;

pub use cache::Buffered;
pub use check::play_headless;
pub use ffi::MPV_ERROR_OPTION_NOT_FOUND;
use ffi::*;
use gl::{Context, Gl, Target, cstr, from_cstr};
pub use native::{Moment, Native};
#[cfg(not(windows))]
use native::render::{Presenter, Released};
use zero_copy::ZeroCopy;

/// Checks the GPU-only frame path on this machine without mpv, and says what it found. Linux: the
/// player's start-up self-test, and whether this GPU reads frames back anyway. Windows: GL clears a
/// D3D11 texture through `WGL_NV_DX_interop2` and D3D11 reads its pixel.
pub use zero_copy::probe as probe_zero_copy;
/// Loads libmpv from `path` (the DLL, or a folder holding `libmpv-2.dll`) unless one is loaded
/// already. Optional: [`Player::new`] loads it from `MPV_SURFACE_LIBMPV` or beside the executable.
#[cfg(windows)]
pub use win::libmpv::load as load_libmpv;
/// Windows: where the loaded libmpv is, as Windows reports it.
#[cfg(windows)]
pub use win::libmpv::loaded as libmpv_loaded_from;
use rune::NativeSurface;
use std::ffi::{c_char, c_int, c_void};
use std::ptr;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The read end of a pipe for [`Player::load_pipe`]: a file descriptor, on Windows a handle.
#[cfg(not(windows))]
pub type Pipe = std::os::fd::OwnedFd;
/// The read end of a pipe for [`Player::load_pipe`]: a file descriptor, on Windows a handle.
#[cfg(windows)]
pub type Pipe = std::os::windows::io::OwnedHandle;

// On Windows OpenGL never draws under the window; Direct3D does (`native::d3d`).
#[cfg(windows)]
type Presenter = ();
#[cfg(windows)]
type Released = ();

/// How long a start given a [`Native`] may take, on the window and then off it, before it's left behind.
const START_WAIT: Duration = Duration::from_secs(8);

/// Called from player threads whenever [`Status`] changes in a way the UI shows. Not for what moves all
/// the time while it plays (the clock, the length, what's loaded): the UI looks at those at its own pace.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// mpv options applied before it starts (`name`, `value`), after the embedder defaults.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub options: Vec<(String, String)>,
}

/// The embedder's options, set before a caller's ([`Options`]).
const DEFAULTS: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    ("config", "no"),
    ("terminal", "no"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("keep-open", "yes"),
    ("hwdec", "auto-safe"),
    // Lua's on-screen controller, where there is one (LUA_OFF).
    ("osc", "no"),
];

/// Options that exist only in a libmpv with a script backend, as mpv 0.42's `options/options.c`
/// lists them under `HAVE_LUA`, `HAVE_JAVASCRIPT` and `HAVE_LUA || HAVE_JAVASCRIPT || HAVE_CPLUGINS`.
/// The bundled libmpv has none of them; any the player sets must be in [`LUA_OFF`].
pub const SCRIPT_ONLY: &[&str] = &[
    "scripts", "script", "script-opts", "script-opt", "load-scripts", "js-memory-report", "osc", "ytdl", "ytdl-format",
    "ytdl-raw-options", "load-stats-overlay", "load-console", "load-osd-console", "load-auto-profiles", "load-select",
    "load-positioning", "load-commands", "load-context-menu",
];

/// Options of mpv's built-in Lua scripts, with the value that turns each off. A libmpv built without
/// Lua (the bundled LGPL one, docs/runtime-builds.md) doesn't know them: it has no OSC to hide and
/// no ytdl hook (ghost-tv resolves streams itself and loads their URLs). The player turns the OSC
/// off; ghost-player turns the ytdl hook off.
pub const LUA_OFF: &[(&str, &str)] = &[("osc", "no"), ("ytdl", "no")];

/// Whether setting `name` to `value` may fail with `rc` and the player still start: only when mpv
/// says it doesn't know the option (`MPV_ERROR_OPTION_NOT_FOUND`) and the option belongs to a Lua
/// script and is being turned off, which a libmpv without Lua already is. Asking such a libmpv to
/// turn one on, an option misspelt, or any other error still fails the start.
pub fn skipped_without_lua(name: &str, value: &str, rc: c_int) -> bool {
    rc == MPV_ERROR_OPTION_NOT_FOUND && LUA_OFF.iter().any(|(k, off)| *k == name && *off == value)
}

/// What the player is doing, for the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Loading,
    Playing,
    Paused,
    Buffering,
    Ended,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub phase: Phase,
    pub time: f64,
    pub duration: Option<f64>,
    pub video_size: Option<[u32; 2]>,
    /// The video's size as shown, after its aspect ratio and rotation (`dwidth`, `dheight`).
    pub display_size: Option<[u32; 2]>,
    pub hwdec: String,
    pub dropped_frames: i64,
    pub decoder_dropped_frames: i64,
    /// What of the file mpv has loaded and can play without waiting.
    pub buffered: Buffered,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            time: 0.0,
            duration: None,
            video_size: None,
            display_size: None,
            hwdec: String::new(),
            dropped_frames: 0,
            decoder_dropped_frames: 0,
            buffered: Buffered::default(),
        }
    }
}

/// Render-thread timings since the last [`Player::take_stats`].
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub frames: u64,
    pub render_ms: Vec<f32>,
    /// Getting the rendered frame to Rune: a CPU readback, or on the GPU-only path the blit;
    /// natively, the buffer swap.
    pub readback_ms: Vec<f32>,
    pub size: [u32; 2],
    /// Frames were shown without crossing the CPU.
    pub zero_copy: bool,
    /// Frames went to the surface under the window ([`Native`]), not to Rune.
    pub native: bool,
    /// Frames dropped because Rune still held every shared buffer.
    pub skipped: u64,
    /// Frames mpv timed but nobody drew or pushed, under [`Player::set_max_fps`].
    pub paced: u64,
    /// Frames read back, at a glance: the first [`GLANCES_KEPT`]; none on the GPU-only path.
    pub glances: Vec<Glance>,
}

/// Glances [`Stats`] keeps between two [`Player::take_stats`]: an embedder that never takes them
/// doesn't hold a glance for every frame of a session.
pub const GLANCES_KEPT: usize = 1024;

/// A frame read back, at a glance: a few samples, enough to tell a picture from black and one
/// picture from the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glance {
    /// The brightest channel of the sampled pixels.
    pub brightest: u8,
    /// A hash of the samples.
    pub digest: u64,
}

impl Glance {
    /// Nothing brighter than a few code values above black.
    pub fn black(&self) -> bool {
        self.brightest <= 8
    }

    /// For headless checks of a clip that moves every frame: the frames read back show a picture,
    /// the frames after the first picture aren't all black, and at least half of them differ
    /// from the frame before (a few repeat, as when mpv redraws). Returns how many differ; an
    /// error says which part failed.
    pub fn check_moving(glances: &[Glance]) -> Result<usize, String> {
        let Some(first) = glances.iter().position(|g| !g.black()) else {
            return Err(format!("all {} frames read back were black", glances.len()));
        };
        let after = &glances[first + 1..];
        if after.is_empty() {
            return Err(format!("only the last of {} frames read back showed a picture", glances.len()));
        }
        if after.iter().all(Glance::black) {
            return Err(format!("the {} frames read back after the first picture were all black", after.len()));
        }
        let changed = glances[first..].windows(2).filter(|w| w[0].digest != w[1].digest).count();
        if changed * 2 < after.len() {
            return Err(format!("only {changed} of the {} frames read back after the first picture differed from the frame before", after.len()));
        }
        Ok(changed)
    }
}

struct Handle(*mut mpv_handle);
// SAFETY: libmpv's client API is thread-safe for one handle (client.h, "Thread safety").
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}

#[derive(Default)]
struct Ctl {
    update: bool,
    /// The element's size in device pixels (`Player::set_size`).
    size: [u32; 2],
    /// The video's display size (mpv's `dwidth`, `dheight`), once known.
    video: [u32; 2],
    /// Push at most this many frames a second (`Player::set_max_fps`); `None`: every frame.
    max_fps: Option<u32>,
    quit: bool,
    /// Where frames go on the surface under the window; `None`: to Rune.
    native: Option<native::Place>,
    /// `native` was asked again, even if it reads the same.
    #[cfg(windows)]
    asked: bool,
}

struct Shared {
    mpv: Handle,
    surface: NativeSurface,
    ctl: Mutex<Ctl>,
    wake: Condvar,
    status: Mutex<Status>,
    stats: Mutex<Stats>,
    notify: Notify,
    native: Option<Native>,
    /// OpenGL is taking over from Direct3D, with no video track until it has: a file without audio then
    /// reads as at its end.
    #[cfg(windows)]
    swapping: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One mpv instance drawing into one surface. Dropping it stops playback and joins its threads.
pub struct Player {
    shared: Arc<Shared>,
    render: Option<JoinHandle<()>>,
    events: Option<JoinHandle<()>>,
}

impl Player {
    /// Starts mpv and its render thread. Fails when libmpv, the GL context (EGL or WGL) or the GL
    /// render context can't start; the caller can fall back to mpv's own window.
    pub fn new(surface: NativeSurface, options: &Options, notify: Notify) -> Result<Self, String> {
        Self::with_native(surface, options, notify, None)
    }

    /// [`Player::new`], drawing into the surface or layer `native` puts under the app's window while
    /// the app asks for it. Waits for that window; without one, or when starting on it hangs, it plays
    /// as [`Player::new`] does, and fails if that start hangs after the window's did.
    pub fn with_native(surface: NativeSurface, options: &Options, notify: Notify, native: Option<Native>) -> Result<Self, String> {
        if let Some(native) = native {
            // Opening the window doesn't count against START_WAIT.
            native.wait_opened();
            let (player, ready) = Self::launch(surface.clone(), options, notify.clone(), Some(native.clone()))?;
            if let Some(started) = player.answered_in_time(ready) {
                return started;
            }
            native.give_up(&format!("it didn't start within {} s", START_WAIT.as_secs()));
            native.tell(Moment::Hung);
            // The stuck thread may hold a driver lock that this start needs too.
            let (player, ready) = Self::launch(surface, options, notify, None)?;
            let hung = || Err(format!("mpv's renderer didn't start within {} s", START_WAIT.as_secs()));
            return player.answered_in_time(ready).unwrap_or_else(hung);
        }
        let (player, ready) = Self::launch(surface, options, notify, native)?;
        player.answered(ready.recv().ok())
    }

    /// Starts mpv and both threads. The receiver gets the render thread's word on whether it started.
    fn launch(surface: NativeSurface, options: &Options, notify: Notify, native: Option<Native>) -> Result<(Self, mpsc::Receiver<Result<(), String>>), String> {
        #[cfg(windows)]
        win::libmpv::load(None)?;
        // SAFETY: mpv_create has no preconditions; a null return is handled.
        let mpv = unsafe { mpv_create() };
        if mpv.is_null() {
            return Err("libmpv could not be created".into());
        }
        let set = |k: &str, v: &str| -> c_int {
            // SAFETY: a live handle and NUL-terminated strings.
            unsafe { mpv_set_option_string(mpv, cstr(k).as_ptr(), cstr(v).as_ptr()) }
        };
        let apply = |k: &str, v: &str| -> Result<(), String> {
            match set(k, v) {
                rc if rc >= 0 || skipped_without_lua(k, v, rc) => Ok(()),
                rc => Err(format!("mpv option {k}={v}: {}", error_string(rc))),
            }
        };
        let configured = DEFAULTS
            .iter()
            .map(|(k, v)| (*k, *v))
            .chain(options.options.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .try_for_each(|(k, v)| apply(k, v));
        if let Err(e) = configured {
            // SAFETY: the handle created above, not yet shared.
            unsafe { mpv_terminate_destroy(mpv) };
            return Err(e);
        }
        // SAFETY: a configured handle.
        let rc = unsafe { mpv_initialize(mpv) };
        if rc < 0 {
            // SAFETY: as above.
            unsafe { mpv_terminate_destroy(mpv) };
            return Err(format!("mpv failed to start: {}", error_string(rc)));
        }
        for (i, (name, format)) in OBSERVED.iter().enumerate() {
            // SAFETY: a live handle and a NUL-terminated name.
            unsafe { mpv_observe_property(mpv, i as u64, cstr(name).as_ptr(), *format) };
        }
        let shared = Arc::new(Shared {
            mpv: Handle(mpv),
            surface,
            ctl: Mutex::new(Ctl::default()),
            wake: Condvar::new(),
            status: Mutex::new(Status::default()),
            stats: Mutex::new(Stats::default()),
            notify,
            native,
            #[cfg(windows)]
            swapping: AtomicBool::new(false),
        });
        let events = {
            let shared = shared.clone();
            std::thread::Builder::new().name("mpv-events".into()).spawn(move || event_loop(&shared))
                .map_err(|e| e.to_string())?
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let render = {
            let shared = shared.clone();
            std::thread::Builder::new().name("mpv-render".into()).spawn(move || render_thread(&shared, ready_tx))
                .map_err(|e| e.to_string())?
        };
        Ok((Self { shared, render: Some(render), events: Some(events) }, ready_rx))
    }

    /// The player, if its render thread started; `None`: the thread ended without saying.
    fn answered(mut self, answer: Option<Result<(), String>>) -> Result<Self, String> {
        let why = match answer {
            Some(Ok(())) => return Ok(self),
            Some(Err(e)) => e,
            None => "the mpv render thread stopped while starting".into(),
        };
        self.shutdown();
        Err(why)
    }

    /// [`Player::answered`], within [`START_WAIT`]. `None`: the render thread said nothing in time,
    /// and the player is abandoned.
    fn answered_in_time(self, ready: mpsc::Receiver<Result<(), String>>) -> Option<Result<Self, String>> {
        match ready.recv_timeout(START_WAIT) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.abandon();
                None
            }
            answer => Some(self.answered(answer.ok())),
        }
    }

    /// Leaves behind a player whose render thread is stuck. That thread may never return, so
    /// neither thread is joined and the mpv core isn't destroyed. If it does come back, `quit`
    /// stops it before it draws.
    fn abandon(mut self) {
        lock(&self.shared.ctl).quit = true;
        self.shared.wake.notify_all();
        // Detached, which also keeps Drop from shutting down.
        self.render = None;
        self.events = None;
    }

    /// Plays `url` (anything mpv opens, including YouTube watch URLs through yt-dlp).
    pub fn load(&self, url: &str) -> Result<(), String> {
        lock(&self.shared.status).phase = Phase::Loading;
        self.command(&["loadfile", url, "replace"])
    }

    /// Plays a stream from the read end of a pipe (`fdclose://`), with per-file `options`
    /// (`name=value,…`). mpv owns the pipe once it accepts the file and closes it when the file
    /// ends or another one loads; if it refuses, the pipe is closed here. On Windows mpv reads a
    /// descriptor of its C runtime wrapping the handle.
    pub fn load_pipe(&self, pipe: Pipe, options: &str) -> Result<(), String> {
        #[cfg(not(windows))]
        use std::os::fd::{AsRawFd, IntoRawFd};
        #[cfg(windows)]
        let pipe = win::crt::CrtFd::new(pipe)?;
        // `loadfile <url> <flags> <index> <options>` (mpv 0.38+): -1 is no index.
        self.command(&["loadfile", &format!("fdclose://{}", pipe.as_raw_fd()), "replace", "-1", options])?;
        let _mpv_closes_it = pipe.into_raw_fd();
        Ok(())
    }

    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<_> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(ptr::null());
        // SAFETY: a NULL-terminated array of NUL-terminated strings that outlive the call.
        let rc = unsafe { mpv_command(self.shared.mpv.0, ptrs.as_mut_ptr()) };
        if rc < 0 { Err(format!("mpv {}: {}", args.first().unwrap_or(&""), error_string(rc))) } else { Ok(()) }
    }

    pub fn set_property(&self, name: &str, value: &str) -> Result<(), String> {
        // SAFETY: a live handle and NUL-terminated strings.
        let rc = unsafe { mpv_set_property_string(self.shared.mpv.0, cstr(name).as_ptr(), cstr(value).as_ptr()) };
        if rc < 0 { Err(format!("mpv {name}={value}: {}", error_string(rc))) } else { Ok(()) }
    }

    pub fn property(&self, name: &str) -> Option<String> {
        // SAFETY: a live handle; the returned string is freed with mpv_free.
        unsafe {
            let p = mpv_get_property_string(self.shared.mpv.0, cstr(name).as_ptr());
            if p.is_null() {
                return None;
            }
            let s = from_cstr(p);
            mpv_free(p.cast());
            Some(s)
        }
    }

    /// The size in device pixels to render at: the element's drawn size. Zero stops rendering.
    pub fn set_size(&self, size: [u32; 2]) {
        let mut ctl = lock(&self.shared.ctl);
        if ctl.size != size {
            ctl.size = size;
            self.shared.wake.notify_one();
        }
    }

    /// Draws and pushes at most `fps` frames a second (`None`: every frame mpv times). The
    /// frames between are still timed by mpv, so audio and video stay in sync, but none is drawn
    /// or reaches Rune, which then redraws the window half as often for a 60 fps video at 30.
    pub fn set_max_fps(&self, fps: Option<u32>) {
        lock(&self.shared.ctl).max_fps = fps.filter(|f| *f > 0);
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }

    pub fn take_stats(&self) -> Stats {
        std::mem::take(&mut *lock(&self.shared.stats))
    }

    fn shutdown(&mut self) {
        {
            let mut ctl = lock(&self.shared.ctl);
            ctl.quit = true;
            self.shared.wake.notify_one();
        }
        if let Some(t) = self.render.take() {
            t.join().ok();
        }
        self.command(&["quit"]).ok();
        if let Some(t) = self.events.take() {
            t.join().ok();
        }
        // SAFETY: both threads that used the handle have ended; this is its last use.
        unsafe { mpv_terminate_destroy(self.shared.mpv.0) };
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if self.render.is_some() || self.events.is_some() {
            self.shutdown();
        }
    }
}

fn error_string(rc: c_int) -> String {
    // SAFETY: mpv returns a static string for any error code.
    from_cstr(unsafe { mpv_error_string(rc) })
}

const OBSERVED: &[(&str, c_int)] = &[
    ("time-pos", MPV_FORMAT_DOUBLE),
    ("duration", MPV_FORMAT_DOUBLE),
    ("pause", MPV_FORMAT_FLAG),
    ("paused-for-cache", MPV_FORMAT_FLAG),
    ("hwdec-current", MPV_FORMAT_STRING),
    ("width", MPV_FORMAT_INT64),
    ("height", MPV_FORMAT_INT64),
    ("frame-drop-count", MPV_FORMAT_INT64),
    ("decoder-frame-drop-count", MPV_FORMAT_INT64),
    ("eof-reached", MPV_FORMAT_FLAG),
    ("dwidth", MPV_FORMAT_INT64),
    ("dheight", MPV_FORMAT_INT64),
    // Observed, not polled: mpv sends it about four times a second while the cache fills, and
    // stops once the cache is idle and playback is paused.
    ("demuxer-cache-state", MPV_FORMAT_NODE),
];

fn event_loop(shared: &Shared) {
    loop {
        // SAFETY: a live handle; the event stays valid until the next wait on this thread.
        let ev = unsafe { &*mpv_wait_event(shared.mpv.0, -1.0) };
        #[cfg(windows)]
        native::d3d::on_reply(shared, ev); // before `status` is locked: it asks mpv
        let mut visible = true;
        {
            let mut st = lock(&shared.status);
            match ev.event_id {
                MPV_EVENT_SHUTDOWN => return,
                MPV_EVENT_START_FILE => {
                    #[cfg(windows)]
                    shared.swapping.store(false, Ordering::Release);
                    st.phase = Phase::Loading;
                    st.buffered = Buffered::default();
                }
                MPV_EVENT_FILE_LOADED | MPV_EVENT_PLAYBACK_RESTART => {
                    if matches!(st.phase, Phase::Loading | Phase::Buffering) {
                        st.phase = Phase::Playing;
                    }
                }
                MPV_EVENT_END_FILE => {
                    // SAFETY: END_FILE carries an mpv_event_end_file.
                    let end = unsafe { &*(ev.data as *const mpv_event_end_file) };
                    st.phase = match end.reason {
                        MPV_END_FILE_REASON_ERROR => Phase::Failed(error_string(end.error)),
                        MPV_END_FILE_REASON_EOF => Phase::Ended,
                        _ => Phase::Idle,
                    };
                }
                MPV_EVENT_PROPERTY_CHANGE => {
                    // SAFETY: PROPERTY_CHANGE carries an mpv_event_property.
                    let p = unsafe { &*(ev.data as *const mpv_event_property) };
                    let shown = st.display_size;
                    #[cfg(windows)]
                    if shared.swapping.load(Ordering::Acquire) && from_cstr(p.name) == "eof-reached" {
                        continue;
                    }
                    visible = apply_property(&mut st, p);
                    if st.display_size != shown {
                        let mut ctl = lock(&shared.ctl);
                        ctl.video = st.display_size.unwrap_or([0, 0]);
                        shared.wake.notify_one();
                    }
                }
                _ => visible = false,
            }
        }
        if visible {
            (shared.notify)();
        }
    }
}

/// The size to render a frame that's read back at: the video fitted into the element, and no
/// bigger than the video itself. Rune scales and places it (`SurfaceFit::Fit`), so this reads back
/// neither the letterbox bars nor an upscale; the GPU-only path renders the whole element, as its
/// cost doesn't grow with size. Until the video's size is known, the element's.
fn readback_size(element: [u32; 2], video: [u32; 2]) -> [u32; 2] {
    if element.contains(&0) || video.contains(&0) {
        return element;
    }
    let [ew, eh] = element.map(f64::from);
    let [vw, vh] = video.map(f64::from);
    let scale = (ew / vw).min(eh / vh).min(1.0);
    [((vw * scale).round() as u32).clamp(1, element[0]), ((vh * scale).round() as u32).clamp(1, element[1])]
}

/// Folds one property change into the status; false when the UI needn't redraw for it.
fn apply_property(st: &mut Status, p: &mpv_event_property) -> bool {
    let name = from_cstr(p.name);
    // SAFETY: `data` points at a value of `format`, or is null for MPV_FORMAT_NONE. A node is
    // mpv's and stays valid until the event loop's next wait, after this function returns.
    let (f, i, b, s, n) = unsafe {
        let has = !p.data.is_null();
        (
            (has && p.format == MPV_FORMAT_DOUBLE).then(|| *(p.data as *const f64)),
            (has && p.format == MPV_FORMAT_INT64).then(|| *(p.data as *const i64)),
            (has && p.format == MPV_FORMAT_FLAG).then(|| *(p.data as *const c_int) != 0),
            (has && p.format == MPV_FORMAT_STRING).then(|| from_cstr(*(p.data as *const *const c_char))),
            (has && p.format == MPV_FORMAT_NODE).then(|| &*(p.data as *const mpv_node)),
        )
    };
    match name.as_str() {
        "time-pos" => {
            st.time = f.unwrap_or(0.0);
            return false;
        }
        "duration" => {
            // A stream still arriving grows with every packet; the clock shows whole seconds.
            let shown = |length: Option<f64>| length.map(|s| s as i64);
            let visible = st.phase != Phase::Playing && shown(f) != shown(st.duration);
            st.duration = f;
            return visible;
        }
        "pause" => {
            let paused = b.unwrap_or(false);
            st.phase = match (&st.phase, paused) {
                (Phase::Playing | Phase::Buffering, true) => Phase::Paused,
                (Phase::Paused, false) => Phase::Playing,
                (other, _) => other.clone(),
            };
        }
        "paused-for-cache" => {
            st.phase = match (&st.phase, b.unwrap_or(false)) {
                (Phase::Playing, true) => Phase::Buffering,
                (Phase::Buffering, false) => Phase::Playing,
                (other, _) => other.clone(),
            };
        }
        "hwdec-current" => {
            st.hwdec = s.unwrap_or_default();
            return false;
        }
        "width" | "height" => {
            let v = i.unwrap_or(0).max(0) as u32;
            let mut size = st.video_size.unwrap_or([0, 0]);
            if name == "width" { size[0] = v } else { size[1] = v }
            st.video_size = (size != [0, 0]).then_some(size);
        }
        "dwidth" | "dheight" => {
            let v = i.unwrap_or(0).max(0) as u32;
            let mut size = st.display_size.unwrap_or([0, 0]);
            if name == "dwidth" { size[0] = v } else { size[1] = v }
            st.display_size = (size != [0, 0]).then_some(size);
            return false;
        }
        "frame-drop-count" => {
            st.dropped_frames = i.unwrap_or(0);
            return false;
        }
        "decoder-frame-drop-count" => {
            st.decoder_dropped_frames = i.unwrap_or(0);
            return false;
        }
        "eof-reached" => {
            if b == Some(true) {
                st.phase = Phase::Ended;
            }
        }
        "demuxer-cache-state" => {
            let buffered = n.map(cache::from_cache_state).unwrap_or_default();
            let shown = |b: &Buffered| b.steps(st.duration, Buffered::STEPS);
            let visible = st.phase != Phase::Playing && shown(&buffered) != shown(&st.buffered);
            st.buffered = buffered;
            return visible;
        }
        _ => return false,
    }
    true
}

unsafe extern "C" fn on_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is the `Shared` the render thread keeps alive until it clears this callback.
    let shared = unsafe { &*(ctx as *const Shared) };
    lock(&shared.ctl).update = true;
    shared.wake.notify_one();
}

/// The render thread's context: on the app's window when it has one to give, else one nobody sees.
#[cfg_attr(windows, allow(unused_variables))]
fn open_context(shared: &Shared) -> Result<(Option<Released>, Context, Option<Presenter>), String> {
    #[cfg(not(windows))]
    if let Some((released, context, presenter)) = shared.native.as_ref().and_then(native::render::window_context) {
        return Ok((Some(released), context, Some(presenter)));
    }
    Context::surfaceless().map(|context| (None, context, None))
}

/// A frame reached Rune's surface: the window's own surface no longer has the newest picture.
fn drew(shared: &Shared) {
    if let Some(native) = &shared.native {
        native.drew();
    }
}

/// With advanced control every update callback must be answered with an update call: its flags.
fn update_flags(rctx: *mut mpv_render_context, update: bool) -> u64 {
    // SAFETY: the render context on its own thread.
    if update { unsafe { mpv_render_context_update(rctx) } } else { 0 }
}

/// Under a frame-rate cap, a frame due too soon after the last one shown is only timed: true when
/// this one was. `cap` is `None` for a redraw, which is always drawn.
fn capped(rctx: *mut mpv_render_context, shared: &Shared, cap: Option<u32>, last_shown: &mut Option<i64>) -> bool {
    let Some(fps) = cap else {
        *last_shown = None;
        return false;
    };
    let shows_at = next_frame_time(rctx, &shared.mpv);
    if paced_frame_shows(fps, *last_shown, shows_at) {
        *last_shown = shows_at;
        return false;
    }
    let mut skip: c_int = 1;
    let mut params = [
        mpv_render_param { kind: MPV_RENDER_PARAM_SKIP_RENDERING, data: (&raw mut skip).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    // SAFETY: the context is current; params end with INVALID. Skipping still answers the frame,
    // so mpv's video output doesn't wait on it.
    unsafe { mpv_render_context_render(rctx, params.as_mut_ptr()) };
    lock(&shared.stats).paced += 1;
    true
}

/// What mpv keeps a pointer into: it must outlive the render context.
#[cfg(not(windows))]
type Va = Option<gl::VaDisplay>;
#[cfg(windows)]
type Va = ();

/// GL's functions and mpv's render context.
type Renderer = (Gl, *mut mpv_render_context, Va);

/// mpv's renderer on `context`, which is current on this thread.
#[cfg_attr(windows, allow(unused_variables))]
fn create_renderer(mpv: &Handle, context: &Context) -> Result<Renderer, String> {
    let gl = Gl::load()?;
    let mut init = mpv_opengl_init_params { get_proc_address: Some(gl::get_proc_address), get_proc_address_ctx: ptr::null_mut() };
    let mut advanced: c_int = 1;
    let mut params = vec![
        mpv_render_param { kind: MPV_RENDER_PARAM_API_TYPE, data: MPV_RENDER_API_TYPE_OPENGL.as_ptr() as *mut c_void },
        mpv_render_param { kind: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, data: (&raw mut init).cast() },
        mpv_render_param { kind: MPV_RENDER_PARAM_ADVANCED_CONTROL, data: (&raw mut advanced).cast() },
    ];
    #[cfg(windows)]
    let va: Va = ();
    #[cfg(not(windows))]
    let mut va = gl::VaDisplay::open(context);
    #[cfg(not(windows))]
    if let Some(va) = va.as_mut() {
        params.push(mpv_render_param { kind: MPV_RENDER_PARAM_DRM_DISPLAY_V2, data: (&raw mut *va.params).cast() });
    }
    params.push(mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() });
    let mut rctx: *mut mpv_render_context = ptr::null_mut();
    // SAFETY: the GL context is current on this thread; params end with INVALID. The one pointer
    // mpv keeps is into `va`'s box, which the caller holds until the render context is freed.
    let rc = unsafe { mpv_render_context_create(&mut rctx, mpv.0, params.as_mut_ptr()) };
    if rc < 0 {
        return Err(format!("mpv's OpenGL renderer failed to start: {}", error_string(rc)));
    }
    Ok((gl, rctx, va))
}

type Opened = (Option<Released>, Context, Option<Presenter>);

/// A context with mpv's renderer in it. When that can't start on the app's window, the window is
/// let go of and it starts on a context nobody sees.
fn start_renderer(shared: &Shared) -> Result<(Opened, Renderer), String> {
    let (released, context, presenter) = open_context(shared)?;
    match create_renderer(&shared.mpv, &context) {
        Ok(renderer) => Ok(((released, context, presenter), renderer)),
        #[cfg(not(windows))]
        Err(why) if presenter.is_some() => {
            if let Some(native) = &shared.native {
                native.give_up(&why);
            }
            drop(presenter);
            drop(context);
            drop(released);
            let context = Context::surfaceless()?;
            let renderer = create_renderer(&shared.mpv, &context)?;
            Ok(((None, context, None), renderer))
        }
        Err(why) => Err(why),
    }
}

fn render_thread(shared: &Arc<Shared>, ready: mpsc::Sender<Result<(), String>>) {
    // With native on, Direct3D draws until it can't. No `ready`: it stopped while playing, long after
    // the player started.
    #[cfg(windows)]
    let (ready, started) = match native::d3d::run(shared, &ready) {
        native::d3d::Ended::Quit => return,
        native::d3d::Ended::Unused => (Some(ready), start_renderer(shared)),
        native::d3d::Ended::Lost => {
            eprintln!("mpv-surface: mpv's Direct3D renderer stopped; OpenGL draws the video from now on and playback goes on");
            let Some(started) = native::d3d::restart_as_opengl(shared) else { return };
            (None, started)
        }
    };
    #[cfg(not(windows))]
    let (ready, started) = (Some(ready), start_renderer(shared));
    // Declared in this order so that, however the thread ends, the VA display goes first, then the
    // window's surface, then the context, and only then does the app hear that the display is free.
    #[cfg_attr(windows, allow(unused_variables, unused_mut))]
    let ((_released, context, mut presenter), (gl, rctx, va)) = match started {
        Ok(started) => started,
        Err(e) => {
            if let Some(ready) = ready {
                ready.send(Err(e)).ok();
            } else {
                lock(&shared.status).phase = Phase::Failed(format!("the picture can't be drawn any more, as OpenGL didn't start after Direct3D stopped ({e}). Sound plays on; restart the app to get the picture back"));
                (shared.notify)();
            }
            return;
        }
    };
    // SAFETY: `shared` outlives the callback, which is cleared before this thread returns.
    unsafe { mpv_render_context_set_update_callback(rctx, Some(on_update), Arc::as_ptr(shared) as *mut c_void) };
    #[cfg(not(windows))]
    if let Some(window) = &presenter {
        window.connect(shared);
    }
    if let Some(ready) = &ready {
        ready.send(Ok(())).ok();
    }
    // Direct3D dropped the video track on its way out: the picture comes back on this renderer.
    #[cfg(windows)]
    if ready.is_none() {
        native::d3d::set_video(shared, c"auto");
    }

    // Not tried now: Rune's GPU (which says whether it imports dmabufs) may not exist yet when
    // the player starts.
    let mut gpu = if readback_choice() == Readback::Always { GpuPath::Off } else { GpuPath::Untried };
    #[cfg(windows)]
    if gpu == GpuPath::Off {
        eprintln!("mpv-surface: copying frames through the CPU (MPV_SURFACE_READBACK is set)");
    }
    let mut zero: Option<ZeroCopy> = None;
    let mut target: Option<Target> = None;
    let mut reader = Reader::Untried;
    let mut frame_id = 0u64;
    // When the last frame drawn under a frame-rate cap shows (`mpv_get_time_us` microseconds).
    let mut last_shown: Option<i64> = None;
    // The newest picture went to the window's surface: Rune hasn't had it.
    let mut window_only = false;
    // What [`zero_copy::start`] said, while native is in use and isn't announced.
    #[cfg_attr(windows, allow(unused_variables, unused_assignments))]
    let mut unsaid: Option<String> = None;
    loop {
        let current = |zero: &Option<ZeroCopy>, target: &Option<Target>| match zero {
            Some(z) => z.size(),
            None => target.as_ref().map_or([0, 0], |t| t.size),
        };
        let wanted = |element: [u32; 2], video: [u32; 2], zero: &Option<ZeroCopy>| if zero.is_some() { element } else { readback_size(element, video) };
        // Nothing to draw until mpv or the app says so.
        let idle = |ctl: &Ctl| {
            // While frames go to the window only their place matters: Rune's path has no buffers.
            #[cfg(not(windows))]
            if let Some(window) = &presenter && ctl.native.is_some() {
                return ctl.native == window.shown();
            }
            !window_only && wanted(ctl.size, ctl.video, &zero) == current(&zero, &target)
        };
        #[cfg(not(windows))]
        let place;
        let (update, element, video, max_fps) = {
            let mut ctl = lock(&shared.ctl);
            while !ctl.update && !ctl.quit && idle(&ctl) {
                if !reader.pending() {
                    ctl = shared.wake.wait(ctl).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                // A frame is being copied: look in on it, so it shows even if none follows (a
                // pause, a seek, the end).
                let (guard, wait) = shared.wake.wait_timeout(ctl, readback::POLL).unwrap_or_else(|e| e.into_inner());
                ctl = guard;
                if wait.timed_out() {
                    break;
                }
            }
            if ctl.quit {
                break;
            }
            #[cfg(not(windows))]
            {
                place = ctl.native;
            }
            (std::mem::take(&mut ctl.update), ctl.size, ctl.video, ctl.max_fps)
        };
        #[cfg(not(windows))]
        if unsaid.is_some() && !presenter.as_ref().is_some_and(Presenter::in_use) && let Some(text) = unsaid.take() {
            eprintln!("mpv-surface: {text}");
        }
        if reader.ready() {
            reader.collect(&gl, shared);
        }
        #[cfg(not(windows))]
        if let Some(place) = place && let Some(window) = presenter.as_mut() {
            let fresh = update_flags(rctx, update) & MPV_RENDER_UPDATE_FRAME != 0;
            let moved = window.shown() != Some(place);
            if (!fresh && !moved) || capped(rctx, shared, max_fps.filter(|_| !moved), &mut last_shown) {
                continue;
            }
            window_only = true;
            match window.present(shared, rctx, place, fresh) {
                // The window has the picture: Rune's path needs no buffers until it draws again.
                Ok(()) if moved && window.shown() == Some(place) => {
                    if let Some(z) = zero.as_mut() && let Err(e) = z.resize(&gl, [0, 0]) {
                        fall_back(&mut zero, &mut unsaid, &gl, &e);
                    }
                    if let Some(t) = target.take() {
                        t.delete(&gl);
                    }
                    reader.reset();
                }
                Ok(()) => {}
                Err(why) => {
                    if let Some(window) = presenter.take() && let Err(e) = window.abandon(&context, &why) {
                        lock(&shared.status).phase = Phase::Failed(e);
                        (shared.notify)();
                        break;
                    }
                    (shared.notify)();
                }
            }
            continue;
        }
        #[cfg(not(windows))]
        if let Some(window) = presenter.as_mut() {
            window.rest();
        }
        // Checked each frame until Rune's GPU answers (a lock and a read); switching paths
        // counts as a resize below.
        if gpu == GpuPath::Untried && !element.contains(&0) {
            match zero_copy::start(&gl, &shared.surface) {
                Ok(Some((z, how))) => {
                    unsaid = say_frame_path(presenter.as_ref(), how);
                    if let Some(t) = target.take() {
                        t.delete(&gl);
                    }
                    reader.reset();
                    zero = Some(z);
                    gpu = GpuPath::Tried;
                }
                Ok(None) => {}
                Err(why) => {
                    unsaid = say_frame_path(presenter.as_ref(), why);
                    gpu = GpuPath::Tried;
                }
            }
        }
        let mut size = wanted(element, video, &zero);
        let resized = current(&zero, &target) != size;
        if resized && let Some(z) = zero.as_mut() && let Err(e) = z.resize(&gl, size) {
            fall_back(&mut zero, &mut unsaid, &gl, &e);
            size = wanted(element, video, &zero);
        }
        if resized && zero.is_none() {
            if let Some(t) = target.take() {
                t.delete(&gl);
            }
            if size[0] > 0 && size[1] > 0 {
                match Target::new(&gl, size) {
                    Ok(t) => target = Some(t),
                    Err(e) => lock(&shared.status).phase = Phase::Failed(e),
                }
            }
        }
        let flags = update_flags(rctx, update);
        // A picture only the window had is drawn again for Rune.
        let redraw = std::mem::take(&mut window_only);
        let fbo = match &zero {
            Some(z) => z.fbo(),
            None => target.as_ref().map(|t| t.fbo),
        };
        let Some(fbo) = fbo else { continue };
        if flags & MPV_RENDER_UPDATE_FRAME == 0 && !resized && !redraw {
            continue;
        }
        if capped(rctx, shared, max_fps.filter(|_| !resized && !redraw), &mut last_shown) {
            continue;
        }
        let [w, h] = size;
        let t0 = Instant::now();
        let mut mpv_fbo = mpv_opengl_fbo { fbo: fbo as c_int, w: w as c_int, h: h as c_int, internal_format: 0 };
        // Unflipped, mpv puts the picture's top in GL row 0, which is the first row in memory
        // (both for glReadPixels and for the shared image Vulkan blits from).
        let mut flip: c_int = 0;
        let mut params = [
            mpv_render_param { kind: MPV_RENDER_PARAM_OPENGL_FBO, data: (&raw mut mpv_fbo).cast() },
            mpv_render_param { kind: MPV_RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            mpv_render_param { kind: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
        ];
        // SAFETY: the context is current and the FBO is complete; params end with INVALID.
        unsafe { mpv_render_context_render(rctx, params.as_mut_ptr()) };
        let t1 = Instant::now();
        frame_id += 1;
        let pushed = match zero.as_mut().map(|z| z.present(&gl)) {
            Some(Ok(Some(frame))) => zero_copy::push(&shared.surface, frame, frame_id).map(|()| true),
            Some(Ok(None)) => Ok(false),
            Some(Err(e)) => {
                // This frame is lost; the next one takes the readback path.
                fall_back(&mut zero, &mut unsaid, &gl, &e);
                Ok(false)
            }
            None => {
                {
                    let mut stats = lock(&shared.stats);
                    stats.zero_copy = false;
                    stats.native = false;
                    stats.size = size;
                }
                // The pixel buffer holds one frame: the last one leaves it now, done or not. It
                // had the time mpv took to render this one.
                reader.collect(&gl, shared);
                if let Some(target) = target.as_ref().filter(|_| reader.buffered())
                    && let Reader::Buffered(buffered) = &mut reader
                    && let Err(e) = buffered.start(&gl, target, frame_id, ms(t1 - t0))
                {
                    reader.fall_back(&e);
                }
                // A frame whose copy has started is delivered when it's collected.
                if !reader.pending() {
                    deliver(shared, readback::sync_bgra(&gl, fbo, size), frame_id, ms(t1 - t0), ms(t1.elapsed()));
                }
                continue;
            }
        };
        let t2 = Instant::now();
        if matches!(pushed, Ok(true)) {
            drew(shared);
        }
        let mut stats = lock(&shared.stats);
        stats.zero_copy = zero.is_some();
        stats.native = false;
        stats.size = size;
        match pushed {
            Ok(true) => {
                stats.frames += 1;
                stats.render_ms.push(ms(t1 - t0));
                stats.readback_ms.push(ms(t2 - t1));
            }
            Ok(false) => stats.skipped += 1,
            Err(e) => {
                drop(stats);
                lock(&shared.status).phase = Phase::Failed(e);
            }
        }
    }
    reader.reset();
    // SAFETY: clear the callback, then free the render context with its GL context current,
    // before the mpv handle is destroyed (render.h, mpv_render_context_free).
    unsafe {
        mpv_render_context_set_update_callback(rctx, None, ptr::null_mut());
        if let Some(t) = target.take() {
            t.delete(&gl);
        }
        if let Some(z) = zero.take() {
            z.destroy(&gl);
        }
        mpv_render_context_free(rctx);
    }
    #[cfg(not(windows))]
    drop(va);
    #[cfg(not(windows))]
    drop(presenter);
    drop(context);
}

/// When mpv will show the frame it asks for next, in `mpv_get_time_us` microseconds; `None` for
/// a redraw, or when it can't say.
fn next_frame_time(rctx: *mut mpv_render_context, mpv: &Handle) -> Option<i64> {
    let mut info = mpv_render_frame_info::default();
    let param = mpv_render_param { kind: MPV_RENDER_PARAM_NEXT_FRAME_INFO, data: (&raw mut info).cast() };
    // SAFETY: a live render context on its own thread; `info` outlives the call.
    let rc = unsafe { mpv_render_context_get_info(rctx, param) };
    // SAFETY: a live handle.
    let now_us = unsafe { mpv_get_time_us(mpv.0) };
    (rc >= 0 && info.target_time > 0).then(|| in_micros(info.target_time, now_us))
}

/// A frame's display time in microseconds. render.h says `target_time` is in `mpv_get_time_us`
/// units, but mpv 0.37 and later (whose clock went to nanoseconds) give nanoseconds; a time
/// within a minute of `now_us` is microseconds, anything else nanoseconds.
fn in_micros(target: i64, now_us: i64) -> i64 {
    if (target - now_us).abs() < 60_000_000 { target } else { target / 1000 }
}

/// Whether a frame showing at `shows_at` is drawn under a cap of `fps`, the last one drawn
/// having shown at `last`. Frames come at the video's own rate: one at least three quarters of
/// the cap's interval after the last is drawn, so a 60 fps video shows every other frame at a
/// 30 cap while a 30 fps one, its frames a little early or late, keeps them all. A frame mpv
/// can't place in time (a redraw) is always drawn, as is one earlier than the last (a seek).
fn paced_frame_shows(fps: u32, last: Option<i64>, shows_at: Option<i64>) -> bool {
    let (Some(last), Some(at)) = (last, shows_at) else { return true };
    let interval = 1_000_000 / i64::from(fps.max(1));
    at < last || at - last >= interval * 3 / 4
}

/// What `MPV_SURFACE_READBACK` asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Readback {
    /// Unset: the GPU-only path where it works, readback elsewhere.
    Auto,
    /// Any value but `0`.
    Always,
    /// `0`: the GPU-only path even where it's off by default (it still falls back if it fails).
    Never,
}

pub(crate) fn readback_choice() -> Readback {
    parse_readback(std::env::var_os("MPV_SURFACE_READBACK").as_deref())
}

fn parse_readback(value: Option<&std::ffi::OsStr>) -> Readback {
    match value {
        None => Readback::Auto,
        Some(v) if v == "0" => Readback::Never,
        Some(_) => Readback::Always,
    }
}

#[derive(PartialEq)]
enum GpuPath {
    /// Not tried yet: waiting for a size, and for Rune's GPU to say it imports dmabufs.
    Untried,
    Tried,
    /// `MPV_SURFACE_READBACK` asked for the CPU path.
    Off,
}

/// Prints what [`zero_copy::start`] said. With native in use it's only about the frames drawn while
/// the video moves; when native isn't announced the text comes back, to print if offscreen takes over.
#[cfg_attr(windows, allow(unused_variables))]
fn say_frame_path(presenter: Option<&Presenter>, text: String) -> Option<String> {
    #[cfg(not(windows))]
    if let Some(window) = presenter.filter(|window| window.in_use()) {
        if !window.announces() {
            return Some(text);
        }
        eprintln!("mpv-surface: while the video moves, the window draws it: {text}");
        return None;
    }
    eprintln!("mpv-surface: {text}");
    None
}

fn fall_back(zero: &mut Option<ZeroCopy>, unsaid: &mut Option<String>, gl: &Gl, why: &str) {
    // What was kept about the GPU-only path isn't true any more.
    *unsaid = None;
    eprintln!("mpv-surface: the GPU-only frame path failed, copying frames through the CPU from now on: {why}");
    if let Some(z) = zero.take() {
        z.destroy(gl);
    }
}

/// How frames that are read back are read.
enum Reader {
    /// Not started: no frame has been read back yet.
    Untried,
    /// Copied into a pixel buffer without waiting for the GPU.
    Buffered(readback::Buffered),
    /// Read with a `glReadPixels` that waits: `Buffered` couldn't start, or failed.
    Plain,
}

impl Reader {
    /// Whether frames go through [`readback::Buffered`], starting it for the first one.
    fn buffered(&mut self) -> bool {
        if matches!(self, Self::Untried) {
            *self = match readback::Buffered::new() {
                Ok(buffered) => Self::Buffered(buffered),
                Err(e) => {
                    eprintln!("mpv-surface: frames can't be copied through a pixel buffer, so the render thread waits for each copy instead (playback is unchanged, it costs more CPU): {e}");
                    Self::Plain
                }
            };
        }
        matches!(self, Self::Buffered(_))
    }

    fn pending(&self) -> bool {
        matches!(self, Self::Buffered(buffered) if buffered.pending())
    }

    /// Whether a frame's copy is done, or has taken long enough to wait for.
    fn ready(&self) -> bool {
        matches!(self, Self::Buffered(buffered) if buffered.ready())
    }

    /// Pushes the frame being copied, if there is one, waiting for the GPU if it isn't done.
    fn collect(&mut self, gl: &Gl, shared: &Shared) {
        let Self::Buffered(buffered) = self else { return };
        match buffered.collect(gl) {
            Ok(Some(frame)) => {
                deliver(shared, frame.frame, frame.frame_id, frame.render_ms, frame.copy_ms);
            }
            Ok(None) => {}
            Err(e) => self.fall_back(&e),
        }
    }

    /// Frees the pixel buffer, with any frame it's copying; the next frame read back starts it
    /// again. One that failed stays failed.
    fn reset(&mut self) {
        self.end(Self::Untried);
    }

    fn fall_back(&mut self, why: &str) {
        eprintln!("mpv-surface: copying frames through a pixel buffer failed, so the render thread waits for each copy from now on (playback goes on, at most one frame was lost, it costs more CPU): {why}");
        self.end(Self::Plain);
    }

    fn end(&mut self, then: Self) {
        if matches!(self, Self::Buffered(_)) && let Self::Buffered(buffered) = std::mem::replace(self, then) {
            buffered.destroy();
        }
    }
}

/// Pushes a frame that was read back, and counts it.
fn deliver(shared: &Shared, frame: rune::native_surface::ByteFrame, frame_id: u64, render_ms: f32, copy_ms: f32) {
    if frame_id == 60 {
        readback::dump_if_asked(&frame);
    }
    let glance = readback::glance(&frame);
    match shared.surface.push_bytes(frame, frame_id) {
        Ok(()) => {
            drew(shared);
            let mut stats = lock(&shared.stats);
            stats.frames += 1;
            stats.render_ms.push(render_ms);
            stats.readback_ms.push(copy_ms);
            if stats.glances.len() < GLANCES_KEPT {
                stats.glances.push(glance);
            }
        }
        Err(e) => lock(&shared.status).phase = Phase::Failed(e),
    }
}

fn ms(d: Duration) -> f32 {
    d.as_secs_f32() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::{DEFAULTS, LUA_OFF, MPV_ERROR_OPTION_NOT_FOUND, SCRIPT_ONLY, skipped_without_lua};

    /// A script-only option among the defaults would stop the player on the bundled libmpv unless
    /// it's turned off, which may be skipped there.
    #[test]
    fn script_only_defaults_are_turned_off() {
        for (k, v) in DEFAULTS.iter().filter(|(k, _)| SCRIPT_ONLY.contains(k)) {
            assert!(skipped_without_lua(k, v, MPV_ERROR_OPTION_NOT_FOUND), "{k}={v} would stop the player on a libmpv without Lua");
        }
        assert!(LUA_OFF.iter().all(|(k, _)| SCRIPT_ONLY.contains(k)));
    }

    #[test]
    fn only_a_lua_option_turned_off_may_be_missing() {
        // A libmpv without Lua: the bundled LGPL build.
        let missing = MPV_ERROR_OPTION_NOT_FOUND;
        assert!(skipped_without_lua("ytdl", "no", missing), "ghost-player's ytdl=no");
        assert!(skipped_without_lua("osc", "no", missing));
        assert!(!skipped_without_lua("ytdl", "yes", missing), "asking for the ytdl hook it doesn't have is an error");
        assert!(!skipped_without_lua("ydtl", "no", missing), "a misspelt option is an error");
        assert!(!skipped_without_lua("hwdec", "auto-safe", missing), "not a Lua script's option");
        // Any other error, for any option, still fails: here a bad value (MPV_ERROR_OPTION_FORMAT).
        let invalid = -7;
        assert!(!skipped_without_lua("ytdl", "no", invalid));
        assert!(LUA_OFF.iter().all(|(_, off)| *off == "no"));
    }

    use super::{Glance, paced_frame_shows};

    mod wakes {
        use crate::cache::tests::state;
        use crate::ffi::{MPV_FORMAT_DOUBLE, MPV_FORMAT_INT64, MPV_FORMAT_NODE, MPV_FORMAT_NONE, mpv_event_property};
        use crate::{Phase, Status, apply_property};
        use std::ffi::CStr;

        fn length(st: &mut Status, seconds: Option<f64>) -> bool {
            let mut value = seconds.unwrap_or_default();
            let (format, data) = if seconds.is_some() { (MPV_FORMAT_DOUBLE, (&raw mut value).cast()) } else { (MPV_FORMAT_NONE, std::ptr::null_mut()) };
            apply_property(st, &mpv_event_property { name: c"duration".as_ptr(), format, data })
        }

        fn count(st: &mut Status, name: &CStr, mut value: i64) -> bool {
            apply_property(st, &mpv_event_property { name: name.as_ptr(), format: MPV_FORMAT_INT64, data: (&raw mut value).cast() })
        }

        /// mpv lengthens a stream relayed through a pipe with every packet it reads.
        #[test]
        fn a_growing_stream_wakes_the_ui_once_a_second_not_once_a_packet() {
            let mut st = Status::default();
            assert!(length(&mut st, Some(20.0)), "the length appears");
            // 60 video and 47 audio packets a second, for ten seconds.
            let packets = 1..=1070;
            let wakes = packets.filter(|n| length(&mut st, Some(20.0 + f64::from(*n) / 107.0))).count();
            assert_eq!(wakes, 10, "the clock shows whole seconds");
            assert_eq!(st.duration, Some(30.0), "every length is still kept");
            assert!(length(&mut st, None), "the length goes");
            assert!(!length(&mut st, None));
        }

        /// Playing, the UI looks at the clock, the length and what's loaded at its own pace.
        #[test]
        fn a_playing_streams_progress_never_wakes_the_ui() {
            let mut st = Status { phase: Phase::Playing, ..Status::default() };
            let wakes = (0..1070).filter(|n| length(&mut st, Some(20.0 + f64::from(*n) / 107.0))).count();
            assert_eq!(wakes, 0);
            let loaded = |st: &mut Status, to| {
                let node = state(&[[0.0, to]]);
                apply_property(st, &mpv_event_property { name: c"demuxer-cache-state".as_ptr(), format: MPV_FORMAT_NODE, data: std::ptr::from_ref(&node).cast_mut().cast() })
            };
            assert!(!loaded(&mut st, 15.0));
            assert_eq!(st.buffered.ranges(), &[[0.0, 15.0]], "kept for when it looks");
            st.phase = Phase::Paused;
            assert!(loaded(&mut st, 5.0), "paused, nothing else would show it");
        }
        #[test]
        fn counters_no_one_sees_dont_wake_the_ui() {
            let mut st = Status::default();
            assert!(!count(&mut st, c"frame-drop-count", 3));
            assert!(!count(&mut st, c"decoder-frame-drop-count", 2));
            assert_eq!((st.dropped_frames, st.decoder_dropped_frames), (3, 2));
            assert!(count(&mut st, c"height", 1080), "the quality menu shows it");
        }
    }

    mod cache_state {
        use crate::cache::tests::state;
        use crate::ffi::{MPV_FORMAT_NODE, MPV_FORMAT_NONE, mpv_event_property, mpv_node};
        use crate::{Buffered, Status, apply_property};

        fn event(node: Option<&mpv_node>) -> mpv_event_property {
            let (format, data) = match node {
                Some(n) => (MPV_FORMAT_NODE, std::ptr::from_ref(n).cast_mut().cast()),
                None => (MPV_FORMAT_NONE, std::ptr::null_mut()),
            };
            mpv_event_property { name: c"demuxer-cache-state".as_ptr(), format, data }
        }

        fn apply(st: &mut Status, ranges: &[[f64; 2]]) -> bool {
            apply_property(st, &event(Some(&state(ranges))))
        }

        #[test]
        fn cache_changes_wake_the_ui_only_when_the_bar_would_change() {
            // 2048 s long: a step of the bar is a second.
            let mut st = Status { duration: Some(2048.0), ..Status::default() };
            assert!(apply(&mut st, &[[0.0, 100.2]]), "the first ranges");
            assert_eq!(st.buffered.ranges(), &[[0.0, 100.2]]);
            assert!(!apply(&mut st, &[[0.0, 100.4]]), "under a step");
            assert_eq!(st.buffered.ranges(), &[[0.0, 100.4]], "still kept");
            assert!(apply(&mut st, &[[0.0, 100.4], [500.0, 520.0]]), "a range after a seek");
        }

        #[test]
        fn without_a_length_ranges_are_kept_but_nothing_shows() {
            let mut st = Status::default();
            assert!(!apply(&mut st, &[[0.0, 10.0]]));
            assert_eq!(st.buffered.ranges(), &[[0.0, 10.0]]);
            assert!(!apply_property(&mut st, &event(None)), "cleared, but nothing was showing");
            assert!(st.buffered.is_empty());
        }

        #[test]
        fn an_unavailable_property_clears_the_ranges() {
            let mut st = Status { duration: Some(100.0), ..Status::default() };
            apply(&mut st, &[[0.0, 50.0]]);
            assert!(apply_property(&mut st, &event(None)), "ranges were showing");
            assert_eq!(st.buffered, Buffered::default());
            assert!(!apply_property(&mut st, &event(None)), "nothing left to clear");
        }
    }

    #[test]
    fn a_moving_clip_shows_a_picture_that_changes_and_doesnt_go_black() {
        let g = |brightest, digest| Glance { brightest, digest };
        let (black, a, b) = (g(0, 1), g(200, 2), g(180, 3));
        assert_eq!(Glance::check_moving(&[black, black, a, b, a]), Ok(2), "black before the first picture is fine");
        assert_eq!(Glance::check_moving(&[a, black, black, b]), Ok(2), "a dark scene that ends is fine");
        assert_eq!(Glance::check_moving(&[a, b, a, b]), Ok(3), "a clip that loops is fine");
        assert!(Glance::check_moving(&[a, black, black, black]).is_err(), "black after the first picture, for good");
        assert!(Glance::check_moving(&[black, black]).is_err(), "no picture at all");
        assert!(Glance::check_moving(&[a, a, a]).is_err(), "a picture that never changes");
        assert!(Glance::check_moving(&[a, b, a, a, a, a]).is_err(), "a picture that changes once, then sticks");
        assert!(Glance::check_moving(&[black, a]).is_err(), "nothing after the picture to look at");
        assert!(Glance::check_moving(&[]).is_err());
        assert!(g(8, 0).black() && !g(9, 0).black());
    }

    /// The frames of a `rate` fps video shown under a cap of `cap`, out of `n`.
    fn shown(rate: f64, cap: u32, n: usize) -> usize {
        let mut last = None;
        let mut count = 0;
        for i in 0..n {
            // A millisecond of jitter either way, as real frame times have.
            let jitter = if i % 2 == 0 { 1_000 } else { -1_000 };
            let at = Some((i as f64 * 1_000_000.0 / rate) as i64 + jitter);
            if paced_frame_shows(cap, last, at) {
                last = at;
                count += 1;
            }
        }
        count
    }

    #[test]
    fn a_30_cap_halves_60_fps_and_keeps_slower_video_whole() {
        assert_eq!(shown(60.0, 30, 120), 60, "every other frame of 60 fps");
        assert_eq!(shown(59.94, 30, 120), 60);
        assert_eq!(shown(30.0, 30, 60), 60, "30 fps keeps every frame");
        assert_eq!(shown(24.0, 30, 48), 48);
        assert!(shown(50.0, 30, 100) <= 60, "50 fps comes down to 30 or less");
        assert_eq!(shown(144.0, 60, 144), 72, "a 60 cap on 144 fps");
    }

    #[test]
    fn frame_times_read_as_microseconds_whichever_unit_mpv_gives() {
        let now_us = 8_218_000_000;
        assert_eq!(super::in_micros(8_218_016_667, now_us), 8_218_016_667, "microseconds, as render.h says");
        assert_eq!(super::in_micros(8_218_016_667_000, now_us), 8_218_016_667, "nanoseconds, as mpv 0.41 gives");
        assert_eq!(super::in_micros(2_016_667_000, 2_000_000), 2_016_667, "nanoseconds soon after mpv starts");
    }

    #[test]
    fn frames_read_back_fit_the_video_and_never_upscale_it() {
        use super::readback_size;
        assert_eq!(readback_size([2880, 1800], [1920, 1080]), [1920, 1080], "a 1080p video in a big box: its own size");
        assert_eq!(readback_size([1280, 1000], [1920, 1080]), [1280, 720], "a small box: the video fitted, without the bars");
        assert_eq!(readback_size([1000, 1000], [1080, 1920]), [563, 1000], "portrait");
        assert_eq!(readback_size([1280, 720], [0, 0]), [1280, 720], "video size unknown: the box");
        assert_eq!(readback_size([0, 0], [1920, 1080]), [0, 0], "no box: nothing");
    }

    #[test]
    fn readback_is_asked_for_by_any_value_but_zero() {
        use super::{Readback, parse_readback};
        use std::ffi::OsStr;
        assert_eq!(parse_readback(None), Readback::Auto);
        assert_eq!(parse_readback(Some(OsStr::new("0"))), Readback::Never);
        for v in ["1", "yes", ""] {
            assert_eq!(parse_readback(Some(OsStr::new(v))), Readback::Always, "{v:?}");
        }
    }

    #[test]
    fn redraws_and_seeks_back_are_always_drawn() {
        assert!(paced_frame_shows(30, Some(1_000_000), None), "a redraw");
        assert!(paced_frame_shows(30, Some(1_000_000), Some(500_000)), "a seek back");
        assert!(paced_frame_shows(30, None, Some(1_000_000)), "the first frame");
        assert!(!paced_frame_shows(30, Some(1_000_000), Some(1_016_667)), "the next 60 fps frame waits");
    }
}
