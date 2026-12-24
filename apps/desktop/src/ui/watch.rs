//! The watch page: the embedded player and its controls, in default, theater or full-screen
//! layout; the video's details; the queue; and what's up next.

use ghost_ui::{icons, surface};
use crate::app::{App, Overlay, Start};
use ghost_player::LIVE_SLACK;
use ghost_player::Playback;
use media_core::Quality;
use ghost_ui::theme::{self, Ink};
use media_core::Video;
use mpv_surface::Phase;
use rune::tok::TextStyle;
use rune::{Color, Cx, Drag, El, Phase as DragPhase, Pixels, ScrollSpec, SurfaceFit, col, el, memo, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement, Slider};
use crate::shell::AppState;
use ghost_kernel::Shell;

const SIDE_W: f32 = 402.0;
const SIDE_THUMB: [f32; 2] = [168.0, 94.0];
const QUEUE_THUMB: [f32; 2] = [112.0, 63.0];
/// Below this width the side column moves under the video.
const TWO_COLUMN_MIN: f32 = 1000.0;
/// The player stops growing here in the default layout, as YouTube's does.
const PRIMARY_MAX_W: f32 = 1720.0;
/// Room theater mode leaves under the player for its controls.
const THEATER_CHROME: f32 = 112.0;
/// A still frame decodes this wide (points): the player at its widest.
const STILL_PT: f32 = 1280.0;

