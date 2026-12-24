//! Where the video's surface goes, and whether it shows: pure geometry and the phase machine that
//! `punch` drives. The surface only shows while the video's place holds still; the rest of the time
//! the window draws the frames.
#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

/// How long a place holds still before the surface is asked for.
const SETTLE: Duration = Duration::from_millis(150);
/// How long an asked surface may take to show before this place is left alone.
const GIVE_UP: Duration = Duration::from_secs(1);
/// How long the surface follows a moving element while no drawn frame arrives.
const LEAVE: Duration = Duration::from_millis(250);
/// A box smaller than this either way (device pixels) isn't worth a surface.
const SMALLEST: f32 = 16.0;
/// Float noise allowed when snapping an edge, so one on a boundary doesn't grow a whole step.
const NOISE: f32 = 1e-3;

/// Where the video's surface goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// Its box in the window's surface coordinates (points): x, y, width, height.
    pub points: [i32; 4],
    /// What mpv renders: that box in device pixels.
    pub pixels: [u32; 2],
}

impl Place {
    /// The smallest box of whole points covering `rect` (device pixels) whose edges also fall on whole device pixels at `scale`,
    /// clamped to the window. None when `rect` is empty, not finite, under 16 px either way, or outside `window` (device pixels).
    pub(crate) fn cover(rect: [f32; 4], scale: f32, window: [u32; 2]) -> Option<Self> {
        if !scale.is_finite() || scale <= 0.0 || rect.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let [x, y, w, h] = rect;
        if w < SMALLEST || h < SMALLEST || x < -0.5 || y < -0.5 || x + w > window[0] as f32 + 0.5 || y + h > window[1] as f32 + 0.5 {
            return None;
        }
        // The fewest points that make whole device pixels, where a few do.
        let step = (1..=4).find(|&k| (k as f32 * scale - (k as f32 * scale).round()).abs() < NOISE).unwrap_or(1);
        let size = window_points(scale, window);
        let span = |from: f32, to: f32, limit: i32| {
            let unit = step as f32 * scale;
            let start = ((from / unit + NOISE).floor() as i32 * step).max(0);
            let end = ((to / unit - NOISE).ceil() as i32 * step).min(limit);
            (end > start).then_some((start, end - start))
        };
        let (left, width) = span(x, x + w, size[0])?;
        let (top, height) = span(y, y + h, size[1])?;
        let pixels = [(width as f32 * scale).round() as u32, (height as f32 * scale).round() as u32];
        Some(Self { points: [left, top, width, height], pixels })
    }
}

/// The window's size in points: its buffer is that many points, scaled and rounded.
pub(super) fn window_points(scale: f32, window: [u32; 2]) -> [i32; 2] {
    window.map(|v| (v as f32 / scale).round() as i32)
}

/// A place and exactly where the element was drawn: equal two frames running means it held still.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    pub place: Place,
    pub rect: [f32; 4],
    pub radii: [f32; 4],
}

/// What one frame saw.
pub(super) struct Seen {
    /// The player element is on screen and has a picture to show.
    pub picture: bool,
    /// Where it could go on the surface; None while it can't (partly outside the window, inside an isolated layer, two players on screen, backend unusable).
    pub spot: Option<Spot>,
    /// What the surface shows now, as the render thread last said (reset by every ask).
    pub shown: Option<Place>,
    /// Frames handed to Rune so far.
    pub drawn: u64,
}

/// Where the render thread is asked to put frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ask {
    Native(Place),
    Drawn,
}

/// What one frame does.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Step {
    pub ask: Option<Ask>,
    /// Clear the video's place out of the window, showing what is under it.
    pub punch: bool,
    /// Another frame is needed even if nothing else changes.
    pub again: bool,
}

