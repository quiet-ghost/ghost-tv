//! The window's shell: the kernel's [`Shell`] with every module registered (`crate::modules`),
//! and the app's lifecycle (`AppSpec`'s init, setup, poll, keys and close) handed to it.
//!
//! The app's state lives in one slot, [`APP`]: YouTube's and Twitch's state are their modules'
//! types held there until navigation and the player move into the shell's slots
//! (docs/architecture-plan.md, "As built in P2/P3"). Code that reads it asks the shell for it
//! through [`AppState`].

mod chat;
pub use chat::chatterino;
pub mod core;
mod host;
pub mod native_guard;
pub mod native_video;
pub mod palette;
pub mod settings;
pub mod tools;
#[cfg(feature = "streamer-tools")]
pub mod tray;
pub mod update;
pub mod vault;

use crate::app::App;
use ghost_kernel::{Env, Shell, Slot};
use rune::{KeyEvent, Tx, Waker};

/// The app's state (YouTube, Twitch, the player, the queue, settings) while it's one slot.
pub static APP: Slot<App> = Slot::new();

/// The app's state in the shell.
pub trait AppState {
    fn app(&self) -> &App;
    fn app_mut(&mut self) -> &mut App;
}

impl AppState for Shell {
    fn app(&self) -> &App {
        self.slots.get(&APP)
    }

    fn app_mut(&mut self) -> &mut App {
        self.slots.get_mut(&APP)
    }
}

/// A handler written for the app's state, as one for the shell's (rune's handlers take the root
/// state).
pub fn on_app(f: fn(&mut App)) -> impl Fn(&mut Shell) + 'static {
    move |s: &mut Shell| f(s.app_mut())
}

/// A key handler written for the app's state, as one for the shell's.
pub fn app_key(f: fn(&mut App, &KeyEvent, &mut Tx) -> bool) -> impl Fn(&mut Shell, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s: &mut Shell, e: &KeyEvent, tx: &mut Tx| f(s.app_mut(), e, tx)
}

/// The shell around `app`, with every module registered and checked.
pub fn build(app: App, headless: bool) -> Shell {
    let mut b = Shell::builder();
    b.slot_with(&APP, app).host(|s| s.app(), |s| s.app_mut());
    b.module(&core::Core);
    for module in crate::modules::MODULES {
        b.module(*module);
    }
    b.build(Env { headless, waker: None })
}

/// The first frame's state.
pub fn init() -> Shell {
    build(crate::app::init(), crate::app::headless())
}

pub fn setup(s: &mut Shell, waker: Waker) {
    crate::app::scene_images::attach(s.app_mut(), &waker);
    s.setup(waker);
}

pub fn poll(s: &mut Shell, now: f64, tx: &mut Tx) -> bool {
    let demo = crate::app::demo::tick(s.app_mut(), now);
    let changed = s.poll(now, tx) | demo;
    if changed && crate::telemetry::active() {
        crate::telemetry::set_accounts(account_names(s.app()));
    }
    changed
}

/// Who's signed in, as reports must not name them.
fn account_names(s: &App) -> Vec<String> {
    let mut names = Vec::new();
    names.extend(s.youtube.account_names());
    names.extend(s.twitch.account_names());
    names
}

pub fn on_key(s: &mut Shell, e: &KeyEvent, tx: &mut Tx) -> bool {
    s.key(e, tx)
}

/// The window closed. With the tray (streamer tools on) the app keeps running there and the video
/// stops; without it (always, in a build without the streamer tools), the app quits.
pub fn on_close(s: &mut Shell, tx: &mut Tx) {
    s.close();
    #[cfg(feature = "streamer-tools")]
    if tray::shown() {
        s.app_mut().stop_playback();
        return;
    }
    vault::on_quit();
    native_guard::closing();
    update::quit(s);
    tx.quit();
}

/// Quit (from the tray, the streamer tools' menu, or an update's Restart) with the window open:
/// what closing does, then a staged update finishes.
pub fn on_quit(s: &mut Shell, _: &mut Tx) {
    s.close();
    vault::on_quit();
    native_guard::closing();
    update::quit(s);
}

/// The window's keyboard focus: the streamer tools' chat marks what arrives while it's away.
#[cfg(feature = "streamer-tools")]
pub fn on_focus(s: &mut Shell, focused: bool, _: &mut Tx) {
    ghost_module_stream_legacy::focused(s, focused);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_s_modules_register_a_valid_shell() {
        let s = build(App::new(), true);
        let k = &s.kernel;
        let mut modules = vec!["shell", "youtube", "twitch", "watch"];
        let mut modes = vec!["youtube", "twitch"];
        let mut ingest = vec!["shell.update", "shell.tools", "youtube.catalog", "youtube.sign-in", "watch.images", "watch.playback", "watch.streams", "twitch.poll", "twitch.sign-in", "shell.connect", "shell.vault"];
        if cfg!(feature = "streamer-tools") {
            modules.push("stream-legacy");
            modes.push("stream");
            ingest.insert(2, "stream-legacy.service");
        }
        assert_eq!(k.modules(), modules);
        assert_eq!(k.modes().iter().map(|m| m.id).collect::<Vec<_>>(), modes);
        for mode in k.modes() {
            assert!(k.page(mode.page).is_some(), "{}'s page", mode.id);
        }
        // The streamer tools draw their own sidebar (one transitional module until P6).
        for mode in ["youtube", "twitch"] {
            assert!(k.sidebar(mode).count() > 0, "{mode}'s guide");
        }
        let shown: Vec<&str> = k.modes().iter().filter(|m| m.shown(&s)).map(|m| m.id).collect();
        assert_eq!(shown, ["youtube", "twitch"], "a fresh install is viewer-only: no Stream mode");
        assert_eq!(k.accounts().iter().map(|a| a.id).collect::<Vec<_>>(), ["youtube", "twitch"]);
        assert_eq!(k.palette_sources().iter().map(|p| p.id).collect::<Vec<_>>(), ["watch.recent", "shell.settings", "youtube.search", "twitch.search"]);
        assert_eq!(k.scheduler().system_names(ghost_kernel::Phase::Ingest).collect::<Vec<_>>(), ingest, "the frame's order");
        assert_eq!(k.key_bands().iter().map(|b| b.name).collect::<Vec<_>>(), ["global", "overlay", "page", "low"]);
    }

    /// The viewer build (`--no-default-features`): no Stream mode, no Settings › Streamer tools
    /// row, no tray, and switching to "stream" stays where it is. The setting itself is still
    /// read and written (`settings.rs`), so a later full build finds the person's choice.
    #[cfg(not(feature = "streamer-tools"))]
    #[test]
    fn a_viewer_build_has_no_streamer_tools() {
        use ghost_kernel::{Navigation, Phase};
        let mut s = build(App::new(), true);
        let k = &s.kernel;
        assert!(k.mode("stream").is_none(), "no Stream mode");
        assert!(k.row("streamer-tools").is_none(), "no Settings › Streamer tools row");
        assert!(k.rows().iter().all(|r| !r.keywords.contains("streamer")), "no row about the streamer tools");
        let systems: Vec<&str> = [Phase::Ingest, Phase::Derive, Phase::React, Phase::Persist]
            .into_iter()
            .flat_map(|phase| k.scheduler().system_names(phase).collect::<Vec<_>>())
            .collect();
        assert!(!systems.iter().any(|n| n.starts_with("stream-legacy") || *n == "shell.tray"), "{systems:?}");
        Navigation::set_mode(s.app_mut(), "stream");
        assert_eq!(Navigation::mode(s.app()), "youtube", "no mode to switch to");
    }
}
