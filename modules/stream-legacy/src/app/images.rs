//! Remote images the window draws (Twitch, 7TV, BTTV and FFZ emotes, badges, avatars, Rainbet game art): fetched by
//! a few background threads from approved HTTPS CDNs only (avatars and badges ahead of emotes), decoded on Rune's image workers, and kept by URL. Pending or failed
//! images draw nothing; text stands in. A zero-width emote's stack (`stack`) is fetched part by part and drawn as one
//! image, the overlays scaled to the base's height and centred over it. Animated art is decoded here, frame by frame,
//! and played by `animation` (Rune draws images inside text without its animation clock).

pub mod animation;

use std::collections::VecDeque;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use crate::Handle;
use image::RgbaImage;
use image::imageops::{self, FilterType};
use rune::{Image, ImageCache, Pixels, Waker};

use self::animation::{Animation, Layer, Player};
use super::state::{Command, State};

/// The largest image accepted (Twitch emotes are a few KiB, animated ones and Rainbet game tiles under 1 MiB).
const MAX_BYTES: u64 = 1024 * 1024;
/// Images kept at once (the picker shows up to 300 emotes beside chat's); the oldest requests are forgotten first.
/// Animations' frames are bounded apart from this (`animation::TOTAL_BYTES`).
const MAX_IMAGES: usize = 1500;
/// Hosts images may come from: Twitch's CDN, the emote providers' CDNs, and Rainbet's for catalogue game art.
const ALLOWED: [&str; 5] = [
    "https://static-cdn.jtvnw.net/",
    "https://cdn.7tv.app/",
    "https://cdn.betterttv.net/",
    "https://cdn.frankerfacez.com/",
    "https://assets.rbgcdn.com/",
];
/// Threads downloading at once: one slow file (a long animation) does not hold up the rest.
const FETCHERS: usize = 4;
/// Twitch's own art other than emotes (avatars, badges): few, small, and shown in fixed places, so fetched first.
const FIRST: &str = "https://static-cdn.jtvnw.net/";
const EMOTES: &str = "https://static-cdn.jtvnw.net/emoticons/";
/// What marks a stack's key; its parts follow, one URL per line, base first.
const STACK: &str = "stack:";
/// Overlays a stack draws over its base at most.
pub const MAX_OVERLAYS: usize = 4;
/// The largest side a stack is drawn at, in pixels.
const STACK_SIDE: u32 = 512;

static CACHE: OnceLock<ImageCache> = OnceLock::new();

/// Called once from `AppSpec::setup` with the app's waker, so finished decodes redraw the window.
pub fn init(_: &mut State, waker: Waker) {
    CACHE.set(ImageCache::new(waker)).ok();
}

#[derive(Default)]
pub struct Images {
    loaded: HashMap<String, Image>,
    /// Images drawn here rather than decoded from one file: still stacks, and scenes' stand-ins.
    drawn: HashMap<String, Pixels>,
    /// Animated images and stacks, with the places on screen that show them.
    pub animations: Player,
    requested: HashSet<String>,
    order: Vec<String>,
    /// Requests never forgotten for room (avatars): emotes come and go far faster.
    kept: HashSet<String>,
}

impl Images {
    /// The decoded image for `url`, once it is ready; an animation's pixels show its current frame.
    pub fn pixels(&self, url: &str) -> Option<Pixels> {
        self.animations.pixels(url).or_else(|| {
            self.loaded
                .get(url)
                .filter(|image| image.is_ready() && image.error().is_none())
                .map(|image| image.pixels().clone())
                .or_else(|| self.drawn.get(url).cloned())
        })
    }

    /// Shows `pixels` for `url` without fetching it: a headless scene's stand-in for an image from the network.
    pub fn insert(&mut self, url: &str, pixels: Pixels) {
        self.requested.insert(url.to_string());
        self.drawn.insert(url.to_string(), pixels);
    }

    /// Plays `animation` for `url` without fetching it: a headless scene's stand-in, as the fetcher decodes one.
    pub fn insert_animation(&mut self, url: &str, animation: Animation) {
        self.requested.insert(url.to_string());
        self.keep_animation(url, animation);
    }

