//! When frames show, and which of them are drawn under a frame-rate cap ([`crate::Player::set_max_fps`]).
#![forbid(unsafe_code)]

/// A frame's display time in microseconds. render.h says `target_time` is in `mpv_get_time_us`
/// units, but mpv 0.37 and later (whose clock went to nanoseconds) give nanoseconds; a time
/// within a minute of `now_us` is microseconds, anything else nanoseconds.
pub(crate) fn in_micros(target: i64, now_us: i64) -> i64 {
    if (target - now_us).abs() < 60_000_000 { target } else { target / 1000 }
}

/// Whether a frame showing at `shows_at` is drawn under a cap of `fps`, the last one drawn
/// having shown at `last`. Frames come at the video's own rate: one at least three quarters of
/// the cap's interval after the last is drawn, so a 60 fps video shows every other frame at a
/// 30 cap while a 30 fps one, its frames a little early or late, keeps them all. A frame mpv
/// can't place in time (a redraw) is always drawn, as is one earlier than the last (a seek).
pub(crate) fn paced_frame_shows(fps: u32, last: Option<i64>, shows_at: Option<i64>) -> bool {
    let (Some(last), Some(at)) = (last, shows_at) else { return true };
    let interval = 1_000_000 / i64::from(fps.max(1));
    at < last || at - last >= interval * 3 / 4
}
