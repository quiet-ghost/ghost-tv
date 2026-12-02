//! The standalone streamer app (ghost-stream) as one transitional module (docs/architecture-plan.md §12, P5):
//! it connects to (or starts) this device's service, signs the owner in, controls hosting and shows the live
//! workspace. P6 splits it into modules, one at a time, until it is empty.
//!
//! It registers as one slot holding its whole [`State`], one per-frame system (its old `AppSpec` poll), the
//! Stream mode and its page (its old window's view, in its own Rosé Pine look), its keys in the shell's lowest
//! band, and its scenes (`stream-` and the standalone scene's name). Nothing of it shows, and its service never
//! starts, until streamer tools are turned on ([`Window::enabled`]).
//!
//! Rune hands every handler the window's root state, so its handlers take the [`Shell`] and reach their state
//! through [`StreamState`]; the rest of its code still takes `&mut State`.

#![forbid(unsafe_code)]

pub mod app;
pub mod service;

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, LazyLock, OnceLock, mpsc};

use ghost_kernel::{
    Builder, CommandEntry, ModeEntry, Module, OverlayRegistration, PageEntry, Shell, Slot, ViewFn,
    band, stage,
};
use rune::{AppHandle, Cx, El, KeyEvent, Tx, col};

pub use app::state::State;
use app::state::{Command, Commands};

/// The Stream mode's id in the shell's registry.
pub const MODE: &str = "stream";
/// Its page: the standalone window.
const PAGE: &str = "stream.page";

/// The standalone app's state, whole, while it is one module.
pub static STATE: Slot<State> = Slot::new();
static WINDOW: Slot<Window> = Slot::new();
/// Set by this module's scenes: the page draws alone, as the standalone window did, without the shell's chrome.
static ALONE: Slot<bool> = Slot::new();

/// The window, set once it is up (never in headless runs); the service worker reaches the state through it.
static HANDLE: OnceLock<AppHandle<Shell>> = OnceLock::new();
/// Frames the window drew or found unchanged (`App::on_frame_encoded`): animated emotes rest while it draws none.
pub static DRAWN: LazyLock<Arc<AtomicU64>> = LazyLock::new(|| Arc::new(AtomicU64::new(0)));

/// What this module asks of the window it is in.
#[derive(Clone, Copy)]
pub struct Window {
    /// Streamer tools are on (Settings › General): the Stream mode shows and the service may start.
    pub enabled: fn(&Shell) -> bool,
    /// What the shell draws above the Stream page (its mode switch).
    pub chrome: ViewFn,
}

fn window(s: &Shell) -> Window {
    *s.slots.get(&WINDOW)
}

/// The legacy state in the shell.
pub trait StreamState {
    fn stream(&self) -> &State;
    fn stream_mut(&mut self) -> &mut State;
}

impl StreamState for Shell {
    fn stream(&self) -> &State {
        self.slots.get(&STATE)
    }

    fn stream_mut(&mut self) -> &mut State {
        self.slots.get_mut(&STATE)
    }
}

/// The window's handle for the service worker's threads: their updates reach the legacy state.
#[derive(Clone)]
pub struct Handle(AppHandle<Shell>);

impl Handle {
    pub fn update(&self, f: impl FnOnce(&mut State, &mut Tx) + Send + 'static) {
        self.0.update(move |s, tx| f(s.stream_mut(), tx));
    }

    pub fn quit(&self) {
        self.0.quit();
    }
}

/// The window is up (`App::on_ready`, windowed runs only): the service may start once streamer tools are on.
pub fn attach(handle: AppHandle<Shell>) {
    // A reopened window keeps the first handle; it names the same app.
    HANDLE.set(handle).ok();
}

/// The window's keyboard focus: chat marks what arrives while it is away.
pub fn focused(s: &mut Shell, focused: bool) {
    s.stream_mut().window_focused = focused;
}

/// Whether the service worker runs.
pub fn running(s: &Shell) -> bool {
    s.stream().commands.connected()
}

/// The tray's Stop hosting.
pub fn stop_hosting(s: &mut Shell) {
    if running(s) {
        s.stream_mut().commands.send(Command::StopHosting);
    }
}

/// The tray's Quit: stops the service, then the app; without the worker, the app alone.
pub fn quit(s: &mut Shell, tx: &mut Tx) {
    if running(s) {
        s.stream_mut().commands.send(Command::Quit);
    } else {
        tx.quit();
    }
}

