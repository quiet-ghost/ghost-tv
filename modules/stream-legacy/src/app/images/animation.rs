//! Animated emotes in chat lines. Rune draws an image inside text (`InlineIcon::image`) without its animation clock,
//! so an animation it decodes shows only its first frame there. Instead, animated GIF, WebP and APNG art is decoded
//! here into its frames, drawn through one streaming `Pixels` per image, and the frame hook (`main.rs`) replaces those
//! pixels when the frame changes: only for images on rows on screen, only while the window draws, and never by
//! running the view. Zero-width stacks animate on their first moving layer's timeline.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use image::{AnimationDecoder, ImageDecoder, Rgba, RgbaImage};
use rune::Pixels;

/// Decoded frames one animation may hold; a larger one is left to Rune, which shows its first frame in chat lines.
pub const ANIMATION_BYTES: usize = 4 << 20;
/// Decoded frames all animations hold at once; past it, the animations longest off screen go still (first frame).
pub const TOTAL_BYTES: usize = 96 << 20;
/// Frames one animation may have.
pub const MAX_FRAMES: usize = 500;
/// The largest frame side accepted.
const MAX_SIDE: u32 = 1024;
/// Places watched at once (rows on screen, the picker's preview); more are dropped, oldest first.
pub const MAX_WATCHED: usize = 256;
/// A frame asked for but not drawn for this long means the window is hidden or covered.
const HIDDEN_AFTER: f64 = 0.5;
/// How often a hidden window checks whether it shows again.
const RECHECK: f64 = 0.5;

/// An animation's frames and when each ends, in seconds from the start of a play.
#[derive(Clone, Debug)]
pub struct Animation {
    frames: Vec<RgbaImage>,
    ends: Vec<f64>,
    /// How many times it plays; `None` loops forever.
    plays: Option<u32>,
}

impl Animation {
    /// `frames` with how long each shows (seconds). Browsers show a frame of 10 ms or less for 100 ms, and so does this.
    /// `None` for fewer than two frames, frames of different or unsupported sizes, or more than the per-animation budget.
    pub fn new(frames: Vec<(RgbaImage, f64)>, plays: Option<u32>) -> Option<Self> {
        let first = frames.first()?.0.dimensions();
        let (w, h) = first;
        let fits = (2..=MAX_FRAMES).contains(&frames.len())
            && w > 0
            && h > 0
            && w <= MAX_SIDE
            && h <= MAX_SIDE
            && frames.len() * frame_bytes(first) <= ANIMATION_BYTES
            && frames.iter().all(|(frame, _)| frame.dimensions() == first);
        if !fits {
            return None;
        }
        let mut elapsed = 0.0;
        let mut ends = Vec::with_capacity(frames.len());
        let mut images = Vec::with_capacity(frames.len());
        for (frame, seconds) in frames {
            elapsed += if seconds.is_finite() && seconds > 0.010 {
                seconds
            } else {
                0.1
            };
            ends.push(elapsed);
            images.push(frame);
        }
        Some(Self {
            frames: images,
            ends,
            plays: plays.filter(|plays| *plays > 0),
        })
    }

    pub fn bytes(&self) -> usize {
        self.frames.len() * frame_bytes(self.size())
    }

