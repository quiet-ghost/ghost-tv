//! Headless scenes (`--snap out.png --scene grid`): the app's state set up from sample data, no
//! network. `main.rs` lists them; tests start from them.

use ghost_module_youtube::protocol::{ChannelSort, ChannelTab};
use ghost_module_youtube::Page;
use super::*;

pub mod demo;
mod demo_data;
pub mod scene_images;
pub mod settings;

fn sample_account() -> Account {
    Account::SignedIn { name: "Sample account".into(), handle: "@sampleaccount".into(), avatar: None, cookie: String::new() }
}

/// Headless scenes (`--snap out.png --scene grid`): sample videos, no network.
pub fn scene_grid(s: &mut App) {
    s.youtube.account = sample_account();
    let mut feed = Feed::new(Source::YouTube(Page::Section(Section::Home)), 0);
    feed.receive(if scene_images::on() { scene_images::videos() } else { sample_videos() }, Some("1.1".into()));
    s.feed = Some(feed);
}

/// The demo scenes' start (`demo`, see `scenes::demo`): Home, signed in to both services, with a
/// few recent visits and searches.
pub fn scene_demo(s: &mut App) {
    scene_grid(s);
    sample_twitch_account(s);
    sample_visits(s);
    for query in ["artemis launch", "open movies", "space shuttle launch"] {
        s.suggest.remember(query);
    }
}

/// The demo signed out, with browsers to sign in from.
pub fn scene_demo_signed_out(s: &mut App) {
    s.youtube.account = Account::SignedOut { notice: None };
    sample_browsers(s);
    let mut feed = Feed::new(Source::YouTube(Page::Section(Section::Home)), 0);
    feed.fail("Sign in to see your feeds. Search works without an account.".into());
    s.feed = Some(feed);
}

/// The demo as a launch finds it after a session that queued two videos: the queue is kept.
pub fn scene_demo_queued(s: &mut App) {
    scene_demo(s);
    let videos = s.feed.as_ref().map(|f| f.videos.clone()).unwrap_or_default();
    s.queue = videos.into_iter().filter(|v| v.video_id.ends_with("charge") || v.video_id.ends_with("llamigos")).collect();
}

pub fn sample_videos() -> Vec<Video> {
    (0..14)
        .map(|i| Video {
            video_id: format!("sample{i:05}"),
            title: if i % 3 == 0 {
                format!("A much longer sample title that has to wrap onto a second line and then be cut off {i}")
            } else if i == 1 {
                "ＮＩＧＨＴ ＤＲＩＶＥ ~ lofi mix 夜のドライブ 🌙".into()
            } else {
                format!("Sample video {i}")
            },
            author: format!("Channel {}", i % 4),
            duration: if i == 2 { "LIVE".into() } else { format!("{}:{:02}", 3 + i, (i * 7) % 60) },
            thumbnail_url: None,
            metadata: format!("{}K views · {} days ago", 10 + i * 3, i + 1),
            channel_id: Some(format!("UCsamplechannel{:07}", i % 4)),
            channel_avatar: None,
            platform: Platform::YouTube,
        })
        .collect()
}

/// The Shorts section with sample Shorts, as the worker lists them (`SHORTS`, no channel).
pub fn scene_shorts(s: &mut App) {
    s.youtube.account = sample_account();
    let mut feed = Feed::new(Source::YouTube(Page::Section(Section::Shorts)), 0);
    feed.receive(sample_shorts(), Some("1.1".into()));
    s.feed = Some(feed);
}

pub fn sample_shorts() -> Vec<Video> {
    (0..16)
        .map(|i| Video {
            video_id: format!("short{i:06}"),
            title: if i % 4 == 0 {
                format!("A long sample Short title that wraps onto a second line and is cut off #shorts {i}")
            } else {
                format!("Sample Short {i}")
            },
            author: String::new(),
            duration: "SHORTS".into(),
            thumbnail_url: None,
            metadata: format!("{}K views", 120 + i * 37),
            channel_id: None,
            channel_avatar: None,
            platform: Platform::YouTube,
        })
        .collect()
}

