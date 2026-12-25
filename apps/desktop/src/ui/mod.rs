//! The window: top bar (menu, wordmark, search, queue, refresh, account menu), guide sidebar, the
//! page (or the settings page in its place), and what floats over it (the command palette,
//! menus, the toast, the version badge).

pub mod about;
pub mod account;
pub mod avatar;
mod connect;
pub mod grid;
mod mini;
pub mod palette;
pub mod settings;
mod suggest;
mod modes;
pub mod notices;
pub mod update;
mod watch;

use ghost_module_youtube::Page;
use crate::app::{App, Overlay, Route};
use crate::build_info::BuildInfo;
use ghost_module_youtube::Account;
use crate::feed::Source;
use ghost_ui::theme::Ink;
use ghost_module_youtube::protocol::Section;
use rune::tok::TextStyle;
use rune::{Curve, Cx, El, Easing, Transition, col, el, icon, row, text};
use ghost_ui::{icons, style, surface};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, TextInput};
use crate::shell::AppState;
use ghost_kernel::Shell;

pub const TOPBAR_H: f32 = 56.0;
pub use mini::MINI_W;
const SIDEBAR_W: f32 = 232.0;
/// The guide folded: a rail of its icons, each where the open guide draws it.
pub const RAIL_W: f32 = 60.0;
/// The guide's padding either side, and a row's before its icon: together they centre the icon
/// in the rail.
const GUIDE_PX: f32 = 10.0;
const NAV_ICON: f32 = 18.0;
const NAV_PX: f32 = (RAIL_W - 2.0 * GUIDE_PX - NAV_ICON) / 2.0;
/// A group's heading ("You"), and the room the rail keeps for it.
const NAV_HEADING_H: f32 = 26.0;
/// What the guide docks and leaves on: the page's left edge, and everything on the page with it,
/// glide on this (the commit's curve, `App::toggle_guide`). Eased in and out, so the edge
/// gathers speed instead of leaping off at full speed as a spring from rest does, and lands
/// without overshooting.
pub const SIDEBAR_MOTION: Curve = Curve::tween(0.34, Easing::cubic(0.4, 0.0, 0.2, 1.0));
/// Narrower than this, the watch page keeps the whole width and the guide opens over it as a
/// drawer instead.
const DOCK_ON_WATCH_MIN: f32 = 1100.0;

/// The frame's kit: the person's theme, accent and colour scheme in this window.
pub fn kit(s: &Shell, cx: &Cx<Shell>) -> &'static Kit {
    ghost_ui::theme::kit(&s.app().settings, cx)
}

/// Whether `source` is the page on screen (a guide entry is picked then; Streams in any language
/// is still Streams).
pub fn on_page(s: &App, source: &Source) -> bool {
    match (s.route(), &s.feed) {
        (Route::Browse, Some(f)) => f.source == *source || f.source.same_page(source),
        _ => false,
    }
}

pub fn view(sh: &Shell, cx: &mut Cx<Shell>) -> El {
    let s = sh.app();
    let k = kit(sh, cx);
    let mut layer: Vec<El> = Vec::new();
    // What "Toggle light/dark" flips from.
    s.palette.dark.set(ghost_ui::theme::is_dark(k));
    // Where the menu docks the guide on the watch page (`App::toggle_guide`).
    s.narrow.set(cx.layout_with("app", |r| r[2] < DOCK_ON_WATCH_MIN).unwrap_or(false));
    // The guide expanded or folded to its rail (the menu button), unless hidden (the toggle).
    let guide = || s.settings.sidebar_open.then(|| docked(sidebar(sh, !s.settings.sidebar_rail, k)));
    // The Stream mode takes the window: the streamer tools' own sidebar and pages, in their own
    // look, under the mode switch (`stream_chrome`) until P6 splits them into modules.
    #[cfg(feature = "streamer-tools")]
    let stream = (s.stream && s.settings_page.is_none()).then(|| {
        let page = sh.kernel.mode(ghost_module_stream_legacy::MODE).and_then(|m| sh.kernel.page(m.page)).map(|p| p.view);
        page.map_or_else(el, |view| view(sh, cx))
    });
    #[cfg(not(feature = "streamer-tools"))]
    let stream: Option<El> = None;
    let base = if let Some(stream) = stream {
        stream
    } else if s.fullscreen
        && s.settings_page.is_none()
        && let Route::Watch(video) = s.route()
    {
        // Controls over video read best in the theme's dark appearance.
        watch::fullscreen(s, video, ghost_ui::theme::kit_in(&s.settings, true), &mut layer)
    } else {
        let (page, side) = match s.route() {
            // Settings take the page and the guide's place, as opencode-rune's screen does.
            _ if s.settings_page.is_some() => {
                let width = cx.layout_size("main").map_or(0.0, |[w, _]| w);
                (settings::page(sh, k, width, cx, &mut layer), None)
            }
            // A narrow window gives the player the whole width; the guide comes as a drawer.
            Route::Watch(video) => (watch::page(s, video, cx, k, &mut layer), guide().filter(|_| !s.narrow.get())),
            // The page of the feed's mode (before any feed, the window's), as its module
            // registered it.
            Route::Browse => {
                let mode = s.feed.as_ref().map_or(s.settings.mode, |f| f.source.mode());
                let page = sh.kernel.mode(mode.id()).and_then(|m| sh.kernel.page(m.page)).map(|p| p.view);
                (browse(page.map_or_else(el, |view| view(sh, cx))), guide())
            }
        };
        // The window in `bg_deep`, the page a raised panel on it, as opencode-rune's. Without the
        // guide or its rail (the settings page, a narrow watch page) the panel takes the width,
        // inset on every side.
        let mut body = row().grow(1.0).min_h(0.0).w_full().pr(surface::PANEL_INSET).pb(surface::PANEL_INSET);
        match side {
            Some(side) => body = body.child(side),
            None => body = body.pl(surface::PANEL_INSET),
        }
        col()
            .w_full()
            .h_full()
            .fill(k.c.bg_deep)
            .child(topbar(sh, k, cx, &mut layer))
            // Above the guide, which goes from under it.
            .child(body.child(surface::panel(col().key("main").grow(1.0).min_w(0.0).h_full().paint_order(1), k).child(page)))
    };
    if s.overlay == Overlay::Guide {
        guide_drawer(sh, k, &mut layer);
    }
    palette::layer(sh, k, cx, &mut layer);
    if s.overlay == Overlay::Connect {
        connect::layer(s, k, cx.layout_size("app").unwrap_or([1440.0, 900.0]), &mut layer);
    }
    let mut root = el().key("app").w_full().h_full().child(base);
    // Over the page and the guide, under menus, the palette and dialogs (`layer`).
    if let Some(mini) = mini::card(s, k, cx.layout_size("app").unwrap_or([1440.0, 900.0])) {
        root = root.child(mini);
    }
    if let Some(notice) = update::notice(sh, k) {
        root = root.child(notice);
    }
    if let Some((message, _)) = &s.toast {
        root = root.child(ghost_ui::toast::view(message, k));
    }
    // The streamer tools show their own build label.
    if !s.fullscreen && !s.stream {
        root = root.child(version_badge(sh, k));
    }
    rune_kit::root(root, layer)
}

