//! One renderer taking over from another in the middle of things, seen from mpv's events. Until the new one is
//! there mpv has no video track (`set vid no`, `set vid auto`), and a file without audio then reads as at its end,
//! or, while it's still loading, as having nothing to play.

use std::ffi::CStr;
use std::ptr;
use std::sync::Mutex;

use crate::ffi::*;
use crate::gl::from_cstr;
use crate::{Phase, Shared, error_string, lock};

/// The reply id of the command that selects mpv's video track again.
const VIDEO_BACK: u64 = 1;

#[derive(Default)]
pub(crate) struct Swap(Mutex<State>);

#[derive(Default)]
struct State {
    /// Between dropping the video track and mpv having it back.
    on: bool,
    /// The file now loading may have been looked at while there was no video track.
    broken: bool,
    /// It failed for that, and is loaded again once the swap is over.
    again: bool,
    /// The last `loadfile`, as it was given.
    load: Option<Vec<String>>,
}

/// What to do about a file that ended with an error.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Real,
    /// The swap's doing: this loads it again, now or, when None, once the swap is over.
    Again(Option<Vec<String>>),
}

impl Swap {
    /// Remembers a file, and forgets it when playback is stopped.
    pub(crate) fn command(&self, args: &[&str]) {
        let mut state = lock(&self.0);
        match args.first() {
            Some(&"loadfile") => (state.load, state.again) = (Some(args.iter().map(|&arg| arg.to_owned()).collect()), false),
            Some(&"stop") => (state.load, state.again) = (None, false),
            _ => {}
        }
    }

    pub(crate) fn begin(&self, loading: bool) {
        let mut state = lock(&self.0);
        state.on = true;
        state.broken |= loading;
    }

    /// mpv has the video track again. The file to load again, if there is one.
    pub(crate) fn end(&self) -> Option<Vec<String>> {
        let mut state = lock(&self.0);
        state.on = false;
        if std::mem::take(&mut state.again) { state.load.clone() } else { None }
    }

    pub(crate) fn on(&self) -> bool {
        lock(&self.0).on
    }

    pub(crate) fn file_started(&self) {
        let mut state = lock(&self.0);
        state.broken = state.on;
    }

    pub(crate) fn file_loaded(&self) {
        lock(&self.0).broken = false;
    }

    pub(crate) fn file_failed(&self) -> Failure {
        let mut state = lock(&self.0);
        // A pipe was read and closed by mpv: there's nothing left to load again.
        let gone = state.load.as_ref().is_none_or(|args| args.get(1).is_some_and(|url| url.starts_with("fdclose://")));
        if !std::mem::take(&mut state.broken) || gone {
            return Failure::Real;
        }
        if state.on {
            state.again = true;
            return Failure::Again(None);
        }
        Failure::Again(state.load.clone())
    }
}

/// For the event thread, before it locks `status`. True: the swap explains this event, which means nothing else.
pub(crate) fn on_event(shared: &Shared, event: &mpv_event) -> bool {
    let swap = &shared.swap;
    match event.event_id {
        MPV_EVENT_START_FILE => swap.file_started(),
        MPV_EVENT_FILE_LOADED => swap.file_loaded(),
        MPV_EVENT_PROPERTY_CHANGE if swap.on() => {
            // SAFETY: PROPERTY_CHANGE carries an mpv_event_property.
            let property = unsafe { &*(event.data as *const mpv_event_property) };
            return from_cstr(property.name) == "eof-reached";
        }
        MPV_EVENT_END_FILE => {
            // SAFETY: END_FILE carries an mpv_event_end_file.
            let end = unsafe { &*(event.data as *const mpv_event_end_file) };
            if end.reason != MPV_END_FILE_REASON_ERROR {
                return false;
            }
            let Failure::Again(load) = swap.file_failed() else { return false };
            lock(&shared.status).phase = Phase::Loading;
            if let Some(load) = load {
                reload(shared, &load);
            }
            return true;
        }
        MPV_EVENT_COMMAND_REPLY if event.reply_userdata == VIDEO_BACK => match swap.end() {
            Some(load) => reload(shared, &load),
            None => ask_for_the_end(shared),
        },
        _ => {}
    }
    false
}

/// Loads a file again that failed because it had no renderer.
fn reload(shared: &Shared, load: &[String]) {
    let args: Vec<&str> = load.iter().map(String::as_str).collect();
    if let Err(why) = shared.command(&args) {
        lock(&shared.status).phase = Phase::Failed(why);
        (shared.notify)();
    }
}

