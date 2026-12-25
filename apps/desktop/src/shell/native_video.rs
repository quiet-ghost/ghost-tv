//! Direct video, which the player calls native: libmpv draws straight to the screen beneath the window's interface.
//! This decides whether this run uses it (`GHOST_TV_VIDEO_BACKEND`, then the person's choice in Settings, then the
//! platform's default), carries the switch out while videos play, and says what Settings tells about it. It's also
//! the player element's slot for the video, and how often the watch page redraws while the video bypasses the
//! window's frames. Where it isn't used, mpv renders offscreen and the window draws each frame.

use crate::app::{App, Start};
use crate::shell::native_guard;
use ghost_player::{Moment, Native, Phase, Unusable};
use rune::El;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Direct video on Windows for everyone who never touched the switch. Off until its Direct3D path has run on enough
/// graphics cards and drivers.
const ON_BY_DEFAULT_ON_WINDOWS: bool = false;

/// Whether this platform has direct video at all, and so the switch.
pub const SUPPORTED: bool = cfg!(any(target_os = "linux", windows));

const fn on_by_default(windows: bool) -> bool {
    !windows || ON_BY_DEFAULT_ON_WINDOWS
}

/// This run's backend, made once before the window opens.
struct Run {
    asked: Asked,
    /// On Linux only when the window opened for it. On Windows always, turned off or on.
    native: Option<Native>,
    /// Why there's none, where that isn't a choice.
    missing: Option<Unusable>,
    /// The crash guard refused it, and nobody has turned it on since.
    guarded: AtomicBool,
    /// How the player last had it.
    turned_on: AtomicBool,
    /// Turned on from the palette, which closed before it was known whether it works.
    owes_word: AtomicBool,
}

impl Run {
    /// `own_window`: videos open in mpv's own window.
    fn standing(&self, own_window: bool) -> DirectVideo {
        let native = self.native.as_ref().map(Native::unusable);
        DirectVideo { asked: self.asked, standing: standing(self.guarded.load(Ordering::Relaxed), own_window, self.missing, native) }
    }

    /// Turned on, and not yet known whether it works.
    fn starting(&self) -> bool {
        self.native.as_ref().is_some_and(Native::starting)
    }
}

/// `missing`: why there's no backend. `native`: why the backend can't be used; None without one.
fn standing(guarded: bool, own_window: bool, missing: Option<Unusable>, native: Option<Option<Unusable>>) -> Standing {
    match (missing, native) {
        _ if own_window => Standing::OwnWindow,
        _ if guarded => Standing::Guarded,
        (Some(reason), _) | (None, Some(Some(reason))) => Standing::Unusable(reason),
        (None, None) => Standing::NeedsRestart,
        (None, Some(None)) => Standing::Ready,
    }
}

/// Whether turning it on now starts Direct3D, which the crash guard has to count.
fn starts_now(on: bool, windows: bool, unusable: Option<Unusable>) -> bool {
    on && windows && !unusable.is_some_and(Unusable::lasts)
}

fn run() -> Option<&'static Run> {
    static RUN: OnceLock<Option<Run>> = OnceLock::new();
    // Headless runs and tests draw the same tree whatever the environment says.
    let start = || (!cfg!(test) && !rune::is_headless() && !crate::app::headless()).then(start);
    RUN.get_or_init(start).as_ref()
}

/// The native backend, on or off; None where this run can't have it.
pub fn get() -> Option<&'static Native> {
    run()?.native.as_ref()
}

