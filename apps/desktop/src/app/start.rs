//! The app's first state and its start: saved settings, then the worker, the player and the
//! accounts. A headless run (snapshots, scripts) starts none of it.

use super::{App, Source};
use crate::platform::Mode;
use crate::shell::vault;
use ghost_module_youtube::Account;
use ghost_player::Playback;
use rune::Waker;

pub fn headless() -> bool {
    std::env::args().any(|a| matches!(a.as_str(), "--snap" | "--tree" | "--frames" | "--strip" | "--script"))
}

/// The first frame's state: saved settings and queue (small files), nothing else.
pub fn init() -> App {
    let mut s = App::new();
    if !headless() {
        (s.settings, s.queue) = crate::settings::load();
        crate::telemetry::set_consent(s.settings.error_reports);
        s.suggest.recent = crate::settings::load_searches();
        s.visits = crate::settings::load_visits();
    }
    s
}

pub fn setup(s: &mut App, waker: Waker) {
    if headless() {
        return;
    }
    if let Err(e) = s.youtube.start(waker.clone()) {
        s.notice = Some(e);
    }
    s.waker = Some(waker.clone());
    s.playback = Some(Playback::start(waker.clone(), s.settings.volume, s.settings.muted));
    vault::wake_on_failure(waker.clone());
    s.youtube.account = Account::Restoring { vault: vault::load(waker.clone()) };
    s.twitch = ghost_module_twitch::Twitch::start(waker, ghost_module_twitch::Secrets { vault: &vault::Keyring, tokens: vault::TWITCH, web: vault::TWITCH_WEB });
    // Twitch opens on Following (it says "Signing in…" until the saved sign-in checks out).
    if s.settings.mode == Mode::Twitch {
        s.load(Source::Twitch(ghost_module_twitch::Page::Following));
    }
    s.smoke = crate::smoke::Smoke::from_env();
}
