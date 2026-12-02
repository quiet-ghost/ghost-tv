//! Remote images (docs/architecture-plan.md §4): thumbnails and channel art fetched on a small
//! thread pool (newest request first, so what's on screen wins while scrolling), kept on disk by
//! id, and decoded off the UI thread at card size by Rune's `ImageCache`. The view asks with
//! [`Images::get`]; `poll` hands finished bytes over. Only HTTPS hosts its consumers name are
//! fetched ([`Hosts`]).
//!
//! What the view reads stays, even past [`KEEP`]: a grid mounts rows two screens either side of the
//! one shown (Rune's `virtual_rows` overscan), and dropping an image a mounted card holds frees
//! nothing but makes the card fetch it again, evicting another, so the grid would flicker.

#![forbid(unsafe_code)]

use rune::{ImageCache, Pixels, Waker};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

const FETCHERS: usize = 6;
/// Decoded images kept (a thumbnail about 1.2 MB at 1.5x, an avatar a few KB) once the view
/// stops reading them, least recently read first. What it still reads stays, past this.
const KEEP: usize = 160;
/// Decode width in points: the widest grid card.
pub const DECODE_PT: f32 = 420.0;
const MAX_BYTES: u64 = 4 << 20;

struct Job {
    id: String,
    url: String,
    /// Decode width in points.
    pt: f32,
}

struct Queue {
    jobs: Mutex<Vec<Job>>,
    ready: Condvar,
}

/// A decoded (or decoding) image and the generation the view last read it in.
struct Entry {
    image: rune::Image,
    read: Cell<u64>,
}

pub struct Images {
    cache: ImageCache,
    scale: f32,
    images: RefCell<HashMap<String, Entry>>,
    requested: RefCell<HashSet<String>>,
    queue: Arc<Queue>,
    done: mpsc::Receiver<(String, f32, Vec<u8>)>,
    /// What the view's reads are stamped with. `poll` starts a new generation when images arrive
    /// (that change re-runs the view, which builds every mounted card again), if the view read
    /// anything in this one.
    generation: Cell<u64>,
    /// The view read an image in the current generation.
    read_since: Cell<bool>,
    /// Images read in this generation or later are mounted: every card built since the view last
    /// re-ran (and every row Rune mounted since without re-running it) asked for them.
    mounted_from: u64,
    show_when: Option<ShowWhen>,
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Where an image's bytes come from, given its cache id and URL: the disk cache, then the network
/// (`Images::new`); tests hand in their own.
pub type Fetch = Arc<dyn Fn(&str, &str) -> Option<Vec<u8>> + Send + Sync>;

/// Holds images back from the view ([`Images::show_when`]): asked with an image's cache id and,
/// when the view names it, its URL, each time the view reads it; the image shows once it says so.
pub type ShowWhen = Box<dyn Fn(&str, Option<&str>) -> bool + Send>;

/// The HTTPS hosts images may come from: each consumer adds its own (YouTube's image hosts, Twitch's
/// CDN), and nothing else is fetched.
#[derive(Clone, Debug, Default)]
pub struct Hosts(Vec<&'static str>);

impl Hosts {
    /// Also allows URLs starting with any of `prefixes` (`https://host/`; others are ignored, so
    /// a prefix can't widen to another scheme or host).
    pub fn allow(mut self, prefixes: &'static [&'static str]) -> Self {
        self.0.extend(prefixes.iter().copied().filter(|p| p.starts_with("https://") && p.ends_with('/') && p.len() > "https:///".len()));
        self
    }

    pub fn allows(&self, url: &str) -> bool {
        self.0.iter().any(|p| url.starts_with(p))
    }
}

/// Where images come from and stay.
#[derive(Clone, Debug)]
pub struct Config {
    /// The disk cache (the app's under the OS cache folder); `None`: memory only.
    pub cache: Option<PathBuf>,
    pub hosts: Hosts,
}

impl Images {
    pub fn new(waker: Waker, scale: f32, config: Config) -> Self {
        let Config { cache, hosts } = config;
        if let Some(dir) = &cache {
            std::fs::create_dir_all(dir).ok();
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let fetch: Fetch = Arc::new(move |id, url| {
            let Some(dir) = &cache else { return fetch(&agent, &hosts, url) };
            let path = dir.join(format!("{id}.jpg"));
            match std::fs::read(&path) {
                Ok(bytes) if !bytes.is_empty() => Some(bytes),
                _ => fetch(&agent, &hosts, url).inspect(|bytes| {
                    let tmp = path.with_extension("part");
                    if std::fs::write(&tmp, bytes).is_ok() {
                        std::fs::rename(&tmp, &path).ok();
                    }
                }),
            }
        });
        Self::with_fetch(waker, scale, fetch)
    }

    /// Thumbnails whose bytes come from `fetch`, on the fetcher threads.
    pub fn with_fetch(waker: Waker, scale: f32, fetch: Fetch) -> Self {
        let queue = Arc::new(Queue { jobs: Mutex::new(Vec::new()), ready: Condvar::new() });
        let (tx, done) = mpsc::channel();
        for i in 0..FETCHERS {
            let (queue, tx, waker, fetch) = (queue.clone(), tx.clone(), waker.clone(), fetch.clone());
            std::thread::Builder::new().name(format!("thumb-fetch-{i}")).spawn(move || loop {
                let job = {
                    let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if let Some(job) = jobs.pop() {
                            break job;
                        }
                        jobs = queue.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
                    }
                };
                if let Some(bytes) = fetch(&job.id, &job.url) {
                    if tx.send((job.id, job.pt, bytes)).is_err() {
                        return;
                    }
                    waker();
                }
            }).ok();
        }
        Self {
            cache: ImageCache::new(waker),
            scale,
            images: RefCell::default(),
            requested: RefCell::default(),
            queue,
            done,
            generation: Cell::new(1),
            read_since: Cell::new(false),
            mounted_from: 1,
            show_when: None,
        }
    }