fn start() -> Run {
    let value = std::env::var_os("GHOST_TV_VIDEO_BACKEND");
    let asked = asked(value.as_ref().map(|v| v.to_string_lossy()).as_deref()).unwrap_or_else(|()| {
        eprintln!("ghost-tv: GHOST_TV_VIDEO_BACKEND is neither \"native\" nor \"offscreen\", so it's ignored.");
        Asked::Unset
    });
    match asked {
        Asked::Offscreen => eprintln!("ghost-tv: video backend requested: offscreen"),
        Asked::Native => eprintln!("ghost-tv: video backend requested: native"),
        Asked::Unset => {}
    }
    let wanted = wanted(asked, crate::settings::load_direct_video(), on_by_default(cfg!(windows)));
    let explicit = asked == Asked::Native;
    let run = |native, missing, guarded, on| Run { asked, native, missing, guarded: AtomicBool::new(guarded), turned_on: AtomicBool::new(on), owes_word: AtomicBool::new(false) };
    let native = match Native::for_session(explicit, announces(crate::channel(), asked), native_guard::tell) {
        Ok(native) => native,
        Err(refusal) => {
            if wanted {
                offscreen(&refusal.why);
            }
            return run(None, Some(refusal.reason), false, false);
        }
    };
    let guarded = wanted && !native_guard::arm(explicit);
    if guarded && native_guard::stopped_by_software() {
        offscreen("Vulkan ran in software here before");
        return run(None, Some(Unusable::GraphicsCard), false, false);
    }
    if guarded {
        offscreen("it didn't start or show cleanly here before; turning Direct video on in Settings tries again, as does GHOST_TV_VIDEO_BACKEND=native");
    }
    let on = wanted && !guarded;
    native.turn(on);
    // On Linux the window opens differently for it, so one that isn't wanted leaves the window alone.
    let kept = on || cfg!(windows);
    run(kept.then_some(native), None, guarded, on)
}

fn offscreen(why: &str) {
    eprintln!("ghost-tv: video backend in use: offscreen (native isn't available: {why}); playback is unchanged");
}

/// What the variable asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Asked {
    #[default]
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

/// Whether to use direct video. `choice`: the person's, None while they never made one.
fn wanted(asked: Asked, choice: Option<bool>, by_default: bool) -> bool {
    match asked {
        Asked::Native => true,
        Asked::Offscreen => false,
        Asked::Unset => choice.unwrap_or(by_default),
    }
}

/// Whether to say that native video is in use: a shipped build does only when asked for it.
fn announces(channel: Option<&str>, asked: Asked) -> bool {
    channel.is_some() || asked == Asked::Native
}

/// Where direct video stands in this run: what Settings goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirectVideo {
    pub asked: Asked,
    pub standing: Standing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Standing {
    /// The switch works at once.
    #[default]
    Ready,
    /// Linux: the window opened without it, so turning it on takes a restart.
    NeedsRestart,
    /// The crash guard turned it off.
    Guarded,
    /// The player couldn't start here, so videos open in mpv's own window.
    OwnWindow,
    Unusable(Unusable),
}

/// The Settings row: what the switch shows, whether it can be pressed, and the line under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectVideoRow {
    pub on: bool,
    pub locked: bool,
    pub note: Option<String>,
    /// A Restart button would help.
    pub restart: bool,
}

const RESTART: &str = "Restart ghost-tv to try again.";
const STUCK: &str = "Direct video stopped responding, and the picture with it. Restart ghost-tv to get it back.";

impl DirectVideo {
    /// `choice`: the person's, None while they never made one.
    pub fn row(self, choice: Option<bool>) -> DirectVideoRow {
        self.row_on(cfg!(windows), choice, on_by_default(cfg!(windows)))
    }

