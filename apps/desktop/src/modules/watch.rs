//! Watching, on either service: the player and its keys, the queue, what was opened recently
//! (the palette's Recent), playback settings, and the frame's image, player and stream systems.
//! The state is still the app's (`shell::APP`); P2 moves it into `ghost-player`'s slot and
//! `media-core`.

use crate::app::Route;
use media_core::Platform;
use crate::settings::MiniFps;
use media_core::Visited;
use crate::shell::{AppState, native_video};
use crate::shell::core::{INGEST, PERSIST, REACT};
use ghost_kernel::{Builder, CommandEntry, Lead, Listing, Module, PaletteRow, PaletteSource, SettingRow, Shell, Trail};
use ghost_ui::icons;
use rune::Tx;

pub struct Watch;

/// The watch page is on screen (not under the settings page).
pub fn watching(s: &Shell) -> bool {
    matches!(s.app().route(), Route::Watch(_)) && s.app().settings_page.is_none()
}

impl Module for Watch {
    fn id(&self) -> &'static str {
        "watch"
    }

    fn register(&self, b: &mut Builder) {
        let not = |_: &Shell| false;
        b.command(
            CommandEntry::new("theater", "Theater mode", 400, |s, _| s.app_mut().toggle_theater())
                .titled(|s| if s.app().settings.theater { "Default view" } else { "Theater mode" }.into())
                .keywords("wide cinema")
                .keys(&["T"])
                .icon(&icons::THEATER)
                .when(|s| watching(s) && !s.app().fullscreen),
        )
        .command(
            CommandEntry::new("fullscreen", "Full screen", 410, |s, tx| {
                let on = !s.app().fullscreen;
                s.app_mut().set_fullscreen(on, tx);
            })
            .titled(|s| if s.app().fullscreen { "Exit full screen" } else { "Full screen" }.into())
            .keywords("fullscreen")
            .keys(&["F"])
            .icon(&icons::FULLSCREEN)
            .when(watching),
        )
        .command(
            CommandEntry::new("miniplayer", "Mini player", 420, |s, _| s.app_mut().minimize())
                .keywords("miniplayer corner small picture float minimize dock")
                .keys(&["I"])
                .when(watching),
        )
        .command(
            CommandEntry::new("refresh", "Refresh", 500, |s, _| {
                s.app_mut().refresh();
            })
            .keywords("reload update")
            .keys(&["F5"])
            .icon(&icons::REFRESH)
            .when(|s| !watching(s) && s.app().feed.is_some() && s.app().settings_page.is_none()),
        )
        .command(
            CommandEntry::new("expandplayer", "Expand player", 510, |s, tx| {
                tx.blur();
                s.app_mut().expand();
            })
            .keywords("miniplayer maximize restore watch page open video stream")
            .keys(&["I"])
            .when(|s| s.app().mini_shown()),
        )
        .command(
            CommandEntry::new("stopplayback", "Stop playback", 520, |s, _| s.app_mut().stop_playback())
                .keywords("close end quit miniplayer video stream")
                .when(|s| s.app().now.is_some()),
        )
        .command(
            CommandEntry::new("playnext", "Play next in queue", 700, |s, _| {
                s.app_mut().play_next();
            })
            .keywords("skip queue")
            .keys(&["Shift", "N"])
            .icon(&icons::NEXT)
            .when(|s| !s.app().queue.is_empty())
            .featured(not),
        );
        b.palette_source(PaletteSource { id: "watch.recent", order: 10, listing: Listing::Always, limit: Some(5), rows: recent, run: open_recent });
        b.setting(
            SettingRow::new("clear-searches", "general", 10, "Recent searches", "Suggested under the search field as you type.", "history forget clear")
                .describe(|s| super::youtube::saved("Suggested under the search field as you type.", s.app().suggest.recent.len()))
                .control(crate::ui::settings::controls::clear_searches),
        )
        .setting(
            SettingRow::new("clear-visits", "general", 20, "Recently watched", "Videos, streams and channels the command palette lists under Recent.", "history forget clear recent")
                .describe(|s| super::youtube::saved("Videos, streams and channels the command palette lists under Recent.", s.app().visits.len()))
                .control(crate::ui::settings::controls::clear_visits),
        )
        .setting(
            SettingRow::new("quality", "playback", 0, "Video quality", "The highest quality to play. Auto fills the player, up to 1440p.", "resolution 1080p 720p 4k hd")
                .detail(|s| s.app().settings.quality.label().to_owned())
                .control(crate::ui::settings::controls::quality),
        )
        .setting(
            SettingRow::new("theater", "playback", 10, "Theater mode", "Videos open wide, the queue under the player.", "wide cinema")
                .detail(|s| crate::ui::settings::on_off(s.app().settings.theater))
                .apply(|s, _| s.app_mut().toggle_theater())
                .control(crate::ui::settings::controls::theater),
        )
        .setting(
            SettingRow::new(
                "mini-fps",
                "playback",
                20,
                "Mini-player frame rate",
                "30 fps does less work while a video plays in the corner as you browse. The watch page always plays every frame.",
                "fps frames per second 30 60 smooth battery power cpu gpu mini player corner picture in picture",
            )
            .names(&["60 fps", "30 fps"])
            .detail(|s| s.app().settings.mini_fps.label().to_owned())
            .apply(|s, query| {
                // The rate the query names ("mini 30"), else the other one.
                let words = crate::shell::settings::words(query);
                let named = MiniFps::ALL.into_iter().find(|f| words.iter().any(|w| f.label().starts_with(*w)));
                let other = if s.app().settings.mini_fps == MiniFps::Sixty { MiniFps::Thirty } else { MiniFps::Sixty };
                s.app_mut().set_mini_fps(named.unwrap_or(other));
            })
            .control(crate::ui::settings::controls::mini_fps),
        );
        if native_video::SUPPORTED {
            b.setting(
                SettingRow::new(
                    "direct-video",
                    "playback",
                    25,
                    "Direct video",
                    "Sends video straight to the screen.",
                    "native backend gpu cpu graphics card battery power performance hardware overlay flicker black screen wayland",
                )
                .info(
                    "Video goes straight to the screen instead of through the app's interface, which uses less of your graphics \
                     card and processor. Turn it off if video flickers, looks wrong or doesn't show.",
                )
                .note(|s| native_video::row(s.app()).note)
                .detail(|s| crate::ui::settings::on_off(native_video::row(s.app()).on))
                .apply(|s, _| native_video::toggle_from_palette(s.app_mut()))
                .control(crate::ui::settings::controls::direct_video),
            );
        }
        const KEYS: [SettingRow; 8] = [
            SettingRow::new("pause", "player", 0, "Play or pause", "", "space resume").keys(&[&["Space"], &["K"]]),
            SettingRow::new("seek-10", "player", 10, "Back or ahead 10 seconds", "", "seek skip rewind forward").keys(&[&["J"], &["L"]]),
            SettingRow::new("seek-5", "player", 20, "Back or ahead 5 seconds", "", "seek skip rewind forward arrow").keys(&[&["←"], &["→"]]),
            SettingRow::new("volume", "player", 30, "Volume up or down", "", "louder quieter sound arrow").keys(&[&["↑"], &["↓"]]),
            SettingRow::new("mute", "player", 40, "Mute", "", "sound audio").keys(&[&["M"]]),
            SettingRow::new("theater-key", "player", 50, "Theater mode", "", "wide").keys(&[&["T"]]),
            SettingRow::new("fullscreen", "player", 60, "Full screen", "", "fullscreen").keys(&[&["F"]]),
            SettingRow::new("next", "player", 70, "Play the next video in the queue", "Media keys work too.", "queue skip").keys(&[&["Shift", "N"]]),
        ];
        for row in KEYS {
            b.setting(row);
        }
        b.schedule(INGEST, "watch.images", |s, _, _| crate::app::poll_images(s.app_mut())).after("youtube.sign-in");
        b.schedule(INGEST, "watch.playback", |s, _, tx| crate::app::poll_playback(s.app_mut(), tx) | native_video::follow(s.app_mut())).after("watch.images");
        b.schedule(INGEST, "watch.streams", |s, _, tx| crate::app::poll_streams(s.app_mut(), tx)).after("watch.playback");
        b.schedule(REACT, "watch.controls", |s, _, tx| crate::app::hide_controls(s.app_mut(), tx));
        b.schedule(PERSIST, "watch.save", |s, _, tx| crate::app::save(s.app_mut(), tx));
    }
}