pub fn scene_watch(s: &mut App) {
    scene_grid(s);
    let videos = s.feed.as_ref().map(|f| f.videos.clone()).unwrap_or_default();
    if let Some(v) = videos.first() {
        s.now = Some(NowPlaying { video: v.clone(), start: Start::Resolving { video_id: v.video_id.clone(), resume: None }, dock: Dock::Page });
    }
    s.queue = videos.into_iter().skip(3).take(3).collect();
    // A third of the way in, so the seek bar shows, loaded to halfway and again past a seek ahead.
    (s.player_view.duration, s.player_view.time_tenths) = (Some(180.0), 600);
    s.player_view.buffered = vec![[0.0, 0.5], [0.7, 0.82]];
}

pub fn scene_theater(s: &mut App) {
    scene_watch(s);
    s.settings.theater = true;
}

/// Home with the watch page's video gone to the mini-player, a third of the way in.
pub fn scene_mini(s: &mut App) {
    scene_watch(s);
    s.player_view.phase = Some(Phase::Playing);
    s.minimize();
}

pub fn scene_mini_light(s: &mut App) {
    scene_mini(s);
    s.settings.theme = "catppuccin".into();
    s.settings.appearance = Appearance::Light;
}

/// Twitch's Following with a stream in the mini-player, in the top-left corner.
pub fn scene_mini_twitch(s: &mut App) {
    scene_twitch(s);
    let mut stream = ghost_module_twitch::channel_video("hutchmf");
    (stream.title, stream.author) = ("Ranked grind, then viewer games".into(), "HutchMF".into());
    let start = Start::Relayed(ghost_module_twitch::relay::Live::new("hutchmf".into(), None));
    s.now = Some(NowPlaying { video: stream, start, dock: Dock::Mini });
    s.player_view.phase = Some(Phase::Playing);
    s.settings.mini_corner = crate::settings::Corner::TopLeft;
}

pub fn scene_mini_twitch_light(s: &mut App) {
    scene_mini_twitch(s);
    s.settings.theme = "catppuccin".into();
    s.settings.appearance = Appearance::Light;
}

/// The settings page on Appearance.
pub fn scene_settings(s: &mut App) {
    scene_grid(s);
    crate::shell::settings::open(s);
    crate::shell::settings::show(s, "appearance");
}

/// Settings with `query` typed into the rail's search.
fn scene_settings_with(s: &mut App, query: &str) {
    scene_settings(s);
    if let Some(p) = &mut s.settings_page {
        p.find.query = TextEdit::new(query);
        p.find.query.focused = true;
    }
}

/// A few recent visits, minutes to days old.
fn sample_visits(s: &mut App) {
    use media_core::{Visited, remember};
    let now = media_core::now_ms();
    if scene_images::on() {
        for (what, ago) in scene_images::visits(s) {
            remember(&mut s.visits, what, now - ago);
        }
        return;
    }
    let videos = sample_videos();
    let mut stream = ghost_module_twitch::channel_video("sample_streamer");
    (stream.title, stream.author) = ("Ranked grind, then viewer games".into(), "SampleStreamer".into());
    let visits = [
        (Visited::Search { query: "linux gaming".into() }, 6 * 86_400_000),
        (Visited::Channel { channel_id: "UCsamplechannel0000001".into(), title: "Sample Channel".into() }, 5 * 3_600_000),
        (Visited::Video { video: stream }, 4 * 3_600_000),
        (Visited::Search { query: "lofi hip hop".into() }, 3 * 3_600_000),
        (Visited::Video { video: videos[1].clone() }, 12 * 60_000),
    ];
    for (what, ago) in visits {
        remember(&mut s.visits, what, now - ago);
    }
}

/// The command palette over Home: commands and recent.
pub fn scene_palette(s: &mut App) {
    scene_grid(s);
    sample_visits(s);
    crate::shell::palette::toggle(s);
}

