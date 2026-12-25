//! ghost-tv: a native YouTube browser and player on Rune.
//!
//! Threads: the UI thread runs `view`/`poll`; the YouTube.js worker process answers catalog
//! requests (and reads browsers' sessions); Twitch's Helix calls run on a thread of their own; thumbnail fetchers and Rune's image decoders work off-thread; yt-dlp resolves
//! streams in child processes; libmpv decodes and renders video on its own threads. Everything
//! comes back through `poll`.

#![forbid(unsafe_code)]
// A release build opens no console window beside its own on Windows (it attaches to a terminal it
// was started from); a debug build keeps one for its logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod build_info;
mod connect;
mod feed;
mod modules;
mod platform;
mod settings;
mod shell;
mod smoke;
mod suggest;
mod telemetry;
mod ui;

pub use build_info::channel;
use rune::{App, AppSpec};

/// A scene of the app's state as one of the shell's (`AppSpec` scenes take the root state).
macro_rules! scene {
    ($f:path) => {
        |s: &mut ghost_kernel::Shell| $f(shell::AppState::app_mut(s))
    };
}

/// The app's name: window title, binary, and its folders (`ghost_sys::dirs`).
pub const APP_ID: &str = "ghost-tv";

/// The window icon: `assets/ghost-tv.png` at 256 px (`scripts/icons` renders it).
const APP_ICON: &[u8] = include_bytes!("../../../assets/icons/hicolor/256x256/apps/ghost-tv.png");

/// What a second launch looks for to find the first. A build with a channel (development, CI)
/// has its own, so it runs beside the installed app.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn instance_id(channel: Option<&str>) -> String {
    match channel {
        // The id becomes part of a pipe's name, where a backslash would start a new part.
        Some(channel) => format!("{APP_ID}.{}", channel.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "-")),
        None => APP_ID.to_owned(),
    }
}