/// What the Stream mode draws above the streamer tools: the mode switch, to get back to
/// watching (the palette's "Switch to YouTube" and "Switch to Twitch" do too).
#[cfg(feature = "streamer-tools")]
pub fn stream_chrome(sh: &Shell, cx: &mut Cx<Shell>) -> El {
    let k = kit(sh, cx);
    row()
        .key("stream-chrome")
        .w_full()
        .pt(8.0)
        .px(GUIDE_PX)
        .fill(k.c.bg_deep)
        .child(el().w(SIDEBAR_W - 2.0 * GUIDE_PX).child(modes::mode_switch(sh, true, k)))
}

fn topbar(sh: &Shell, k: &'static Kit, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
    let s = sh.app();
    let twitch_mode = s.settings.mode == crate::platform::Mode::Twitch;
    let search = TextInput::new(&s.search)
        .placeholder(if twitch_mode { "Search Twitch channels and categories" } else { "Search" })
        .leading_icon(&icons::SEARCH)
        .width(None)
        .height(40.0)
        .clear_button()
        .on_edit(|s: &mut Shell| { let s = s.app_mut(); &mut s.search })
        .on_change(|s: &mut Shell, tx| {
            let s = s.app_mut();
            if let Some(wait) = s.suggest.edited(&s.search.text, s.settings.mode) {
                tx.wake_after(wait);
            }
        })
        .on_key(crate::shell::app_key(crate::suggest::field_key))
        .auto_complete(rune::AutoComplete::List)
        .active_descendant(s.suggest.pick.filter(|_| crate::suggest::visible(s)).map(suggest::entry_key))
        .on_submit(|s: &mut Shell, tx| {
            let s = s.app_mut();
            s.submit_search();
            tx.blur();
        })
        .build(k)
        .key("search");
    let search = surface::field(search, k);
    let mut right = row().w(SIDEBAR_W + 80.0).gap(6.0).justify_end().items_center();
    if !s.queue.is_empty() && matches!(s.route(), Route::Browse) {
        right = right.child(
            Button::new(format!("Queue · {}", s.queue.len()))
                .icon(&icons::QUEUE)
                .variant(ButtonVariant::Neutral)
                .help("Play the queue (Shift+N)")
                .on_press(|s: &mut Shell| {
                    let s = s.app_mut();
                    s.play_next();
                })
                .build(k),
        );
    }
    if let Some(refresh) = refresh_button(s, k) {
        right = right.child(refresh);
    }
    // The account's avatar and menu (Settings, Theme, sign-in and -out), or Sign in.
    right = right.child(account::top_bar(sh, k, cx, layer));
    row()
        .key("topbar")
        .h(TOPBAR_H)
        .w_full()
        .px(16.0)
        .gap(16.0)
        .items_center()
        .child(
            row()
                .w(SIDEBAR_W - 32.0)
                .gap(12.0)
                .items_center()
                .child(menu_button(s, k))
                .child(wordmark(k))
                .children(sidebar_toggle(s, k)),
        )
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .justify_center()
                .child(el().w_full().max_w(640.0).child(search).children(suggest::dropdown(s, k))),
        )
        .child(right)
}