/// The palette with a query: commands, recent, settings and themes it finds, and the search.
pub fn scene_palette_search(s: &mut App) {
    scene_palette(s);
    s.palette.query = TextEdit::new("the");
    s.palette.query.focused = true;
}

/// The palette's theme list, the third theme lit and previewed.
pub fn scene_palette_themes(s: &mut App) {
    scene_grid(s);
    crate::shell::palette::open_themes(s);
    if let Some(t) = ghost_ui::theme::all().get(2) {
        s.palette.lit = Some(format!("theme-{}", t.id));
        s.settings.theme = t.id.clone();
    }
}

pub fn scene_settings_search(s: &mut App) {
    scene_settings_with(s, "catppuccin dark");
}

pub fn scene_settings_empty(s: &mut App) {
    scene_settings_with(s, "subtitles");
}

/// Settings with a query only fuzzy matching finds.
pub fn scene_settings_fuzzy(s: &mut App) {
    scene_settings_with(s, "ctppcn");
}

/// The search field focused with "lofi" typed: recent searches, a channel and videos the app
/// knows, and YouTube's suggestions (cached, so no network); the second entry lit.
pub fn scene_search_suggest(s: &mut App) {
    scene_grid(s);
    let lofi = |id: &str, title: &str| Video {
        video_id: id.into(),
        title: title.into(),
        author: "Lofi Girl".into(),
        duration: "LIVE".into(),
        thumbnail_url: None,
        metadata: "31K watching".into(),
        channel_id: Some("UCsamplechannel00000lofi".into()),
        channel_avatar: None,
        platform: Platform::YouTube,
    };
    if let Some(f) = &mut s.feed {
        f.videos.insert(0, lofi("samplelofi1", "lofi hip hop radio 📚 beats to relax/study to"));
    }
    s.queue = vec![lofi("samplelofi2", "synthwave radio 🌌 beats to chill/game to")].into();
    s.suggest.recent = vec!["lofi jazz piano".into(), "linux gaming".into(), "lofi hip hop".into()];
    let youtube = ["lofi", "lofi girl", "lofi hip hop", "lofi coffee shop", "lofi music", "lofi christmas"];
    s.suggest.store("lofi", youtube.map(String::from).to_vec());
    s.search = TextEdit::new("lofi");
    s.search.focused = true;
    s.suggest.pick = Some(1);
}

pub fn scene_channel(s: &mut App) {
    s.youtube.account = sample_account();
    let channel_id = "UCsamplechannel0000001".to_owned();
    s.youtube.channel = Some(ChannelPage {
        channel_id: channel_id.clone(),
        info: Remote::Ready(ChannelInfo {
            channel_id: channel_id.clone(),
            title: "Sample Channel".into(),
            handle: "@samplechannel".into(),
            avatar_url: None,
            banner_url: Some("https://yt3.googleusercontent.com/sample".into()),
            subscribers: "177K subscribers".into(),
            video_count: "137 videos".into(),
            description: "Videos about small computers, homelabs and things that blink.".into(),
            tabs: vec![ChannelTab::Videos, ChannelTab::Shorts, ChannelTab::Playlists],
        }),
    });
    let mut feed = Feed::new(Source::YouTube(Page::Channel { channel_id, tab: ChannelTab::Videos, sort: ChannelSort::Popular }), 0);
    feed.sorting = Some(ghost_module_youtube::protocol::Sorting {
        selected: ChannelSort::Popular,
        options: vec![ChannelSort::Newest, ChannelSort::Oldest, ChannelSort::Popular],
    });
    feed.receive(sample_videos().into_iter().map(|v| Video { author: String::new(), ..v }).collect(), None);
    s.feed = Some(feed);
}

pub fn scene_themed(s: &mut App) {
    scene_watch(s);
    s.settings.theme = "tokyonight".into();
}

pub fn scene_themed_light(s: &mut App) {
    scene_grid(s);
    s.settings.theme = "catppuccin".into();
    s.settings.appearance = Appearance::Light;
}