fn main() {
    // First: answering it starts no update, reports or window (the smoke test runs it headless).
    // A release build on Windows has no console: this attaches to the terminal's for the print only.
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--version") {
        ghost_sys::print_to_terminal(&format!("ghost-tv {}{}", env!("CARGO_PKG_VERSION"), channel().map(|c| format!(" ({c})")).unwrap_or_default()));
        return;
    }
    // The Windows update's applier does its job and exits here, before the single-instance claim:
    // it isn't the app.
    #[cfg(windows)]
    ghost_update::folder::run_helper_if_asked(&ghost_update::folder::Host { version: env!("CARGO_PKG_VERSION") });
    // Windows starts a process per launch: a second one brings the running window forward and
    // ends here, before it could judge the first one's update or open a window.
    #[cfg(windows)]
    if !rune::is_headless() && !rune::single_instance(&instance_id(channel())) {
        return;
    }
    // Before the app starts: a new version that didn't start cleanly is undone here.
    shell::update::startup();
    // First, so every thread reports; kept to the end, and flushed in `app::on_close`.
    let _telemetry = telemetry::start();
    // Map the fallback families (CJK, symbols, emoji) on a thread now, so titles in any script
    // draw on their first frame instead of relaying out when a face arrives.
    rune::text::prewarm_system_fonts();
    // Before the window opens: title bars, the taskbar and window switchers show it (on Wayland
    // only where the compositor reads xdg-toplevel-icon; elsewhere a desktop entry's icon wins).
    if let Err(e) = rune::set_app_icon(APP_ICON) {
        eprintln!("ghost-tv: the window icon couldn't be set ({e}); the window opens with the system's default icon.");
    }
    let app = App::new(AppSpec {
        setup: Some(shell::setup),
        poll: Some(shell::poll),
        on_key: Some(shell::on_key),
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        min_size: Some((720.0, 480.0)),
        scenes: scenes(),
        ..AppSpec::new(APP_ID, (1440.0, 900.0), shell::init, ui::view)
    });
    // One hook for every frame: an update's trial counts from the first frame drawn, and the
    // streamer tools' animated emotes rest while the window draws none (hidden or covered).
    let app = app.on_frame_encoded(|frame| {
        let outcome = frame.outcome();
        if matches!(outcome, rune::FrameOutcome::Drawn) {
            shell::update::drawn();
        }
        #[cfg(feature = "streamer-tools")]
        if matches!(outcome, rune::FrameOutcome::Drawn | rune::FrameOutcome::Unchanged) {
            ghost_module_stream_legacy::DRAWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    #[cfg(feature = "streamer-tools")]
    let app = streamer_tools(app);
    let app = match shell::native_video::get() {
        Some(native) => native.install(app),
        None => app,
    };
    app.on_close(shell::on_close)
        .on_quit(shell::on_quit)
        // Closing the window quits unless the tray shows (`shell::on_close`).
        .keep_running()
        .media_keys()
        // `--snap --settle` with sample images (`GHOST_TV_SCENE_IMAGES`) waits for them to decode.
        .settle_ready(std::time::Duration::from_secs(20), |s| app::scene_images::settled(shell::AppState::app(s)))
        .run();
    // A quit from the tray with the window closed passes no window hook.
    shell::vault::on_quit();
    shell::native_guard::closing();
}

/// The streamer tools' window hooks.
#[cfg(feature = "streamer-tools")]
fn streamer_tools(app: App<ghost_kernel::Shell>) -> App<ghost_kernel::Shell> {
    let app = app.on_focus(shell::on_focus);
    let handle = app.handle();
    // Windowed runs only: headless snapshots never start the streamer service or the tray.
    app.on_ready(move |_| {
        ghost_module_stream_legacy::attach(handle.clone());
        shell::tray::attach(handle.clone());
    })
}

/// A headless scene: its name and how it sets the shell up.
type Scene = (&'static str, fn(&mut ghost_kernel::Shell));

/// Every scene (`--list-scenes`, `--snap --scene <name>`): the app's, then the streamer tools'
/// (`stream-<name>`, as the standalone app named them). Built once at start.
fn scenes() -> &'static [Scene] {
    scenes_in(cfg!(debug_assertions))
}

/// None in a release build: Rune applies `--scene` to windowed runs too, which would put sample
/// data into a real session (and save its queue).
fn scenes_in(debug_build: bool) -> &'static [Scene] {
    if !debug_build {
        return &[];
    }
    #[cfg(feature = "streamer-tools")]
    let all: Vec<Scene> = SCENES.iter().chain(ghost_module_stream_legacy::scenes()).copied().collect();
    #[cfg(not(feature = "streamer-tools"))]
    let all: Vec<Scene> = SCENES.to_vec();
    // Lives as long as the process, as AppSpec's scenes must.
    Box::leak(all.into_boxed_slice())
}

const SCENES: &[Scene] = &[
    ("grid", scene!(app::scene_grid)),
    ("shorts", scene!(app::scene_shorts)),
    ("watch", scene!(app::scene_watch)),
    ("theater", scene!(app::scene_theater)),
    ("mini", scene!(app::scene_mini)),
    ("mini-light", scene!(app::scene_mini_light)),
    ("mini-twitch", scene!(app::scene_mini_twitch)),
    ("mini-twitch-light", scene!(app::scene_mini_twitch_light)),
    ("settings", scene!(app::scene_settings)),
    ("settings-search", scene!(app::scene_settings_search)),
    ("settings-empty", scene!(app::scene_settings_empty)),
    ("settings-fuzzy", scene!(app::scene_settings_fuzzy)),
    ("palette", scene!(app::scene_palette)),
    ("palette-search", scene!(app::scene_palette_search)),
    ("palette-themes", scene!(app::scene_palette_themes)),
    ("search-suggest", scene!(app::scene_search_suggest)),
    ("quality", scene!(app::scene_quality)),
    ("account-menu", scene!(app::scene_account_menu)),
    ("account-menu-theme", scene!(app::scene_account_menu_theme)),
    ("themed", scene!(app::scene_themed)),
    ("channel", scene!(app::scene_channel)),
    ("themed-light", scene!(app::scene_themed_light)),
    ("twitch", scene!(app::scene_twitch)),
    ("twitch-code", scene!(app::scene_twitch_code)),
    ("twitch-browse", scene!(app::scene_twitch_browse)),
    ("twitch-category", scene!(app::scene_twitch_category)),
    ("twitch-streams", scene!(app::scene_twitch_streams)),
    ("twitch-channels", scene!(app::scene_twitch_channels)),
    ("twitch-search", scene!(app::scene_twitch_search)),
    ("twitch-suggest", scene!(app::scene_twitch_suggest)),
    ("twitch-channel", scene!(app::scene_twitch_channel)),
    ("twitch-channel-offline", scene!(app::scene_twitch_channel_offline)),
    ("connect", scene!(app::scene_connect)),
    ("connect-light", scene!(app::scene_connect_light)),
    ("connect-youtube", scene!(app::scene_connect_youtube)),
    ("connect-youtube-waiting", scene!(app::scene_connect_youtube_waiting)),
    ("connect-youtube-keyring", scene!(app::scene_connect_youtube_keyring)),
    ("connect-failed", scene!(app::scene_connect_failed)),
    ("connect-twitch-code", scene!(app::scene_connect_twitch_code)),
    ("connect-twitch-code-light", scene!(app::scene_connect_twitch_code_light)),
    ("connect-twitch-perks", scene!(app::scene_connect_twitch_perks)),
    ("connect-twitch-accounts", scene!(app::scene_connect_twitch_accounts)),
    ("connect-youtube-accounts-light", scene!(app::scene_connect_youtube_accounts_light)),
    ("settings-accounts", scene!(app::scene_settings_accounts)),
    ("settings-accounts-out", scene!(app::scene_settings_accounts_out)),
    ("demo", scene!(app::scene_demo)),
    ("demo-signed-out", scene!(app::scene_demo_signed_out)),
    ("demo-queued", scene!(app::scene_demo_queued)),
    ("settings-general-dark", scene!(app::settings::general_dark)),
    ("settings-general-light", scene!(app::settings::general_light)),
    ("settings-appearance-dark", scene!(app::settings::appearance_dark)),
    ("settings-appearance-light", scene!(app::settings::appearance_light)),
    ("settings-playback-dark", scene!(app::settings::playback_dark)),
    ("settings-playback-light", scene!(app::settings::playback_light)),
    ("settings-direct-video-info-dark", scene!(app::settings::direct_video_info_dark)),
    ("settings-direct-video-info-light", scene!(app::settings::direct_video_info_light)),
    ("settings-direct-video-unusable-dark", scene!(app::settings::direct_video_unusable_dark)),
    ("settings-direct-video-unusable-light", scene!(app::settings::direct_video_unusable_light)),
    ("settings-direct-video-restart-dark", scene!(app::settings::direct_video_restart_dark)),
    ("settings-direct-video-restart-light", scene!(app::settings::direct_video_restart_light)),
    ("settings-shortcuts-dark", scene!(app::settings::shortcuts_dark)),
    ("settings-shortcuts-light", scene!(app::settings::shortcuts_light)),
    ("settings-accounts-dark", scene!(app::settings::accounts_dark)),
    ("settings-accounts-light", scene!(app::settings::accounts_light)),
    ("settings-about-dark", scene!(app::settings::about_dark)),
    ("settings-about-light", scene!(app::settings::about_light)),
    ("settings-notices-dark", scene!(app::settings::notices_dark)),
    ("settings-notices-light", scene!(app::settings::notices_light)),
    ("update-available", shell::update::scene_available),
    ("update-ready", shell::update::scene_ready),
    ("update-settings", shell::update::scene_settings),
    ("update-ready-dev", shell::update::scene_ready_dev),
    ("settings-about-dev", shell::update::scene_about_dev),
];

#[cfg(test)]
mod tests {
    #[test]
    fn each_channel_is_its_own_single_instance() {
        use super::instance_id;
        assert_eq!(instance_id(None), "ghost-tv", "the shipped app");
        assert_eq!(instance_id(Some("dev")), "ghost-tv.dev");
        assert_eq!(instance_id(Some("dry-run")), "ghost-tv.dry-run");
        assert_eq!(instance_id(Some(r"a\b c")), "ghost-tv.a-b-c", "nothing that splits a pipe's name");
        assert_ne!(instance_id(None), instance_id(Some("dev")));
        // The dev update channel is the version's: such a build sets no `GHOST_TV_CHANNEL`.
        let dev_build = crate::build_info::BuildInfo::of("0.0.0-dev-34", crate::build_info::channel_for(None, false), None);
        assert_eq!(instance_id(dev_build.channel), "ghost-tv", "a dev-channel build is the installed app");
    }

    #[test]
    fn release_builds_have_no_scenes() {
        assert!(super::scenes_in(false).is_empty());
        assert!(super::scenes_in(true).iter().any(|(name, _)| *name == "grid"));
    }

    /// The embedded window icon is a 256×256 PNG (rune wants 256 px or more on Linux and Windows).
    #[test]
    fn app_icon_is_a_256_px_png() {
        let icon = super::APP_ICON;
        assert!(icon.starts_with(b"\x89PNG\r\n\x1a\n"), "assets/icons/hicolor/256x256/apps/ghost-tv.png isn't a PNG; rerun scripts/icons");
        // IHDR's width and height, big-endian, right after the signature and chunk header.
        let size = |at: usize| icon.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        assert_eq!((size(16), size(20)), (Some(256), Some(256)), "the window icon should be 256×256; rerun scripts/icons");
    }
}