    pub fn size(&self) -> (u32, u32) {
        self.frames
            .first()
            .map_or((0, 0), |frame| frame.dimensions())
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn frame(&self, index: usize) -> Option<&RgbaImage> {
        self.frames.get(index)
    }

    fn period(&self) -> f64 {
        self.ends.last().copied().unwrap_or(0.0)
    }

    /// The frame `t` seconds after the animation started, and when (on the same clock) the next one shows; `None` once
    /// its last play has ended and it rests on its last frame.
    pub fn at(&self, t: f64) -> (usize, Option<f64>) {
        let last = self.ends.len().saturating_sub(1);
        let period = self.period();
        if period <= 0.0 {
            return (0, None);
        }
        let t = t.max(0.0);
        let play = (t / period).floor();
        if self.plays.is_some_and(|plays| play >= f64::from(plays)) {
            return (last, None);
        }
        let within = t - play * period;
        let index = self.ends.partition_point(|end| *end <= within).min(last);
        (index, Some(play * period + self.ends[index]))
    }

    /// The frame `t` seconds in, looping however many plays the file names (for a stack's other layers).
    fn looping(&self, t: f64) -> &RgbaImage {
        let period = self.period();
        let within = if period > 0.0 {
            t.rem_euclid(period)
        } else {
            0.0
        };
        let index = self
            .ends
            .partition_point(|end| *end <= within)
            .min(self.frames.len().saturating_sub(1));
        &self.frames[index]
    }
}

fn frame_bytes((w, h): (u32, u32)) -> usize {
    w as usize * h as usize * 4
}

/// The animation in `bytes` (GIF, animated WebP or APNG), every frame composited onto the canvas. `None` for a still,
/// a format that does not animate, a file that fails to decode, or one over the budget: those decode as any image.
pub fn decode(bytes: &[u8]) -> Option<Animation> {
    let cursor = Cursor::new(bytes);
    let finite = |count: image::metadata::LoopCount| match count {
        image::metadata::LoopCount::Infinite => None,
        image::metadata::LoopCount::Finite(n) => Some(n.get()),
    };
    // Each format's own loop count: a GIF's says how often it repeats after its first play, a WebP's and an APNG's how
    // often it plays (as browsers and Rune count them).
    let (size, frames, plays) = if bytes.starts_with(b"GIF8") {
        let decoder = image::codecs::gif::GifDecoder::new(cursor).ok()?;
        let plays = finite(decoder.loop_count()).map(|n| n.saturating_add(1));
        (decoder.dimensions(), decoder.into_frames(), plays)
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let mut decoder = image::codecs::webp::WebPDecoder::new(cursor).ok()?;
        if !decoder.has_animation() {
            return None;
        }
        decoder.set_background_color(Rgba([0, 0, 0, 0])).ok()?;
        let plays = finite(decoder.loop_count());
        (decoder.dimensions(), decoder.into_frames(), plays)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let decoder = image::codecs::png::PngDecoder::new(cursor).ok()?;
        if !decoder.is_apng().ok()? {
            return None;
        }
        let size = decoder.dimensions();
        let decoder = decoder.apng().ok()?;
        let plays = finite(decoder.loop_count());
        (size, decoder.into_frames(), plays)
    } else {
        return None;
    };
    let most = ANIMATION_BYTES / frame_bytes(size).max(1);
    let mut kept = Vec::new();
    for frame in frames {
        // A truncated file plays the frames it has, as browsers do.
        let Ok(frame) = frame else { break };
        if kept.len() >= most.min(MAX_FRAMES) {
            return None;
        }
        let (numer, denom) = frame.delay().numer_denom_ms();
        let seconds = f64::from(numer) / f64::from(denom.max(1)) / 1000.0;
        kept.push((frame.into_buffer(), seconds));
    }
    Animation::new(kept, plays)
}

/// One layer of a zero-width stack.
pub enum Layer {
    Still(RgbaImage),
    Moving(Animation),
}

/// `layers` drawn as one image by `compose`: still when nothing moves, else on the first moving layer's timeline (the
/// base's when it moves), every other moving layer shown at that frame's start. `None` when it cannot be composed.
pub fn stack(
    layers: &[Layer],
    compose: impl Fn(&[RgbaImage]) -> Option<RgbaImage>,
) -> Option<Layer> {
    let Some(lead) = layers.iter().find_map(|layer| match layer {
        Layer::Moving(animation) => Some(animation),
        Layer::Still(_) => None,
    }) else {
        let stills: Vec<RgbaImage> = layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::Still(image) => Some(image.clone()),
                Layer::Moving(_) => None,
            })
            .collect();
        return compose(&stills).map(Layer::Still);
    };
    let mut frames = Vec::with_capacity(lead.frame_count());
    let mut start = 0.0;
    for (index, end) in lead.ends.iter().enumerate() {
        let parts: Vec<RgbaImage> = layers
            .iter()
            .map(|layer| match layer {
                Layer::Still(image) => image.clone(),
                Layer::Moving(animation) if std::ptr::eq(animation, lead) => {
                    animation.frames[index].clone()
                }
                Layer::Moving(animation) => animation.looping(start).clone(),
            })
            .collect();
        frames.push((compose(&parts)?, end - start));
        start = *end;
    }
    let plays = lead.plays;
    match Animation::new(frames, plays) {
        Some(animation) => Some(Layer::Moving(animation)),
        // Over the budget once composed: its first frame, still.
        None => {
            let parts: Vec<RgbaImage> = layers
                .iter()
                .map(|layer| match layer {
                    Layer::Still(image) => image.clone(),
                    Layer::Moving(animation) => animation.frames[0].clone(),
                })
                .collect();
            compose(&parts).map(Layer::Still)
        }
    }
}