fn clock(seconds: f64) -> String {
    let t = seconds.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// The line over the player while it has no picture to show (loading, a Twitch ad break, a
/// failure), if any.
pub fn notice(s: &App, playback: &Playback) -> Option<String> {
    // A Twitch stream's notice from Streamlink (an ad break, waiting to go live) comes first: mpv
    // just buffers meanwhile.
    let twitch = match s.start() {
        Some(Start::Relayed(live)) => live.notice(),
        _ => None,
    };
    match (s.start(), &s.player_view.phase) {
        _ if twitch.is_some() => twitch,
        (Some(Start::Failed(m)), _) => Some(format!("This video can't play: {m}")),
        (Some(Start::Resolving { .. } | Start::Waiting { .. }), _) => Some("Loading…".to_owned()),
        _ if playback.external_reason().is_some() => Some("Playing in mpv's window (embedded playback is unavailable on this system).".to_owned()),
        (_, Some(Phase::Failed(m))) => Some(format!("This video can't play: {m}")),
        (_, Some(Phase::Loading | Phase::Buffering | Phase::Idle) | None) => Some("Loading…".to_owned()),
        _ => None,
    }
}

/// The video on the page (`fly`: it travels to and from the mini-player, sharing its element;
/// not in full screen, which the window itself grows into).
fn player_surface(s: &App, k: &Kit, radius: f32, fly: bool) -> El {
    let mut surface = el().key("player").w_full().h_full().radius(radius).fill(Color::BLACK);
    if fly {
        surface = surface.matched(super::mini::MATCHED);
    }
    let Some(playback) = &s.playback else { return still(s, surface) };
    let mut surface = surface
        .native_surface(&playback.surface, SurfaceFit::Fit)
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(|s: &mut Shell, tx| {
            let s = s.app_mut();
            // A click on the video takes focus off search, so the player's keys work (YouTube's way).
            tx.blur();
            s.toggle_pause();
        })
        .on_double_press_tx(|s: &mut Shell, tx| { let s = s.app_mut(); s.set_fullscreen(!s.fullscreen, tx) })
        // The render size follows the box in device pixels; no view commit for it.
        .on_layout_tx(|s: &mut Shell, r: [f32; 4], tx| {
            let s = s.app_mut();
            let scale = tx.scale();
            let size = [(r[2] * scale).round() as u32, (r[3] * scale).round() as u32];
            s.player_px = Some(size[1]);
            if let Some(p) = s.playback.as_ref().and_then(Playback::player) {
                p.set_size(size);
            }
            tx.live_only();
        })
        .justify_center()
        .items_center();
    surface = crate::shell::native_video::over(surface, s, [radius; 4]);
    if let Some(msg) = notice(s, playback) {
        surface = surface.child(text(msg).font(k.ty.body_medium).color(Color::WHITE.alpha(0.82)).wrap().max_w(520.0));
    }
    surface
}

/// No player (headless scenes): the video's still frame, when the scene has images
/// (`app::scene_images`); black otherwise. A scripted demo (`app::scenes::demo`) draws its reel's
/// frames instead, and nothing while the video starts.
pub(super) fn still(s: &App, surface: El) -> El {
    use crate::app::demo::Still;
    let image = |url: &str| s.thumbs.as_ref().and_then(|t| t.image(Some(url), STILL_PT));
    let px = match crate::app::demo::still(s) {
        Some(Still::Starting { warm }) => image(&warm).and(None),
        Some(Still::Frame { now, next }) => {
            image(&next);
            image(&now)
        }
        None => s.now.as_ref().and_then(|n| n.video.thumbnail_url.as_deref()).and_then(image),
    };
    match px {
        Some(px) => surface.pixels_fit(&px, SurfaceFit::Fit),
        None => surface,
    }
}

/// The seek bar. A video's runs 0 to its length; a live stream's spans its rewind window, its end
/// the live edge, and a drag lands on release, reopening the stream there.
fn seek_bar(s: &App, live: bool, on_dark: bool, k: &Kit) -> El {
    let v = &s.player_view;
    let (progress, span) = match (live, s.dvr()) {
        (true, Some(d)) => ((1.0 - s.live_behind() / d.window).clamp(0.0, 1.0) as f32, d.window),
        _ => {
            let end = v.duration.unwrap_or(0.0);
            ((v.time_tenths as f64 / 10.0 / end.max(1e-6)).clamp(0.0, 1.0) as f32, end)
        }
    };
    let track = if on_dark { Color::WHITE.alpha(0.25) } else { k.c.layer_03 };
    let loaded = if on_dark { Color::WHITE.alpha(0.45) } else { k.c.text_faint };
    let played = Ink::of(k).fill;
    let mut track_el = el().key("seek-track").w_full().h(4.0).mt(6.0).radius(2.0).fill(track);
    if !live && !v.buffered.is_empty() {
        track_el = track_el.child(buffered(&v.buffered, loaded).key("seek-buffered").clip_rounded(2.0));
    }
    el().key("seek")
        .w_full()
        .h(16.0)
        .hover_group()
        .cursor(rune::Cursor::Pointer)
        .role("slider")
        .label("Seek")
        .on_drag(move |s: &mut Shell, d: &mut Drag, _| {
            let s = s.app_mut();
            let frac = f64::from((d.x / d.w.max(1.0)).clamp(0.0, 1.0));
            let release = matches!(d.phase, DragPhase::Up);
            if live {
                if release {
                    s.seek_live((1.0 - frac) * span);
                } else {
                    s.live = ghost_player::LiveClock { behind: (1.0 - frac) * span, paused_since: s.live.paused_since };
                }
                return;
            }
            let target = frac * span;
            if let Some(p) = s.playback.as_ref().and_then(Playback::player) {
                let mode = if release { "absolute" } else { "absolute+keyframes" };
                p.command(&["seek", &format!("{target:.2}"), mode]).ok();
            }
            s.player_view.time_tenths = (target * 10.0) as i64;
        })
        .child(
            track_el.child(
                el().key("seek-fill").w_frac(progress).h(4.0).radius(2.0).fill(played).child(
                    // The handle, at the played end while the pointer is over the bar.
                    el().key("seek-handle")
                        .pin(None, Some(-4.0), Some(-6.0), None)
                        .size(12.0, 12.0)
                        .radius(6.0)
                        .fill(played)
                        .group_opacity(0.0, 1.0),
                ),
            ),
        )
}

/// What's loaded (`PlayerView::buffered`), filled over the whole of a progress bar's track and
/// under its played part: a gap, then a range, for each range.
pub(super) fn buffered(ranges: &[[f32; 2]], fill: Color) -> El {
    let mut at = 0.0;
    let mut layer = row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    for &[from, to] in ranges {
        layer = layer.child(el().w_frac(from - at).h_full()).child(el().w_frac(to - from).h_full().fill(fill));
        at = to;
    }
    layer
}

fn quality_menu(s: &App, k: &'static Kit, on_dark: bool, layer: &mut Vec<El>) -> El {
    let playing = match s.start() {
        Some(Start::Started { stream }) => Some(stream.height),
        _ => s.player_view.video_height,
    };
    let current = s.settings.quality;
    let label = match (current, playing) {
        (Quality::Auto, Some(h)) => format!("Auto · {h}p"),
        (q, _) => q.label().trim_end_matches(" (4K)").to_owned(),
    };
    let available = s.qualities();
    let open = s.overlay == Overlay::QualityMenu;
    let mut menu = Menu::new("quality")
        .label("Quality")
        .placement(Placement::TopEnd)
        .min_width(180.0)
        .trigger(
            Button::new(label)
                .variant(if on_dark { ButtonVariant::Ghost } else { ButtonVariant::Neutral })
                .expanded(open)
                .help("Quality")
                .on_press(|s: &mut Shell| {
                    let s = s.app_mut();
                    s.overlay = if s.overlay == Overlay::QualityMenu { Overlay::None } else { Overlay::QualityMenu };
                })
                .build(k),
        );
    for q in Quality::ALL {
        // Offer what the video has (all of them until it's resolved).
        if let Some(h) = q.height()
            && !available.is_empty()
            && !available.contains(&h)
        {
            continue;
        }
        let name = match (q, playing) {
            (Quality::Auto, Some(h)) if current == Quality::Auto => format!("Auto ({h}p)"),
            _ => q.label().to_owned(),
        };
        menu = menu.item(MenuItem::new(name).checked(q == current).on_select(move |s: &mut Shell| { let s = s.app_mut(); s.set_quality(q) }));
    }
    // The check by the current quality and the row under the pointer take the accent.
    menu.open(open).on_close(|s: &mut Shell| { let s = s.app_mut(); s.overlay = Overlay::None }).build(ghost_ui::theme::accented(k), layer)
}

fn controls(s: &App, video: &Video, k: &'static Kit, on_dark: bool, layer: &mut Vec<El>) -> El {
    let v = &s.player_view;
    let duration = v.duration.unwrap_or(0.0);
    let time = v.time_tenths as f64 / 10.0;
    let playing = matches!(v.phase, Some(Phase::Playing | Phase::Buffering | Phase::Loading));
    let ink = if on_dark { Color::WHITE } else { k.c.text_base };
    // On the page the controls are raised buttons; over the video, ghosts on its gradient.
    let variant = if on_dark { IconButtonVariant::Ghost } else { IconButtonVariant::Neutral };
    let button = |glyph: &'static rune::Icon, label: &str| IconButton::new(glyph).variant(variant).label(label);
    let live = video.is_live();
    let position = if live {
        // The live edge is mpv's `duration`; a stream plays ~15 s behind it as it buffers, so
        // "at the edge" allows `LIVE_SLACK`. Behind it, the dot greys and jumps back when clicked.
        let behind = s.live_behind();
        let at_edge = behind < LIVE_SLACK;
        let mut pos = row()
            .key("live")
            .gap(6.0)
            .px(6.0)
            .py(2.0)
            .radius(6.0)
            .items_center()
            .child(el().w(8.0).h(8.0).radius(4.0).fill(if at_edge { Ink::of(k).live_dot } else { ink.alpha(0.5) }))
            .child(text("LIVE").font(k.ty.small_medium).color(ink));
        if !at_edge {
            pos = pos
                .role("button")
                .label("Go to live")
                .help("Go to live")
                .cursor(rune::Cursor::Pointer)
                .hover(k.c.surface_hover)
                .on_press(|s: &mut Shell| { let s = s.app_mut(); s.go_live() })
                .child(text(format!("−{}", clock(behind))).font(TextStyle { features: "'tnum' 1", ..k.ty.small }).color(ink.alpha(0.7)));
        }
        pos
    } else {
        row().child(
            text(format!("{} / {}", clock(time), clock(duration)))
                .font(TextStyle { features: "'tnum' 1", ..k.ty.small_medium })
                .color(ink)
                .nowrap(),
        )
    };
    let volume = s.audible_volume();
    let mut left = row().gap(4.0).items_center().child(
        button(if playing { &icons::PAUSE } else { &icons::PLAY }, if playing { "Pause (k)" } else { "Play (k)" })
            .on_press(|s: &mut Shell| { let s = s.app_mut(); s.toggle_pause() })
            .build(k),
    );
    if !s.queue.is_empty() {
        left = left.child(button(&icons::NEXT, "Next in queue (Shift+N)").on_press(|s: &mut Shell| {
            let s = s.app_mut();
            s.play_next();
        }).build(k));
    }
    left = left
        .child(
            button(if volume == 0.0 { &icons::MUTED } else { &icons::VOLUME }, "Mute (m)")
                .on_press(|s: &mut Shell| { let s = s.app_mut(); s.toggle_mute() })
                .build(k),
        )
        .child(
            Slider::new("volume", volume as f32)
                .range(0.0..=100.0)
                .step(1.0)
                .label("Volume")
                .hide_label()
                .value_text(format!("{volume:.0}%"))
                .width(96.0)
                .on_change(|s: &mut Shell, value, _| { let s = s.app_mut(); s.set_volume(f64::from(value)) })
                .build(k),
        )
        .child(el().w(8.0))
        .child(position);
    let mut right = row().gap(4.0).items_center();
    // A Twitch stream's chat: whoever takes `OpenChat` (with no chat module, Chatterino when it's
    // installed, else the popout in the browser: `shell/chat.rs`).
    if let media_core::Platform::TwitchLive { login } = &video.platform {
        let variant = if on_dark { ButtonVariant::Ghost } else { ButtonVariant::Neutral };
        let help = if crate::shell::chatterino().is_some() { "Open the chat in Chatterino" } else { "Open the chat in your browser" };
        let login = login.clone();
        right = right.child(
            Button::new("Chat")
                .variant(variant)
                .help(help)
                .on_press_tx(move |s: &mut Shell, tx| ghost_module_twitch::open_chat(s, login.clone(), tx))
                .build(k)
                .key("twitch-chat"),
        );
    }
    let mut right = right.child(quality_menu(s, k, on_dark, layer)).child(
        button(&icons::MINIPLAYER, "Mini player (i)")
            .on_press(|s: &mut Shell| { let s = s.app_mut(); s.minimize() })
            .build(k)
            .key("mini-player"),
    );
    if !s.fullscreen {
        let theater = s.settings.theater;
        right = right.child(
            button(if theater { &icons::DEFAULT_VIEW } else { &icons::THEATER }, if theater { "Default view (t)" } else { "Theater mode (t)" })
                .on_press(|s: &mut Shell| { let s = s.app_mut(); s.toggle_theater() })
                .build(k),
        );
    }
    right = right.child(
        button(if s.fullscreen { &icons::EXIT_FULLSCREEN } else { &icons::FULLSCREEN }, if s.fullscreen { "Exit full screen (f)" } else { "Full screen (f)" })
            .on_press_tx(|s: &mut Shell, tx| { let s = s.app_mut(); s.set_fullscreen(!s.fullscreen, tx) })
            .build(k),
    );
    let mut bar = col().key("controls").w_full().gap(2.0);
    // A live stream's bar needs its rewind window (read from the playlist when resolved).
    if if live { s.dvr().is_some() } else { duration > 0.0 } {
        bar = bar.child(seek_bar(s, live, on_dark, k));
    }
    bar.child(row().w_full().h(40.0).items_center().justify_between().child(left).child(right))
}

/// Under the player: the title, the channel (a link to its page) and the description, as
/// YouTube's watch page has them. Details arrive a moment after the video starts.
fn details(s: &App, video: &Video, k: &Kit) -> El {
    let info = s.youtube.details.as_ref().filter(|d| d.video_id == video.video_id);
    let ready = info.and_then(|d| d.info.ready());
    let channel_id = ready.and_then(|d| d.channel_id.clone()).or_else(|| video.channel_id.clone());
    let name = ready.map_or(video.author.clone(), |d| d.channel_name.clone());
    let avatar_url = super::avatar::url_for(s, video, 40.0, ready.and_then(|d| d.channel_avatar.as_deref()));
    let avatar = super::avatar::round(s, avatar_url.as_deref(), &name, 40.0, k).key("channel-avatar");
    let tint = Ink::of(k);
    let mut who = col().gap(2.0).child(
        text(name).font(TextStyle { size: 16.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong).group_color(tint.accent),
    );
    if let Some(subs) = ready.map(|d| d.subscribers.clone()).filter(|s| !s.is_empty()) {
        who = who.child(text(subs).font(k.ty.small).color(k.c.text_weak));
    }
    let mut channel = row().key("channel").gap(12.0).items_center().child(avatar).child(who);
    // A Twitch stream's channel opens its Twitch page.
    let target = match &video.platform {
        media_core::Platform::TwitchLive { login } => Some(media_core::Channel::Twitch(login.clone())),
        media_core::Platform::YouTube => channel_id.map(media_core::Channel::YouTube),
    };
    if let Some(target) = target {
        channel = channel
            .role("link")
            .label("Open the channel")
            .help("Open the channel")
            .cursor(rune::Cursor::Pointer)
            .padding(4.0)
            .ml(-4.0)
            .radius(ghost_ui::style::radius::NAV + 2.0)
            .hover(k.c.surface_hover)
            .hover_group()
            .on_press_tx(move |s: &mut Shell, tx| {
                let s = s.app_mut();
                tx.blur();
                super::grid::open_channel(s, &target);
            });
    }
    let mut column = col()
        .gap(12.0)
        .pt(4.0)
        .child(
            text(video.title.clone())
                .font(TextStyle { size: 20.0, weight: 650.0, line_height: 28.0, ..k.ty.body })
                .color(k.c.text_strong)
                .wrap(),
        )
        .child(channel);
    let (facts, description) = match ready {
        Some(d) => (
            [d.views.as_str(), d.published.as_str()].into_iter().filter(|f| !f.is_empty()).collect::<Vec<_>>().join(" · "),
            d.description.clone(),
        ),
        None => (video.metadata.clone(), String::new()),
    };
    if !facts.is_empty() || !description.is_empty() {
        let expanded = info.is_some_and(|d| d.expanded);
        let mut body = text(description.clone()).font(k.ty.body).color(k.c.text_base).wrap().selectable(true);
        if !expanded {
            body = body.max_lines(3);
        }
        let mut panel = col()
            .key("description")
            .w_full()
            .padding(12.0)
            .gap(6.0)
            .radius(ghost_ui::style::radius::CARD)
            .fill(k.c.layer_01)
            .child(text(facts).font(TextStyle { weight: 650.0, ..k.ty.body }).color(k.c.text_strong));
        if !description.is_empty() {
            panel = panel.child(body);
            // Long descriptions fold to three lines; "more" opens them.
            if description.lines().count() > 3 || description.len() > 280 {
                panel = panel.child(
                    text(if expanded { "Show less" } else { "…more" })
                        .key("description-toggle")
                        .font(TextStyle { weight: 650.0, ..k.ty.body })
                        .color(tint.accent)
                        .cursor(rune::Cursor::Pointer)
                        .on_press(|s: &mut Shell| {
                            let s = s.app_mut();
                            if let Some(d) = &mut s.youtube.details {
                                d.expanded = !d.expanded;
                            }
                        }),
                );
            }
        }
        column = column.child(panel);
    }
    column
}

pub fn page(s: &App, video: &Video, cx: &mut Cx<Shell>, k: &'static Kit, layer: &mut Vec<El>) -> El {
    let [width, height] = cx.layout_size("main").unwrap_or([1400.0, 820.0]);
    let two_columns = width >= TWO_COLUMN_MIN;
    let side = side_column(s, video, k);
    let content = if s.settings.theater {
        // Theater: the player spans the window on black; everything else goes under it.
        let band = (width * 9.0 / 16.0).min(height - THEATER_CHROME).max(240.0).round();
        let below = col().key("primary").grow(1.0).min_w(0.0).gap(8.0).child(controls(s, video, k, false, layer)).child(details(s, video, k));
        let lower = if two_columns {
            row().w_full().px(24.0).pt(4.0).pb(48.0).gap(24.0).items_start().child(below).child(side.w(SIDE_W))
        } else {
            col().w_full().px(16.0).pt(4.0).pb(48.0).gap(24.0).child(below).child(side.w_full())
        };
        // Its top corners follow the page panel's.
        let r = surface::PANEL_RADIUS;
        let band = el().key("player-box").w_full().h(band).corners([r, r, 0.0, 0.0]).clip_rounded(r).fill(Color::BLACK);
        col().w_full().child(band.child(player_surface(s, k, 0.0, true))).child(lower)
    } else {
        let primary = col()
            .key("primary")
            .grow(1.0)
            .min_w(0.0)
            .max_w(PRIMARY_MAX_W)
            .gap(8.0)
            .child(el().key("player-box").w_full().aspect_ratio(16.0 / 9.0).child(surface::thumb(player_surface(s, k, 12.0, true), k)))
            .child(controls(s, video, k, false, layer))
            .child(details(s, video, k));
        if two_columns {
            row().w_full().px(24.0).pt(16.0).pb(48.0).gap(24.0).items_start().justify_center().child(primary).child(side.w(SIDE_W))
        } else {
            col().w_full().px(16.0).pt(16.0).pb(48.0).gap(24.0).child(primary).child(side.w_full())
        }
    };
    col().key("watch-scroll").grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec::default()).child(content)
}

/// Full screen: the video on black with controls over its bottom edge that hide when the
/// pointer rests.
pub fn fullscreen(s: &App, video: &Video, k: &'static Kit, layer: &mut Vec<El>) -> El {
    let shown = s.controls_visible();
    el().key("fullscreen")
        .w_full()
        .h_full()
        .fill(Color::BLACK)
        .on_pointer_move_local(|s: &mut Shell, _, tx| { let s = s.app_mut(); s.nudge_controls(tx) })
        .child(player_surface(s, k, 0.0, false))
        .child(
            col()
                .key("fullscreen-controls")
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .px(20.0)
                .pt(48.0)
                .pb(8.0)
                .gradient(Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.75))
                .opacity(if shown { 1.0 } else { 0.0 })
                .child(controls(s, video, k, true, layer)),
        )
}

