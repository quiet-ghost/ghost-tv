//! The render thread's frames on a target under the window ([`Presenter`]): mpv draws into it, and each frame
//! is swapped in when it's due.

use std::time::{Duration, Instant};

use super::{Moment, Native, Place};
use crate::ffi::*;
use crate::{Shared, lock, ms, next_frame_time};

/// A display time further ahead than this (microseconds) isn't waited for.
const LONGEST_WAIT_US: i64 = 200_000;
/// The frame after which the backend says it's in use: by then mpv knows its decoder.
const LOG_AFTER: u32 = 30;

/// What a [`Presenter`] draws into. Stays on the render thread.
pub(crate) trait Target {
    /// What it is, for the line that says native is in use.
    const SURFACE: &'static str;
    /// Sizes it to `place`, from the next swap.
    fn fit(&mut self, place: Place) -> Result<(), String>;
    /// mpv draws its picture for `place` into it, without waiting for the time it's due.
    fn render(&mut self, rctx: *mut mpv_render_context, place: Place) -> Result<(), String>;
    /// Shows what was rendered. Never waits for the compositor.
    fn swap(&mut self) -> Result<(), String>;
}

/// Frames on a target under the window.
pub(crate) struct Presenter<T> {
    pub(super) native: Native,
    pub(super) target: T,
    /// The place of the frame on the target, while frames go there.
    shown: Option<Place>,
    swapped: u32,
}

impl<T: Target> Presenter<T> {
    pub(crate) fn new(native: Native, target: T) -> Self {
        Self { native, target, shown: None, swapped: 0 }
    }

    pub(crate) fn shown(&self) -> Option<Place> {
        self.shown
    }

    /// Native was turned on again: the app hears once more when it's in use.
    #[cfg(windows)]
    pub(super) fn count_again(&mut self) {
        self.swapped = 0;
    }

    /// Frames go to Rune from here on.
    pub(crate) fn rest(&mut self) {
        self.shown = None;
    }

    /// Renders mpv's picture at `place` and shows it when it's due. `fresh`: mpv has a new frame
    /// (its display time is asked before rendering). Nothing is shown if the place changes first.
    pub(crate) fn present(&mut self, shared: &Shared, rctx: *mut mpv_render_context, place: Place, fresh: bool) -> Result<(), String> {
        self.target.fit(place)?;
        let shows_at = if fresh { next_frame_time(rctx, &shared.mpv) } else { None };
        let t0 = Instant::now();
        let [w, h] = place.pixels;
        self.target.render(rctx, place)?;
        let render = t0.elapsed();
        if !wait_to_show(shared, place, shows_at) {
            return Ok(());
        }
        let t1 = Instant::now();
        self.target.swap()?;
        let swap = t1.elapsed();
        {
            let mut stats = lock(&shared.stats);
            stats.frames += 1;
            stats.render_ms.push(ms(render));
            stats.readback_ms.push(ms(swap));
            stats.size = place.pixels;
            stats.zero_copy = true;
            stats.native = true;
        }
        self.swapped = self.swapped.saturating_add(1);
        if self.swapped == LOG_AFTER {
            // Once: another device's frames are nothing new.
            if self.native.tell(Moment::Shown) && self.native.announces() {
                let hwdec = lock(&shared.status).hwdec.clone();
                let decoder = match hwdec.as_str() {
                    "" | "no" => "software",
                    name => name,
                };
                eprintln!("mpv-surface: video backend in use: native (libmpv draws into {}; decoder {decoder}), {w}x{h}", T::SURFACE);
            }
        }
        let moved = self.shown.replace(place) != Some(place);
        self.native.presented(place);
        if moved {
            (shared.notify)();
        }
        Ok(())
    }
}

/// Waits until `shows_at` (`mpv_get_time_us` microseconds). False, at once, when the player
/// quits or the picture is wanted somewhere else.
fn wait_to_show(shared: &Shared, place: Place, shows_at: Option<i64>) -> bool {
    // SAFETY: a live handle.
    let now_us = unsafe { mpv_get_time_us(shared.mpv.0) };
    let ahead = shows_at.map(|at| at - now_us).filter(|ahead| (0..=LONGEST_WAIT_US).contains(ahead));
    let until = Instant::now() + Duration::from_micros(ahead.unwrap_or(0) as u64);
    let mut ctl = lock(&shared.ctl);
    loop {
        if ctl.quit || ctl.native != Some(place) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        ctl = shared.wake.wait_timeout(ctl, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}
