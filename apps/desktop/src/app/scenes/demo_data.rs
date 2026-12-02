//! What the demo scenes' pages hold (`super::demo`): sample videos, channels, playlists,
//! Shorts, categories and search suggestions over the openly licensed sample images
//! (`super::scene_images`). Every name is made up.

use super::scene_images::{self, url};
use ghost_module_youtube::protocol::{ChannelInfo, ChannelSort, ChannelTab, Playlist, VideoDetails};
use media_core::{Platform, Video};

/// A sample video: its picture, title, channel (name, avatar), length and views.
type Sample = (&'static str, &'static str, (&'static str, &'static str), &'static str, &'static str);

/// More of Home, after the screenshot scenes' fourteen: a feed long enough to scroll.
const MORE: [Sample; 10] = [
    ("atlantis", "Shuttle Atlantis undocks: the last look back", ("Space Archive", "earthrise"), "9:12", "402K views · 2 years ago"),
    ("sintel-painting", "Painting Sintel: a two-hour digital portrait", ("Render Club", "coffee-run"), "2:04:31", "88K views · 4 days ago"),
    ("llama-night", "Caminandes: the night scene, shot by shot", ("Llama Lab", "llama-drama"), "11:40", "64K views · 1 week ago"),
    ("ed-machine", "Inside the machine: Elephants Dream's sets", ("Short Film Vault", "ed-machine"), "16:05", "211K views · 3 years ago"),
    ("artemis-day", "Artemis I from the press site, in daylight", ("Space Archive", "earthrise"), "7:58", "1.3M views · 1 year ago"),
    ("bbb-bow", "Big Buck Bunny's bow: every frame of the shot", ("Open Movie Studio", "bbb-portrait"), "3:17", "540K views · 5 months ago"),
    ("ingenuity", "Ingenuity up close: Mastcam-Z's best shots", ("Orbital Views", "blue-marble"), "5:46", "730K views · 2 years ago"),
    ("coffee-run", "Coffee Run: concept to final frame", ("Render Club", "coffee-run"), "13:22", "120K views · 6 months ago"),
    ("night-lights", "Earth at night, one city at a time", ("Orbital Views", "blue-marble"), "21:09", "2.2M views · 4 years ago"),
    ("bbb-forest", "A walk in Big Buck Bunny's forest, 4K", ("Open Movie Studio", "bbb-portrait"), "1:00:00", "3.1M views · 2 years ago"),
];

fn video(image: &str, title: &str, (author, avatar): (&str, &str), duration: &str, metadata: &str) -> Video {
    Video {
        video_id: format!("scene-{image}"),
        title: title.into(),
        author: author.into(),
        duration: duration.into(),
        thumbnail_url: Some(url(image)),
        metadata: metadata.into(),
        channel_id: Some(channel_id(author)),
        channel_avatar: Some(url(avatar)),
        platform: Platform::YouTube,
    }
}

/// A sample channel's id, from its name.
pub fn channel_id(name: &str) -> String {
    format!("scene-channel-{}", name.to_lowercase().replace(' ', "-"))
}

/// Home: the screenshot scenes' videos, then more.
pub fn home() -> Vec<Video> {
    let mut videos = scene_images::videos();
    videos.iter_mut().for_each(|v| v.channel_id = Some(channel_id(&v.author)));
    videos.extend(MORE.iter().map(|&(image, title, by, duration, metadata)| video(image, title, by, duration, metadata)));
    videos
}

/// Subscriptions: the newest from the channels followed, newest first.
pub fn subscriptions() -> Vec<Video> {
    let ages = ["12 minutes ago", "1 hour ago", "3 hours ago", "5 hours ago", "9 hours ago", "1 day ago", "1 day ago", "2 days ago", "2 days ago", "3 days ago", "4 days ago", "5 days ago"];
    let order = ["charge", "aurora", "bbb-bow", "tos-city", "artemis-day", "llama-night", "ingenuity", "cosmos", "sintel-painting", "llamigos", "sintel-dragon", "night-lights", "coffee-run", "saturn-rollout", "elephants-dream", "bbb-forest"];
    let all = home();
    order
        .iter()
        .enumerate()
        .filter_map(|(i, id)| {
            let mut v = all.iter().find(|v| v.video_id.ends_with(id))?.clone();
            let views = v.metadata.split(" · ").next().unwrap_or_default().to_owned();
            v.metadata = format!("{views} · {}", ages.get(i).copied().unwrap_or("1 week ago"));
            Some(v)
        })
        .collect()
}

/// History: what was watched lately, the open movies first.
pub fn history() -> Vec<Video> {
    let order = ["sintel-dragon", "bbb-bow", "cosmos", "earthrise", "llama-night", "charge", "aurora", "tos-city", "saturn-rollout"];
    let all = home();
    order.iter().filter_map(|id| all.iter().find(|v| v.video_id.ends_with(id)).cloned()).collect()
}

