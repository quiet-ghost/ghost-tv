//! Sample images for headless scenes (README and site screenshots): with
//! `GHOST_TV_SCENE_IMAGES=<dir>` set, a `--snap` run draws the screenshot scenes' thumbnails,
//! avatars, live previews, box art and the player's still frame from files in `<dir>`, named as
//! the sample data below names them (`bbb-meadow.png`, …; `scripts/screenshot-images` fetches
//! the set, `docs/images/CREDITS.md` credits it). Unset, or in a windowed run, nothing here
//! happens: scenes keep their placeholder data. Nothing here touches the network.
//!
//! Sample image URLs are `scene:<name>`; Twitch's helpers may add a size (`scene:<name>-188x250`
//! for box art), which is dropped when the file is looked up.

use ghost_images::{Fetch, Images};
use media_core::{Platform, Video, Visited};
use rune::Waker;
use std::path::PathBuf;
use std::sync::Arc;

use super::App;

const VAR: &str = "GHOST_TV_SCENE_IMAGES";
const SCHEME: &str = "scene:";
/// Scene images decode at 2x, so they stay sharp at any `--scale` up to it.
const SCALE: f32 = 2.0;

/// The folder of sample images, in a headless run with `GHOST_TV_SCENE_IMAGES` set.
fn dir() -> Option<PathBuf> {
    if !crate::app::headless() {
        return None;
    }
    std::env::var_os(VAR).filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// Whether the scenes use the sample images (and the sample data that fits them).
pub fn on() -> bool {
    dir().is_some()
}

/// The scenes' images, read from the folder (at setup; `s.thumbs` stays unset otherwise).
pub fn attach(s: &mut App, waker: &Waker) {
    if let Some(dir) = dir() {
        let mut images = Images::with_fetch(waker.clone(), SCALE, from_dir(dir));
        if super::demo::on() {
            images.show_when(s.demo.gate());
        }
        s.thumbs = Some(images);
    }
}

/// Whether the scene's images are all in and decoded (`--settle` waits for it).
pub fn settled(s: &App) -> bool {
    s.thumbs.as_ref().is_none_or(Images::settled)
}

/// Reads `scene:` URLs from `dir`, and a demo category's box art by Twitch's URL for its id (a
/// category's page asks for it so); nothing else.
fn from_dir(dir: PathBuf) -> Fetch {
    Arc::new(move |_, url| {
        let name = file_name(url).map(str::to_owned).or_else(|| box_art(url))?;
        ["jpg", "png", "webp"].iter().find_map(|ext| std::fs::read(dir.join(format!("{name}.{ext}"))).ok())
    })
}

/// The picture of a demo category's box art, from Twitch's URL for it by id
/// (`…/ttv-boxart/<id>-<w>x<h>.jpg`, `helix::box_art`).
fn box_art(url: &str) -> Option<String> {
    let id = url.strip_prefix("https://static-cdn.jtvnw.net/ttv-boxart/")?.split('-').next()?;
    let art = super::demo_data::categories().into_iter().find(|c| c.id == id)?.box_art_url;
    file_name(&art.replace("{width}x{height}", "1x1")).map(str::to_owned)
}

/// The file a `scene:` URL names (without its extension), its size suffix dropped; `None` for
/// any other URL or a name that isn't plain `a-z0-9-`.
fn file_name(url: &str) -> Option<&str> {
    let name = url.strip_prefix(SCHEME)?;
    let sized = |dims: &str| dims.split_once('x').is_some_and(|(w, h)| [w, h].iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())));
    let name = match name.rsplit_once('-') {
        Some((head, dims)) if sized(dims) => head,
        _ => name,
    };
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).then_some(name)
}

pub fn url(name: &str) -> String {
    format!("{SCHEME}{name}")
}