    fn keep_animation(&mut self, url: &str, animation: Animation) {
        self.loaded.remove(url);
        self.drawn.remove(url);
        // Past the budget, animations off screen (or this one) are kept as their first frame.
        for (key, still) in self.animations.insert(url, animation) {
            self.drawn.insert(key, still);
        }
    }

    fn drop_image(&mut self, url: &str) {
        self.loaded.remove(url);
        self.drawn.remove(url);
        let _ = self.animations.remove(url);
        self.requested.remove(url);
    }
}

/// A Twitch emote at 2× in the dark theme.
pub fn emote_url(id: &str, animated: bool) -> String {
    format!(
        "https://static-cdn.jtvnw.net/emoticons/v2/{id}/{}/dark/2.0",
        if animated { "animated" } else { "static" }
    )
}

/// The key of `base` with `overlays` drawn over it, as `request` and `Images::pixels` take it.
pub fn stack(base: &str, overlays: &[&str]) -> String {
    let mut key = format!("{STACK}{base}");
    for overlay in overlays.iter().take(MAX_OVERLAYS) {
        key.push('\n');
        key.push_str(overlay);
    }
    key
}

/// The URLs a key fetches: itself, or a stack's parts.
fn parts(key: &str) -> Vec<&str> {
    match key.strip_prefix(STACK) {
        Some(parts) => parts.split('\n').collect(),
        None => vec![key],
    }
}

fn allowed(url: &str) -> bool {
    ALLOWED.iter().any(|host| url.starts_with(host)) && !url.contains(char::is_whitespace)
}

/// Asks for `url` (or a stack) once; nothing happens for hosts outside the allowed list.
pub fn request(s: &mut State, url: String) {
    let parts = parts(&url);
    if parts.is_empty()
        || parts.len() > MAX_OVERLAYS + 1
        || !parts.iter().all(|part| allowed(part))
        || s.images.requested.contains(&url)
    {
        return;
    }
    s.images.requested.insert(url.clone());
    s.images.order.push(url.clone());
    while s.images.order.len() > MAX_IMAGES {
        let Some(at) = s
            .images
            .order
            .iter()
            .position(|known| !s.images.kept.contains(known))
        else {
            break;
        };
        let oldest = s.images.order.remove(at);
        s.images.drop_image(&oldest);
    }
    s.commands.send(Command::FetchImage(url));
}

/// `request`, and the image is never forgotten to make room: for a handful of fixed images (channel avatars).
pub fn request_kept(s: &mut State, url: String) {
    s.images.kept.insert(url.clone());
    request(s, url);
}

/// Drops `url` and its decoded image, so a frame replaced by a newer one does not use memory until evicted.
pub fn forget(s: &mut State, url: &str) {
    s.images.drop_image(url);
    s.images.order.retain(|known| known != url);
}

fn loaded(s: &mut State, url: String, bytes: Vec<u8>) {
    if let Some(cache) = CACHE.get()
        && s.images.requested.contains(&url)
    {
        s.images.loaded.insert(url, cache.load(bytes));
    }
}

fn stacked(s: &mut State, key: String, pixels: Pixels) {
    if s.images.requested.contains(&key) {
        s.images.drawn.insert(key, pixels);
    }
}

fn animated(s: &mut State, key: String, animation: Animation) {
    if s.images.requested.contains(&key) {
        s.images.keep_animation(&key, animation);
    }
}

/// A still image's pixels.
fn still_pixels(image: RgbaImage) -> Pixels {
    let pixels = Pixels::new();
    pixels.set(image.width(), image.height(), image.into_raw());
    pixels
}

/// `layers` drawn as one image: the first as it is, each later one scaled to its height and centred over it, on a
/// canvas as wide as the widest. `None` without a base or when the base is empty.
pub fn compose(layers: &[RgbaImage]) -> Option<RgbaImage> {
    let base = layers.first()?;
    let (bw, bh) = base.dimensions();
    if bw == 0 || bh == 0 {
        return None;
    }
    let fit = bh.min(STACK_SIDE);
    let scaled: Vec<RgbaImage> = layers
        .iter()
        .filter(|layer| layer.width() > 0 && layer.height() > 0)
        .map(|layer| {
            let width = (u64::from(layer.width()) * u64::from(fit) / u64::from(layer.height()))
                .clamp(1, u64::from(STACK_SIDE));
            let width = u32::try_from(width).unwrap_or(STACK_SIDE);
            if layer.dimensions() == (width, fit) {
                layer.clone()
            } else {
                imageops::resize(layer, width, fit, FilterType::Triangle)
            }
        })
        .collect();
    let width = scaled.iter().map(RgbaImage::width).max().unwrap_or(bw);
    let mut canvas = RgbaImage::new(width, fit);
    for layer in &scaled {
        let x = i64::from((width - layer.width()) / 2);
        imageops::overlay(&mut canvas, layer, x, 0);
    }
    Some(canvas)
}

