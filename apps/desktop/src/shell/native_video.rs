//! The native video backend, the default on Linux Wayland (`GHOST_TV_VIDEO_BACKEND=offscreen`
//! turns it off): whether it's on, the player element's slot for it, and how often the watch page
//! redraws while the video bypasses the window's frames. Where it can't be used, mpv renders
//! offscreen and the window draws each frame.

use crate::app::{App, Start};
use crate::shell::native_guard;
use ghost_player::{Native, Phase};
use rune::El;
use std::sync::OnceLock;

/// The native backend, unless it's switched off or this session can't have it.
pub fn get() -> Option<&'static Native> {
    static NATIVE: OnceLock<Option<Native>> = OnceLock::new();
    NATIVE.get_or_init(start).as_ref()
}

fn start() -> Option<Native> {
    // Headless runs and tests draw the same tree whatever the environment says.
    if cfg!(test) || rune::is_headless() || crate::app::headless() {
        return None;
    }
    let value = std::env::var_os("GHOST_TV_VIDEO_BACKEND");
    let asked = asked(value.as_ref().map(|v| v.to_string_lossy()).as_deref()).unwrap_or_else(|()| {
        eprintln!("ghost-tv: GHOST_TV_VIDEO_BACKEND is neither \"native\" nor \"offscreen\", so it's ignored.");
        Asked::Unset
    });
    match asked {
        Asked::Offscreen => {
            eprintln!("ghost-tv: video backend requested: offscreen");
            return None;
        }
        Asked::Native => eprintln!("ghost-tv: video backend requested: native"),
        Asked::Unset => {}
    }
    let explicit = asked == Asked::Native;
    match Native::for_session(announces(crate::channel(), asked), native_guard::tell) {
        Ok(native) if native_guard::arm(explicit) => Some(native),
        Ok(_) => {
            offscreen("it didn't start or show cleanly here before; GHOST_TV_VIDEO_BACKEND=native tries again");
            None
        }
        Err(why) => {
            // Windows has no native backend, so only an ask for it is worth an answer there.
            if explicit || !cfg!(windows) {
                offscreen(&why);
            }
            None
        }
    }
}

fn offscreen(why: &str) {
    eprintln!("ghost-tv: video backend in use: offscreen (native isn't available: {why}); playback is unchanged");
}

/// What the variable asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Unset,
    Native,
    Offscreen,
}

/// `Err` for a value it doesn't know.
fn asked(value: Option<&str>) -> Result<Asked, ()> {
    match value {
        None | Some("") => Ok(Asked::Unset),
        Some("native") => Ok(Asked::Native),
        Some("offscreen" | "default") => Ok(Asked::Offscreen),
        Some(_) => Err(()),
    }
}

/// Whether to say that native video is in use: a shipped build does only when asked for it.
fn announces(channel: Option<&str>, asked: Asked) -> bool {
    channel.is_some() || asked == Asked::Native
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
    fn the_variable_s_values() {
        for value in [None, Some("")] {
            assert_eq!(asked(value), Ok(Asked::Unset), "{value:?}");
        }
        assert_eq!(asked(Some("native")), Ok(Asked::Native));
        for value in ["offscreen", "default"] {
            assert_eq!(asked(Some(value)), Ok(Asked::Offscreen), "{value}");
        }
        for value in ["Native", "native ", "1", "wayland"] {
            assert_eq!(asked(Some(value)), Err(()), "{value}");
        }
    }

    #[test]
    fn a_shipped_build_says_native_is_in_use_only_when_asked_for_it() {
        assert!(!announces(None, Asked::Unset));
        assert!(announces(None, Asked::Native));
        assert!(announces(Some("dev"), Asked::Unset));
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
