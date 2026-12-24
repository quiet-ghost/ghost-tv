//! The mini-player: what's playing, kept on in a corner while the window browses (YouTube's and
//! Twitch's own). A raised card over the page and the guide, under menus and dialogs: a header
//! (the channel's avatar, "Watching <name>" or the video's title, × to stop) over the live
//! video, which shows expand and play/pause on hover and a thin progress bar (a LIVE badge for a
//! stream). The video is the watch page's player element moved here (`MATCHED`), so going to the
//! corner and back is one spring flight. Drag the card anywhere: it snaps to the nearest corner,
//! kept in the settings.

use super::watch;
use ghost_ui::{icons, style};
use crate::app::App;
use crate::settings::Corner;
use ghost_ui::theme::Ink;
use rune::{Anim, Color, Drag, El, Phase as DragPhase, Spring, SurfaceFit, Transition, col, el, row, text};
use rune_kit::{IconButton, IconButtonVariant, Kit};
use crate::shell::AppState;
use ghost_kernel::Shell;

/// The card's width; the video under its header is 16:9 at it.
pub const MINI_W: f32 = 360.0;
const VIDEO_H: f32 = 203.0;
const HEADER_H: f32 = 48.0;
const CARD_H: f32 = HEADER_H + VIDEO_H;
/// From the window's edges; a top corner stays clear of the top bar.
const MARGIN: f32 = 16.0;
/// The id the watch page's player and the mini-player's video share: one element, flying.
pub const MATCHED: &str = "now-playing";
/// The flight between the watch page and the corner, and a let-go card's settle into its corner:
/// quick, a touch of bounce.
pub const SPRING: Spring = Spring::new(0.38, 0.12);

/// Where the card rests in `corner` of an `app`-sized window: its top-left, in window points.
fn rest(corner: Corner, [w, h]: [f32; 2]) -> [f32; 2] {
    let x = if corner.left() { MARGIN } else { w - MARGIN - MINI_W };
    let y = if corner.top() { super::TOPBAR_H + MARGIN / 2.0 } else { h - MARGIN - CARD_H };
    [x, y]
}

/// The corner a card let go at `drag` from its rest in `corner` is nearest: by where its centre
/// ended up.
pub fn snap(corner: Corner, drag: [f32; 2], app: [f32; 2]) -> Corner {
    let [x, y] = rest(corner, app);
    let centre = [x + drag[0] + MINI_W / 2.0, y + drag[1] + CARD_H / 2.0];
    Corner::nearest(centre[0] < app[0] / 2.0, centre[1] < app[1] / 2.0)
}

/// The card, while something plays away from the watch page. `app` is the window's size.
pub fn card(s: &App, k: &'static Kit, app: [f32; 2]) -> Option<El> {
    if !s.mini_shown() {
        return None;
    }
    let video = s.playing()?;
    let corner = s.settings.mini_corner;
    let (left, right) = if corner.left() { (Some(MARGIN), None) } else { (None, Some(MARGIN)) };
    let (top, bottom) = if corner.top() { (Some(super::TOPBAR_H + MARGIN / 2.0), None) } else { (None, Some(MARGIN)) };
    let mut card = col()
        .key("mini")
        .role("region")
        .label("Mini player")
        .pin(left, top, right, bottom)
        .w(MINI_W)
        .radius(style::radius::CARD)
        .fill(k.c.surface_raised)
        .cursor(rune::Cursor::Grab)
        .transition(Transition::scale(0.94).combined(Transition::opacity()))
        .on_drag(move |s: &mut Shell, d: &mut Drag, tx| { let s = s.app_mut(); match d.phase {
            DragPhase::Up => {
                let corner = snap(s.settings.mini_corner, [d.dx, d.dy], app);
                // It settles from where it was let go, on its own spring.
                tx.animated();
                tx.motion(SPRING);
                s.set_mini_corner(corner);
            }
            _ => s.mini_drag = Some([d.dx, d.dy]),
        } })
        .child(header(s, video, k))
        .child(picture(s, video, k));
    if let Some([dx, dy]) = s.mini_drag {
        // Under the pointer exactly while it moves.
        card = card.offset(dx, dy).offset_motion(Anim::INSTANT);
    }
    Some(k.elevate(card, &k.elevation.floating))
}