    /// Shows an image in hand only once `gate` says so, as if it were still on its way (a
    /// scripted demo's simulated network, `ghost-tv`'s `app::scenes::demo`). Unset, as everywhere
    /// else, images show as soon as they arrive.
    pub fn show_when(&mut self, gate: ShowWhen) {
        self.show_when = Some(gate);
    }

    fn shown(&self, id: &str, url: Option<&str>) -> bool {
        self.show_when.as_ref().is_none_or(|gate| gate(id, url))
    }

    /// The thumbnail's pixels once decoded (or decoding); asks for it the first time.
    pub fn get(&self, id: &str, url: Option<&str>) -> Option<Pixels> {
        self.get_sized(id, url, DECODE_PT)
    }

    /// Channel art (an avatar, a banner) by URL, decoded `pt` points wide.
    pub fn image(&self, url: Option<&str>, pt: f32) -> Option<Pixels> {
        let url = url?;
        self.get_sized(&image_id(url), Some(url), pt)
    }

    fn get_sized(&self, id: &str, url: Option<&str>, pt: f32) -> Option<Pixels> {
        // Asked before the image is in hand too: a gate counts from the view's first read.
        let shown = self.shown(id, url);
        if let Some(entry) = self.images.borrow().get(id) {
            self.mark_read(entry);
            return shown.then(|| entry.image.pixels().clone());
        }
        let url = url?;
        if safe_id(id) && self.requested.borrow_mut().insert(id.to_owned()) {
            let mut jobs = self.queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
            jobs.push(Job { id: id.to_owned(), url: url.to_owned(), pt });
            self.queue.ready.notify_one();
        }
        None
    }

    /// Whether a thumbnail is in hand, for memo versions. A card asks on every build, so this
    /// counts as the view reading it: it stays while the card is mounted.
    pub fn has(&self, id: &str) -> bool {
        self.images.borrow().get(id).inspect(|e| self.mark_read(e)).is_some() && self.shown(id, None)
    }

    fn mark_read(&self, entry: &Entry) {
        entry.read.set(self.generation.get());
        self.read_since.set(true);
    }

    /// Whether channel art (`image`'s) is in hand, for memo versions.
    pub fn has_image(&self, url: Option<&str>) -> bool {
        url.is_some_and(|u| self.has(&image_id(u)))
    }

    /// Whether everything asked for has arrived and finished decoding (or failed to): headless
    /// scenes with sample images wait on this (`--settle`) before the snapshot.
    pub fn settled(&self) -> bool {
        let images = self.images.borrow();
        self.requested.borrow().iter().all(|id| images.get(id).is_some_and(|e| e.image.is_ready()))
    }

    /// Whether the thumbnail `id` (or channel art by URL) is decoded: a card built now draws it.
    #[cfg(any(test, feature = "fake"))]
    pub fn decoded(&self, id: &str) -> bool {
        self.images.borrow().get(id).is_some_and(|e| e.image.is_ready() && e.image.error().is_none())
    }