/// Home's videos: open movies and space archive footage.
pub fn videos() -> Vec<Video> {
    const OPEN_MOVIES: (&str, &str) = ("Open Movie Studio", "bbb-portrait");
    const SPACE: (&str, &str) = ("Space Archive", "earthrise");
    const ORBIT: (&str, &str) = ("Orbital Views", "blue-marble");
    const LLAMAS: (&str, &str) = ("Llama Lab", "llama-drama");
    const RENDER: (&str, &str) = ("Render Club", "coffee-run");
    const VAULT: (&str, &str) = ("Short Film Vault", "ed-machine");
    let videos = [
        ("bbb-meadow", "Big Buck Bunny – 4K remaster", OPEN_MOVIES, "10:34", "2.4M views · 3 weeks ago"),
        ("artemis-night", "Artemis I launch from the pad – full countdown", SPACE, "1:12:08", "861K views · 1 year ago"),
        ("iss", "ISS live: Earth from orbit 🌍", ORBIT, "LIVE", "4.1K watching"),
        ("sintel-dragon", "Sintel – the full short film, remastered", OPEN_MOVIES, "14:48", "5.3M views · 6 years ago"),
        ("llamigos", "Caminandes 3: Llamigos", LLAMAS, "2:30", "1.1M views · 2 years ago"),
        ("earthrise", "Earthrise, restored: Apollo 8's famous photo", SPACE, "6:21", "312K views · 5 months ago"),
        ("cosmos", "Cosmos Laundromat – First Cycle", VAULT, "12:10", "2.7M views · 8 years ago"),
        ("charge", "CHARGE – an open movie from Blender Studio", OPEN_MOVIES, "4:20", "1.6M views · 1 year ago"),
        ("aurora", "Aurora australis from the space station, timelapse", ORBIT, "8:45", "604K views · 4 years ago"),
        ("tos-city", "Tears of Steel: building the VFX city shots", RENDER, "18:02", "97K views · 2 weeks ago"),
        ("sprite-fright", "Sprite Fright concept art: from sketch to screen", RENDER, "22:15", "143K views · 3 years ago"),
        ("blue-marble", "One day on Earth in four minutes", ORBIT, "4:02", "1.9M views · 7 years ago"),
        ("elephants-dream", "Elephants Dream – the first open movie (2006)", VAULT, "10:54", "488K views · 9 years ago"),
        ("saturn-rollout", "Saturn V rollout, 1969: archive photos in 4K", SPACE, "27:40", "226K views · 1 month ago"),
    ];
    videos
        .into_iter()
        .map(|(image, title, (author, avatar), duration, metadata)| Video {
            video_id: format!("scene-{image}"),
            title: title.into(),
            author: author.into(),
            duration: duration.into(),
            thumbnail_url: Some(url(image)),
            metadata: metadata.into(),
            channel_id: Some(format!("scene-channel-{avatar}")),
            channel_avatar: Some(url(avatar)),
            platform: Platform::YouTube,
        })
        .collect()
}

/// Twitch's live channels: login, name, title, category, viewers, preview and avatar.
const STREAMS: [(&str, &str, &str, &str, u64, &str, &str); 10] = [
    ("orbitcam", "OrbitCam", "24/7 view from orbit: Earth, docking replays and chill music", "Science & Technology", 12_840, "atlantis", "blue-marble"),
    ("lunarradio", "LunarRadio", "lofi beats to watch rockets launch to 🚀", "Music", 7_730, "artemis-day", "earthrise"),
    ("pixelforge", "PixelForge", "Painting a fantasy heroine, ask me anything about brushes", "Art", 3_410, "sintel-painting", "sintel-dragon"),
    ("roverwatch", "RoverWatch", "Ingenuity's flight logs: reading the data live", "Science & Technology", 2_960, "ingenuity", "night-lights"),
    ("llamalounge", "LlamaLounge", "Caminandes watch party + viewer polls 🦙", "Just Chatting", 2_205, "llama-night", "llama-drama"),
    ("bunnyhoptv", "BunnyHopTV", "Big Buck Bunny frame-by-frame commentary", "Just Chatting", 1_480, "bbb-bow", "bbb-portrait"),
    ("groundcontrol", "GroundControl", "City lights from orbit: a live map tour", "Travel & Outdoors", 1_120, "night-lights", "saturn-rollout"),
    ("nightshiftrenders", "NightShiftRenders", "Rendering a machine room overnight, timelapse at 2x", "Software and Game Development", 960, "ed-machine", "elephants-dream"),
    ("studiosprite", "StudioSprite", "Concept art critique night: send me your sketches", "Art", 640, "coffee-run", "sprite-fright"),
    ("forestwalks", "ForestWalks", "Slow forest walk, birdsong, no talking", "Travel & Outdoors", 410, "bbb-forest", "bbb-meadow"),
];