/// Watch later: saved for the evening, the long ones.
pub fn watch_later() -> Vec<Video> {
    pick(&["bbb-forest", "sintel-painting", "night-lights", "saturn-rollout", "artemis-night", "tos-city", "sprite-fright", "ed-machine"])
}

/// Liked videos.
pub fn liked() -> Vec<Video> {
    pick(&["charge", "llamigos", "bbb-meadow", "aurora", "blue-marble", "coffee-run", "cosmos", "atlantis", "ingenuity"])
}

/// Home's videos named by their pictures, in that order.
fn pick(order: &[&str]) -> Vec<Video> {
    let all = home();
    order.iter().filter_map(|id| all.iter().find(|v| v.video_id == format!("scene-{id}")).cloned()).collect()
}

/// Shorts: vertical cards, the posters and portraits first.
pub fn shorts() -> Vec<Video> {
    let shorts = [
        ("bbb-poster", "The bunny's comeback in 30 seconds", "2.1M views"),
        ("sintel-poster", "Sintel's dragon, sketch to screen", "880K views"),
        ("cosmos-poster", "One shot from Cosmos Laundromat", "412K views"),
        ("spring-poster", "Spring: the forest spirit wakes", "1.4M views"),
        ("bbb-portrait", "Close-up: fur in Blender, real time", "655K views"),
        ("llama-drama", "Llama vs. fence, round two", "3.3M views"),
        ("saturn-rollout", "Saturn V rollout in 20 seconds", "970K views"),
        ("iss", "The station passes overhead tonight", "248K views"),
        ("sprite-fright", "Sprite Fright: the mushroom scare", "1.9M views"),
        ("ingenuity", "Ingenuity's shadow on Mars", "702K views"),
        ("aurora", "Aurora from orbit, sped up", "5.6M views"),
        ("llamigos", "Two llamas, one snack", "2.8M views"),
    ];
    shorts
        .iter()
        .map(|&(image, title, views)| Video {
            video_id: format!("scene-short-{image}"),
            title: title.into(),
            author: String::new(),
            duration: "SHORTS".into(),
            thumbnail_url: Some(url(image)),
            metadata: views.into(),
            channel_id: None,
            channel_avatar: None,
            platform: Platform::YouTube,
        })
        .collect()
}

/// What a search finds: the videos whose title or channel has the most of the words typed first,
/// then the open movies.
pub fn found(query: &str) -> Vec<Video> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let score = |v: &Video| words.iter().filter(|w| v.title.to_lowercase().contains(w.as_str()) || v.author.to_lowercase().contains(w.as_str())).count();
    let (mut hits, rest): (Vec<Video>, Vec<Video>) = home().into_iter().partition(|v| score(v) > 0);
    hits.sort_by_key(|v| std::cmp::Reverse(score(v)));
    hits.extend(rest.into_iter().filter(|v| v.author == "Open Movie Studio" || v.author == "Short Film Vault"));
    hits
}

/// A search's second page: the rest of Home.
pub fn found_more(query: &str) -> Vec<Video> {
    let first = found(query);
    home().into_iter().filter(|v| !first.iter().any(|f| f.video_id == v.video_id)).collect()
}

/// YouTube's suggestions for what's typed: the phrases starting with it.
pub fn suggestions(query: &str) -> Vec<String> {
    const PHRASES: [&str; 18] = [
        "big buck bunny", "big buck bunny 4k", "big buck bunny full movie", "big buck bunny 60fps", "big buck bunny blender",
        "sintel", "sintel full movie", "sintel dragon scene", "sintel soundtrack", "sintel blender open movie",
        "space station live", "space shuttle launch", "saturn v rollout",
        "llamigos", "llama drama", "open movies", "orbit timelapse", "open movie studio",
    ];
    let q = query.trim().to_lowercase();
    PHRASES.iter().filter(|p| p.starts_with(&q)).take(5).map(|p| (*p).to_owned()).collect()
}

/// The channels' pages: their header, and what each tab lists.
pub fn channel(channel_id: &str) -> Option<ChannelInfo> {
    let (title, handle, avatar, banner, subscribers, count, description) = [
        ("Open Movie Studio", "@openmoviestudio", "bbb-portrait", "bbb-forest", "1.2M subscribers", "86 videos", "Open movies, made in the open: every frame, model and sound shared for anyone to learn from."),
        ("Space Archive", "@spacearchive", "earthrise", "saturn-rollout", "412K subscribers", "230 videos", "Launches, landings and the archive photos in between, restored in 4K."),
        ("Orbital Views", "@orbitalviews", "blue-marble", "night-lights", "638K subscribers", "154 videos", "Earth from orbit, day and night."),
        ("Llama Lab", "@llamalab", "llama-drama", "llama-night", "95K subscribers", "41 videos", "Short films about two llamas and one fence."),
        ("Render Club", "@renderclub", "coffee-run", "tos-city", "77K subscribers", "112 videos", "Concept art, breakdowns and long renders."),
        ("Short Film Vault", "@shortfilmvault", "ed-machine", "cosmos", "203K subscribers", "64 videos", "The short films that started it all."),
    ]
    .into_iter()
    // The screenshot scenes name a channel by its avatar (`scene_images::videos`).
    .find(|c| self::channel_id(c.0) == channel_id || url(c.2).replace("scene:", "scene-channel-") == channel_id)?;
    Some(ChannelInfo {
        channel_id: channel_id.to_owned(),
        title: title.into(),
        handle: handle.into(),
        avatar_url: Some(url(avatar)),
        banner_url: Some(url(banner)),
        subscribers: subscribers.into(),
        video_count: count.into(),
        description: description.into(),
        tabs: vec![ChannelTab::Videos, ChannelTab::Shorts, ChannelTab::Live, ChannelTab::Playlists],
    })
}