fn thumb(s: &App, v: &Video, size: [f32; 2], k: &Kit) -> El {
    let px: Option<Pixels> = s.thumbs.as_ref().and_then(|t| t.get(&v.video_id, v.thumbnail_url.as_deref()));
    let mut t = surface::thumb(el().w(size[0]).h(size[1]).radius(ghost_ui::style::radius::SMALL + 1.0).fill(k.c.layer_02), k);
    if let Some(px) = px {
        t = t.pixels_fit(&px, SurfaceFit::Fill);
    }
    surface::lifting(t, size, 8.0, k)
}

fn side_column(s: &App, current: &Video, k: &'static Kit) -> El {
    let mut side = col().key("side").gap(16.0);
    if !s.queue.is_empty() {
        side = side.child(queue_panel(s, k));
    }
    side.child(up_next(s, current, k))
}

fn queue_panel(s: &App, k: &'static Kit) -> El {
    let tint = Ink::of(k);
    col()
        .key("queue")
        .w_full()
        .radius(ghost_ui::style::radius::CARD)
        .border(1.0, tint.edge)
        .padding(12.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    col()
                        .child(text("Queue").font(TextStyle { size: 16.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong))
                        .child(text(format!("{} up next · plays when this video ends", s.queue.len())).font(k.ty.small).color(k.c.text_weak)),
                )
                .child(Button::new("Clear").variant(ButtonVariant::GhostMuted).on_press(|s: &mut Shell| { let s = s.app_mut(); s.clear_queue() }).build(k)),
        )
        .children(s.queue.iter().enumerate().map(|(i, v)| {
            let ready = s.thumbs.as_ref().is_some_and(|t| t.has(&v.video_id));
            memo(format!("queued-{}", v.video_id), (ready, i, theme::id(k)), || {
                let (play, remove) = (v.video_id.clone(), v.video_id.clone());
                row()
                    .key(format!("queued-{}", v.video_id))
                    .w_full()
                    .gap(10.0)
                    .padding(4.0)
                    .radius(ghost_ui::style::radius::NAV + 2.0)
                    .items_center()
                    .cursor(rune::Cursor::Pointer)
                    .hover(k.c.surface_hover)
                    .hover_group()
                    .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.play_queued(&play) })
                    .child(text(format!("{}", i + 1)).font(k.ty.small_medium).color(tint.accent).w(14.0))
                    .child(thumb(s, v, QUEUE_THUMB, k))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text(v.title.clone())
                                    .font(TextStyle { size: 13.0, weight: 600.0, line_height: 18.0, ..k.ty.body })
                                    .color(k.c.text_strong)
                                    .wrap()
                                    .max_lines(2),
                            )
                            .child(text(v.author.clone()).font(k.ty.small).color(k.c.text_weak).truncate()),
                    )
                    .child(
                        IconButton::new(k.glyph.close)
                            .variant(IconButtonVariant::Ghost)
                            .label("Remove from queue")
                            .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.remove_queued(&remove) })
                            .build(k)
                            .key(format!("unqueue-{}", v.video_id))
                            .group_opacity(0.0, 1.0),
                    )
            })
        }))
}

