//! One renderer taking over from another in the middle of things, seen from mpv's events. Until the new one is
//! there mpv has no video track (`set vid no`, `set vid auto`), and a file without audio then reads as at its end,
//! or, while it's still loading, as having nothing to play.
//!
//! Two locks, never held together by the render thread, which takes only the first: [`Swap`]'s state, held for no
//! call and with no other lock taken under it, and the last `loadfile`, held while mpv takes one or a `stop`, so that loading a file again can't
//! overtake what the user asked for since.

use std::ffi::CStr;
use std::ptr;
use std::sync::Mutex;

use crate::ffi::*;
use crate::gl::from_cstr;
use crate::{Phase, Shared, cstr, error_string, lock};

#[derive(Default)]
pub(crate) struct Swap {
    state: Mutex<State>,
    /// The last file asked for, unless playback was stopped since.
    load: Mutex<Option<Load>>,
}

#[derive(Default)]
struct State {
    /// The swap under way, by number: mpv's answer to an earlier one doesn't end it.
    on: Option<u64>,
    count: u64,
    /// The file now loading may have been looked at while there was no video track.
    broken: bool,
    /// The file that failed for that, to load again once the swap is over.
    again: Option<i64>,
}

/// A `loadfile`, as it was given, and the playlist entry mpv made of it (they count from 1).
#[derive(Clone)]
struct Load {
    entry: i64,
    args: Vec<String>,
}

/// What an error at the end of a file means.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Real,
    /// The swap's doing: to load again now.
    Now,
    /// The same, once the swap is over.
    Later,
}

impl State {
    fn begin(&mut self, loading: bool) {
        self.count += 1;
        self.on = Some(self.count);
        self.broken |= loading;
    }

    /// mpv has the video track again for swap `number`: whether that ended the swap, and the file to load again.
    fn end(&mut self, number: u64) -> (bool, Option<i64>) {
        if self.on != Some(number) {
            return (false, None);
        }
        self.on = None;
        (true, self.again.take())
    }

    /// No renderer will come. The file that was waiting for one, if there is one.
    fn give_up(&mut self) -> Option<i64> {
        (self.on, self.broken) = (None, false);
        self.again.take()
    }

    fn started(&mut self) {
        self.broken = self.on.is_some();
    }

    fn failed(&mut self, entry: i64) -> Failure {
        if !std::mem::take(&mut self.broken) {
            return Failure::Real;
        }
        if self.on.is_some() {
            self.again = Some(entry);
            return Failure::Later;
        }
        Failure::Now
    }
}

impl Load {
    /// Whether this is the file of `entry` and there's something left to load: mpv reads and closes a pipe.
    fn again(&self, entry: i64) -> bool {
        self.entry == entry && !self.args.get(1).is_some_and(|url| url.starts_with("fdclose://"))
    }
}

/// [`crate::Player::command`]: remembers the file it loads, and forgets it on `stop`.
pub(crate) fn command(shared: &Shared, args: &[&str]) -> Result<(), String> {
    match args.first() {
        Some(&"loadfile") => load(shared, &mut lock(&shared.swap.load), args),
        Some(&"stop") => {
            let mut last = lock(&shared.swap.load);
            *last = None;
            shared.command(args)
        }
        _ => shared.command(args),
    }
}

/// Loads a file and keeps it in `last`, whose lock the caller holds.
fn load(shared: &Shared, last: &mut Option<Load>, args: &[&str]) -> Result<(), String> {
    let owned: Vec<_> = args.iter().map(|a| cstr(a)).collect();
    let mut ptrs: Vec<_> = owned.iter().map(|a| a.as_ptr()).chain([ptr::null()]).collect();
    let mut result = mpv_node { u: mpv_node_u { int64: 0 }, format: MPV_FORMAT_NONE };
    // SAFETY: a live handle, a NULL-terminated array of NUL-terminated strings that outlive the call, and a node
    // mpv fills in, freed below.
    let rc = unsafe { mpv_command_ret(shared.mpv.0, ptrs.as_mut_ptr(), &mut result) };
    if rc < 0 {
        return Err(format!("mpv loadfile: {}", error_string(rc)));
    }
    *last = Some(Load { entry: entry(&result).unwrap_or(0), args: args.iter().map(|&arg| arg.to_owned()).collect() });
    // SAFETY: the node mpv filled in, freed once and not read again.
    unsafe { mpv_free_node_contents(&mut result) };
    Ok(())
}