/// A channel's uploads, as `sort` orders them: newest first, most viewed first, or oldest first.
pub fn uploads(channel_id: &str, sort: ChannelSort) -> Vec<Video> {
    let Some(info) = channel(channel_id) else { return Vec::new() };
    let mut videos: Vec<Video> = home().into_iter().filter(|v| v.author == info.title).collect();
    videos.iter_mut().for_each(|v| v.author.clear());
    match sort {
        ChannelSort::Newest => {}
        ChannelSort::Popular => videos.sort_by(|a, b| views(&b.metadata).total_cmp(&views(&a.metadata))),
        ChannelSort::Oldest => videos.reverse(),
    }
    videos
}

/// "2.4M views · …" as a number.
fn views(metadata: &str) -> f64 {
    let count = metadata.split(' ').next().unwrap_or_default();
    let (digits, scale) = match count.chars().last() {
        Some('K') => (&count[..count.len() - 1], 1e3),
        Some('M') => (&count[..count.len() - 1], 1e6),
        _ => (count, 1.0),
    };
    digits.parse::<f64>().unwrap_or(0.0) * scale
}

/// A channel's playlists.
pub fn playlists(channel_id: &str) -> Vec<Playlist> {
    let lists = [("open-movies", "Every open movie, in order", "bbb-poster", "14 videos"), ("making-of", "Making of: from sketch to screen", "sprite-fright", "22 videos"), ("shorts", "Short and sweet", "llamigos", "9 videos"), ("4k", "Remastered in 4K", "sintel-dragon", "6 videos")];
    lists
        .iter()
        .map(|&(id, title, image, count)| Playlist { playlist_id: format!("{channel_id}-{id}"), title: title.into(), thumbnail_url: Some(url(image)), metadata: count.into() })
        .collect()
}

/// A playlist's videos.
pub fn playlist() -> Vec<Video> {
    let order = ["bbb-meadow", "elephants-dream", "sintel-dragon", "cosmos", "charge", "llamigos", "sprite-fright", "tos-city", "coffee-run"];
    let all = home();
    order.iter().filter_map(|id| all.iter().find(|v| v.video_id.ends_with(id)).cloned()).collect()
}

/// The watch page's details for a sample video.
pub fn details(video: &Video) -> VideoDetails {
    let views = video.metadata.split(" · ").next().unwrap_or_default();
    VideoDetails {
        video_id: video.video_id.clone(),
        channel_id: video.channel_id.clone(),
        channel_name: video.author.clone(),
        channel_avatar: video.channel_avatar.clone(),
        subscribers: video.channel_id.as_deref().and_then(channel).map(|c| c.subscribers).unwrap_or_default(),
        views: views.to_owned(),
        published: video.metadata.split(" · ").nth(1).unwrap_or_default().to_owned(),
        likes: Some(48_200),
        description: "An open movie from the Blender community, shared under a Creative Commons licence.".into(),
    }
}

/// Browse's categories: the screenshot scenes' six, then more, so its rows fill.
pub fn categories() -> Vec<ghost_module_twitch::helix::Category> {
    let first = scene_images::categories();
    let more = MORE_CATEGORIES.iter().enumerate().map(|(i, &(name, art))| ghost_module_twitch::helix::Category {
        id: format!("{}", 600 + i),
        name: name.into(),
        box_art_url: format!("{}-{{width}}x{{height}}", url(art)),
    });
    first.into_iter().chain(more).collect()
}

const MORE_CATEGORIES: &[(&str, &str)] = &[
    ("Science & Technology", "iss"),
    ("Music", "aurora"),
    ("Art", "sintel-painting"),
    ("Just Chatting", "coffee-run"),
    ("Travel & Outdoors", "bbb-forest"),
    ("Software and Game Development", "ed-machine"),
    ("Rockets", "artemis-night"),
    ("Earth from Orbit", "blue-marble"),
    ("Animation", "sprite-fright"),
    ("Visual Effects", "tos-city"),
    ("Night Skies", "night-lights"),
    ("Mars", "ingenuity"),
];