    fn row_on(self, windows: bool, choice: Option<bool>, by_default: bool) -> DirectVideoRow {
        let wanted = wanted(self.asked, choice, by_default);
        let locked = self.asked != Asked::Unset;
        let (note, restart) = match self.standing {
            // Turning it off doesn't bring the picture back.
            Standing::Unusable(Unusable::Stuck) => (Some(STUCK.to_owned()), true),
            _ if !wanted => (None, false),
            Standing::Ready => (None, false),
            Standing::NeedsRestart => (Some("Restart ghost-tv to start using direct video. Until then it uses the standard method.".to_owned()), true),
            Standing::Guarded => (Some("Turned off because it didn't work properly here before. Turn it on to try again.".to_owned()), false),
            Standing::OwnWindow => (Some("Videos open in mpv's own window here, so this changes nothing for now.".to_owned()), false),
            Standing::Unusable(reason) => {
                let (why, again) = match reason {
                    Unusable::NotWayland => ("direct video needs a Wayland session.", None),
                    Unusable::Desktop => ("this desktop can't show direct video.", None),
                    Unusable::GraphicsCard => ("there's no graphics card here that can show direct video.", None),
                    Unusable::RemoteDesktop => ("direct video isn't used over Remote Desktop.", None),
                    // Windows starts it again at once; elsewhere the window has to open for it.
                    Unusable::Failed if windows && !locked => ("direct video ran into a problem.", Some("Turn it off and on to try again.")),
                    Unusable::Failed | Unusable::Window | Unusable::Hung | Unusable::Stuck => ("direct video ran into a problem.", Some(RESTART)),
                };
                let again_words = again.map_or(String::new(), |words| format!(" {words}"));
                (Some(format!("Using the standard method: {why}{again_words}")), again == Some(RESTART))
            }
        };
        let note = match self.asked {
            Asked::Unset => note,
            Asked::Native | Asked::Offscreen => {
                let set = format!("GHOST_TV_VIDEO_BACKEND turns direct video {} for this run, so the switch can't change it.", if wanted { "on" } else { "off" });
                Some(note.map_or_else(|| set.clone(), |note| format!("{set} {note}")))
            }
        };
        DirectVideoRow { on: wanted && self.standing != Standing::Guarded, locked, note, restart }
    }

    /// Where it stands once the person has turned the switch on: a guarded one gets its fresh try.
    fn turned_on(self, windows: bool) -> Self {
        let standing = match self.standing {
            Standing::Guarded if windows => Standing::Ready,
            Standing::Guarded => Standing::NeedsRestart,
            other => other,
        };
        Self { standing, ..self }
    }
}

/// The Settings row as it is now.
pub fn row(s: &App) -> DirectVideoRow {
    s.direct_video.row(s.settings.direct_video)
}

/// The switch, pressed: keeps the choice for later runs, and carries it out now if this run can.
pub fn toggle(s: &mut App) {
    let row = row(s);
    if row.locked {
        return;
    }
    let on = !row.on;
    s.settings.direct_video = Some(on);
    s.store.settings_changed();
    if on {
        s.direct_video = s.direct_video.turned_on(cfg!(windows));
        if let Some(run) = run() {
            // The next start is the fresh try too, should this run end before it had one.
            if run.guarded.swap(false, Ordering::Relaxed) || run.native.is_none() {
                native_guard::forget();
            }
        }
    }
    follow(s);
}

/// [`toggle`] from the palette, which closes: what the row's line would say comes as a toast.
pub fn toggle_from_palette(s: &mut App) {
    toggle(s);
    match run() {
        // The renderer's answer comes later, and [`follow`] passes it on.
        Some(run) if run.starting() => run.owes_word.store(true, Ordering::Relaxed),
        _ => say_note(s),
    }
}

fn say_note(s: &mut App) {
    if let Some(note) = row(s).note {
        s.show_toast(note);
    }
}

/// Looks where direct video stands, and has the player follow the switch as soon as it can. True when what the
/// Settings row goes by changed.
pub fn follow(s: &mut App) -> bool {
    let Some(run) = run() else { return false };
    let own_window = s.playback.as_ref().is_some_and(|playback| playback.external_reason().is_some());
    let before = std::mem::replace(&mut s.direct_video, run.standing(own_window));
    let on = row(s).on;
    let player = s.playback.as_ref().filter(|playback| playback.player().is_some());
    if let (Some(native), Some(playback)) = (&run.native, player)
        && run.turned_on.swap(on, Ordering::Relaxed) != on
    {
        if starts_now(on, cfg!(windows), native.unusable()) {
            // A driver that ends the app here is counted. The window has long drawn.
            native_guard::arm(true);
            native_guard::tell(Moment::Drew);
        }
        playback.turn_native(on);
        s.direct_video = run.standing(own_window);
    }
    let changed = s.direct_video != before;
    let stuck = changed && s.direct_video.standing == Standing::Unusable(Unusable::Stuck) && s.settings_page.is_none();
    if !run.starting() && (run.owes_word.swap(false, Ordering::Relaxed) || stuck) {
        say_note(s);
    }
    changed
}