/// The `playlist_entry_id` in `loadfile`'s answer.
fn entry(answer: &mpv_node) -> Option<i64> {
    if answer.format != MPV_FORMAT_NODE_MAP {
        return None;
    }
    // SAFETY: a map node holds a list of `num` values with as many NUL-terminated keys, all mpv's until it's freed.
    unsafe {
        let list = answer.u.list.as_ref()?;
        (0..usize::try_from(list.num).ok()?).find_map(|i| {
            let value = &*list.values.add(i);
            (value.format == MPV_FORMAT_INT64 && CStr::from_ptr(*list.keys.add(i)) == c"playlist_entry_id").then_some(value.u.int64)
        })
    }
}

/// For the event thread, before it locks `status`. True: the swap explains this event, which means nothing else.
pub(crate) fn on_event(shared: &Shared, event: &mpv_event) -> bool {
    let state = &shared.swap.state;
    match event.event_id {
        MPV_EVENT_START_FILE => lock(state).started(),
        MPV_EVENT_FILE_LOADED => lock(state).broken = false,
        MPV_EVENT_PROPERTY_CHANGE if lock(state).on.is_some() => {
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
            // Not in the `match`, which would hold the lock through it.
            let failure = lock(state).failed(end.playlist_entry_id);
            return match failure {
                Failure::Real => false,
                Failure::Later => true,
                Failure::Now => load_again(shared, end.playlist_entry_id),
            };
        }
        MPV_EVENT_COMMAND_REPLY if event.reply_userdata != 0 => {
            let (over, again) = lock(state).end(event.reply_userdata);
            // The render thread may be waiting for this to change renderers again ([`under_way`]).
            drop(lock(&shared.ctl));
            shared.wake.notify_all();
            match again {
                Some(entry) => {
                    if !load_again(shared, entry) {
                        fail(shared, "it couldn't be loaded while the renderer was changing".into());
                    }
                }
                None if over => ask_for_the_end(shared),
                None => {}
            }
        }
        _ => {}
    }
    false
}

/// Loads the file of `entry` again. False: there's nothing to load it from any more. True also when another file
/// was asked for since, or none: then its failure is nobody's concern.
fn load_again(shared: &Shared, entry: i64) -> bool {
    // Held while mpv takes the command, so a file or a stop the user asks for comes after it.
    let mut last = lock(&shared.swap.load);
    let Some(load) = last.clone() else {
        // Stopped, which mpv would have said had the file not failed first.
        lock(&shared.status).phase = Phase::Idle;
        (shared.notify)();
        return true;
    };
    // An answer without an entry (0): there's no telling whose failure this is.
    if load.entry != entry && load.entry != 0 {
        return true;
    }
    if !load.again(entry) {
        return false;
    }
    let args: Vec<&str> = load.args.iter().map(String::as_str).collect();
    if let Err(why) = self::load(shared, &mut last, &args) {
        fail(shared, why);
    }
    true
}