/// Twitch's Following: live streams with previews, their avatars set as Helix would give them.
pub fn streams(s: &mut App) -> Vec<ghost_module_twitch::helix::LiveStream> {
    STREAMS
        .iter()
        .enumerate()
        .map(|(i, &(login, name, title, game, viewers, preview, avatar))| {
            s.twitch.set_avatar(login, &url(avatar));
            ghost_module_twitch::helix::LiveStream {
                user_id: format!("{}", 1000 + i),
                user_login: login.into(),
                user_name: name.into(),
                game_name: game.into(),
                title: title.into(),
                viewer_count: viewers,
                language: "en".into(),
                thumbnail_url: url(preview),
                ..Default::default()
            }
        })
        .collect()
}

/// Twitch's Channels: every channel followed, the live ones (ringed, with viewers and title)
/// first, then the offline ones.
pub fn channels() -> Vec<ghost_module_twitch::helix::ChannelEntry> {
    use ghost_module_twitch::helix::{ChannelEntry, OnAir};
    STREAMS
        .iter()
        .enumerate()
        .map(|(i, &(login, name, title, game, viewers, _, avatar))| ChannelEntry {
            id: format!("{}", 1000 + i),
            login: login.into(),
            name: name.into(),
            live: (i < 6).then(|| OnAir { title: title.into(), game: game.into(), viewers: Some(viewers) }),
            avatar: Some(url(avatar)),
        })
        .collect()
}

/// Browse's categories, with box art.
pub fn categories() -> Vec<ghost_module_twitch::helix::Category> {
    [
        ("Open Movies", "bbb-poster"),
        ("Fantasy", "sintel-poster"),
        ("Sci-Fi Shorts", "cosmos-poster"),
        ("Nature", "spring-poster"),
        ("Space", "saturn-rollout"),
        ("Animals", "llama-drama"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, art))| ghost_module_twitch::helix::Category { id: format!("{}", 500 + i), name: name.into(), box_art_url: format!("{}-{{width}}x{{height}}", url(art)) })
    .collect()
}

/// Recent visits for the palette (what, how long ago in ms): searches, a channel, a stream and a
/// video.
pub fn visits(s: &mut App) -> [(Visited, i64); 5] {
    let video = videos().swap_remove(3);
    let (login, name, title, _, _, _, avatar) = STREAMS[0];
    s.twitch.set_avatar(login, &url(avatar));
    let mut stream = ghost_module_twitch::channel_video(login);
    (stream.title, stream.author) = (title.into(), name.into());
    [
        (Visited::Search { query: "open movies".into() }, 6 * 86_400_000),
        (Visited::Channel { channel_id: "scene-channel-bbb-portrait".into(), title: "Open Movie Studio".into() }, 5 * 3_600_000),
        (Visited::Video { video: stream }, 4 * 3_600_000),
        (Visited::Search { query: "artemis launch".into() }, 3 * 3_600_000),
        (Visited::Video { video }, 12 * 60_000),
    ]
}

#[cfg(test)]
mod tests {
    use super::{file_name, url};

    #[test]
    fn scene_urls_name_files_in_the_folder_and_nothing_else_does() {
        assert_eq!(file_name(&url("bbb-meadow")), Some("bbb-meadow"));
        assert_eq!(file_name("scene:bbb-poster-188x250"), Some("bbb-poster"), "box art's size goes");
        assert_eq!(file_name("scene:sprite-fright"), Some("sprite-fright"), "a word after a dash stays");
        assert_eq!(file_name("https://i.ytimg.com/vi/x/hq720.jpg"), None);
        assert_eq!(file_name("https://static-cdn.jtvnw.net/ttv-boxart/500-188x250.jpg"), None);
        assert_eq!(super::box_art("https://static-cdn.jtvnw.net/ttv-boxart/500-188x250.jpg").as_deref(), Some("bbb-poster"), "a demo category's art by its id");
        assert_eq!(super::box_art("https://static-cdn.jtvnw.net/ttv-boxart/33214-188x250.jpg"), None);
        for bad in ["scene:", "scene:../secret", "scene:a/b", "scene:Big", "scene:-188x250"] {
            assert_eq!(file_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn off_outside_headless_runs() {
        // Tests aren't `--snap` runs: scenes keep their placeholder data whatever the env says.
        assert!(!super::on());
    }
}