/// The player's element, with the native video's slot over its picture when the backend is on and
/// needs one (Windows doesn't: Rune punches the video's surface itself).
/// Call before adding any child that has to show over the video.
pub fn over(player: El, s: &App, corners: [f32; 4]) -> El {
    let Some(native) = get() else { return player };
    let picture = matches!(s.start(), Some(Start::Started { .. } | Start::Relayed(_)))
        && matches!(s.player_view.phase, Some(Phase::Playing | Phase::Paused | Phase::Buffering | Phase::Ended));
    match native.slot(picture) {
        Some(slot) => player.child(slot.corners(corners)),
        None => player,
    }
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

    const ALL: [Unusable; 7] =
        [Unusable::NotWayland, Unusable::Desktop, Unusable::GraphicsCard, Unusable::RemoteDesktop, Unusable::Window, Unusable::Hung, Unusable::Failed];

    fn standing(standing: Standing) -> DirectVideo {
        DirectVideo { standing, ..DirectVideo::default() }
    }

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
    fn the_variable_wins_over_the_choice_and_the_choice_over_the_default() {
        for by_default in [false, true] {
            for choice in [None, Some(false), Some(true)] {
                assert!(wanted(Asked::Native, choice, by_default), "{choice:?} {by_default}");
                assert!(!wanted(Asked::Offscreen, choice, by_default), "{choice:?} {by_default}");
            }
            assert!(wanted(Asked::Unset, Some(true), by_default));
            assert!(!wanted(Asked::Unset, Some(false), by_default));
            assert_eq!(wanted(Asked::Unset, None, by_default), by_default, "never touched: a new default reaches them");
        }
    }

    #[test]
    fn linux_has_it_on_by_default_and_windows_as_the_one_constant_says() {
        assert!(on_by_default(false));
        assert_eq!(on_by_default(true), ON_BY_DEFAULT_ON_WINDOWS);
    }

    #[test]
    fn where_it_works_the_switch_shows_the_choice_and_says_nothing() {
        for windows in [false, true] {
            for by_default in [false, true] {
                for (choice, on) in [(None, by_default), (Some(true), true), (Some(false), false)] {
                    let row = standing(Standing::Ready).row_on(windows, choice, by_default);
                    assert_eq!(row, DirectVideoRow { on, locked: false, note: None, restart: false });
                }
            }
        }
    }

    #[test]
    fn the_variable_locks_the_switch_and_the_row_says_so() {
        for (asked, on, word) in [(Asked::Native, true, "video on"), (Asked::Offscreen, false, "video off")] {
            for choice in [None, Some(false), Some(true)] {
                let row = DirectVideo { asked, standing: Standing::Ready }.row_on(false, choice, true);
                assert!(row.locked && row.on == on, "{row:?}");
                let note = row.note.expect("said");
                assert!(note.contains(word) && note.contains("GHOST_TV_VIDEO_BACKEND"), "{note}");
            }
        }
        let row = DirectVideo { asked: Asked::Native, standing: Standing::Unusable(Unusable::NotWayland) }.row_on(false, None, true);
        assert!(row.note.is_some_and(|note| note.contains("GHOST_TV_VIDEO_BACKEND") && note.contains("Wayland session")), "asked for, and still not possible");
    }

    #[test]
    fn where_it_can_t_be_used_the_row_says_why_while_it_s_on() {
        for windows in [false, true] {
            for reason in ALL {
                let session = standing(Standing::Unusable(reason));
                let row = session.row_on(windows, Some(true), false);
                assert!(row.on && !row.locked, "{reason:?}");
                let note = row.note.expect("said");
                assert!(note.starts_with("Using the standard method: "), "{note}");
                assert_eq!(row.restart, note.ends_with(RESTART), "{note}");
                assert_eq!(session.row_on(windows, Some(false), true).note, None, "off is what they asked for");
            }
            let failed = standing(Standing::Unusable(Unusable::Failed)).row_on(windows, None, true);
            assert_eq!(failed.restart, !windows, "Windows tries again without one");
        }
    }

    #[test]
    fn a_picture_that_stopped_with_it_is_said_even_once_it_s_turned_off() {
        for choice in [None, Some(false), Some(true)] {
            let row = standing(Standing::Unusable(Unusable::Stuck)).row_on(true, choice, false);
            assert_eq!((row.note.as_deref(), row.restart), (Some(STUCK), true), "{choice:?}");
        }
    }

    #[test]
    fn with_videos_in_mpv_s_own_window_the_row_doesn_t_claim_a_method() {
        let row = standing(Standing::OwnWindow).row_on(true, Some(true), false);
        assert!(!row.restart && row.note.is_some_and(|note| note.contains("mpv's own window") && !note.contains("method")));
        assert_eq!(standing(Standing::OwnWindow).row_on(true, None, false).note, None, "nobody asked for it");
    }

    #[test]
    fn where_it_stands_in_order() {
        use super::standing as stands;
        assert_eq!(stands(false, false, None, Some(None)), Standing::Ready);
        assert_eq!(stands(false, false, None, None), Standing::NeedsRestart, "the window opened without it");
        assert_eq!(stands(true, false, None, Some(None)), Standing::Guarded);
        assert_eq!(stands(false, false, Some(Unusable::NotWayland), None), Standing::Unusable(Unusable::NotWayland));
        assert_eq!(stands(false, false, None, Some(Some(Unusable::Hung))), Standing::Unusable(Unusable::Hung), "a start that hung");
        for native in [None, Some(None), Some(Some(Unusable::Hung))] {
            assert_eq!(stands(true, true, None, native), Standing::OwnWindow, "no player here, whatever else");
        }
    }

    #[test]
    fn only_a_start_that_happens_now_is_counted() {
        assert!(starts_now(true, true, None) && starts_now(true, true, Some(Unusable::Failed)));
        assert!(!starts_now(false, true, None), "turned off");
        assert!(!starts_now(true, false, None), "Linux's renderer goes on");
        for lasting in [Unusable::Window, Unusable::Hung, Unusable::Stuck] {
            assert!(!starts_now(true, true, Some(lasting)), "a hung start stays counted: {lasting:?}");
        }
    }

    #[test]
    fn the_guard_turns_the_switch_off_and_turning_it_on_is_a_fresh_try() {
        let guarded = standing(Standing::Guarded);
        for windows in [false, true] {
            let row = guarded.row_on(windows, None, true);
            assert!(!row.on && !row.locked && !row.restart);
            assert!(row.note.is_some_and(|note| note.contains("Turn it on to try again")));
        }
        let windows = guarded.turned_on(true).row_on(true, Some(true), false);
        assert_eq!((windows.on, windows.note, windows.restart), (true, None, false), "at once on Windows");
        let linux = guarded.turned_on(false).row_on(false, Some(true), true);
        assert!(linux.on && linux.restart && linux.note.is_some(), "after a restart on Linux");
    }

    #[test]
    fn a_window_that_opened_without_it_needs_a_restart_only_once_it_s_turned_on() {
        let session = standing(Standing::NeedsRestart);
        let off = session.row_on(false, Some(false), true);
        assert_eq!((off.on, off.note, off.restart), (false, None, false));
        let on = session.row_on(false, Some(true), true);
        assert!(on.on && on.restart && on.note.is_some_and(|note| note.starts_with("Restart ghost-tv")));
    }

    #[test]
    fn pressing_the_switch_keeps_the_choice_and_a_locked_one_stays() {
        let mut s = App::new();
        assert_eq!(s.settings.direct_video, None, "not chosen until pressed");
        let before = row(&s).on;
        toggle(&mut s);
        assert_eq!(s.settings.direct_video, Some(!before));
        toggle(&mut s);
        assert_eq!(s.settings.direct_video, Some(before), "chosen, even if it's the default again");
        s.direct_video.standing = Standing::Guarded;
        s.settings.direct_video = Some(true);
        assert!(!row(&s).on);
        toggle(&mut s);
        assert!(row(&s).on, "turned on again");
        s.direct_video.asked = Asked::Offscreen;
        toggle_from_palette(&mut s);
        assert_eq!(s.settings.direct_video, Some(true), "locked");
        assert!(s.toast.is_some_and(|(words, _)| words.contains("GHOST_TV_VIDEO_BACKEND")), "and says why");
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
