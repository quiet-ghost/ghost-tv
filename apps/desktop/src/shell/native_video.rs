//! The opt-in native video backend (`GHOST_TV_VIDEO_BACKEND=native`, builds with a channel):
//! whether it's on, the player element's slot for it, and how often the watch page redraws
//! while the video bypasses the window's frames.

use crate::app::{App, Start};
use ghost_player::{Native, Phase};
use rune::El;
use std::sync::OnceLock;

/// The native backend, when this run asked for it and the platform has one.
pub fn get() -> Option<&'static Native> {
    static NATIVE: OnceLock<Option<Native>> = OnceLock::new();
    NATIVE.get_or_init(start).as_ref()
}

fn start() -> Option<Native> {
    // Headless runs and tests draw the same tree whatever the environment says; shipped builds
    // ignore the variable.
    if cfg!(test) || crate::app::headless() || crate::channel().is_none() {
        return None;
    }
    let value = std::env::var_os("GHOST_TV_VIDEO_BACKEND");
    match asked(value.as_ref().map(|v| v.to_string_lossy()).as_deref()) {
        Ok(true) => {}
        Ok(false) => return None,
        Err(()) => {
            eprintln!("ghost-tv: GHOST_TV_VIDEO_BACKEND is neither \"native\" nor \"default\"; playing with the default video backend.");
            return None;
        }
    }
    eprintln!("ghost-tv: video backend requested: native");
    match Native::new() {
        Ok(native) => Some(native),
        Err(why) => {
            eprintln!("ghost-tv: video backend in use: default (native was asked for, but {why}); playback is unchanged");
            None
        }
    }
}

/// Whether the variable's value asks for the native backend; `Err` for a value it doesn't know.
fn asked(value: Option<&str>) -> Result<bool, ()> {
    match value {
        None | Some("" | "default") => Ok(false),
        Some("native") => Ok(true),
        Some(_) => Err(()),
    }
}

/// The player's element, with the native video's slot over its picture when the backend is on.
/// Call before adding any child that has to show over the video.
pub fn over(player: El, s: &App, corners: [f32; 4]) -> El {
    let Some(native) = get() else { return player };
    let picture = matches!(s.start(), Some(Start::Started { .. } | Start::Relayed(_)))
        && matches!(s.player_view.phase, Some(Phase::Playing | Phase::Paused | Phase::Buffering | Phase::Ended));
    player.child(native.slot(picture).corners(corners))
}

/// Tenths of a second between redraws of the watch page's time. Every one while the window draws
/// the video anyway; fewer while the surface shows it, as each redraws the window by itself.
pub fn page_step(duration: Option<f64>, player_px: Option<u32>) -> i64 {
    if get().is_some_and(Native::presenting) { presenting_step(duration, player_px) } else { 1 }
}

/// The largest of 10, 5, 2 and 1 tenths that doesn't move the seek bar more than a pixel. The bar
/// is about as wide as a 16:9 player of this height (device pixels).
fn presenting_step(duration: Option<f64>, player_px: Option<u32>) -> i64 {
    let (Some(duration), Some(height)) = (duration.filter(|d| *d > 0.0), player_px.filter(|h| *h > 0)) else { return 10 };
    let tenths_per_pixel = duration * 10.0 / (f64::from(height) * 16.0 / 9.0);
    [10_u8, 5, 2].into_iter().find(|&step| f64::from(step) <= tenths_per_pixel).map_or(1, i64::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_native_asks_for_the_native_backend() {
        assert_eq!(asked(Some("native")), Ok(true));
        for value in [None, Some(""), Some("default")] {
            assert_eq!(asked(value), Ok(false), "{value:?}");
        }
        for value in ["Native", "native ", "1", "wayland"] {
            assert_eq!(asked(Some(value)), Err(()), "{value}");
        }
    }

    #[test]
    fn the_time_redraws_when_the_seek_bar_would_move() {
        // A 720 px player: a bar of 1280 px.
        let step = |seconds: f64| presenting_step(Some(seconds), Some(720));
        assert_eq!(step(60.0), 1);
        assert_eq!(step(256.0), 2);
        assert_eq!(step(640.0), 5);
        assert_eq!(step(1279.0), 5);
        assert_eq!(step(1280.0), 10);
        assert_eq!(step(36_000.0), 10, "never less than once a second");
    }

    #[test]
    fn an_unknown_length_or_height_redraws_once_a_second() {
        for (duration, height) in [(None, Some(720)), (Some(0.0), Some(720)), (Some(60.0), None), (Some(60.0), Some(0))] {
            assert_eq!(presenting_step(duration, height), 10, "{duration:?} {height:?}");
        }
    }
}