/// The menu button: expands the guide or folds it to its rail (`App::fold_guide`); in a narrow
/// window's watch page, opens the guide as a drawer.
fn menu_button(s: &App, k: &'static Kit) -> El {
    let words = if s.guide_is_drawer() {
        "Menu"
    } else if s.settings.sidebar_open && !s.settings.sidebar_rail {
        "Collapse sidebar"
    } else {
        "Expand sidebar"
    };
    IconButton::new(&icons::MENU)
        .variant(IconButtonVariant::Ghost)
        .label(words)
        .help(words)
        .on_press_tx(|s: &mut Shell, tx| { let s = s.app_mut(); s.fold_guide(tx) })
        .build(k)
        .key("menu")
}

/// The sidebar toggle: hides the guide entirely or shows it again (`App::toggle_guide`). With
/// the guide expanded beside the page it sits at the guide's right edge, heading it; folded to
/// the rail or hidden, it rides in beside the wordmark (the spacer before it springs with the
/// page), so it's always in reach. None on the settings page, which has no guide.
fn sidebar_toggle(s: &App, k: &'static Kit) -> Option<El> {
    if s.settings_page.is_some() {
        return None;
    }
    let shown = s.settings.sidebar_open;
    let headed = shown && !s.settings.sidebar_rail && !s.guide_is_drawer();
    let words = if shown { "Hide sidebar (Ctrl+B)" } else { "Show sidebar (Ctrl+B)" };
    let button = IconButton::new(if shown { &icons::PANEL_LEFT_FULL } else { &icons::PANEL_LEFT })
        .variant(IconButtonVariant::Ghost)
        .label(if shown { "Hide sidebar" } else { "Show sidebar" })
        .help(words)
        .on_press_tx(|s: &mut Shell, tx| { let s = s.app_mut(); s.toggle_guide(tx) })
        .build(k)
        .key("sidebar-toggle");
    Some(row().key("sidebar-toggle-slot").grow(if headed { 1.0 } else { 0.0 }).justify_end().child(button))
}

/// Refresh, while a feed of yours (Home, Subscriptions, Shorts…) is on screen: Home has no header
/// to hold it, so it sits in the top bar. F5 and Ctrl+R do the same on any page of videos.
fn refresh_button(s: &App, k: &'static Kit) -> Option<El> {
    let on_section = matches!((s.route(), &s.feed), (Route::Browse, Some(f)) if matches!(f.source, Source::YouTube(Page::Section(_)) | Source::Twitch(ghost_module_twitch::Page::Following)));
    on_section.then(|| {
        IconButton::new(&icons::REFRESH)
            .variant(IconButtonVariant::Neutral)
            .label("Refresh (F5)")
            .on_press(|s: &mut Shell| {
                let s = s.app_mut();
                s.refresh();
            })
            .build(k)
            .key("refresh")
    })
}