/// Waiting downloads in two lanes: Twitch's avatars and badges first, then emotes and game art, each in request order.
#[derive(Default)]
struct Queue {
    lanes: Mutex<(VecDeque<String>, VecDeque<String>)>,
    ready: Condvar,
}

impl Queue {
    fn push(&self, url: String) {
        if let Ok(mut lanes) = self.lanes.lock() {
            if url.starts_with(FIRST) && !url.starts_with(EMOTES) {
                lanes.0.push_back(url);
            } else {
                lanes.1.push_back(url);
            }
            self.ready.notify_one();
        }
    }

    #[cfg(test)]
    fn try_pop(&self) -> Option<String> {
        let mut lanes = self.lanes.lock().ok()?;
        lanes.0.pop_front().or_else(|| lanes.1.pop_front())
    }

    /// The next URL, waiting for one; `None` only if the lock is poisoned.
    fn pop(&self) -> Option<String> {
        let mut lanes = self.lanes.lock().ok()?;
        loop {
            if let Some(url) = lanes.0.pop_front().or_else(|| lanes.1.pop_front()) {
                return Some(url);
            }
            lanes = self.ready.wait(lanes).ok()?;
        }
    }
}

/// The fetcher: a few threads of its own, so image downloads never hold up the service worker, fed in priority order.
pub fn spawn_fetcher(handle: Handle) -> Sender<String> {
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    let queue = Arc::new(Queue::default());
    let feeding = queue.clone();
    std::thread::spawn(move || {
        for url in receiver {
            feeding.push(url);
        }
    });
    for _ in 0..FETCHERS {
        let handle = handle.clone();
        let queue = queue.clone();
        std::thread::spawn(move || fetch_loop(&handle, &queue));
    }
    sender
}