/// The avatar, who or what is playing, and × (stops it).
fn header(s: &App, video: &media_core::Video, k: &'static Kit) -> El {
    let details = s.youtube.details.as_ref().filter(|d| d.video_id == video.video_id).and_then(|d| d.info.ready());
    let name = details.map_or(video.author.clone(), |d| d.channel_name.clone());
    let name = match &video.platform {
        media_core::Platform::TwitchLive { login } if name.is_empty() => login.clone(),
        _ => name,
    };
    let url = super::avatar::url_for(s, video, 28.0, details.and_then(|d| d.channel_avatar.as_deref()));
    let (title, detail) = if video.platform.is_youtube() {
        (video.title.clone(), name.clone())
    } else {
        (format!("Watching {name}"), video.title.clone())
    };
    let tint = Ink::of(k);
    let mut sub = row().gap(6.0).items_center().min_w(0.0);
    if video.is_live() {
        sub = sub
            .child(el().size(6.0, 6.0).radius(3.0).fill(tint.live_dot))
            .child(text("LIVE").font(style::ty::meta(k)).color(k.c.text_strong));
    }
    if !detail.is_empty() {
        sub = sub.child(text(detail).font(style::ty::meta(k)).color(k.c.text_weak).truncate().shrink().min_w(0.0));
    }
    row()
        .key("mini-header")
        .h(HEADER_H)
        .w_full()
        .pl(10.0)
        .pr(6.0)
        .gap(10.0)
        .items_center()
        .child(super::avatar::round(s, url.as_deref(), &name, 28.0, k))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(title).font(style::ty::heading(k)).color(k.c.text_strong).truncate())
                .child(sub),
        )
        .child(
            IconButton::new(k.glyph.close)
                .variant(IconButtonVariant::Ghost)
                .label("Close the mini player (stops playback)")
                .on_press(|s: &mut Shell| { let s = s.app_mut(); s.stop_playback() })
                .build(k)
                .key("mini-close"),
        )
}

/// The live video: a click brings it back to the watch page; on hover, expand and play/pause
/// over a scrim; a thin progress bar along its bottom, or a LIVE badge.
fn picture(s: &App, video: &media_core::Video, k: &'static Kit) -> El {
    let r = style::radius::CARD;
    let mut pic = el()
        .key("mini-video")
        .matched(MATCHED)
        .w(MINI_W)
        .h(VIDEO_H)
        .corners([0.0, 0.0, r, r])
        .fill(Color::BLACK)
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .on_press_tx(|s: &mut Shell, tx| {
            let s = s.app_mut();
            tx.blur();
            s.expand();
        });
    if let Some(playback) = &s.playback {
        pic = pic
            .native_surface(&playback.surface, SurfaceFit::Fit)
            // mpv renders at the card's size while it's here (the watch page sets its own again).
            .on_layout_tx(|s: &mut Shell, r: [f32; 4], tx| {
                let s = s.app_mut();
                let scale = tx.scale();
                if let Some(p) = s.playback.as_ref().and_then(ghost_player::Playback::player) {
                    p.set_size([(r[2] * scale).round() as u32, (r[3] * scale).round() as u32]);
                }
                tx.live_only();
            });
        pic = crate::shell::native_video::over(pic, s, [0.0, 0.0, r, r]);
        if let Some(msg) = watch::notice(s, playback) {
            pic = pic.child(
                row()
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .padding(16.0)
                    .justify_center()
                    .items_center()
                    .child(text(msg).font(k.ty.small_medium).color(Color::WHITE.alpha(0.85)).wrap().max_lines(3)),
            );
        }
    } else {
        pic = watch::still(s, pic);
    }
    pic = pic.child(controls(s));
    if video.is_live() {
        return pic;
    }
    let v = &s.player_view;
    let progress = v.duration.filter(|d| *d > 0.0).map(|d| (v.time_tenths as f64 / 10.0 / d).clamp(0.0, 1.0) as f32);
    let Some(p) = progress else { return pic };
    let mut bar = el().key("mini-progress").pin(Some(0.0), None, Some(0.0), Some(0.0)).h(3.0).fill(Color::WHITE.alpha(0.22));
    if !v.buffered.is_empty() {
        bar = bar.child(watch::buffered(&v.buffered, Color::WHITE.alpha(0.4)).key("mini-buffered"));
    }
    pic.child(bar.child(el().w_frac(p).h_full().fill(Ink::of(k).fill)))
}

