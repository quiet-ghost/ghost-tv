//! What the Twitch module (`ghost_module_twitch`) asks of this window: where its state and the
//! feed on screen are (the app holds them), and the window's navigation, player, Connect dialog,
//! search field and settings. It shrinks as those move into the shell's slots.

use crate::app::{Route, Start};
use crate::connect::Service;
use crate::feed::{Feed, Source};
use crate::shell::AppState;
use ghost_kernel::{AccountStatus, Shell};
use ghost_module_twitch::Window;
use media_core::Platform;

pub const WINDOW: Window = Window {
    state: |s| &s.app().twitch,
    state_mut: |s| &mut s.app_mut().twitch,
    feed: |s| s.app().feed.as_ref().and_then(Feed::twitch_view),
    images: |s| s.app().thumbs.as_ref(),
    kit: crate::ui::kit,
    open: |s, page| s.app_mut().open(Source::Twitch(page)),
    selected: |s, page| crate::ui::on_page(s.app(), &Source::Twitch(page.clone())),
    search: |s, query, tx| super::youtube::search_for(s.app_mut(), query, tx),
    cards: crate::ui::grid::CARDS,
    more: crate::ui::grid::MORE,
    on_screen: channel_on_screen,
    watching,
    connect: |s| s.app_mut().open_connect(Some(Service::Twitch)),
    perks: |s| s.app_mut().open_twitch_perks(),
    sign_out: |s| s.app_mut().twitch_sign_out(),
    cancel_sign_in: |s| s.app_mut().twitch_cancel_sign_in(),
    cancel_perks: |s| s.app_mut().cancel_twitch_web(),
    poll: |s, _, tx| crate::app::poll_twitch(s.app_mut(), tx),
    identity: crate::ui::settings::identity,
    account_button: crate::ui::settings::account_button,
};

/// Where the Twitch account stands, for the Connect dialog (which lists the services itself).
pub fn status_of(app: &crate::app::App) -> AccountStatus {
    let scale = app.thumbs.as_ref().map_or(2.0, ghost_images::Images::scale);
    ghost_module_twitch::status_of(&app.twitch, crate::ui::account::HEAD_AVATAR * scale)
}