pub fn scene_quality(s: &mut App) {
    scene_watch(s);
    s.overlay = Overlay::QualityMenu;
}

/// The account menu open over Home, signed in to YouTube and Twitch (avatars fall back to
/// initials: scenes fetch nothing).
pub fn scene_account_menu(s: &mut App) {
    scene_grid(s);
    sample_twitch_account(s);
    s.overlay = Overlay::AccountMenu(AccountSubmenu::None);
}

/// Browser profiles as the sign-in chooser lists them (nothing on disk).
fn sample_browsers(s: &mut App) {
    use browser_signin::{Engine, Profile};
    let home = std::env::var_os("HOME").map_or_else(|| std::path::PathBuf::from("/home/you"), std::path::PathBuf::from);
    let at = |mut p: Profile, dir: &str| {
        p.dir = home.join(dir);
        p
    };
    s.browsers.profiles = vec![
        at(Profile::sample("Helium", "Default", Engine::Chromium, true), ".config/net.imput.helium/Default"),
        at(Profile::sample("Helium", "Work", Engine::Chromium, true), ".config/net.imput.helium/Profile 1"),
        at(Profile::sample("Firefox", "default-release", Engine::Firefox, false), ".mozilla/firefox/abcd1234.default-release"),
    ];
    s.browsers.window = Some("helium-browser".into());
}

/// Twitch signed in through the device code, as `sampleviewer` (no tokens: scenes fetch nothing).
pub fn sample_twitch_account(s: &mut App) {
    use ghost_module_twitch::{auth, helix};
    s.twitch.account = auth::Account::SignedIn {
        user: auth::User { login: "sampleviewer".into(), id: "1".into(), scopes: helix::SCOPES.split(' ').map(str::to_owned).collect() },
        tokens: helix::Tokens { access_token: String::new(), refresh_token: String::new() },
        validated: Instant::now(),
        check: None,
    };
}

/// The Connect dialog on `step`, as if it had got there.
fn scene_connect_at(s: &mut App, step: crate::connect::Step) {
    s.connect = crate::connect::Connect { dialog: Some(crate::connect::Dialog { step }), ..crate::connect::Connect::default() };
    s.overlay = Overlay::Connect;
}

/// The Connect dialog's list over Home: YouTube connected, Twitch not.
pub fn scene_connect(s: &mut App) {
    scene_grid(s);
    sample_browsers(s);
    s.open_connect(None);
}

/// The list in a light theme.
pub fn scene_connect_light(s: &mut App) {
    scene_connect(s);
    s.settings.theme = "catppuccin".into();
    s.settings.appearance = Appearance::Light;
}

/// YouTube's ways to sign in, signed out.
pub fn scene_connect_youtube(s: &mut App) {
    scene_grid(s);
    s.youtube.account = Account::SignedOut { notice: None };
    sample_browsers(s);
    s.open_connect(Some(crate::connect::Service::YouTube));
}

/// YouTube's session being read from a browser profile.
pub fn scene_connect_youtube_waiting(s: &mut App) {
    use crate::connect::{Goal, Method, Phase, Service, Step};
    scene_connect_youtube(s);
    let from = s.browsers.profiles.first().map(browser_signin::Profile::label).unwrap_or_default();
    s.youtube.account = Account::Importing { request: 0, from: from.clone(), wait: browser_signin::ImportWait::Reading };
    let method = Method::Import { profile: 0, from };
    scene_connect_at(s, Step::SignIn { service: Service::YouTube, goal: Goal::Account, phase: Phase::Waiting(method), followup: false });
}

/// That import waiting on the keyring's unlock prompt.
pub fn scene_connect_youtube_keyring(s: &mut App) {
    scene_connect_youtube_waiting(s);
    if let Account::Importing { wait, .. } = &mut s.youtube.account {
        *wait = browser_signin::ImportWait::Keyring;
    }
}