/// Where a watched image is shown, so a place that is gone stops it: rows of a channel's chat, or the picker's preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Where {
    Chat(String),
    Picker,
}

/// Whether watched animations move: they play, or show their first frame (the chat setting is off, or the system asks
/// for reduced motion).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Play,
    Still,
}

/// When the frame hook should run again for animations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wake {
    /// Nothing moves on screen.
    Idle,
    /// The next frame change, on the window's clock.
    At(f64),
    /// The window draws nothing: look again in this many seconds.
    After(f64),
}

/// Frames the window drew or found unchanged, counted from `App::on_frame_encoded`. Headless runs have no counter and
/// always count as shown.
#[derive(Clone, Debug, Default)]
pub struct Drawn(Option<Arc<AtomicU64>>);

impl Drawn {
    pub fn counter(counter: Arc<AtomicU64>) -> Self {
        Self(Some(counter))
    }

    fn count(&self) -> Option<u64> {
        self.0.as_ref().map(|count| count.load(Ordering::Relaxed))
    }
}

struct Playing {
    animation: Animation,
    pixels: Pixels,
    shown: usize,
    /// When it first played, on the window's clock; every place showing it shares this.
    start: Option<f64>,
    /// When it last showed on screen, for choosing which goes still past the budget.
    seen: f64,
}

impl Playing {
    fn show(&mut self, index: usize) {
        if let Some(frame) = self.animation.frame(index) {
            self.shown = index;
            self.pixels
                .set(frame.width(), frame.height(), frame.as_raw().clone());
        }
    }
}

struct Watched {
    scope: Where,
    keys: Vec<String>,
}

/// The animations decoded so far, the places on screen that show them, and the last frame asked for.
#[derive(Default)]
pub struct Player {
    playing: HashMap<String, Playing>,
    bytes: usize,
    watched: HashMap<String, Watched>,
    /// Watched places by when they were added, for dropping the oldest past `MAX_WATCHED`.
    order: Vec<String>,
    pub drawn: Drawn,
    /// The drawn count and clock when a frame change was last asked for while frames were drawn.
    asked: Option<(u64, f64)>,
}

impl Player {
    /// The pixels `key` draws, once decoded; they change as it plays.
    pub fn pixels(&self, key: &str) -> Option<Pixels> {
        self.playing.get(key).map(|playing| playing.pixels.clone())
    }

    #[cfg(test)]
    pub fn contains(&self, key: &str) -> bool {
        self.playing.contains_key(key)
    }