fn up_next(s: &App, current: &Video, k: &'static Kit) -> El {
    let videos = s.feed.as_ref().map_or(&[][..], |f| &f.videos[..]);
    let queued = |id: &str| s.queue.iter().any(|q| q.video_id == id);
    col().key("up-next").gap(8.0).children(
        videos.iter().filter(|v| v.video_id != current.video_id && !queued(&v.video_id)).take(24).map(|v| {
            let ready = s.thumbs.as_ref().is_some_and(|t| t.has(&v.video_id));
            memo(format!("next-{}", v.video_id), (ready, theme::id(k)), || {
                let video = v.clone();
                let hover_id = v.video_id.clone();
                row()
                    .key(format!("next-{}", v.video_id))
                    .w_full()
                    .gap(10.0)
                    .padding(4.0)
                    .radius(ghost_ui::style::radius::NAV + 2.0)
                    .items_start()
                    .cursor(rune::Cursor::Pointer)
                    .hover(k.c.surface_hover)
                    .hover_group()
                    .on_press_tx(move |s: &mut Shell, tx| { let s = s.app_mut(); s.watch_from(video.clone(), tx) })
                    .on_hover_change(move |s: &mut Shell, inside, tx| { let s = s.app_mut(); s.hover_card(&hover_id, inside, tx) })
                    .child(thumb(s, v, SIDE_THUMB, k))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(4.0)
                            .child(
                                text(v.title.clone())
                                    .font(TextStyle { size: 14.0, weight: 600.0, line_height: 20.0, ..k.ty.body })
                                    .color(k.c.text_strong)
                                    .wrap()
                                    .max_lines(2),
                            )
                            .child(text(v.author.clone()).font(k.ty.small).color(k.c.text_weak).truncate())
                            .child(text(v.metadata.clone()).font(k.ty.small).color(k.c.text_weak).truncate()),
                    )
            })
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn clock_reads_like_youtube() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(clock(3725.0), "1:02:05");
    }
}