/// YouTube's sign-in window that closed too soon: the failure, with Try again.
pub fn scene_connect_failed(s: &mut App) {
    use crate::connect::{Goal, Method, Phase, Service, Step};
    scene_connect_youtube(s);
    let error = "The sign-in window closed before YouTube finished signing in.".to_owned();
    scene_connect_at(s, Step::SignIn { service: Service::YouTube, goal: Goal::Account, phase: Phase::Failed { method: Method::Window, error }, followup: false });
}

/// Twitch's device code, waiting to be entered at twitch.tv/activate.
pub fn scene_connect_twitch_code(s: &mut App) {
    use crate::connect::{Goal, Method, Phase, Service, Step};
    scene_twitch_code(s);
    scene_connect_at(s, Step::SignIn { service: Service::Twitch, goal: Goal::Account, phase: Phase::Waiting(Method::DeviceCode), followup: false });
}

/// The code step in a light theme.
pub fn scene_connect_twitch_code_light(s: &mut App) {
    scene_connect_twitch_code(s);
    s.settings.theme = "catppuccin".into();
    s.settings.appearance = Appearance::Light;
}

/// Twitch just connected: its perks offered next.
pub fn scene_connect_twitch_perks(s: &mut App) {
    use crate::connect::{Goal, Phase, Service, Step};
    scene_twitch(s);
    sample_browsers(s);
    scene_connect_at(s, Step::SignIn { service: Service::Twitch, goal: Goal::Perks, phase: Phase::Choosing, followup: true });
}

/// Twitch's accounts: signed in, perks on.
pub fn scene_connect_twitch_accounts(s: &mut App) {
    scene_twitch(s);
    sample_twitch_web(s);
    s.open_connect(Some(crate::connect::Service::Twitch));
}

/// The scenes' Twitch web session: signed in, perks on. (The sample token is well formed.)
fn sample_twitch_web(s: &mut App) {
    if let Some(session) = ghost_module_twitch::web::Session::new("sampletokensampletokensample00".into(), "sampleviewer".into()) {
        s.twitch.web = ghost_module_twitch::web::Web::On { session, check: None };
    }
}

/// YouTube's account in the dialog, in a light theme.
pub fn scene_connect_youtube_accounts_light(s: &mut App) {
    scene_grid(s);
    s.open_connect(Some(crate::connect::Service::YouTube));
    s.settings.theme = "catppuccin".into();
    s.settings.appearance = Appearance::Light;
}

/// Settings › Accounts: YouTube signed in, Twitch signed in with its perks on.
pub fn scene_settings_accounts(s: &mut App) {
    scene_account_menu(s);
    s.overlay = Overlay::None;
    sample_twitch_web(s);
    crate::shell::settings::open(s);
    crate::shell::settings::show(s, "accounts");
}

/// Settings › Accounts signed out of both.
pub fn scene_settings_accounts_out(s: &mut App) {
    scene_grid(s);
    s.youtube.account = Account::SignedOut { notice: None };
    crate::shell::settings::open(s);
    crate::shell::settings::show(s, "accounts");
}

/// The account menu with its Theme submenu open.
pub fn scene_account_menu_theme(s: &mut App) {
    scene_grid(s);
    s.overlay = Overlay::AccountMenu(AccountSubmenu::Theme);
}

/// Twitch mode, signed in, on Following with sample live channels (no network).
pub fn scene_twitch(s: &mut App) {
    use ghost_module_twitch::{auth, helix};
    s.settings.mode = Mode::Twitch;
    s.twitch.account = auth::Account::SignedIn {
        user: auth::User { login: "sampleviewer".into(), id: "1".into(), scopes: helix::SCOPES.split(' ').map(str::to_owned).collect() },
        tokens: helix::Tokens { access_token: String::new(), refresh_token: String::new() },
        validated: Instant::now(),
        check: None,
    };
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Following), 0);
    let streams = if scene_images::on() { scene_images::streams(s) } else { sample_streams(10) };
    feed.receive(streams.iter().map(|st| helix::card(st, 0)).collect(), None);
    s.feed = Some(feed);
}