/// An end reported during the swap was dropped and isn't sent again.
fn ask_for_the_end(shared: &Shared) {
    // SAFETY: a live handle and a NUL-terminated name; a returned string is read, then freed with mpv_free.
    let ended = unsafe {
        let value = mpv_get_property_string(shared.mpv.0, c"eof-reached".as_ptr());
        let ended = !value.is_null() && CStr::from_ptr(value) == c"yes";
        if !value.is_null() {
            mpv_free(value.cast());
        }
        ended
    };
    if ended {
        lock(&shared.status).phase = Phase::Ended;
        (shared.notify)();
    }
}

/// Selects mpv's video track (`no` or `auto`). Queued, not waited for: a render thread must not wait for
/// mpv's core (render.h).
fn set_video(shared: &Shared, track: &CStr, reply: u64) {
    let mut args = [c"set".as_ptr(), c"vid".as_ptr(), track.as_ptr(), ptr::null()];
    // SAFETY: a live handle and a NULL-terminated array of NUL-terminated strings, which mpv copies
    // before returning.
    let rc = unsafe { mpv_command_async(shared.mpv.0, reply, args.as_mut_ptr()) };
    if rc < 0 {
        // No reply will come to end the swap.
        shared.swap.end();
        eprintln!("mpv-surface: mpv didn't take `set vid {}`: {}", track.to_string_lossy(), error_string(rc));
    }
}

/// Before the old renderer goes: with no video track selected, freeing it can't end a file that has no audio.
pub(crate) fn begin(shared: &Shared) {
    let loading = lock(&shared.status).phase == Phase::Loading;
    shared.swap.begin(loading);
    set_video(shared, c"no", 0);
}

/// Once the new renderer is there. The swap is over when mpv answers.
pub(crate) fn finish(shared: &Shared) {
    set_video(shared, c"auto", VIDEO_BACK);
}

#[cfg(test)]
mod tests {
    use super::{Failure, Swap};

    fn loaded(url: &str) -> Option<Vec<String>> {
        Some(vec!["loadfile".to_owned(), url.to_owned()])
    }

    #[test]
    fn a_file_that_failed_for_want_of_a_renderer_is_loaded_again_after_the_swap() {
        let swap = Swap::default();
        swap.command(&["loadfile", "a"]);
        swap.file_started();
        swap.begin(true);
        assert_eq!(swap.file_failed(), Failure::Again(None), "not before mpv has a video track");
        assert_eq!(swap.end(), loaded("a"));
        swap.file_started();
        assert_eq!(swap.file_failed(), Failure::Real, "it had one this time");
        assert_eq!(swap.end(), None);
    }

    #[test]
    fn a_failure_told_after_the_swap_is_still_the_swap_s() {
        let swap = Swap::default();
        swap.begin(false);
        swap.command(&["loadfile", "a"]);
        swap.file_started();
        assert_eq!(swap.end(), None);
        assert_eq!(swap.file_failed(), Failure::Again(loaded("a")));
        assert_eq!(swap.file_failed(), Failure::Real, "once");
    }

    #[test]
    fn a_loaded_file_a_stopped_one_and_a_pipe_are_not_loaded_again() {
        let swap = Swap::default();
        swap.command(&["loadfile", "a"]);
        swap.file_started();
        swap.file_loaded();
        swap.begin(false);
        assert_eq!(swap.file_failed(), Failure::Real, "it was playing");
        swap.end();

        swap.command(&["loadfile", "a"]);
        swap.file_started();
        swap.begin(true);
        assert_eq!(swap.file_failed(), Failure::Again(None));
        swap.command(&["stop"]);
        assert_eq!(swap.end(), None);

        swap.command(&["loadfile", "fdclose://5"]);
        swap.begin(false);
        swap.file_started();
        assert_eq!(swap.file_failed(), Failure::Real);
    }

    #[test]
    fn another_file_asked_for_meanwhile_is_the_one_that_counts() {
        let swap = Swap::default();
        swap.command(&["loadfile", "a"]);
        swap.file_started();
        swap.begin(true);
        assert_eq!(swap.file_failed(), Failure::Again(None));
        swap.command(&["loadfile", "b"]);
        assert_eq!(swap.end(), None, "mpv has b already");
    }
}