    /// Bytes of decoded frames held.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Keeps `animation` for `key`, showing its first frame. Past the total budget, animations not on screen go still,
    /// longest unseen first (their first frame, returned for keeping as a still); when that is not enough, `animation`
    /// itself is returned still.
    pub fn insert(&mut self, key: &str, animation: Animation) -> Vec<(String, Pixels)> {
        let mut stilled = Vec::new();
        if let Some(old) = self.playing.remove(key) {
            self.bytes -= old.animation.bytes();
        }
        let watched: Vec<String> = self.watched_keys().map(str::to_string).collect();
        while self.bytes + animation.bytes() > TOTAL_BYTES {
            let oldest = self
                .playing
                .iter()
                .filter(|(held, _)| !watched.contains(held))
                .min_by(|a, b| a.1.seen.total_cmp(&b.1.seen))
                .map(|(held, _)| held.clone());
            let Some(oldest) = oldest else { break };
            if let Some(still) = self.remove(&oldest) {
                stilled.push((oldest, still));
            }
        }
        let pixels = Pixels::new();
        let mut playing = Playing {
            animation,
            pixels,
            shown: 0,
            start: None,
            seen: f64::NEG_INFINITY,
        };
        playing.show(0);
        if self.bytes + playing.animation.bytes() > TOTAL_BYTES {
            stilled.push((key.to_string(), playing.pixels));
            return stilled;
        }
        self.bytes += playing.animation.bytes();
        self.playing.insert(key.to_string(), playing);
        stilled
    }

    /// Forgets `key`'s frames, returning its pixels showing its first frame.
    pub fn remove(&mut self, key: &str) -> Option<Pixels> {
        let mut playing = self.playing.remove(key)?;
        self.bytes -= playing.animation.bytes();
        if playing.shown != 0 {
            playing.show(0);
        }
        Some(playing.pixels)
    }

    /// A place showing `keys` came on screen (`on`) or left it.
    pub fn watch(&mut self, place: &str, scope: Where, keys: Vec<String>, on: bool) {
        self.order.retain(|held| held != place);
        if !on {
            self.watched.remove(place);
            return;
        }
        self.watched
            .insert(place.to_string(), Watched { scope, keys });
        self.order.push(place.to_string());
        while self.order.len() > MAX_WATCHED {
            let oldest = self.order.remove(0);
            self.watched.remove(&oldest);
        }
    }

    /// Drops watched places whose scope no longer shows (chat hidden, another channel shown, the picker closed).
    pub fn retain_watched(&mut self, shows: impl Fn(&Where) -> bool) {
        let before = self.watched.len();
        self.watched.retain(|_, watched| shows(&watched.scope));
        if self.watched.len() != before {
            let watched = &self.watched;
            self.order.retain(|place| watched.contains_key(place));
        }
    }

    #[cfg(test)]
    pub fn is_watched(&self, place: &str) -> bool {
        self.watched.contains_key(place)
    }

    fn watched_keys(&self) -> impl Iterator<Item = &str> {
        self.watched
            .values()
            .flat_map(|watched| watched.keys.iter().map(String::as_str))
    }

    /// Shows each watched animation's frame for `clock` (or its first, when still), and says when to run again: at the
    /// next frame change, never while nothing on screen moves, and only every `RECHECK` seconds while the window has
    /// drawn none of the frames asked for (hidden, minimised or covered).
    pub fn tick(&mut self, motion: Motion, clock: f64) -> Wake {
        if motion == Motion::Still {
            self.asked = None;
            for playing in self.playing.values_mut() {
                if playing.shown != 0 {
                    playing.show(0);
                }
            }
            return Wake::Idle;
        }
        let drawn = self.drawn.count();
        if let (Some(now), Some((then, at))) = (drawn, self.asked)
            && now == then
            && clock - at >= HIDDEN_AFTER
        {
            return Wake::After(RECHECK);
        }
        let mut next: Option<f64> = None;
        let keys: Vec<String> = self.watched_keys().map(str::to_string).collect();
        for key in keys {
            let Some(playing) = self.playing.get_mut(&key) else {
                continue;
            };
            playing.seen = clock;
            let start = *playing.start.get_or_insert(clock);
            let (index, change) = playing.animation.at(clock - start);
            if index != playing.shown {
                playing.show(index);
            }
            if let Some(change) = change.map(|change| start + change) {
                next = Some(next.map_or(change, |next| next.min(change)));
            }
        }
        let Some(next) = next else {
            self.asked = None;
            return Wake::Idle;
        };
        if self
            .asked
            .is_none_or(|(then, _)| drawn.is_none_or(|now| now != then))
        {
            self.asked = Some((drawn.unwrap_or(0), clock));
        }
        Wake::At(next)
    }

