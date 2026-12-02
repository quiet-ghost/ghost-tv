//! The app's modules, registered in this order (docs/architecture-plan.md §3). YouTube, Twitch and
//! the streamer tools are their crates (`modules/youtube`, `modules/twitch`,
//! `modules/stream-legacy`), each in the window its file below describes; watching (the player's
//! page and keys) still lives in the app (`modules/watch.rs`).

#[cfg(feature = "streamer-tools")]
mod stream;
mod twitch;
mod watch;
mod youtube;

use ghost_kernel::Module;

pub const MODULES: &[&dyn Module] = &[
    &ghost_module_youtube::Youtube { window: youtube::WINDOW },
    &ghost_module_twitch::TwitchModule { window: twitch::WINDOW },
    &watch::Watch,
    #[cfg(feature = "streamer-tools")]
    &ghost_module_stream_legacy::StreamLegacy { window: stream::WINDOW },
];

pub use watch::watching;

/// Who's signed in to `mode`'s service, for the Connect dialog (which lists the services itself).
pub fn profile(app: &crate::app::App, mode: crate::platform::Mode) -> Option<ghost_kernel::Profile> {
    let status = match mode {
        crate::platform::Mode::YouTube => ghost_module_youtube::status_of(&app.youtube),
        crate::platform::Mode::Twitch => twitch::status_of(app),
    };
    match status {
        ghost_kernel::AccountStatus::SignedIn(profile) => Some(profile),
        _ => None,
    }
}