pub struct StreamLegacy {
    pub window: Window,
}

impl Module for StreamLegacy {
    fn id(&self) -> &'static str {
        "stream-legacy"
    }

    fn register(&self, b: &mut Builder) {
        b.slot(&STATE).slot_with(&WINDOW, self.window).slot(&ALONE);
        b.mode(ModeEntry {
            id: MODE,
            label: "Stream",
            icon: &ghost_ui::icons::BROADCAST,
            order: 30,
            page: PAGE,
            visible: Some(|s| (window(s).enabled)(s)),
        })
        .page(PageEntry {
            id: PAGE,
            view: page,
        });
        b.setup("stream-legacy.images", |s, waker| {
            app::images::init(s.stream_mut(), waker)
        });
        b.schedule(stage::INGEST, "stream-legacy.service", service);
        b.schedule(stage::REACT, "stream-legacy.poll", |s, clock, tx| {
            poll(s.stream_mut(), clock, tx)
        });
        // Its old window's keys (its settings on Ctrl+P, chat's channel switcher on Ctrl+K) come after the
        // shell's, which take those two first.
        b.overlay(OverlayRegistration::new("stream-legacy.keys").with_key_in(band::LOW, keys));
        b.command(
            CommandEntry::new("switchmode-stream", "Switch to Stream", 320, |s, _| {
                s.host().set_mode(MODE)
            })
            .keywords("mode streamer tools home chat giveaways hunts")
            .icon(&ghost_ui::icons::BROADCAST)
            .when(|s| (window(s).enabled)(s) && s.host_ref().mode() != MODE),
        );
    }
}

/// The Stream page: the standalone window under the shell's chrome (alone in this module's scenes).
fn page(s: &Shell, cx: &mut Cx<Shell>) -> El {
    let mut own = cx.retype::<State>();
    let body = app::scenes::view(s.stream(), &mut own);
    cx.absorb(own);
    if *s.slots.get(&ALONE) {
        return body;
    }
    col()
        .w_full()
        .h_full()
        .child((window(s).chrome)(s, cx))
        .child(col().w_full().grow(1.0).min_h(0.0).child(body))
}

fn keys(s: &mut Shell, event: &KeyEvent, tx: &mut Tx) -> bool {
    s.host_ref().mode() == MODE && app::settings::shortcuts(s.stream_mut(), event, tx)
}

/// Starts the service worker once streamer tools are on and the window is up, and stops it (and the service)
/// when they are turned off.
fn service(s: &mut Shell, _: f64, _: &mut Tx) -> bool {
    if s.env.headless {
        return false;
    }
    let enabled = (window(s).enabled)(s);
    match (enabled, running(s), HANDLE.get()) {
        (true, false, Some(handle)) => {
            let (sender, receiver) = mpsc::channel::<Command>();
            let state = s.stream_mut();
            *state = State::with_commands(Commands::new(sender));
            state.images.animations.drawn = app::images::animation::Drawn::counter(DRAWN.clone());
            app::worker::spawn(Handle(handle.clone()), receiver);
            true
        }
        (false, true, _) => {
            s.stream_mut().commands.send(Command::Shutdown);
            *s.stream_mut() = State::default();
            if s.host_ref().mode() == MODE {
                s.host().set_mode("youtube");
            }
            true
        }
        _ => false,
    }
}

/// Runs every page's per-frame work; true when any of it changed state.
fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let timer = app::pages::giveaways::tick(s, clock, tx);
    let drum = app::pages::calls::poll(s, clock, tx);
    let picker = app::pages::picker::poll(s, clock, tx);
    let obs = app::pages::obs::poll(s);
    let moderation = app::pages::moderation::watch_home(s);
    let chat = app::pages::chat::header::watch(s);
    let emotes = app::pages::chat::emotes::animate(s, clock, tx);
    let new_line = app::pages::chat::divider::watch(s);
    timer || drum || picker || obs || moderation || chat || emotes || new_line
}

/// A scene of the standalone window: the Stream mode, drawn alone.
pub fn alone(s: &mut Shell) {
    *s.slots.get_mut(&ALONE) = true;
    s.host().set_mode(MODE);
}

/// This module's scenes for the app's list (`--snap --scene stream-home`).
pub fn scenes() -> &'static [app::scenes::ShellScene] {
    app::scenes::SHELL_SCENES
}

#[cfg(test)]
pub mod testing;