/// Sample live streams, as Helix lists them (no thumbnails: scenes fetch nothing).
pub fn sample_streams(n: u64) -> Vec<ghost_module_twitch::helix::LiveStream> {
    let games = ["Just Chatting", "Counter-Strike", "Minecraft", "Music", "Software and Game Development"];
    (0..n)
        .map(|i| ghost_module_twitch::helix::LiveStream {
            user_id: format!("{}", 1000 + i),
            user_login: format!("sample_channel{i}"),
            user_name: format!("SampleChannel{i}"),
            game_name: games[i as usize % games.len()].into(),
            title: if i % 3 == 0 { format!("A long stream title that wraps onto a second line and is cut off there {i}") } else { format!("Live sample stream {i}") },
            viewer_count: 120 + (n - i) * (n - i) * 3_717,
            language: "en".into(),
            ..Default::default()
        })
        .collect()
}

/// Sample categories, as `/games/top` lists them (no art: scenes fetch nothing).
fn sample_categories() -> Vec<ghost_module_twitch::helix::Category> {
    ["Just Chatting", "Grand Theft Auto V", "League of Legends", "Counter-Strike", "VALORANT", "Minecraft", "Fortnite", "Music",
        "Dota 2", "World of Warcraft", "Software and Game Development", "Art", "Elden Ring", "Apex Legends"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| ghost_module_twitch::helix::Category { id: format!("{}", 500 + i), name: name.into(), box_art_url: String::new() })
        .collect()
}

/// Sample followed channels: a few live, the rest offline.
fn sample_channels() -> Vec<ghost_module_twitch::helix::ChannelEntry> {
    use ghost_module_twitch::helix::{ChannelEntry, OnAir};
    let names = ["Ahmpy", "CohhCarnage", "DansGaming", "Lirik", "Northernlion", "Pokimane", "Shroud", "Sodapoppin", "Summit1G", "TimTheTatman", "Vinesauce", "xQc"];
    names
        .into_iter()
        .enumerate()
        .map(|(i, name)| ChannelEntry {
            id: format!("{}", 2000 + i),
            login: name.to_ascii_lowercase(),
            name: name.into(),
            live: (i % 3 == 0).then(|| OnAir { title: format!("Sample stream title {i}"), game: "Just Chatting".into(), viewers: Some(1_200 + i as u64 * 911) }),
            avatar: None,
        })
        .collect()
}

/// Twitch's Browse: the top categories.
pub fn scene_twitch_browse(s: &mut App) {
    scene_twitch(s);
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Browse), 0);
    let categories = if scene_images::on() { scene_images::categories() } else { sample_categories() };
    feed.receive_twitch(ghost_module_twitch::Batch { categories, cursor: Some("c".into()), ..Default::default() });
    s.feed = Some(feed);
}

/// A category's live streams, filtered to English.
pub fn scene_twitch_category(s: &mut App) {
    scene_twitch(s);
    let source = Source::Twitch(ghost_module_twitch::Page::Category { id: "509658".into(), name: "Just Chatting".into(), language: Some("en".into()) });
    let mut feed = Feed::new(source, 0);
    let videos = sample_streams(10).iter().map(|st| ghost_module_twitch::helix::card(&ghost_module_twitch::helix::LiveStream { game_name: "Just Chatting".into(), ..st.clone() }, 0)).collect();
    feed.receive_twitch(ghost_module_twitch::Batch { videos, cursor: Some("c".into()), ..Default::default() });
    s.feed = Some(feed);
}

/// Twitch's top live streams, all languages.
pub fn scene_twitch_streams(s: &mut App) {
    scene_twitch(s);
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Streams { language: None }), 0);
    let videos = sample_streams(12).iter().map(|st| ghost_module_twitch::helix::card(st, 0)).collect();
    feed.receive_twitch(ghost_module_twitch::Batch { videos, cursor: Some("c".into()), ..Default::default() });
    s.feed = Some(feed);
}