/// The key a visit's row has in the palette.
fn key_of(what: &Visited) -> String {
    match what {
        Visited::Search { query } => format!("recent-search-{query}"),
        Visited::Video { video } => format!("recent-video-{}", video.video_id),
        Visited::Channel { channel_id, .. } => format!("recent-channel-{channel_id}"),
    }
}

/// What was opened recently, then recent searches not among it.
fn recent(s: &Shell, query: &str) -> Vec<PaletteRow> {
    let app = s.app();
    let mut out: Vec<PaletteRow> = app
        .visits
        .iter()
        .filter_map(|v| {
            let (title, detail, lead) = match &v.what {
                Visited::Search { query } => (query.clone(), "Search".to_owned(), Lead::Icon(&icons::SEARCH)),
                Visited::Video { video } => match &video.platform {
                    Platform::TwitchLive { login } => {
                        let name = if video.author.is_empty() { &video.title } else { &video.author };
                        let url = crate::ui::avatar::url_for(app, video, crate::ui::palette::LEAD, None);
                        let detail = if video.author.is_empty() { login.clone() } else { video.author.clone() };
                        (video.title.clone(), detail, Lead::Avatar { url, name: name.clone(), live: true })
                    }
                    Platform::YouTube => (
                        video.title.clone(),
                        video.author.clone(),
                        Lead::Thumbnail { id: video.video_id.clone(), url: video.thumbnail_url.clone() },
                    ),
                },
                Visited::Channel { title, .. } => (title.clone(), "Channel".to_owned(), Lead::Avatar { url: None, name: title.clone(), live: false }),
            };
            let row = PaletteRow::new(key_of(&v.what), "Recent", title, detail, lead, Trail::Ago(v.at));
            crate::shell::palette::matched(row, query, "")
        })
        .collect();
    let searched = |q: &str| app.visits.iter().any(|v| matches!(&v.what, Visited::Search { query } if query.eq_ignore_ascii_case(q)));
    for q in app.suggest.recent.iter().filter(|q| !searched(q)) {
        let row = PaletteRow::new(format!("recent-search-{q}"), "Recent", q.clone(), "Search".into(), Lead::Icon(&icons::SEARCH), Trail::None);
        out.extend(crate::shell::palette::matched(row, query, ""));
    }
    out
}

/// Opens what a Recent row is: the search, the video or stream, the channel.
fn open_recent(s: &mut Shell, row: &PaletteRow, _: &str, tx: &mut Tx) {
    let what = s.app().visits.iter().map(|v| &v.what).find(|w| key_of(w) == row.key).cloned();
    let what = what.or_else(|| row.key.strip_prefix("recent-search-").map(|q| Visited::Search { query: q.to_owned() }));
    match what {
        Some(Visited::Search { query }) => super::youtube::search_for(s.app_mut(), &query, tx),
        Some(Visited::Video { video }) => s.app_mut().watch_from(video, tx),
        Some(Visited::Channel { channel_id, .. }) => s.app_mut().open_channel(&channel_id),
        None => {}
    }
}