fn wordmark(k: &Kit) -> El {
    // One word, "ghosttv", told apart by weight (and the accent) alone.
    row()
        .items_center()
        .cursor(rune::Cursor::Pointer)
        // The mode's first page: Home, or Twitch's Following.
        .on_press(|s: &mut Shell| { let s = s.app_mut(); match s.settings.mode {
            crate::platform::Mode::Twitch => s.open(Source::Twitch(ghost_module_twitch::Page::Following)),
            crate::platform::Mode::YouTube => s.open(Source::YouTube(Page::Section(Section::Home))),
        } })
        .child(text("ghost").font(TextStyle { size: 17.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong))
        .child(text("tv").font(TextStyle { size: 17.0, weight: 400.0, ..k.ty.body }).color(Ink::of(k).accent))
}

/// The guide over the watch page: a scrim that closes it, and the guide on the left under its
/// own copy of the menu button and wordmark, as YouTube's drawer has. Two layers, so each plays
/// its own entrance: the scrim fades, the guide slides in from the window's edge (and back out).
fn guide_drawer(s: &Shell, k: &Kit, layer: &mut Vec<El>) {
    let close = |s: &mut Shell| { let s = s.app_mut(); s.overlay = Overlay::None };
    layer.push(el().key("guide-scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(k.c.scrim).on_press(close));
    layer.push(
        col()
            .key("guide-panel")
            .pin(Some(0.0), Some(0.0), None, Some(0.0))
            .w(SIDEBAR_W)
            .transition(Transition::move_edge(rune::Edge::Leading))
            .transition_motion(SIDEBAR_MOTION, Curve::tween(0.18, Easing::EASE_IN))
            .fill(k.c.bg_base)
            .shadow(0.0, 24.0, rune::Color::BLACK.alpha(0.35))
            .child(
                row()
                    .h(TOPBAR_H)
                    .px(16.0)
                    .gap(12.0)
                    .items_center()
                    .child(IconButton::new(&icons::MENU).variant(IconButtonVariant::Ghost).label("Close menu").on_press(close).build(k))
                    .child(wordmark(k)),
            )
            .child(sidebar(s, true, k)),
    );
}

/// The guide docked beside the page. Coming back (from the settings page, or a narrow watch
/// page), the page's edge moves first (the commit's spring), then the guide comes in from under
/// it, a step behind; leaving, it goes quickly while the page slides back over it. Under Reduce
/// Motion the travel lands at once and the fades shorten.
fn docked(side: El) -> El {
    side.transition(Transition::offset(-12.0, 0.0).combined(Transition::opacity()))
        .transition_motion(Curve::tween(0.2, Easing::EASE_OUT), Curve::tween(0.12, Easing::EASE_IN))
        .enter_delay(0.09)
}

/// A browse page (a grid of cards) while the page's edge glides (the guide docking, folding or
/// leaving): it takes the layout it lands at in the first frame and slides with the edge as one.
/// A card's height follows its width, and Rune lands heights inside a grid's rows at once while
/// widths spring, so springing the cards would snap every row taller or shorter mid-glide.
fn browse(page: El) -> El {
    page.hold_landing_width()
}

/// What opening the guide adds to the rail (labels, headings, notes): it fades in once the
/// page's edge is on its way, and out quickly as the page slides back over it.
fn unfolds(e: El) -> El {
    e.transition(Transition::offset(-6.0, 0.0).combined(Transition::opacity()))
        .transition_motion(Curve::tween(0.18, Easing::EASE_OUT), Curve::tween(0.08, Easing::EASE_IN))
        .enter_delay(0.08)
}

/// The guide, open (`SIDEBAR_W`: icons and labels, headings, the account's notes) or folded to
/// the rail (`RAIL_W`: the icons alone). Open or folded, every icon sits at the same place, so
/// opening only widens the column (the page's edge springs with it) and fades the words in. Its
/// entries are the mode's, as the modules registered them, in their groups: the open guide and
/// the rail draw the same list.
fn sidebar(sh: &Shell, open: bool, k: &Kit) -> El {
    let s = sh.app();
    let mode = s.settings.mode.id();
    let mut side = col()
        .key("sidebar")
        .w(if open { SIDEBAR_W } else { RAIL_W })
        .h_full()
        .px(GUIDE_PX)
        .pt(4.0)
        .gap(2.0)
        .child(modes::mode_switch(sh, open, k));
    let entries: Vec<ghost_kernel::SidebarEntry> = sh.kernel.sidebar(mode).copied().collect();
    for (at, group) in entries.chunk_by(|a, b| a.group == b.group).enumerate() {
        if at > 0 {
            side = side.child(el().key(format!("nav-divider-{at}")).h(1.0).w_full().my(10.0).fill(k.c.border_weak));
        }
        if let Some(heading) = group[0].heading {
            // Its room is kept in the rail, so the icons under it don't move as it opens.
            let slot = row().key(format!("nav-heading-{at}")).h(NAV_HEADING_H).w_full().px(12.0).items_center();
            side = side.child(match open {
                true => slot.child(unfolds(text(heading).font(k.ty.small_medium).color(k.c.text_weak).key("words"))),
                false => slot,
            });
        }
        for entry in group {
            side = side.child(nav_item(entry, (entry.selected)(sh), open, k));
        }
    }
    if !open {
        return side;
    }
    let note = |words: String, color| unfolds(text(words).font(k.ty.small).color(color).wrap().px(12.0).pt(16.0));
    if s.settings.mode == crate::platform::Mode::Twitch {
        return ghost_module_twitch::ui::sidebar_notes(sh).into_iter().fold(side, |side, (words, danger)| {
            side.child(note(words, if danger { k.c.danger.fg } else { k.c.text_weak }))
        });
    }
    match &s.youtube.account {
        Account::SignedOut { notice: Some(n) } => side.child(note(n.clone(), k.c.danger.fg)),
        Account::Importing { from, .. } => side.child(note(format!("Reading your YouTube session from {from}…"), k.c.text_weak)),
        Account::SigningIn { .. } => side.child(note(signing_in_note(browser_signin::Finish::HOST).to_owned(), k.c.text_weak)),
        _ => side,
    }
}

/// The guide's note while YouTube's sign-in window is open.
fn signing_in_note(finish: browser_signin::Finish) -> &'static str {
    match finish {
        browser_signin::Finish::ClosesItself => "Finish signing in in the browser window. It closes on its own once YouTube is signed in.",
        browser_signin::Finish::PersonCloses => "Sign in to YouTube in the browser window, then close the window to finish.",
    }
}

/// An entry's row: its icon `NAV_PX` in (centred in the rail), its label after it while the
/// guide is open. The page you're on is washed in the accent, its icon in it.
fn nav_item(entry: &ghost_kernel::SidebarEntry, selected: bool, open: bool, k: &Kit) -> El {
    let label = entry.label;
    let ink = if selected { k.c.text_strong } else { k.c.text_base };
    let tint = Ink::of(k);
    let go = entry.open;
    let item = row()
        .key(format!("nav-{label}"))
        .role("button")
        .label(label)
        .h(40.0)
        .w_full()
        .px(NAV_PX)
        .gap(20.0)
        .items_center()
        .radius(style::radius::NAV)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut Shell| go(s));
    let item = if selected { item.fill(tint.selected).hover_fill(tint.selected_hover) } else { item.fill(rune::Color::TRANSPARENT).hover(k.c.surface_hover) }
        .child(icon(entry.icon, NAV_ICON).color(if selected { tint.accent } else { ink }));
    match open {
        true => item.child(unfolds(text(label).font(if selected { k.ty.ui_medium } else { k.ty.ui }).color(ink).truncate().shrink().min_w(0.0).key("words"))),
        // The rail names it on hover.
        false => item.help(label),
    }
}

/// The bottom-left corner: the `dev` tag on development builds, the build's number (`dev-34`) on
/// the dev channel, the version on stable ones.
fn version_badge(sh: &Shell, k: &Kit) -> El {
    let tint = Ink::of(k);
    let badge = row().key("version").pin(Some(12.0), None, None, Some(8.0)).items_center().opacity(0.8);
    let mut build = crate::shell::update::build_info(sh);
    // The demo scenes record what a shipped build shows, though they run a debug build.
    if crate::app::demo::on() {
        build.channel = None;
    }
    match corner(&build) {
        Corner::Tag(tag) => badge.child(
            row().px(5.0).py(1.0).radius(4.0).fill(tint.selected).child(text(tag).font(k.ty.small_medium).color(tint.accent)),
        ),
        Corner::Version(version) => badge.child(text(version).font(k.ty.small).color(k.c.text_weak)),
    }
}

/// What the bottom-left corner shows.
#[derive(Debug, PartialEq, Eq)]
enum Corner {
    /// A development or CI build's channel (`dev`, `dry-run`), or a dev build's number.
    Tag(String),
    Version(String),
}

fn corner(build: &BuildInfo) -> Corner {
    match (build.channel, build.updates) {
        (Some(channel), _) => Corner::Tag(channel.to_owned()),
        (None, ghost_update::Channel::Dev) => Corner::Tag(build.short()),
        (None, ghost_update::Channel::Stable) => Corner::Version(format!("v{}", build.version)),
    }
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{App, Overlay, Route, scene_grid, scene_watch};
    use rune::{Env, Runtime};

    fn runtime(scene: fn(&mut App)) -> Runtime<Shell> {
        let mut s = App::new();
        scene(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), super::view, (1440.0, 900.0), Env::new(true, 1.0));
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
    fn the_sign_in_note_says_to_close_the_window_where_it_does_not_close_itself() {
        use browser_signin::Finish;
        assert_eq!(super::signing_in_note(Finish::ClosesItself), "Finish signing in in the browser window. It closes on its own once YouTube is signed in.");
        assert_eq!(super::signing_in_note(Finish::PersonCloses), "Sign in to YouTube in the browser window, then close the window to finish.");
    }

    #[test]
    fn a_shipped_build_shows_its_version_in_the_corner() {
        use super::{Corner, corner};
        let build = |version, debug_build| crate::build_info::BuildInfo::of(version, crate::build_info::channel_for(None, debug_build), None);
        assert_eq!(corner(&build("0.1.0", false)), Corner::Version("v0.1.0".into()));
        assert_eq!(corner(&build("0.1.0", true)), Corner::Tag("dev".into()));
        assert_eq!(corner(&build("0.0.0-dev-34", false)), Corner::Tag("dev-34".into()), "which dev build this machine is on");
        assert_eq!(corner(&build("0.0.0-dev-34", true)), Corner::Tag("dev".into()), "a build with a channel still shows it");
    }

    #[test]
    fn the_card_queue_button_queues_without_opening_the_video() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "queue-add-sample00000");
        assert_eq!(rt.state.app().queue.len(), 1);
        assert!(matches!(rt.state.app().route(), Route::Browse), "the card's own press didn't run");
        assert!(rt.state.app().toast.is_some());
    }

    #[test]
    fn the_queue_panel_plays_and_removes() {
        let mut rt = runtime(scene_watch);
        let first = rt.state.app().queue.as_slice()[0].video_id.clone();
        let second = rt.state.app().queue.as_slice()[1].video_id.clone();
        click(&mut rt, &format!("unqueue-{first}"));
        assert!(rt.state.app().queue.iter().all(|v| v.video_id != first));
        click(&mut rt, &format!("queued-{second}"));
        assert_eq!(rt.state.app().watching().map(|v| v.video_id.clone()), Some(second));
    }

    #[test]
    fn slash_focuses_search_and_ctrl_k_opens_the_palette_even_while_typing() {
        use rune::{Key, KeyEvent, Mods};
        let mut rt = runtime(scene_grid);
        rt.on_key = Some(crate::shell::on_key);
        let key = |rt: &mut Runtime<Shell>, key: Key, mods: Mods| {
            rt.key(KeyEvent { key, mods });
            rt.frame(1.0 / 60.0);
        };
        assert_eq!(rt.presented_focus_key(), None);
        key(&mut rt, Key::Text("/".into()), Mods::default());
        assert_eq!(rt.presented_focus_key(), Some("input"), "the search field's editable");
        key(&mut rt, Key::Command('k'), Mods { cmd: true, ctrl: true, ..Mods::default() });
        assert_eq!(rt.state.app().overlay, Overlay::Palette);
        key(&mut rt, Key::Escape, Mods::default());
        assert_eq!(rt.state.app().overlay, Overlay::None);
    }

    #[test]
    fn the_menu_opens_the_guide_over_the_watch_page_of_a_narrow_window() {
        let mut s = App::new();
        scene_watch(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), super::view, (1000.0, 700.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("sidebar").is_none(), "no room to dock it beside the video");
        click(&mut rt, "menu");
        assert_eq!(rt.state.app().overlay, Overlay::Guide);
        assert!(rt.state.app().settings.sidebar_open, "the drawer leaves the docked guide's setting alone");
        settle(&mut rt);
        click(&mut rt, "nav-History");
        assert_eq!(rt.state.app().overlay, Overlay::None);
        assert!(matches!(rt.state.app().route(), Route::Browse), "the guide navigates away from the video");
    }

    fn settle(rt: &mut Runtime<Shell>) {
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// The page panel's left edge, as drawn.
    fn page_left(rt: &Runtime<Shell>) -> f32 {
        rt.presented("main").expect("the page panel").0[0]
    }

    /// The left edge of the drawn element keyed `key`.
    fn left(rt: &Runtime<Shell>, key: &str) -> f32 {
        rt.presented(key).unwrap_or_else(|| panic!("no element {key:?}")).0[0]
    }

    /// The page's left edge with the guide folded: the rail's width (the panel's inset is inside it).
    fn rail_edge() -> f32 {
        super::RAIL_W
    }

    #[test]
    fn the_menu_folds_the_guide_to_its_rail_and_back_on_browse_and_watch_pages() {
        for scene in [scene_grid as fn(&mut App), scene_watch] {
            let mut rt = runtime(scene);
            assert!(rt.state.app().settings.sidebar_open && !rt.state.app().settings.sidebar_rail);
            assert!(rt.find("nav-History/words").is_some(), "expanded: the entries' labels");
            assert_eq!(page_left(&rt), super::SIDEBAR_W);
            let icon_x = left(&rt, "nav-History");
            click(&mut rt, "menu");
            assert!(rt.state.app().settings.sidebar_rail && rt.state.app().settings.sidebar_open, "folded, still shown");
            assert_eq!(rt.state.app().overlay, Overlay::None, "wide enough to dock: no drawer");
            settle(&mut rt);
            assert!(rt.find("nav-History").is_some(), "folded: the rail keeps the entry's icon");
            assert!(rt.find("nav-History/words").is_none(), "but not its label");
            assert_eq!(left(&rt, "nav-History"), icon_x, "the rail's icons sit where the expanded guide's do");
            assert_eq!(page_left(&rt), rail_edge(), "the page takes the width beside the rail");
            click(&mut rt, "menu");
            assert!(!rt.state.app().settings.sidebar_rail);
            settle(&mut rt);
            assert!(rt.find("nav-History/words").is_some());
            assert_eq!(page_left(&rt), super::SIDEBAR_W);
        }
    }

    #[test]
    fn the_toggle_hides_the_guide_entirely_and_brings_back_its_last_shape() {
        for scene in [scene_grid as fn(&mut App), scene_watch] {
            let mut rt = runtime(scene);
            click(&mut rt, "menu");
            settle(&mut rt);
            assert_eq!(page_left(&rt), rail_edge());
            click(&mut rt, "sidebar-toggle");
            assert!(!rt.state.app().settings.sidebar_open);
            assert!(rt.state.app().settings.sidebar_rail, "hiding keeps the rail chosen");
            settle(&mut rt);
            assert!(rt.find("nav-History").is_none(), "hidden: no rail either");
            assert_eq!(page_left(&rt), ghost_ui::surface::PANEL_INSET, "the page takes the width, still inset");
            assert!(rt.find("sidebar-toggle").is_some(), "the toggle stays in reach beside the wordmark");
            click(&mut rt, "sidebar-toggle");
            assert!(rt.state.app().settings.sidebar_open);
            settle(&mut rt);
            assert_eq!(page_left(&rt), rail_edge(), "shown again as the rail it was");
            assert!(rt.find("nav-History/words").is_none());
            // Hidden, the menu brings it back expanded.
            click(&mut rt, "sidebar-toggle");
            settle(&mut rt);
            click(&mut rt, "menu");
            assert!(rt.state.app().settings.sidebar_open && !rt.state.app().settings.sidebar_rail);
            settle(&mut rt);
            assert_eq!(page_left(&rt), super::SIDEBAR_W);
        }
    }

    #[test]
    fn hiding_and_showing_glide_the_page_edge() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "sidebar-toggle");
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let edge = page_left(&rt);
        assert!(edge > ghost_ui::surface::PANEL_INSET && edge < super::SIDEBAR_W, "mid-glide hiding: {edge}");
        settle(&mut rt);
        click(&mut rt, "sidebar-toggle");
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let edge = page_left(&rt);
        assert!(edge > ghost_ui::surface::PANEL_INSET && edge < super::SIDEBAR_W, "mid-glide showing: {edge}");
        let guide = rt.presented("sidebar").map_or(0.0, |(_, opacity)| opacity);
        assert!(guide < 0.2, "the guide comes in behind the page's edge: {guide}");
        settle(&mut rt);
        assert_eq!(page_left(&rt), super::SIDEBAR_W);
    }

    /// DEV-808: folding, unfolding, hiding and showing the guide reflow the cards where they are.
    /// When the page's new width changes how many cards fit across, a card jumps to its new
    /// row once; it doesn't leave a copy behind, or mount further down and glide up into place.
    #[test]
    fn the_guide_gliding_reflows_the_cards_in_place() {
        use crate::app::{scene_shorts, scene_twitch, scene_twitch_browse};
        type Scene = fn(&mut App);
        let scenes: [(&str, Scene); 4] = [("Home", scene_grid), ("Shorts", scene_shorts), ("Following", scene_twitch), ("Browse", scene_twitch_browse)];
        // The reported windows (the recording's is 2440 × 2120 pixels at 2×), a common laptop
        // one, and one where Home's columns change on folding.
        for size in [(2184.0, 1410.0), (1440.0, 900.0), (1600.0, 1000.0), (1220.0, 1060.0)] {
            for (page, scene) in scenes {
                let mut s = App::new();
                scene(&mut s);
                let mut rt = Runtime::new(crate::shell::build(s, true), super::view, size, Env::new(true, 1.0));
                settle(&mut rt);
                let cards: Vec<String> = {
                    let feed = rt.state.app().feed.as_ref().expect("the scene's feed");
                    feed.videos.iter().map(|v| v.video_id.clone()).chain(feed.twitch.categories.iter().map(|c| format!("cat-{}", c.id))).collect()
                };
                for toggle in ["menu", "menu", "sidebar-toggle", "sidebar-toggle"] {
                    let at = |rt: &Runtime<Shell>| cards.iter().map(|c| rt.presented(c).map(|(r, _)| r[1])).collect::<Vec<_>>();
                    let faded = |rt: &Runtime<Shell>| cards.iter().filter(|c| rt.presented(c).is_some_and(|(_, opacity)| opacity < 0.99)).cloned().collect::<Vec<_>>();
                    let mut ys = vec![at(&rt)];
                    click(&mut rt, toggle);
                    for _ in 0..40 {
                        let ghosts: Vec<String> = rt.elements().into_iter().filter(|e| e.exiting && e.opacity > 0.01 && e.key.as_ref().is_some_and(|k| cards.contains(k))).filter_map(|e| e.key).collect();
                        assert!(ghosts.is_empty(), "{size:?} {page} {toggle}: cards remounted, their old copies still drawn: {ghosts:?}");
                        assert!(faded(&rt).is_empty(), "{size:?} {page} {toggle}: cards fading in, as if new: {:?}", faded(&rt));
                        ys.push(at(&rt));
                        rt.frame(1.0 / 60.0);
                    }
                    for (c, card) in cards.iter().enumerate() {
                        let path: Vec<f32> = ys.iter().filter_map(|f| f[c]).collect();
                        let moves = path.windows(2).filter(|w| (w[1] - w[0]).abs() > 0.5).count();
                        assert!(moves <= 1, "{size:?} {page} {toggle}: {card} travels instead of settling once: {path:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_controls_name_what_they_do() {
        let mut rt = runtime(scene_grid);
        let help = |rt: &Runtime<Shell>, key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.label);
        assert_eq!(help(&rt, "menu").as_deref(), Some("Collapse sidebar"));
        assert_eq!(help(&rt, "sidebar-toggle").as_deref(), Some("Hide sidebar"));
        click(&mut rt, "menu");
        assert_eq!(help(&rt, "menu").as_deref(), Some("Expand sidebar"));
        click(&mut rt, "sidebar-toggle");
        assert_eq!(help(&rt, "sidebar-toggle").as_deref(), Some("Show sidebar"));
    }

    #[test]
    fn the_rail_navigates_and_switches_mode() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "menu");
        settle(&mut rt);
        click(&mut rt, "nav-History");
        assert!(matches!(rt.state.app().route(), Route::Browse));
        assert!(rt.state.app().settings.sidebar_rail, "navigating from the rail leaves it folded");
        click(&mut rt, "mode-switch");
        assert_eq!(rt.state.app().settings.mode, crate::platform::Mode::Twitch);
        settle(&mut rt);
        assert!(rt.find("nav-Following").is_some(), "the rail shows the mode's entries");
        assert!(rt.find("nav-Home").is_none());
    }

    #[test]
    fn the_rail_and_the_expanded_guide_draw_the_same_entries() {
        let kernel = crate::shell::build(App::new(), true).kernel;
        for mode in crate::platform::Mode::ALL {
            let labels: Vec<&str> = kernel.sidebar(mode.id()).map(|e| e.label).collect();
            assert!(!labels.is_empty(), "{mode:?} registers its guide");
            for rail in [false, true] {
                let mut rt = runtime(scene_grid);
                rt.update(move |s, _| {
                    let s = s.app_mut();
                    s.settings.mode = mode;
                    s.settings.sidebar_rail = rail;
                });
                settle(&mut rt);
                for label in &labels {
                    assert!(rt.find(&format!("nav-{label}")).is_some(), "{mode:?} rail={rail}: {label}");
                }
            }
        }
    }

    #[test]
    fn the_page_edge_glides_over_before_the_labels_appear() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "menu");
        settle(&mut rt);
        let icon_x = left(&rt, "nav-Home");
        click(&mut rt, "menu");
        // A few frames in, the page is on its way and the labels haven't shown yet.
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let edge = page_left(&rt);
        assert!(edge > rail_edge() && edge < super::SIDEBAR_W, "mid-glide: {edge}");
        let words = rt.presented("nav-Home/words").map_or(0.0, |(_, opacity)| opacity);
        assert!(words < 0.2, "the labels come in behind the page's edge: {words}");
        assert_eq!(left(&rt, "nav-Home"), icon_x, "the icons stay put as the guide opens");
        settle(&mut rt);
        assert_eq!(page_left(&rt), super::SIDEBAR_W);
        assert_eq!(rt.presented("nav-Home/words").map(|(_, opacity)| opacity), Some(1.0));
    }

    /// DEV-685: the page's edge gathers speed rather than leaping off, and the cards take their
    /// new size once, as the glide starts, instead of their rows jumping taller mid-glide.
    #[test]
    fn folding_the_guide_eases_the_edge_and_resizes_the_cards_once() {
        for toggle in ["menu", "sidebar-toggle"] {
            let mut rt = runtime(scene_grid);
            let card = |rt: &Runtime<Shell>| rt.presented("sample00000").expect("the first card").0;
            let before = card(&rt);
            click(&mut rt, toggle);
            let (mut edges, mut sizes) = (vec![page_left(&rt)], vec![]);
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
                edges.push(page_left(&rt));
                sizes.push([card(&rt)[2], card(&rt)[3]]);
            }
            let end = *sizes.last().expect("frames ran");
            assert_ne!([before[2], before[3]], end, "{toggle}: the cards change size");
            let first = sizes.iter().position(|s| *s != [before[2], before[3]]).expect("they resize");
            assert!(sizes[first..].iter().all(|s| *s == end), "{toggle}: one resize, then steady: {sizes:?}");
            let steps: Vec<f32> = edges.windows(2).map(|w| (w[1] - w[0]).abs()).filter(|d| *d > 0.01).collect();
            assert!(steps.len() > 8, "{toggle}: the edge glides: {edges:?}");
            let peak = steps.iter().copied().fold(0.0, f32::max);
            assert!(steps[0] < peak / 3.0, "{toggle}: the edge starts slowly, not at full speed: {steps:?}");
        }
    }

    #[test]
    fn ctrl_b_hides_and_shows_the_guide_but_not_while_typing_in_search() {
        use rune::{Key, KeyEvent, Mods};
        let mut rt = runtime(scene_grid);
        rt.on_key = Some(crate::shell::on_key);
        let ctrl_b = |rt: &mut Runtime<Shell>| {
            rt.key(KeyEvent { key: Key::Command('b'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } });
            rt.frame(1.0 / 60.0);
        };
        ctrl_b(&mut rt);
        assert!(!rt.state.app().settings.sidebar_open);
        settle(&mut rt);
        assert!(rt.find("nav-Home").is_none(), "hidden: no rail");
        ctrl_b(&mut rt);
        assert!(rt.state.app().settings.sidebar_open);
        assert!(!rt.state.app().settings.sidebar_rail, "Ctrl+B leaves expanded/folded alone");
        rt.update(|_, tx| tx.focus("search", true));
        rt.frame(1.0 / 60.0);
        ctrl_b(&mut rt);
        assert!(rt.state.app().settings.sidebar_open, "Ctrl+B in the search field stays the field's");
    }

    #[test]
    fn the_palette_offers_both_sidebar_commands() {
        let mut s = App::new();
        scene_grid(&mut s);
        let commands = crate::shell::palette::commands(&crate::shell::build(s, true));
        assert!(commands.contains(&("togglesidebar", true)));
        assert!(commands.contains(&("foldsidebar", true)));
    }

    #[test]
    fn player_keys_work_while_a_button_has_focus_but_not_while_typing() {
        use rune::{Key, KeyEvent, Mods};
        let mut rt = runtime(scene_watch);
        rt.on_key = Some(crate::shell::on_key);
        rt.update(|_, tx| tx.focus("menu", true));
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent { key: Key::Text("t".into()), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.app().settings.theater, "t toggles theater with a button focused");
        rt.update(|_, tx| tx.focus("search", true));
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent { key: Key::Text("t".into()), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.app().settings.theater, "typing a t in search doesn't toggle it back");
        assert_eq!(rt.state.app().search.text, "t");
    }

    #[test]
    fn a_theme_tile_applies_the_theme() {
        let mut rt = runtime(scene_grid);
        rt.update(|s, _| {
            let s = s.app_mut();
            crate::shell::settings::open(s);
            crate::shell::settings::show(s, "appearance");
        });
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "theme-aura");
        assert_eq!(rt.state.app().settings.theme, "aura");
    }
}
