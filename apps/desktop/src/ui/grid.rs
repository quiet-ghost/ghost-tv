//! The card handlers both services' grids use ([`CARDS`], [`MORE`]): the cards play on the watch
//! page, resolve ahead while rested on, queue, and open their channel's page. The grids are the
//! modules' (`ghost_module_youtube::ui`, `ghost_module_twitch::ui`).

use crate::app::App;
use crate::shell::AppState;
use media_core::Channel;
use media_ui::card::Cards;
use media_ui::grid::More;

/// What a card does here: plays on the watch page, resolves ahead while rested on, queues, opens
/// its channel's page.
pub const CARDS: Cards = Cards {
    watch: |s, video, tx| s.app_mut().watch_from(video, tx),
    hover: |s, id, inside, tx| s.app_mut().hover_card(id, inside, tx),
    enqueue: |s, video| s.app_mut().enqueue(video),
    open_channel: |s, channel| open_channel(s.app_mut(), channel),
};

/// The paging row under a feed's cards: more of the feed on screen.
pub const MORE: More = More { load: |s| s.app_mut().load_more(), visible: |s, visible| s.app_mut().more_visible = visible };

/// Opens `channel`'s page: YouTube's by id, Twitch's by login.
pub fn open_channel(s: &mut App, channel: &Channel) {
    match channel {
        Channel::YouTube(id) => s.open_channel(id),
        Channel::Twitch(login) => s.open_twitch_channel(login),
    }
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::App;
    use ghost_images::Images;
    use media_core::Video;
    use rune::{Env, Runtime};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Delivers what the fetchers brought, as the app's `poll` does, then steps a frame.
    fn step(rt: &mut Runtime<Shell>) {
        std::thread::sleep(std::time::Duration::from_millis(2));
        rt.update_if(|s, _| { let s = s.app_mut(); s.thumbs.as_mut().is_some_and(Images::poll) });
        rt.frame(1.0 / 60.0);
    }

    /// The feed's videos whose cards show in its scroll viewport.
    fn on_screen(rt: &Runtime<Shell>) -> Vec<Video> {
        let elements = rt.elements();
        let Some(view) = elements.iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("feed-scroll"))).map(|e| e.rect) else {
            return Vec::new();
        };
        let Some(feed) = &rt.state.app().feed else { return Vec::new() };
        feed.videos
            .iter()
            .filter(|v| {
                elements.iter().any(|e| {
                    e.key.as_deref() == Some(v.video_id.as_str()) && e.rect[1] < view[1] + view[3] && e.rect[1] + e.rect[3] > view[1]
                })
            })
            .cloned()
            .collect()
    }

    /// The owner's report: Home scrolled a few screens down in a big window with the mini-player
    /// on, thumbnails and avatars blanking to placeholders and back frame after frame. In the
    /// recording's window, scrolled down, every card on screen keeps its images (`drawn`) frame
    /// after frame, and nothing is fetched again.
    fn keeps_every_card_on_screen_drawn(what: &str, mut s: App, drawn: impl Fn(&App, &Video) -> bool) {
        let fetches = Arc::new(AtomicUsize::new(0));
        s.thumbs = Some(ghost_images::fake::images(fetches.clone()));
        // Six columns, about four rows a screen: Rune mounts about five screens of them.
        let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, (2184.0, 1410.0), Env::new(true, 1.0));
        rt.frame(0.0);
        for _ in 0..12 {
            rt.wheel(1200.0, 700.0, -400.0);
            step(&mut rt);
        }
        let missing = |rt: &Runtime<Shell>| -> Vec<String> {
            on_screen(rt).into_iter().filter(|v| !drawn(rt.state.app(), v)).map(|v| v.video_id).collect()
        };
        // Everything fetched and decoded (fetchers and decoders are threads).
        let mut quiet = 0;
        for _ in 0..1500 {
            let before = fetches.load(Ordering::Relaxed);
            step(&mut rt);
            quiet = if fetches.load(Ordering::Relaxed) == before && missing(&rt).is_empty() { quiet + 1 } else { 0 };
            if quiet >= 30 {
                break;
            }
        }
        let shown = on_screen(&rt);
        let first = rt.state.app().feed.as_ref().and_then(|f| f.videos.first()).map(|v| v.video_id.clone());
        assert!(shown.len() >= 12 && shown.iter().all(|v| Some(&v.video_id) != first.as_ref()), "{what}: scrolled down: {} cards", shown.len());
        let settled = fetches.load(Ordering::Relaxed);
        for frame in 0..120 {
            step(&mut rt);
            let gone = missing(&rt);
            assert!(gone.is_empty(), "{what}, frame {frame}: cards on screen lost their images: {gone:?}");
        }
        assert_eq!(fetches.load(Ordering::Relaxed), settled, "{what}: images fetched again: the cache evicts what the grid shows");
    }

    fn decoded(s: &App, id: &str) -> bool {
        s.thumbs.as_ref().is_some_and(|t| t.decoded(id))
    }

    fn decoded_image(s: &App, url: Option<&str>) -> bool {
        s.thumbs.as_ref().is_some_and(|t| url.is_some_and(|u| t.decoded_image(u)))
    }

    #[test]
    fn a_scrolled_home_grid_keeps_every_cards_thumbnail_and_avatar() {
        let mut s = App::new();
        crate::app::scene_mini(&mut s);
        let base = crate::app::sample_videos().remove(0);
        let videos = (0..300)
            .map(|i| Video {
                video_id: format!("v{i:05}"),
                thumbnail_url: Some(format!("https://i.ytimg.com/vi/v{i:05}/hq720.jpg")),
                channel_avatar: Some(format!("https://yt3.ggpht.com/avatar-{i}")),
                ..base.clone()
            })
            .collect();
        let mut feed = crate::feed::Feed::new(crate::feed::Source::YouTube(ghost_module_youtube::Page::Section(ghost_module_youtube::protocol::Section::Home)), 0);
        feed.receive(videos, None);
        s.feed = Some(feed);
        keeps_every_card_on_screen_drawn("Home", s, |s, v| decoded(s, &v.video_id) && decoded_image(s, v.channel_avatar.as_deref()));
    }

    #[test]
    fn a_scrolled_shorts_grid_keeps_every_thumbnail() {
        let mut s = App::new();
        crate::app::scene_shorts(&mut s);
        let base = crate::app::sample_shorts().remove(0);
        let videos = (0..400)
            .map(|i| Video { video_id: format!("s{i:05}"), thumbnail_url: Some(format!("https://i.ytimg.com/vi/s{i:05}/oar2.jpg")), ..base.clone() })
            .collect();
        let mut feed = crate::feed::Feed::new(crate::feed::Source::YouTube(ghost_module_youtube::Page::Section(ghost_module_youtube::protocol::Section::Shorts)), 0);
        feed.receive(videos, None);
        s.feed = Some(feed);
        keeps_every_card_on_screen_drawn("Shorts", s, |s, v| decoded_image(s, v.thumbnail_url.as_deref()));
    }

    #[test]
    fn a_scrolled_twitch_grid_keeps_every_streams_preview_and_avatar() {
        let mut s = App::new();
        crate::app::scene_twitch_streams(&mut s);
        let videos: Vec<Video> = crate::app::sample_streams(300)
            .iter()
            .map(|st| Video {
                thumbnail_url: Some(format!("https://static-cdn.jtvnw.net/previews-ttv/live_user_{}-640x360.jpg", st.user_login)),
                ..ghost_module_twitch::helix::card(st, 0)
            })
            .collect();
        for st in crate::app::sample_streams(300) {
            s.twitch.set_avatar(&st.user_login, &format!("https://static-cdn.jtvnw.net/jtv_user_pictures/{}-profile_image-300x300.png", st.user_login));
        }
        let mut feed = crate::feed::Feed::new(crate::feed::Source::Twitch(ghost_module_twitch::Page::Streams { language: None }), 0);
        feed.receive_twitch(ghost_module_twitch::Batch { videos, ..Default::default() });
        s.feed = Some(feed);
        keeps_every_card_on_screen_drawn("Twitch streams", s, |s, v| {
            decoded(s, &v.video_id) && decoded_image(s, crate::ui::avatar::url_for(s, v, ghost_module_twitch::ui::CARD_AVATAR, None).as_deref())
        });
    }
}