/// Expand and play/pause, centred over a scrim while the pointer's over the video.
fn controls(s: &App) -> El {
    // White on the video, as the full-screen controls are.
    let dark = ghost_ui::theme::kit_in(&s.settings, true);
    let playing = matches!(s.player_view.phase, Some(mpv_surface::Phase::Playing | mpv_surface::Phase::Buffering | mpv_surface::Phase::Loading));
    let button = |glyph: &'static rune::Icon, label: &str| IconButton::new(glyph).variant(IconButtonVariant::Ghost).label(label);
    row()
        .key("mini-controls")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .gap(20.0)
        .justify_center()
        .items_center()
        .fill(Color::BLACK.alpha(0.38))
        .group_opacity(0.0, 1.0)
        .child(button(&icons::EXPAND, "Expand (i)").on_press_tx(|s: &mut Shell, tx| {
            let s = s.app_mut();
            tx.blur();
            s.expand();
        }).build(dark).key("mini-expand"))
        .child(
            button(if playing { &icons::PAUSE } else { &icons::PLAY }, if playing { "Pause (k)" } else { "Play (k)" })
                .on_press(|s: &mut Shell| { let s = s.app_mut(); s.toggle_pause() })
                .build(dark)
                .key("mini-play"),
        )
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{App, Route, Start, scene_grid, scene_mini, scene_mini_twitch, scene_watch};
    use ghost_player::Dock;
    use crate::settings::Corner;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    fn runtime(scene: fn(&mut App)) -> Runtime<Shell> {
        let mut s = App::new();
        scene(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), super::super::view, (1440.0, 900.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn settle(rt: &mut Runtime<Shell>) {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn press(rt: &mut Runtime<Shell>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn text(rt: &mut Runtime<Shell>, t: &str) {
        press(rt, Key::Text(t.into()), Mods::default());
    }

    fn click(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    fn dock(rt: &Runtime<Shell>) -> Option<Dock> {
        rt.state.app().now.as_ref().map(|n| n.dock)
    }

    /// Still on, not stopped: the start the watch page had is the same one.
    fn still_resolving(rt: &Runtime<Shell>) -> bool {
        matches!(rt.state.app().start(), Some(Start::Resolving { video_id, .. }) if video_id == "sample00000")
    }

    #[test]
    fn leaving_the_watch_page_any_way_keeps_the_video_on_in_the_mini_player() {
        type Leave = fn(&mut Runtime<Shell>);
        let leave: [(&str, Leave); 4] = [
            ("Escape", |rt| press(rt, Key::Escape, Mods::default())),
            ("Alt+Left", |rt| press(rt, Key::Left, Mods { alt: true, ..Mods::default() })),
            ("the guide", |rt| click(rt, "nav-History")),
            ("the channel link", |rt| click(rt, "channel")),
        ];
        for (how, leave) in leave {
            let mut rt = runtime(scene_watch);
            assert!(rt.find("mini").is_none(), "{how}: no mini-player on the watch page");
            leave(&mut rt);
            settle(&mut rt);
            assert!(matches!(rt.state.app().route(), Route::Browse), "{how}: off the watch page");
            assert_eq!(dock(&rt), Some(Dock::Mini), "{how}");
            assert!(still_resolving(&rt), "{how}: the same session plays on");
            assert!(rt.find("mini").is_some() && rt.find("mini-video").is_some(), "{how}: the card shows");
            assert!(rt.find("player").is_none());
        }
    }

    #[test]
    fn a_failed_video_stops_instead_of_going_to_the_corner() {
        let mut rt = runtime(scene_watch);
        rt.update(|s, _| {
            let s = s.app_mut();
            if let Some(n) = &mut s.now {
                n.start = Start::Failed("gone".into());
            }
        });
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.app().now.is_none());
        settle(&mut rt);
        assert!(rt.find("mini").is_none());
    }

    #[test]
    fn the_video_and_expand_go_back_to_the_watch_page_where_it_was() {
        for target in ["mini-video", "mini-expand"] {
            let mut rt = runtime(scene_mini);
            let time = rt.state.app().player_view.time_tenths;
            click(&mut rt, target);
            assert!(matches!(rt.state.app().route(), Route::Watch(v) if v.video_id == "sample00000"), "{target}");
            assert!(still_resolving(&rt), "{target}: nothing restarted");
            assert_eq!(rt.state.app().player_view.time_tenths, time);
            settle(&mut rt);
            assert!(rt.find("mini").is_none() && rt.find("player").is_some(), "{target}");
        }
    }

    #[test]
    fn close_stops_playback_and_takes_the_card_away() {
        let mut rt = runtime(scene_mini_twitch);
        click(&mut rt, "mini-close");
        assert!(rt.state.app().now.is_none(), "the session, and a Twitch stream's Streamlink run with it, ends");
        settle(&mut rt);
        assert!(rt.find("mini").is_none());
    }

    #[test]
    fn i_toggles_between_the_page_and_the_corner_but_not_while_typing() {
        let mut rt = runtime(scene_watch);
        text(&mut rt, "i");
        assert_eq!(dock(&rt), Some(Dock::Mini));
        settle(&mut rt);
        text(&mut rt, "i");
        assert_eq!(dock(&rt), Some(Dock::Page));
        settle(&mut rt);
        rt.update(|_, tx| tx.focus("search", true));
        rt.frame(1.0 / 60.0);
        text(&mut rt, "i");
        assert_eq!(dock(&rt), Some(Dock::Page), "typed into search instead");
        assert_eq!(rt.state.app().search.text, "i");
    }

    #[test]
    fn player_keys_work_in_the_corner_unless_typing() {
        let mut rt = runtime(scene_mini);
        text(&mut rt, "m");
        assert!(rt.state.app().settings.muted, "m mutes from the corner");
        rt.update(|_, tx| tx.focus("search", true));
        rt.frame(1.0 / 60.0);
        text(&mut rt, "m");
        assert!(rt.state.app().settings.muted, "typing an m in search leaves it");
    }

    #[test]
    fn the_watch_page_button_sends_it_to_the_corner() {
        let mut rt = runtime(scene_watch);
        click(&mut rt, "mini-player");
        assert_eq!(dock(&rt), Some(Dock::Mini));
    }

    #[test]
    fn a_dragged_card_snaps_to_the_nearest_corner_and_it_is_kept() {
        let mut rt = runtime(scene_mini);
        settle(&mut rt);
        let (start, _) = rt.presented("mini").expect("the card");
        assert_eq!(rt.state.app().settings.mini_corner, Corner::BottomRight);
        let (x, y) = rt.find("mini-header").expect("its header");
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        for step in 1..=10 {
            let f = step as f32 / 10.0;
            rt.pointer_move(x - 900.0 * f, y - 500.0 * f);
            rt.frame(1.0 / 60.0);
        }
        let (dragged, _) = rt.presented("mini").expect("the card");
        assert!((dragged[0] - (start[0] - 900.0)).abs() < 2.0, "it follows the pointer: {dragged:?} from {start:?}");
        rt.pointer_up(x - 900.0, y - 500.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.app().settings.mini_corner, Corner::TopLeft);
        assert_eq!(dock(&rt), Some(Dock::Mini), "a drag isn't a click: it stays in the corner");
        rt.frame(1.0 / 60.0);
        let (moving, _) = rt.presented("mini").expect("the card");
        assert!(moving[0] > super::MARGIN + 1.0, "it settles from where it was let go, not at once: {moving:?}");
        settle(&mut rt);
        let (rest, _) = rt.presented("mini").expect("the card");
        assert!((rest[0] - super::MARGIN).abs() < 0.5 && (rest[1] - (crate::ui::TOPBAR_H + super::MARGIN / 2.0)).abs() < 0.5, "top-left: {rest:?}");
    }

    #[test]
    fn snapping_goes_by_where_the_cards_centre_ends_up() {
        let app = [1440.0, 900.0];
        assert_eq!(super::snap(Corner::BottomRight, [0.0, 0.0], app), Corner::BottomRight);
        assert_eq!(super::snap(Corner::BottomRight, [-700.0, 0.0], app), Corner::BottomLeft);
        assert_eq!(super::snap(Corner::BottomRight, [0.0, -500.0], app), Corner::TopRight);
        assert_eq!(super::snap(Corner::TopLeft, [800.0, 500.0], app), Corner::BottomRight);
    }

    #[test]
    fn another_card_replaces_whats_playing_on_the_watch_page() {
        let mut rt = runtime(scene_mini);
        click(&mut rt, "sample00004");
        assert!(matches!(rt.state.app().route(), Route::Watch(v) if v.video_id == "sample00004"));
        settle(&mut rt);
        assert!(rt.find("mini").is_none());
    }

    #[test]
    fn switching_mode_keeps_the_stream_playing_in_the_corner() {
        let mut rt = runtime(scene_mini_twitch);
        // Out of the top-left corner, where it covers the mode switch.
        rt.update(|s, _| { let s = s.app_mut(); s.set_mini_corner(Corner::BottomRight) });
        settle(&mut rt);
        click(&mut rt, "mode-youtube");
        assert_eq!(rt.state.app().settings.mode, crate::platform::Mode::YouTube);
        assert!(matches!(rt.state.app().start(), Some(Start::Relayed(live)) if live.login == "hutchmf"));
        settle(&mut rt);
        assert!(rt.find("mini").is_some());
        // And back: a YouTube video in the corner while Twitch is browsed.
        let mut rt = runtime(scene_mini);
        click(&mut rt, "mode-twitch");
        assert_eq!(rt.state.app().settings.mode, crate::platform::Mode::Twitch);
        assert!(still_resolving(&rt));
        settle(&mut rt);
        assert!(rt.find("mini").is_some());
    }

    #[test]
    fn the_queue_plays_on_in_the_corner() {
        let mut s = App::new();
        scene_mini(&mut s);
        let next = s.queue.first().map(|v| v.video_id.clone()).unwrap_or_default();
        assert!(s.play_next());
        assert_eq!(s.playing().map(|v| v.video_id.clone()), Some(next));
        assert_eq!(s.now.as_ref().map(|n| n.dock), Some(Dock::Mini), "the next one stays in the corner");
        let mut s = App::new();
        scene_grid(&mut s);
        s.queue = crate::app::sample_videos().into_iter().take(1).collect();
        assert!(s.play_next());
        assert!(matches!(s.route(), Route::Watch(_)), "with nothing playing, the queue opens the watch page");
    }

    #[test]
    fn the_settings_page_over_a_video_shows_it_in_the_corner_and_expand_comes_back() {
        let mut rt = runtime(scene_watch);
        // Ctrl+P, as the person opens it: the video must stay visible, not just its audio.
        press(&mut rt, Key::Command('p'), Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() });
        settle(&mut rt);
        assert!(rt.state.app().settings_page.is_some());
        assert!(still_resolving(&rt), "the session plays on under the settings page");
        assert!(rt.find("player").is_none(), "the watch page's player is covered");
        assert!(rt.find("mini").is_some() && rt.find("mini-video").is_some(), "the video shows in the corner instead");
        // Closing settings puts it back on the watch page.
        press(&mut rt, Key::Escape, Mods::default());
        settle(&mut rt);
        assert!(matches!(rt.state.app().route(), Route::Watch(_)) && rt.find("player").is_some() && rt.find("mini").is_none());
        press(&mut rt, Key::Command('p'), Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() });
        settle(&mut rt);
        click(&mut rt, "mini-video");
        assert!(rt.state.app().settings_page.is_none());
        assert!(matches!(rt.state.app().route(), Route::Watch(_)));
    }

    #[test]
    fn the_palette_offers_mini_player_expand_and_stop() {
        use crate::shell::palette::commands;
        let has = |s: &Shell, c: &str| commands(s).iter().any(|(x, _)| *x == c);
        let mut app = App::new();
        scene_watch(&mut app);
        let mut s = crate::shell::build(app, true);
        assert!(has(&s, "miniplayer") && has(&s, "stopplayback") && !has(&s, "expandplayer"));
        s.app_mut().minimize();
        assert!(has(&s, "expandplayer") && has(&s, "stopplayback") && !has(&s, "miniplayer"));
        s.app_mut().stop_playback();
        assert!(!has(&s, "expandplayer") && !has(&s, "stopplayback"));
    }

    /// At 30 fps the cap holds only while the mini-player shows (in the corner, or under the
    /// settings page); the watch page and full screen draw every frame.
    #[test]
    fn the_mini_player_frame_rate_caps_only_the_corner() {
        use crate::settings::MiniFps;
        let mut s = App::new();
        scene_watch(&mut s);
        s.set_mini_fps(MiniFps::Thirty);
        assert_eq!(s.frame_cap(), None, "the watch page plays every frame");
        s.minimize();
        assert_eq!(s.frame_cap(), Some(30), "the corner");
        s.expand();
        crate::shell::settings::open(&mut s);
        assert_eq!(s.frame_cap(), Some(30), "the corner, under settings");
        s.settings_page = None;
        s.fullscreen = true;
        assert_eq!(s.frame_cap(), None, "full screen");
        s.fullscreen = false;
        s.minimize();
        s.set_mini_fps(MiniFps::Sixty);
        assert_eq!(s.frame_cap(), None, "60 fps: every frame in the corner too");
    }

    #[test]
    fn the_mini_player_redraws_per_point_of_progress_not_per_tenth() {
        assert_eq!(crate::app::mini_time_step(Some(180.0)), 10, "a short video: once a second");
        assert_eq!(crate::app::mini_time_step(Some(3600.0)), 100, "an hour: every 10 s, a point of the bar");
        assert_eq!(crate::app::mini_time_step(None), i64::MAX, "a stream: never");
    }
}