    /// How many images are kept, decoded or decoding.
    #[cfg(any(test, feature = "fake"))]
    pub fn kept(&self) -> usize {
        self.images.borrow().len()
    }

    #[cfg(any(test, feature = "fake"))]
    pub fn decoded_image(&self, url: &str) -> bool {
        self.decoded(&image_id(url))
    }

    /// Device pixels per point: images decode at this.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Starts decoding what the fetchers brought. True when a card has new pixels to draw.
    pub fn poll(&mut self) -> bool {
        let arrived: Vec<_> = self.done.try_iter().collect();
        if arrived.is_empty() {
            return false;
        }
        // The last arrival re-ran the view, which read every mounted card's images: a new
        // generation starts, and what was read in the last one is what's mounted. With nothing
        // read since (no frame between two polls), the last one still says what's mounted.
        if self.read_since.replace(false) {
            self.mounted_from = self.generation.get();
            self.generation.set(self.mounted_from + 1);
        }
        let mut images = self.images.borrow_mut();
        for (id, pt, bytes) in arrived {
            // A mounted card asked for it: mounted until the view's reads say otherwise.
            let read = Cell::new(self.generation.get());
            images.insert(id, Entry { image: self.cache.load_scaled(bytes, pt, self.scale), read });
        }
        let excess = images.len().saturating_sub(KEEP);
        if excess > 0 {
            let mut idle: Vec<(u64, String)> = images
                .iter()
                .filter(|(_, e)| e.read.get() < self.mounted_from)
                .map(|(id, e)| (e.read.get(), id.clone()))
                .collect();
            idle.sort_unstable();
            let mut requested = self.requested.borrow_mut();
            for (_, id) in idle.into_iter().take(excess) {
                images.remove(&id);
                requested.remove(&id);
            }
        }
        true
    }
}

/// A file-safe cache id for an image URL (FNV-1a; collisions only cost a wrong cached image).
fn image_id(url: &str) -> String {
    let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("img-{hash:016x}")
}

fn fetch(agent: &ureq::Agent, hosts: &Hosts, url: &str) -> Option<Vec<u8>> {
    if !hosts.allows(url) {
        return None;
    }
    let mut response = agent.get(url).call().ok()?;
    response.body_mut().with_config().limit(MAX_BYTES).read_to_vec().ok()
}

/// Images served from memory for headless tests: no disk, no network (feature `fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake {
    use super::Images;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A `w` × `h` 24-bit BMP of one colour: a stand-in image Rune decodes.
    fn bmp(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let stride = (w * 3).div_ceil(4) * 4;
        let size = 54 + stride * h;
        let mut b = Vec::with_capacity(size as usize);
        b.extend_from_slice(b"BM");
        for v in [size, 0, 54, 40, w, h] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        for v in [0, stride * h, 2835, 2835, 0, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let mut row: Vec<u8> = (0..w).flat_map(|_| [rgb[2], rgb[1], rgb[0]]).collect();
        row.resize(stride as usize, 0);
        for _ in 0..h {
            b.extend_from_slice(&row);
        }
        b
    }

    /// Thumbnails whose every fetch (counted in `fetches`) is a small solid image: square for
    /// channel art (`yt3.` URLs), 16:9 otherwise.
    pub fn images(fetches: Arc<AtomicUsize>) -> Images {
        Images::with_fetch(
            Arc::new(|| {}),
            1.0,
            Arc::new(move |_, url| {
                fetches.fetch_add(1, Ordering::Relaxed);
                let n = url.bytes().fold(0u8, |a, b| a.wrapping_add(b));
                Some(if url.contains("yt3.") { bmp(16, 16, [n, 90, 200]) } else { bmp(64, 36, [200, n, 90]) })
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Hosts, Images, KEEP, image_id, safe_id};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn url(id: &str) -> String {
        format!("https://i.ytimg.com/vi/{id}/hq720.jpg")
    }

    /// One view build: every mounted card asks for its thumbnail (its memo version, then the
    /// image when it builds).
    fn build(t: &Images, mounted: &[String]) {
        for id in mounted {
            if !t.has(id) {
                t.get(id, Some(&url(id)));
            }
        }
    }

    /// Polls and builds, as the app's frames do, until every mounted card has its thumbnail.
    fn settle(t: &mut Images, mounted: &[String]) {
        build(t, mounted);
        for _ in 0..2000 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            t.poll();
            build(t, mounted);
            if mounted.iter().all(|id| t.decoded(id)) {
                return;
            }
        }
        panic!("thumbnails never arrived");
    }

    #[test]
    fn a_gate_holds_an_image_in_hand_back_until_it_says_so() {
        let mut t = super::fake::images(Arc::new(AtomicUsize::new(0)));
        let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate = open.clone();
        t.show_when(Box::new(move |_, _| gate.load(Ordering::Relaxed)));
        let id = "gated".to_owned();
        for _ in 0..2000 {
            t.get(&id, Some(&url(&id)));
            t.poll();
            if t.decoded(&id) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(t.decoded(&id), "the image arrived");
        assert!(t.get(&id, Some(&url(&id))).is_none() && !t.has(&id), "held back");
        open.store(true, Ordering::Relaxed);
        assert!(t.get(&id, Some(&url(&id))).is_some() && t.has(&id), "shown once the gate opens");
    }

    #[test]
    fn what_the_view_reads_stays_past_keep_and_what_it_stopped_reading_goes() {
        let fetches = Arc::new(AtomicUsize::new(0));
        let mut t = super::fake::images(fetches.clone());
        let ids: Vec<String> = (0..KEEP + 40).map(|i| format!("v{i:05}")).collect();
        // A big window's grid mounts more cards than KEEP: none is dropped, none fetched twice.
        settle(&mut t, &ids);
        assert_eq!(t.kept(), ids.len());
        assert_eq!(fetches.load(Ordering::Relaxed), ids.len());
        // Scrolled on: the first hundred cards unmount, twenty new ones come in over two windows.
        // What the view no longer reads goes, least recently read first, down to KEEP; what it
        // reads stays.
        let scrolled = |n: usize| -> Vec<String> { ids[100..].iter().cloned().chain((0..n).map(|i| format!("n{i:05}"))).collect() };
        settle(&mut t, &scrolled(10));
        let mounted = scrolled(20);
        settle(&mut t, &mounted);
        assert_eq!(t.kept(), KEEP);
        assert!(mounted.iter().all(|id| t.has(id)));
        assert_eq!(fetches.load(Ordering::Relaxed), ids.len() + 20, "nothing mounted was fetched again");
        // A card scrolled back to asks again and gets it.
        assert!(!t.has(&ids[0]));
        settle(&mut t, &ids[..1]);
        assert!(t.decoded(&ids[0]));
    }

    #[test]
    fn settled_once_everything_asked_for_has_decoded() {
        let mut t = super::fake::images(Arc::new(AtomicUsize::new(0)));
        assert!(t.settled(), "nothing asked for yet");
        let ids: Vec<String> = (0..3).map(|i| format!("v{i:05}")).collect();
        build(&t, &ids);
        assert!(!t.settled(), "asked for, not here yet");
        settle(&mut t, &ids);
        assert!(t.settled());
        t.image(Some("https://yt3.ggpht.com/avatar"), 36.0);
        assert!(!t.settled(), "channel art counts too");
    }

    #[test]
    fn image_ids_are_stable_file_names_and_only_named_https_hosts_are_fetched() {
        let id = image_id("https://yt3.googleusercontent.com/abc=w2560");
        assert_eq!(id, image_id("https://yt3.googleusercontent.com/abc=w2560"));
        assert_ne!(id, image_id("https://yt3.googleusercontent.com/abd=w2560"));
        assert!(safe_id(&id));
        let hosts = Hosts::default().allow(&["https://yt3.ggpht.com/", "https://i.ytimg.com/"]).allow(&["https://static-cdn.jtvnw.net/"]);
        assert!(hosts.allows("https://yt3.ggpht.com/x") && hosts.allows("https://i.ytimg.com/vi/x/hq720.jpg"));
        assert!(!hosts.allows("https://yt3.ggpht.com.evil.example/x") && !hosts.allows("http://i.ytimg.com/x"));
        assert!(hosts.allows("https://static-cdn.jtvnw.net/previews-ttv/live_user_x-960x540.jpg"));
        assert!(!hosts.allows("https://static-cdn.jtvnw.net.evil.example/x"));
        let loose = Hosts::default().allow(&["http://i.ytimg.com/", "https://", "https://example.com"]);
        assert!(!loose.allows("http://i.ytimg.com/x") && !loose.allows("https://example.com.evil/x"), "only https://host/ prefixes count");
        assert!(!Hosts::default().allows("https://i.ytimg.com/x"), "nothing unless a consumer names it");
    }
}