fn fetch(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut response = agent.get(url).call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    let read = response
        .body_mut()
        .as_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes);
    (read.is_ok() && bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

fn fetch_loop(handle: &Handle, queue: &Queue) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(0)
        .build()
        .into();
    while let Some(url) = queue.pop() {
        if url.starts_with(STACK) {
            // Every part, moving or still; a part that does not load or decode leaves the stack undrawn (its base
            // shows).
            let layers: Option<Vec<Layer>> = parts(&url)
                .into_iter()
                .map(|part| {
                    let bytes = fetch(&agent, part)?;
                    match animation::decode(&bytes) {
                        Some(moving) => Some(Layer::Moving(moving)),
                        None => image::load_from_memory(&bytes)
                            .ok()
                            .map(|decoded| Layer::Still(decoded.to_rgba8())),
                    }
                })
                .collect();
            match layers.and_then(|layers| animation::stack(&layers, compose)) {
                Some(Layer::Moving(moving)) => handle.update(move |s, _| animated(s, url, moving)),
                Some(Layer::Still(composed)) => {
                    let pixels = still_pixels(composed);
                    handle.update(move |s, _| stacked(s, url, pixels));
                }
                None => {}
            }
            continue;
        }
        let Some(bytes) = fetch(&agent, &url) else {
            continue;
        };
        // Animations play from frames decoded here; stills (and animations over the budget) decode on Rune's workers.
        match animation::decode(&bytes) {
            Some(moving) => handle.update(move |s, _| animated(s, url, moving)),
            None => handle.update(move |s, _| loaded(s, url, bytes)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn avatars_and_badges_jump_the_queue_ahead_of_emotes() {
        let queue = Queue::default();
        let emote = emote_url("25", true);
        let seventv = "https://cdn.7tv.app/emote/01FCY771D800007PQ2DF3GDTN6/2x.webp".to_string();
        let avatar = "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-300x300.png"
            .to_string();
        let badge = "https://static-cdn.jtvnw.net/badges/v1/abc/2".to_string();
        for url in [&emote, &seventv, &avatar, &badge] {
            queue.push(url.clone());
        }
        let order: Vec<String> = std::iter::from_fn(|| queue.try_pop()).collect();
        assert_eq!(order, vec![avatar, badge, emote, seventv]);
    }

    #[test]
    fn emotes_never_push_a_kept_avatar_out_of_the_cache() {
        let mut s = State::default();
        let avatar = "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-300x300.png"
            .to_string();
        request_kept(&mut s, avatar.clone());
        for id in 0..MAX_IMAGES + 10 {
            request(&mut s, emote_url(&id.to_string(), false));
        }
        assert!(s.images.requested.contains(&avatar), "the avatar stays");
        assert!(
            !s.images.requested.contains(&emote_url("0", false)),
            "the oldest emote went"
        );
        assert_eq!(
            s.commands
                .sent
                .iter()
                .filter(|sent| **sent == Command::FetchImage(avatar.clone()))
                .count(),
            1,
            "fetched once"
        );
    }

    #[test]
    fn only_twitch_cdn_images_are_requested_once() {
        let mut s = State::default();
        request(&mut s, "https://evil.example/x.png".into());
        assert!(s.commands.sent.is_empty());
        let url = emote_url("25", false);
        request(&mut s, url.clone());
        request(&mut s, url.clone());
        assert_eq!(s.commands.sent, vec![Command::FetchImage(url)]);
    }

    #[test]
    fn game_art_comes_only_from_rainbets_cdn() {
        let mut s = State::default();
        request(
            &mut s,
            "https://assets.rbgcdn.com.evil.example/x.webp".into(),
        );
        request(&mut s, "http://assets.rbgcdn.com/x.webp".into());
        assert!(s.commands.sent.is_empty());
        let art = "https://assets.rbgcdn.com/gates-of-olympus.webp".to_string();
        request(&mut s, art.clone());
        assert_eq!(s.commands.sent, vec![Command::FetchImage(art)]);
    }

    #[test]
    fn emote_providers_cdns_are_allowed_and_a_stack_needs_every_part_allowed() {
        let mut s = State::default();
        for url in [
            "https://cdn.7tv.app/emote/a/2x.webp",
            "https://cdn.betterttv.net/emote/b/2x.png",
            "https://cdn.frankerfacez.com/emote/1/2",
        ] {
            request(&mut s, url.into());
        }
        assert_eq!(s.commands.sent.len(), 3);
        request(
            &mut s,
            stack(
                "https://cdn.7tv.app/emote/a/2x.webp",
                &["https://evil.example/x.webp"],
            ),
        );
        assert_eq!(s.commands.sent.len(), 3, "a stack with an unknown host");
        let key = stack(
            &emote_url("25", false),
            &["https://cdn.7tv.app/emote/z/2x_static.webp"],
        );
        request(&mut s, key.clone());
        assert_eq!(s.commands.sent.last(), Some(&Command::FetchImage(key)));
        // A forged key cannot smuggle a line break into a URL or carry more overlays than are drawn.
        let many: Vec<&str> = vec!["https://cdn.7tv.app/emote/z/2x.webp"; 9];
        request(&mut s, format!("{STACK}{}", many.join("\n")));
        assert_eq!(s.commands.sent.len(), 4);
    }

    #[test]
    fn overlays_are_scaled_to_the_base_and_centred_over_it() {
        let base = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255]));
        // Twice as wide and tall: it is drawn at the base's height, so twice the base's width.
        let wide = RgbaImage::from_pixel(16, 8, Rgba([0, 0, 255, 128]));
        let Some(stacked) = compose(&[base.clone(), wide]) else {
            panic!("no stack");
        };
        assert_eq!(stacked.dimensions(), (8, 4));
        // The base sits in the middle under the half-transparent overlay; its edges show the overlay alone.
        assert_eq!(stacked.get_pixel(0, 0)[2], 255);
        assert!(stacked.get_pixel(4, 2)[0] > 100);
        assert!(stacked.get_pixel(4, 2)[2] > 100);
        assert!(compose(&[]).is_none());
        assert_eq!(
            compose(&[base]).map(|image| image.dimensions()),
            Some((4, 4))
        );
    }
}