fn fail(shared: &Shared, why: String) {
    lock(&shared.status).phase = Phase::Failed(why);
    (shared.notify)();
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
fn set_video(shared: &Shared, track: &CStr, reply: u64) -> Result<(), String> {
    let mut args = [c"set".as_ptr(), c"vid".as_ptr(), track.as_ptr(), ptr::null()];
    // SAFETY: a live handle and a NULL-terminated array of NUL-terminated strings, which mpv copies
    // before returning.
    let rc = unsafe { mpv_command_async(shared.mpv.0, reply, args.as_mut_ptr()) };
    if rc < 0 { Err(format!("mpv didn't take `set vid {}`: {}", track.to_string_lossy(), error_string(rc))) } else { Ok(()) }
}

/// mpv hasn't taken up the renderer that draws now. One freed before that takes the video with it: mpv finds
/// nothing to show it on, which ends a file that has no audio.
pub(crate) fn under_way(shared: &Shared) -> bool {
    lock(&shared.swap.state).on.is_some()
}

/// Before the old renderer goes: with no video track selected, freeing it can't end a file that has no audio.
pub(crate) fn begin(shared: &Shared) {
    let loading = lock(&shared.status).phase == Phase::Loading;
    lock(&shared.swap.state).begin(loading);
    if let Err(why) = set_video(shared, c"no", 0) {
        eprintln!("mpv-surface: {why}");
    }
}

/// Once the new renderer is there. The swap is over when mpv answers.
pub(crate) fn finish(shared: &Shared) {
    let Some(number) = lock(&shared.swap.state).on else { return };
    if let Err(why) = set_video(shared, c"auto", number) {
        // No answer will come.
        give_up(shared, why);
    }
}

/// No new renderer comes, for `why`. From here on ends and failures are real again.
pub(crate) fn give_up(shared: &Shared, why: String) {
    lock(&shared.swap.state).give_up();
    fail(shared, why);
}

#[cfg(test)]
mod tests {
    use super::{Failure, Load, State};

    #[test]
    fn a_file_that_failed_for_want_of_a_renderer_waits_for_the_swap_to_end() {
        let mut swap = State::default();
        swap.started();
        swap.begin(true);
        assert_eq!(swap.failed(7), Failure::Later);
        assert_eq!(swap.end(1), (true, Some(7)));
        swap.started();
        assert_eq!(swap.failed(8), Failure::Real, "it had one this time");
    }

    #[test]
    fn a_failure_told_after_the_swap_is_still_the_swap_s() {
        let mut swap = State::default();
        swap.begin(false);
        swap.started();
        assert_eq!(swap.end(1), (true, None));
        assert_eq!(swap.failed(7), Failure::Now);
        assert_eq!(swap.failed(7), Failure::Real, "once");
    }

    #[test]
    fn a_file_that_was_playing_failed_by_itself() {
        let mut swap = State::default();
        swap.started();
        swap.broken = false;
        swap.begin(false);
        assert_eq!(swap.failed(7), Failure::Real);
    }

    #[test]
    fn an_earlier_swap_s_answer_doesnt_end_this_one() {
        let mut swap = State::default();
        swap.begin(true);
        assert_eq!(swap.failed(7), Failure::Later);
        swap.begin(false);
        assert_eq!(swap.end(1), (false, None));
        assert!(swap.on.is_some());
        assert_eq!(swap.end(2), (true, Some(7)));
        assert_eq!(swap.end(2), (false, None));
    }

    #[test]
    fn giving_up_makes_ends_and_failures_real_again() {
        let mut swap = State::default();
        swap.begin(true);
        assert_eq!(swap.failed(7), Failure::Later);
        assert_eq!(swap.give_up(), Some(7));
        swap.started();
        assert!(swap.on.is_none());
        assert_eq!(swap.failed(8), Failure::Real);
        assert_eq!(swap.end(1), (false, None), "an answer that still comes");
    }

    #[test]
    fn only_the_last_file_asked_for_is_loaded_again_and_never_a_pipe() {
        let load = |url: &str| Load { entry: 7, args: vec!["loadfile".to_owned(), url.to_owned()] };
        assert!(load("https://example.com/a").again(7));
        assert!(!load("https://example.com/a").again(6));
        assert!(!load("fdclose://5").again(7));
    }
}