    /// The frame `key` shows now.
    #[cfg(test)]
    pub fn shown(&self, key: &str) -> Option<usize> {
        self.playing.get(key).map(|playing| playing.shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(value: u8) -> RgbaImage {
        RgbaImage::from_pixel(4, 4, Rgba([value, 0, 0, 255]))
    }

    /// Three frames of 0.1, 0.2 and 0.3 s.
    fn three(plays: Option<u32>) -> Animation {
        Animation::new(
            vec![(solid(1), 0.1), (solid(2), 0.2), (solid(3), 0.3)],
            plays,
        )
        .expect("animation")
    }

    #[test]
    fn picks_the_frame_for_a_time_and_when_the_next_shows() {
        let animation = three(None);
        let near = |(index, next): (usize, Option<f64>), want: (usize, f64)| {
            assert_eq!(index, want.0);
            assert!(
                next.is_some_and(|next| (next - want.1).abs() < 1e-9),
                "{next:?}"
            );
        };
        near(animation.at(0.0), (0, 0.1));
        near(animation.at(0.05), (0, 0.1));
        near(animation.at(0.1), (1, 0.3));
        near(animation.at(0.35), (2, 0.6));
        // It loops: the second play starts at 0.6.
        near(animation.at(0.65), (0, 0.7));
        near(animation.at(-1.0), (0, 0.1));
        // A finite animation rests on its last frame once its plays end.
        let twice = three(Some(2));
        near(twice.at(0.75), (1, 0.9));
        assert_eq!(twice.at(1.25), (2, None));
        assert_eq!(twice.at(50.0), (2, None));
    }

    #[test]
    fn short_frames_show_for_a_tenth_of_a_second_and_budgets_hold() {
        let quick =
            Animation::new(vec![(solid(1), 0.0), (solid(2), 0.01)], None).expect("animation");
        assert_eq!(quick.at(0.15).0, 1);
        assert!(
            Animation::new(vec![(solid(1), 0.1)], None).is_none(),
            "one frame is a still"
        );
        let mixed = vec![(solid(1), 0.1), (RgbaImage::new(8, 4), 0.1)];
        assert!(Animation::new(mixed, None).is_none());
        // 600 × 600 × 4 bytes is 1.44 MB a frame: two fit in 4 MiB, but not three.
        let big = |n: usize| (0..n).map(|_| (RgbaImage::new(600, 600), 0.1)).collect();
        assert!(Animation::new(big(2), None).is_some());
        assert!(Animation::new(big(3), None).is_none());
        let many = (0..MAX_FRAMES + 1).map(|_| (solid(1), 0.1)).collect();
        assert!(Animation::new(many, None).is_none());
    }

    #[test]
    fn decodes_an_animated_gif_and_leaves_stills_to_rune() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame};
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite).expect("repeat");
            for value in [40u8, 200] {
                let frame =
                    Frame::from_parts(solid(value), 0, 0, Delay::from_numer_denom_ms(50, 1));
                encoder.encode_frame(frame).expect("frame");
            }
        }
        let animation = decode(&bytes).expect("animated");
        assert_eq!(animation.frame_count(), 2);
        assert_eq!(animation.size(), (4, 4));
        assert_eq!(animation.at(0.06).0, 1);
        assert!(
            animation
                .frame(0)
                .is_some_and(|f| f.get_pixel(0, 0)[0] < 100)
        );
        assert!(
            animation
                .frame(1)
                .is_some_and(|f| f.get_pixel(0, 0)[0] > 150)
        );
        let mut png = Vec::new();
        solid(9)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        assert!(decode(&png).is_none(), "a still PNG decodes as any image");
        assert!(decode(b"not an image").is_none());
    }

    fn compose_first(layers: &[RgbaImage]) -> Option<RgbaImage> {
        // Stands in for `images::compose`: the overlay's red channel over the base's green.
        let base = layers.first()?;
        let mut out = base.clone();
        if let Some(over) = layers.get(1) {
            for (pixel, top) in out.pixels_mut().zip(over.pixels()) {
                pixel[1] = top[0];
            }
        }
        Some(out)
    }

    #[test]
    fn a_stack_moves_on_its_first_moving_layer_and_samples_the_others() {
        let base = Layer::Still(solid(7));
        let over = Layer::Moving(three(None));
        let Some(Layer::Moving(stacked)) = stack(&[base, over], compose_first) else {
            panic!("a moving overlay moves the stack");
        };
        assert_eq!(stacked.frame_count(), 3);
        assert_eq!(stacked.at(0.35).0, 2);
        let greens: Vec<u8> = (0..3)
            .filter_map(|i| stacked.frame(i).map(|frame| frame.get_pixel(0, 0)[1]))
            .collect();
        assert_eq!(greens, vec![1, 2, 3], "each frame shows the overlay's");
        // A moving base leads; a moving overlay is shown at each base frame's start.
        let base = Layer::Moving(
            Animation::new(vec![(solid(10), 0.35), (solid(20), 0.35)], None).expect("base"),
        );
        let over = Layer::Moving(three(None));
        let Some(Layer::Moving(stacked)) = stack(&[base, over], compose_first) else {
            panic!("moving");
        };
        let frames: Vec<(u8, u8)> = (0..stacked.frame_count())
            .filter_map(|i| {
                stacked
                    .frame(i)
                    .map(|f| (f.get_pixel(0, 0)[0], f.get_pixel(0, 0)[1]))
            })
            .collect();
        // At 0.35 s the overlay shows its third frame (0.3–0.6).
        assert_eq!(frames, vec![(10, 1), (20, 3)]);
        // Nothing moving: still.
        assert!(matches!(
            stack(
                &[Layer::Still(solid(1)), Layer::Still(solid(2))],
                compose_first
            ),
            Some(Layer::Still(_))
        ));
    }

    fn due(wake: Wake) -> f64 {
        match wake {
            Wake::At(at) => at,
            other => panic!("not waking for a frame: {other:?}"),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn only_watched_animations_move_and_wake_at_their_next_frame() {
        let mut player = Player::default();
        let _ = player.insert("a", three(None));
        let _ = player.insert("b", three(None));
        assert_eq!(
            player.tick(Motion::Play, 0.0),
            Wake::Idle,
            "nothing on screen"
        );
        player.watch("row-1", Where::Chat("1001".into()), vec!["a".into()], true);
        assert!(close(due(player.tick(Motion::Play, 10.0)), 10.1));
        assert!(close(due(player.tick(Motion::Play, 10.15)), 10.3));
        assert_eq!(player.shown("a"), Some(1));
        assert_eq!(player.shown("b"), Some(0), "off screen stays where it was");
        // Leaving the screen stops it; coming back resumes on its own clock.
        player.watch("row-1", Where::Chat("1001".into()), vec!["a".into()], false);
        assert_eq!(player.tick(Motion::Play, 10.35), Wake::Idle);
        assert_eq!(player.shown("a"), Some(1));
        player.watch("row-1", Where::Chat("1001".into()), vec!["a".into()], true);
        assert!(close(due(player.tick(Motion::Play, 10.4)), 10.6));
        assert_eq!(player.shown("a"), Some(2));
        // Another channel shown drops this channel's rows.
        player.retain_watched(|scope| *scope == Where::Chat("4004".into()));
        assert!(!player.is_watched("row-1"));
        assert_eq!(player.tick(Motion::Play, 10.5), Wake::Idle);
    }

    #[test]
    fn still_motion_shows_first_frames_and_asks_for_nothing() {
        let mut player = Player::default();
        let _ = player.insert("a", three(None));
        player.watch("row-1", Where::Chat("1001".into()), vec!["a".into()], true);
        let _ = player.tick(Motion::Play, 0.0);
        let _ = player.tick(Motion::Play, 0.4);
        assert_eq!(player.shown("a"), Some(2));
        assert_eq!(player.tick(Motion::Still, 0.5), Wake::Idle);
        assert_eq!(player.shown("a"), Some(0));
        let pixels = player.pixels("a").expect("pixels");
        assert_eq!(pixels.size(), (4, 4));
    }

    #[test]
    fn a_window_that_draws_none_of_the_frames_asked_for_rests() {
        let counter = Arc::new(AtomicU64::new(0));
        let mut player = Player {
            drawn: Drawn::counter(counter.clone()),
            ..Player::default()
        };
        let _ = player.insert("a", three(None));
        player.watch("row-1", Where::Chat("1001".into()), vec!["a".into()], true);
        assert!(close(due(player.tick(Motion::Play, 0.0)), 0.1));
        // Drawn frames keep it going.
        counter.fetch_add(1, Ordering::Relaxed);
        assert!(close(due(player.tick(Motion::Play, 0.12)), 0.3));
        counter.fetch_add(1, Ordering::Relaxed);
        assert!(close(due(player.tick(Motion::Play, 0.32)), 0.6));
        // Hidden: frames asked for are not drawn; after half a second it only looks now and then, frames unchanged.
        assert!(close(due(player.tick(Motion::Play, 0.62)), 0.7));
        assert_eq!(player.tick(Motion::Play, 0.83), Wake::After(RECHECK));
        assert_eq!(
            player.shown("a"),
            Some(0),
            "0.62 s showed the second play's first frame"
        );
        assert_eq!(player.tick(Motion::Play, 1.4), Wake::After(RECHECK));
        assert_eq!(player.shown("a"), Some(0));
        // Shown again: a drawn frame resumes it.
        counter.fetch_add(1, Ordering::Relaxed);
        assert!(close(due(player.tick(Motion::Play, 1.55)), 1.8));
        assert_eq!(player.shown("a"), Some(2));
    }

    #[test]
    fn past_the_total_budget_animations_off_screen_go_still_first() {
        // 600 × 600 frames, two per animation: 2.88 MB each; 34 fit in 96 MiB.
        let big = || {
            Animation::new(
                (0..2).map(|_| (RgbaImage::new(600, 600), 0.1)).collect(),
                None,
            )
            .expect("big")
        };
        let mut player = Player::default();
        let fits = TOTAL_BYTES / big().bytes();
        for index in 0..fits {
            assert!(player.insert(&format!("k{index}"), big()).is_empty());
        }
        player.watch("row", Where::Picker, vec!["k0".into()], true);
        let _ = player.tick(Motion::Play, 1.0);
        let stilled = player.insert("new", big());
        assert_eq!(stilled.len(), 1);
        assert_ne!(stilled[0].0, "k0", "the one on screen keeps moving");
        assert!(player.contains("k0") && player.contains("new"));
        assert!(player.bytes() <= TOTAL_BYTES);
    }

    #[test]
    fn watched_places_are_bounded() {
        let mut player = Player::default();
        for index in 0..MAX_WATCHED + 10 {
            player.watch(&format!("row-{index}"), Where::Picker, Vec::new(), true);
        }
        assert!(!player.is_watched("row-0"));
        assert!(player.is_watched(&format!("row-{}", MAX_WATCHED + 9)));
    }
}