/// Who shows the video.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Phase {
    /// The window draws the frames.
    #[default]
    Drawn,
    /// Drawn, waiting for the place to hold still.
    Settling { spot: Spot, since: Instant },
    /// The surface is asked for and has no picture yet.
    Placing { spot: Spot, since: Instant },
    /// The surface shows the video through the window.
    Native { spot: Spot },
    /// The place moved: the surface follows it until a drawn frame arrives.
    Leaving { place: Place, after: u64, since: Instant },
    /// The surface never showed here; not asked again until the place changes.
    Refused { spot: Spot },
}

#[derive(Default)]
pub(super) struct Machine {
    phase: Phase,
}

impl Machine {
    pub(super) fn phase(&self) -> Phase {
        self.phase
    }

    pub(super) fn name(&self) -> &'static str {
        match self.phase {
            Phase::Drawn => "drawn",
            Phase::Settling { .. } => "settling",
            Phase::Placing { .. } => "placing",
            Phase::Native { .. } => "native",
            Phase::Leaving { .. } => "leaving",
            Phase::Refused { .. } => "refused",
        }
    }

    /// One frame: moves the phase on and says what the frame does.
    pub(super) fn step(&mut self, seen: &Seen, now: Instant) -> Step {
        let spot = seen.spot.filter(|_| seen.picture);
        match self.phase {
            Phase::Drawn => self.settle(spot, now),
            Phase::Settling { spot: held, since } => match spot {
                Some(spot) if spot != held => self.settle(Some(spot), now),
                Some(spot) if now.saturating_duration_since(since) >= SETTLE => {
                    self.phase = Phase::Placing { spot, since: now };
                    Step { ask: Some(Ask::Native(spot.place)), punch: false, again: true }
                }
                Some(_) => Step { again: true, ..Step::default() },
                None => self.settle(None, now),
            },
            Phase::Placing { spot: held, since } => {
                if spot != Some(held) {
                    Step { ask: Some(Ask::Drawn), ..self.settle(spot, now) }
                } else if seen.shown == Some(held.place) {
                    self.phase = Phase::Native { spot: held };
                    Step { punch: true, ..Step::default() }
                } else if now.saturating_duration_since(since) >= GIVE_UP {
                    self.phase = Phase::Refused { spot: held };
                    Step { ask: Some(Ask::Drawn), ..Step::default() }
                } else {
                    Step { again: true, ..Step::default() }
                }
            }
            Phase::Native { spot: held } => {
                let same = seen.spot == Some(held);
                if seen.picture && same && seen.shown == Some(held.place) {
                    Step { punch: true, ..Step::default() }
                } else if !seen.picture || same {
                    // No picture, or the surface lost it where it is: the window takes over at once.
                    self.phase = Phase::Drawn;
                    Step { ask: Some(Ask::Drawn), ..Step::default() }
                } else {
                    self.phase = Phase::Leaving { place: held.place, after: seen.drawn, since: now };
                    Step { ask: Some(Ask::Drawn), punch: true, again: true }
                }
            }
            Phase::Leaving { after, since, .. } => {
                if !seen.picture || seen.drawn > after || now.saturating_duration_since(since) >= LEAVE {
                    self.settle(spot, now)
                } else {
                    Step { ask: None, punch: true, again: true }
                }
            }
            Phase::Refused { spot: held } => {
                if seen.spot == Some(held) {
                    return Step::default();
                }
                // One more frame, so a place that came to rest on this one still settles.
                self.phase = Phase::Drawn;
                Step { again: spot.is_some(), ..Step::default() }
            }
        }
    }

    /// Drawn, and on the way to the surface when there is somewhere to go.
    fn settle(&mut self, spot: Option<Spot>, now: Instant) -> Step {
        self.phase = spot.map_or(Phase::Drawn, |spot| Phase::Settling { spot, since: now });
        Step { again: spot.is_some(), ..Step::default() }
    }
}