/// The channels the account follows, live and offline.
pub fn scene_twitch_channels(s: &mut App) {
    scene_twitch(s);
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Channels), 0);
    feed.receive_twitch(ghost_module_twitch::Batch { channels: sample_channels(), ..Default::default() });
    s.feed = Some(feed);
}

/// Twitch search results: channels (live first) and categories.
pub fn scene_twitch_search(s: &mut App) {
    scene_twitch(s);
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Search("sample".into())), 0);
    feed.receive_twitch(ghost_module_twitch::Batch { channels: sample_channels(), categories: sample_categories().into_iter().take(5).collect(), ..Default::default() });
    s.feed = Some(feed);
    s.search = TextEdit::new("sample");
}

/// The search field in Twitch mode, Twitch's matches under it.
pub fn scene_twitch_suggest(s: &mut App) {
    scene_twitch(s);
    let matches = ghost_module_twitch::Matches { channels: sample_channels().into_iter().take(4).collect(), categories: sample_categories().into_iter().skip(10).take(2).collect() };
    s.suggest.store_twitch("s", matches);
    s.suggest.recent = vec!["speedruns".into()];
    s.search = TextEdit::new("s");
    s.search.focused = true;
}

/// A Twitch channel's page, live.
pub fn scene_twitch_channel(s: &mut App) {
    use ghost_module_twitch::helix::{ChannelProfile, LiveStream, Relation, User};
    scene_twitch(s);
    let live = LiveStream { game_name: "Software and Game Development".into(), title: "Building a Twitch client in Rust, live".into(), ..sample_streams(1).remove(0) };
    let profile = ChannelProfile {
        user: User {
            id: "1000".into(),
            login: live.user_login.clone(),
            display_name: live.user_name.clone(),
            description: "Rust, graphics and the occasional speedrun. Streams most weekdays from noon.".into(),
            broadcaster_type: "partner".into(),
            ..User::default()
        },
        followers: Some(184_220),
        title: live.title.clone(),
        game_id: "1469308723".into(),
        game: live.game_name.clone(),
        live: Some(live),
        following: Relation::Yes("2023-03-14T18:21:00Z".into()),
        subscription: Relation::No,
    };
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Channel { login: profile.user.login.clone() }), 0);
    let videos = profile.live.iter().map(|st| ghost_module_twitch::helix::card(st, 0)).collect();
    feed.receive_twitch(ghost_module_twitch::Batch { videos, profile: Some(Box::new(profile)), ..Default::default() });
    s.feed = Some(feed);
}

/// The same channel offline, with no follow.
pub fn scene_twitch_channel_offline(s: &mut App) {
    scene_twitch_channel(s);
    if let Some(f) = &mut s.feed {
        f.videos.clear();
        if let Some(p) = &mut f.twitch.profile {
            p.live = None;
            p.following = ghost_module_twitch::helix::Relation::No;
            p.subscription = ghost_module_twitch::helix::Relation::Unknown;
        }
    }
}

/// Twitch's device sign-in: the code to enter at twitch.tv/activate.
pub fn scene_twitch_code(s: &mut App) {
    use ghost_module_twitch::{auth, helix};
    s.settings.mode = Mode::Twitch;
    let now = Instant::now();
    s.twitch.account = auth::Account::Authorizing {
        device: helix::DeviceCode {
            device_code: String::new(),
            user_code: "WDJBMJHT".into(),
            verification_uri: "https://www.twitch.tv/activate?public=true&device-code=WDJBMJHT".into(),
            interval: 5,
            expires_in: 1800,
        },
        interval: Duration::from_secs(5),
        next_poll: now,
        expires: now + Duration::from_secs(1800),
        request: None,
    };
    let mut feed = Feed::new(Source::Twitch(ghost_module_twitch::Page::Following), 0);
    feed.fail("Sign in to Twitch to see which channels you follow are live.".into());
    s.feed = Some(feed);
}