/// The Twitch channel whose page or stream is on screen.
fn channel_on_screen(s: &Shell) -> Option<String> {
    let app = s.app();
    if app.settings_page.is_some() {
        return None;
    }
    match (app.route(), &app.feed) {
        (Route::Watch(v), _) => match &v.platform {
            Platform::TwitchLive { login } => Some(login.clone()),
            Platform::YouTube => None,
        },
        (Route::Browse, Some(f)) => match &f.source {
            Source::Twitch(ghost_module_twitch::Page::Channel { login }) => Some(login.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The Twitch stream on the watch page (relayed by Streamlink): its channel.
fn watching(s: &Shell) -> Option<String> {
    match s.app().start() {
        Some(Start::Relayed(live)) if super::watch::watching(s) => Some(live.login.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{App, Route, Start, scene_grid, scene_twitch, scene_twitch_code};
    use crate::feed::Source;
    use media_core::Paging;
    use crate::platform::Mode;
    use media_core::Platform;
    use rune::{Env, Runtime};

    fn runtime(scene: fn(&mut App)) -> Runtime<Shell> {
        let mut s = App::new();
        scene(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, (1440.0, 900.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn click(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn the_mode_switch_opens_twitch_following_and_youtube_home_again() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "mode-twitch");
        assert_eq!(rt.state.app().settings.mode, Mode::Twitch);
        let feed = rt.state.app().feed.as_ref().expect("a feed");
        assert_eq!(feed.source, Source::Twitch(ghost_module_twitch::Page::Following));
        // With no client (as in tests) the page says why sign-in is off.
        assert!(matches!(&feed.paging, Paging::Failed(m) if m.contains("TWITCH_CLIENT_ID")));
        assert!(rt.find("nav-Following").is_some());
        click(&mut rt, "mode-youtube");
        assert_eq!(rt.state.app().settings.mode, Mode::YouTube);
        assert!(rt.find("nav-Home").is_some());
    }

    #[test]
    fn a_twitch_link_or_in_twitch_mode_a_name_plays_the_channel() {
        let mut s = App::new();
        s.search.text = "https://www.twitch.tv/SomeChannel".into();
        s.submit_search();
        assert_eq!(s.watching().map(|v| v.platform.clone()), Some(Platform::TwitchLive { login: "somechannel".into() }));
        assert!(matches!(s.start(), Some(Start::Relayed(live)) if live.login == "somechannel"));
        assert_eq!(s.settings.mode, Mode::Twitch, "a Twitch link switches to Twitch mode");
        s.leave_watch();
        assert!(matches!(s.start(), Some(Start::Relayed(_))), "leaving keeps the stream on in the mini-player");
        s.stop_playback();
        assert!(s.start().is_none(), "stopping drops the Streamlink run");
        s.search.text = "other_channel".into();
        s.submit_search();
        assert!(matches!(s.route(), Route::Watch(v) if v.platform == Platform::TwitchLive { login: "other_channel".into() }));
    }

    #[test]
    fn the_guide_lists_twitchs_pages_and_each_scene_draws_its_page() {
        use crate::app::{
            scene_twitch_browse, scene_twitch_category, scene_twitch_channel, scene_twitch_channel_offline, scene_twitch_channels, scene_twitch_search,
            scene_twitch_streams, scene_twitch_suggest,
        };
        let rt = runtime(scene_twitch);
        for nav in ["nav-Following", "nav-Browse", "nav-Streams", "nav-Channels"] {
            assert!(rt.find(nav).is_some(), "{nav}");
        }
        type Scene = fn(&mut App);
        let checks: [(Scene, &[&str]); 8] = [
            (scene_twitch_browse, &["cat-500", "cat-513"]),
            (scene_twitch_category, &["category-art", "lang-all", "lang-en", "twitch-sample_channel0-0"]),
            (scene_twitch_streams, &["lang-all", "twitch-sample_channel11-0"]),
            (scene_twitch_channels, &["chan-ahmpy", "chan-xqc"]),
            (scene_twitch_search, &["label-Channels", "label-Categories", "chan-lirik", "cat-504"]),
            (scene_twitch_suggest, &["search-suggest", "suggest-0"]),
            (scene_twitch_channel, &["channel-avatar", "channel-follow", "channel-subscribe", "channel-category", "twitch-sample_channel0-0"]),
            (scene_twitch_channel_offline, &["channel-wait", "channel-follow"]),
        ];
        for (scene, keys) in checks {
            let rt = runtime(scene);
            for key in keys {
                assert!(rt.find(key).is_some(), "{key} in {:?}", rt.state.app().feed.as_ref().map(|f| f.source.clone()));
            }
        }
    }

    #[test]
    fn twitch_pages_open_from_cards_and_chips_and_back_retraces_them() {
        use crate::app::{scene_twitch_browse, scene_twitch_channel, scene_twitch_search};
        let mut rt = runtime(scene_twitch_browse);
        click(&mut rt, "cat-500");
        // No client id in tests: the page says how to set it up, after its header.
        assert_eq!(rt.state.app().feed.as_ref().map(|f| f.source.clone()), Some(Source::Twitch(ghost_module_twitch::Page::Category { id: "500".into(), name: "Just Chatting".into(), language: None })));
        assert_eq!(rt.state.app().back, [Source::Twitch(ghost_module_twitch::Page::Browse)]);
        // A language replaces the page instead of stacking another Back step, and is kept.
        click(&mut rt, "lang-de");
        assert_eq!(rt.state.app().feed.as_ref().and_then(|f| f.source.twitch()).and_then(ghost_module_twitch::Page::language), Some(Some("de")));
        assert_eq!(rt.state.app().back, [Source::Twitch(ghost_module_twitch::Page::Browse)]);
        assert_eq!(rt.state.app().twitch.language.as_deref(), Some("de"));
        assert!(rt.state.app_mut().go_back());
        assert_eq!(rt.state.app().feed.as_ref().map(|f| f.source.clone()), Some(Source::Twitch(ghost_module_twitch::Page::Browse)));

        // A live card's avatar opens the channel's page; the Following page is a step back.
        let mut rt = runtime(scene_twitch);
        click(&mut rt, "card-avatar");
        assert!(matches!(rt.state.app().feed.as_ref().map(|f| &f.source), Some(Source::Twitch(ghost_module_twitch::Page::Channel { login })) if login.starts_with("sample_channel")));
        assert_eq!(rt.state.app().back, [Source::Twitch(ghost_module_twitch::Page::Following)]);

        let mut rt = runtime(scene_twitch_search);
        click(&mut rt, "chan-lirik");
        assert_eq!(rt.state.app().feed.as_ref().map(|f| f.source.clone()), Some(Source::Twitch(ghost_module_twitch::Page::Channel { login: "lirik".into() })));
        let mut rt = runtime(scene_twitch_channel);
        click(&mut rt, "channel-category");
        assert!(matches!(rt.state.app().feed.as_ref().map(|f| &f.source), Some(Source::Twitch(ghost_module_twitch::Page::Category { name, .. })) if name == "Software and Game Development"));
        assert!(matches!(rt.state.app().back.last(), Some(Source::Twitch(ghost_module_twitch::Page::Channel { .. }))));
    }

    #[test]
    fn signed_in_twitch_search_opens_results_and_the_watch_pages_channel_opens_its_page() {
        let mut s = App::new();
        scene_twitch(&mut s);
        s.search.text = "lirik".into();
        s.submit_search();
        assert_eq!(s.feed.as_ref().map(|f| f.source.clone()), Some(Source::Twitch(ghost_module_twitch::Page::Search("lirik".into()))));
        assert_eq!(s.suggest.recent, ["lirik"]);
        let mut rt = runtime(scene_twitch);
        rt.update(|s, _| { let s = s.app_mut(); s.watch(ghost_module_twitch::channel_video("lirik")) });
        rt.frame(1.0 / 60.0);
        click(&mut rt, "channel");
        assert_eq!(rt.state.app().feed.as_ref().map(|f| f.source.clone()), Some(Source::Twitch(ghost_module_twitch::Page::Channel { login: "lirik".into() })));
        assert!(matches!(rt.state.app().route(), Route::Browse));
    }

    #[test]
    fn the_palette_offers_each_twitch_page_and_twitch_tv_on_a_channel() {
        use crate::shell::palette::commands;
        let mut app = App::new();
        scene_twitch(&mut app);
        let mut s = crate::shell::build(app, true);
        let listed = commands(&s);
        for c in ["following", "twitchbrowse", "twitchstreams", "twitchchannels"] {
            assert!(listed.contains(&(c, true)), "{c}");
        }
        assert!(!listed.iter().any(|(c, _)| *c == "openontwitch"));
        crate::app::scene_twitch_channel(s.app_mut());
        assert!(commands(&s).contains(&("openontwitch", true)));
    }

    #[test]
    fn following_shows_live_cards_and_the_sign_in_code_page_shows_the_code() {
        let rt = runtime(scene_twitch);
        assert!(rt.find("twitch-sample_channel0-0").is_some(), "a live channel's card");
        assert!(rt.find("card-avatar").is_some(), "with the channel's avatar (its initial until fetched)");
        assert!(rt.find("nav-Following").is_some());
        let rt = runtime(scene_twitch_code);
        assert!(rt.find("twitch-code").is_some());
    }
}