/// While leaving, the old-sized surface follows the element: (video top-left, hole box), in points. The hole is the covering box of
/// `rect` clipped to the window (at least 1x1, as a surface can't be empty); the video's top-left follows it but is clamped so the
/// video stays inside the window. No top-left when the video is wider or taller than the window, as nothing clips a subsurface.
pub(super) fn follow(place: Place, rect: [f32; 4], scale: f32, window: [u32; 2]) -> (Option<[i32; 2]>, [i32; 4]) {
    let size = window_points(scale, window);
    let [x, y, w, h] = rect;
    let axis = |from: f32, length: f32, video: i32, limit: i32| {
        let start = (from / scale + NOISE).floor() as i32;
        let end = ((from + length) / scale - NOISE).ceil() as i32;
        let low = start.clamp(0, (limit - 1).max(0));
        let high = end.clamp(low + 1, limit.max(low + 1));
        (start.clamp(0, (limit - video).max(0)), low, high - low)
    };
    let (video_x, hole_x, hole_w) = axis(x, w, place.points[2], size[0]);
    let (video_y, hole_y, hole_h) = axis(y, h, place.points[3], size[1]);
    let fits = place.points[2] <= size[0] && place.points[3] <= size[1];
    (fits.then_some([video_x, video_y]), [hole_x, hole_y, hole_w, hole_h])
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: [u32; 2] = [1280, 720];
    const RECT: [f32; 4] = [100.0, 50.0, 640.0, 360.0];

    fn covered(rect: [f32; 4], scale: f32) -> ([i32; 4], [u32; 2]) {
        let place = Place::cover(rect, scale, [2000, 2000]).unwrap();
        (place.points, place.pixels)
    }

    fn spot(x: f32) -> Spot {
        let rect = [x, RECT[1], RECT[2], RECT[3]];
        Spot { place: Place::cover(rect, 1.0, WINDOW).unwrap(), rect, radii: [8.0; 4] }
    }

    fn seen(spot: Option<Spot>) -> Seen {
        Seen { picture: true, spot, shown: None, drawn: 0 }
    }

    fn showing(spot: Spot) -> Seen {
        Seen { shown: Some(spot.place), ..seen(Some(spot)) }
    }

    fn ms(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn placing(start: Instant) -> Machine {
        let mut machine = Machine::default();
        machine.step(&seen(Some(spot(100.0))), start);
        machine.step(&seen(Some(spot(100.0))), ms(start, 150));
        assert_eq!(machine.name(), "placing");
        machine
    }

    fn native(start: Instant) -> Machine {
        let mut machine = placing(start);
        machine.step(&showing(spot(100.0)), ms(start, 160));
        assert_eq!(machine.name(), "native");
        machine
    }

    fn leaving(start: Instant) -> Machine {
        let mut machine = native(start);
        let moved = Seen { drawn: 7, ..showing(spot(120.0)) };
        assert_eq!(machine.step(&moved, ms(start, 200)), Step { ask: Some(Ask::Drawn), punch: true, again: true });
        assert_eq!(machine.phase(), Phase::Leaving { place: spot(100.0).place, after: 7, since: ms(start, 200) });
        machine
    }

    const IDLE: Step = Step { ask: None, punch: false, again: false };
    const AGAIN: Step = Step { ask: None, punch: false, again: true };

    #[test]
    fn a_box_is_snapped_to_whole_device_pixels_at_each_scale() {
        assert_eq!(covered([10.3, 20.7, 100.0, 50.0], 1.0), ([10, 20, 101, 51], [101, 51]));
        assert_eq!(covered(RECT, 1.25), ([80, 40, 512, 288], [640, 360]));
        assert_eq!(covered([101.0, 52.0, 640.0, 360.0], 1.25), ([80, 40, 516, 292], [645, 365]));
        assert_eq!(covered(RECT, 1.5), ([66, 32, 428, 242], [642, 363]));
        assert_eq!(covered([101.0, 51.0, 641.0, 361.0], 2.0), ([50, 25, 321, 181], [642, 362]));
        // No step up to 4 makes 1.1 whole, so the box is in single points and the pixels are rounded.
        assert_eq!(covered(RECT, 1.1), ([90, 45, 583, 328], [641, 361]));
    }

    #[test]
    fn an_edge_on_a_boundary_does_not_grow_the_box_through_float_noise() {
        let third = 4.0 / 3.0;
        assert_eq!(covered([400.0, 200.0, 800.0, 400.0], third), ([300, 150, 600, 300], [800, 400]));
    }

    #[test]
    fn a_box_is_clamped_to_the_window_it_would_round_past() {
        let place = Place::cover([361.0, 0.0, 640.0, 360.0], 1.25, [1001, 1000]).unwrap();
        assert_eq!((place.points, place.pixels), ([288, 0, 513, 288], [641, 360]));
        let place = Place::cover([-0.4, -0.4, 100.0, 100.0], 1.0, WINDOW).unwrap();
        assert_eq!(place.points, [0, 0, 100, 100]);
        let place = Place::cover([0.0, 0.0, 1280.4, 720.4], 1.0, WINDOW).unwrap();
        assert_eq!(place.points, [0, 0, 1280, 720]);
    }

    #[test]
    fn a_box_outside_the_window_too_small_or_not_a_number_has_no_place() {
        for rect in [
            [-1.0, 0.0, 100.0, 100.0],
            [0.0, -1.0, 100.0, 100.0],
            [1200.0, 0.0, 100.0, 100.0],
            [0.0, 700.0, 100.0, 100.0],
            [0.0, 0.0, 15.9, 100.0],
            [0.0, 0.0, 100.0, 15.9],
            [0.0, 0.0, 0.0, 0.0],
            [f32::NAN, 0.0, 100.0, 100.0],
            [0.0, 0.0, f32::INFINITY, 100.0],
        ] {
            assert_eq!(Place::cover(rect, 1.0, WINDOW), None, "{rect:?}");
        }
        assert_eq!(Place::cover(RECT, 0.0, WINDOW), None);
        assert_eq!(Place::cover(RECT, f32::NAN, WINDOW), None);
        assert!(Place::cover([0.0, 0.0, 16.0, 16.0], 1.0, WINDOW).is_some());
    }

    #[test]
    fn drawn_stays_idle_until_there_is_a_picture_and_a_spot() {
        let now = Instant::now();
        let mut machine = Machine::default();
        assert_eq!(machine.step(&seen(None), now), IDLE);
        assert_eq!(machine.step(&Seen { picture: false, ..seen(Some(spot(100.0))) }, now), IDLE);
        assert_eq!(machine.phase(), Phase::Drawn);
        assert_eq!(machine.step(&seen(Some(spot(100.0))), now), AGAIN);
        assert_eq!(machine.phase(), Phase::Settling { spot: spot(100.0), since: now });
    }

    #[test]
    fn a_place_is_asked_for_once_it_has_held_still() {
        let start = Instant::now();
        let mut machine = Machine::default();
        machine.step(&seen(Some(spot(100.0))), start);
        assert_eq!(machine.step(&seen(Some(spot(100.0))), ms(start, 149)), AGAIN);
        // A move starts the wait over.
        assert_eq!(machine.step(&seen(Some(spot(101.0))), ms(start, 150)), AGAIN);
        assert_eq!(machine.step(&seen(Some(spot(101.0))), ms(start, 299)), AGAIN);
        let asked = machine.step(&seen(Some(spot(101.0))), ms(start, 300));
        assert_eq!(asked, Step { ask: Some(Ask::Native(spot(101.0).place)), punch: false, again: true });
        assert_eq!(machine.name(), "placing");
    }

    #[test]
    fn settling_is_dropped_without_a_picture_or_a_spot() {
        let now = Instant::now();
        for gone in [seen(None), Seen { picture: false, ..seen(Some(spot(100.0))) }] {
            let mut machine = Machine::default();
            machine.step(&seen(Some(spot(100.0))), now);
            assert_eq!(machine.step(&gone, now), IDLE);
            assert_eq!(machine.phase(), Phase::Drawn);
        }
    }

    #[test]
    fn a_shown_picture_is_punched_to_and_then_the_window_idles() {
        let start = Instant::now();
        let mut machine = placing(start);
        assert_eq!(machine.step(&seen(Some(spot(100.0))), ms(start, 155)), AGAIN);
        let punch = Step { ask: None, punch: true, again: false };
        assert_eq!(machine.step(&showing(spot(100.0)), ms(start, 160)), punch);
        assert_eq!(machine.step(&showing(spot(100.0)), ms(start, 60_000)), punch);
        assert_eq!(machine.phase(), Phase::Native { spot: spot(100.0) });
    }

    #[test]
    fn a_move_while_placing_asks_for_drawn_and_settles_again() {
        let start = Instant::now();
        let mut machine = placing(start);
        let step = machine.step(&showing(spot(120.0)), ms(start, 160));
        assert_eq!(step, Step { ask: Some(Ask::Drawn), punch: false, again: true });
        assert_eq!(machine.phase(), Phase::Settling { spot: spot(120.0), since: ms(start, 160) });

        for gone in [seen(None), Seen { picture: false, ..showing(spot(100.0)) }] {
            let mut machine = placing(start);
            assert_eq!(machine.step(&gone, ms(start, 160)), Step { ask: Some(Ask::Drawn), ..IDLE });
            assert_eq!(machine.phase(), Phase::Drawn);
        }
    }

    #[test]
    fn a_surface_that_never_shows_is_refused_until_the_place_changes() {
        let start = Instant::now();
        let mut machine = placing(start);
        assert_eq!(machine.step(&seen(Some(spot(100.0))), ms(start, 1149)), AGAIN);
        assert_eq!(machine.step(&seen(Some(spot(100.0))), ms(start, 1150)), Step { ask: Some(Ask::Drawn), ..IDLE });
        assert_eq!(machine.phase(), Phase::Refused { spot: spot(100.0) });
        assert_eq!(machine.step(&seen(Some(spot(100.0))), ms(start, 5000)), IDLE);
        assert_eq!(machine.step(&Seen { picture: false, ..seen(Some(spot(100.0))) }, ms(start, 5001)), IDLE);
        assert_eq!(machine.name(), "refused");
        assert_eq!(machine.step(&seen(Some(spot(120.0))), ms(start, 5002)), AGAIN);
        assert_eq!(machine.phase(), Phase::Drawn);
        assert_eq!(machine.step(&seen(Some(spot(120.0))), ms(start, 5003)), AGAIN);
        assert_eq!(machine.name(), "settling");
    }

    #[test]
    fn native_without_a_picture_or_with_the_surface_lost_goes_drawn_without_a_punch() {
        let start = Instant::now();
        for gone in [Seen { picture: false, ..showing(spot(100.0)) }, seen(Some(spot(100.0)))] {
            let mut machine = native(start);
            assert_eq!(machine.step(&gone, ms(start, 200)), Step { ask: Some(Ask::Drawn), ..IDLE });
            assert_eq!(machine.phase(), Phase::Drawn);
        }
    }

    #[test]
    fn native_follows_a_spot_that_moved_or_went() {
        let start = Instant::now();
        let mut machine = native(start);
        assert_eq!(machine.step(&seen(None), ms(start, 200)), Step { ask: Some(Ask::Drawn), punch: true, again: true });
        assert_eq!(machine.name(), "leaving");

        // A fraction of a pixel is still a move.
        let mut machine = native(start);
        assert_eq!(machine.step(&showing(spot(100.25)), ms(start, 200)).ask, Some(Ask::Drawn));
        assert_eq!(machine.name(), "leaving");
    }

    #[test]
    fn leaving_punches_until_a_fresh_drawn_frame() {
        let start = Instant::now();
        let mut machine = leaving(start);
        let stale = Seen { drawn: 7, ..seen(Some(spot(140.0))) };
        assert_eq!(machine.step(&stale, ms(start, 210)), Step { ask: None, punch: true, again: true });
        let fresh = Seen { drawn: 8, ..seen(Some(spot(160.0))) };
        assert_eq!(machine.step(&fresh, ms(start, 220)), AGAIN);
        assert_eq!(machine.phase(), Phase::Settling { spot: spot(160.0), since: ms(start, 220) });
    }

    #[test]
    fn leaving_does_not_wait_forever_for_a_drawn_frame() {
        let start = Instant::now();
        let mut machine = leaving(start);
        let stale = Seen { drawn: 7, ..seen(None) };
        assert_eq!(machine.step(&stale, ms(start, 449)), Step { ask: None, punch: true, again: true });
        assert_eq!(machine.step(&stale, ms(start, 450)), IDLE);
        assert_eq!(machine.phase(), Phase::Drawn);
    }

    #[test]
    fn leaving_without_a_picture_stops_at_once() {
        let start = Instant::now();
        let mut machine = leaving(start);
        assert_eq!(machine.step(&Seen { picture: false, ..seen(Some(spot(120.0))) }, ms(start, 210)), IDLE);
        assert_eq!(machine.phase(), Phase::Drawn);
    }

    const PLACE: Place = Place { points: [100, 100, 400, 200], pixels: [400, 200] };

    #[test]
    fn the_surface_follows_the_element_without_sticking_out() {
        let window = [1000, 800];
        assert_eq!(follow(PLACE, [150.0, 120.0, 400.0, 200.0], 1.0, window), (Some([150, 120]), [150, 120, 400, 200]));
        // The flight to the mini-player: the hole shrinks into the corner, the video keeps its size.
        assert_eq!(follow(PLACE, [700.0, 700.0, 200.0, 100.0], 1.0, window), (Some([600, 600]), [700, 700, 200, 100]));
        // Scrolled partly off the top.
        assert_eq!(follow(PLACE, [20.0, -80.0, 400.0, 200.0], 1.0, window), (Some([20, 0]), [20, 0, 400, 120]));
        // Gone altogether: the hole stays a valid surface size.
        assert_eq!(follow(PLACE, [2000.0, 900.0, 100.0, 100.0], 1.0, window), (Some([600, 600]), [999, 799, 1, 1]));
        assert_eq!(follow(PLACE, [-500.0, -500.0, 100.0, 100.0], 1.0, window), (Some([0, 0]), [0, 0, 1, 1]));
        // Points, not device pixels.
        assert_eq!(follow(PLACE, [125.0, 250.0, 500.0, 250.0], 1.25, window), (Some([100, 200]), [100, 200, 400, 200]));
    }

    #[test]
    fn a_video_bigger_than_the_window_is_not_placed_in_it() {
        let rect = [150.0, 120.0, 400.0, 200.0];
        assert_eq!(follow(PLACE, rect, 1.0, [300, 800]), (None, [150, 120, 150, 200]));
        assert_eq!(follow(PLACE, rect, 1.0, [400, 199]), (None, [150, 120, 250, 79]));
        // An exact fit still shows.
        assert_eq!(follow(PLACE, rect, 1.0, [400, 200]), (Some([0, 0]), [150, 120, 250, 80]));
    }

    #[test]
    fn the_video_and_hole_stay_inside_the_window_everywhere() {
        let (scale, window) = (1.25, [1000, 800]);
        for x in (-900..1500).step_by(37) {
            for y in (-700..1100).step_by(41) {
                let (video, hole) = follow(PLACE, [x as f32, y as f32, 321.0, 123.0], scale, window);
                let video = video.unwrap();
                assert!(video[0] >= 0 && video[0] + PLACE.points[2] <= 800, "{video:?}");
                assert!(video[1] >= 0 && video[1] + PLACE.points[3] <= 640, "{video:?}");
                assert!(hole[0] >= 0 && hole[2] >= 1 && hole[0] + hole[2] <= 800, "{hole:?}");
                assert!(hole[1] >= 0 && hole[3] >= 1 && hole[1] + hole[3] <= 640, "{hole:?}");
            }
        }
    }
}
