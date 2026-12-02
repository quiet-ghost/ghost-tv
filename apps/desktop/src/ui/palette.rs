//! The command palette's look: ghost-tv's own (`ghost_ui::style`), over opencode-rune's layout
//! (`features/switcher`): a 680-point dialog (the window less 32 when narrower) whose top sits
//! where a 600-point dialog would be centred, as tall as its rows. Soft 14-point corners and an
//! accent glow along the top; a large search row with the accent glass; groups under tracked
//! capital labels with an accent tick that stick; 40-point rows with an icon well (or a
//! thumbnail, a channel's avatar, a theme's swatch), the highlighted one an accent pill with a
//! return hint at its end. Over a dimmed window, on the overlay elevation.

use ghost_ui::icons;
use ghost_ui::style::{self, Tint, radius, space, ty};
use crate::app::App;
use crate::platform::Mode;
use crate::shell::palette::{self, Entry, View};
use ghost_kernel::{Lead, Trail};
use ghost_ui::palette::{self as palette_ui, HEADER_H, header, meta, swatch};
use rune::{Color, Cx, El, PointerEvent, ScrollSpec, SurfaceFit, Transition, Tx, col, el, hairline, icon, row, text};
use rune_kit::Kit;
use std::hash::{DefaultHasher, Hash, Hasher};
use crate::shell::AppState;
use ghost_kernel::Shell;

/// The dialog's widest and its tallest (`DialogSize::Large`).
const WIDTH: f32 = 680.0;
const MAX_H: f32 = 600.0;
/// The search row, the rule under it, and 4 after.
const FIELD_H: f32 = 54.0;
const HEAD_H: f32 = FIELD_H + 1.0 + 4.0;
const ROW_H: f32 = 40.0;
/// Between rows and the header in a group, and under a group that isn't last.
const GAP: f32 = 2.0;
const GROUP_PB: f32 = 6.0;
const EMPTY_H: f32 = 120.0;
/// A row's lead: icon wells and avatars are 28 square, a video's thumbnail 40 × 24.
pub use palette_ui::LEAD;
const THUMB: [f32; 2] = [40.0, 24.0];

/// The scrim and the dialog, while the palette is open.
pub fn layer(sh: &Shell, k: &'static Kit, cx: &Cx<Shell>, layer: &mut Vec<El>) {
    let s = sh.app();
    if s.overlay != crate::app::Overlay::Palette {
        return;
    }
    let [win_w, win_h] = cx.layout_size("app").unwrap_or([1440.0, 900.0]);
    let w = (win_w - 32.0).clamp(0.0, WIDTH);
    let max_h = (win_h - 96.0).clamp(0.0, MAX_H);
    let top = ((win_h - max_h) / 2.0).max(0.0);
    layer.push(el().key("palette-scrim").absolute(0.0, 0.0).w_full().h_full().fill(k.c.scrim).transition(Transition::none()));
    layer.push(dialog(sh, k, w, max_h).absolute(((win_w - w) / 2.0).max(0.0), top));
}

fn dialog(sh: &Shell, k: &'static Kit, w: f32, max_h: f32) -> El {
    let s = sh.app();
    let t = Tint::of(k);
    let rows = palette::entries(sh);
    let lit = palette::lit(s, &rows);
    let query = s.palette.query.text.trim();
    let mut results = col().key("palette-results").w_full().px(8.0).pb(8.0);
    let mut content_h = 0.0;
    let mut i = 0;
    while i < rows.len() {
        let group = rows[i].row.group;
        let end = rows[i..].iter().position(|e| e.row.group != group).map_or(rows.len(), |n| i + n);
        let last = end == rows.len();
        // The themes alone need no header: the field says what they are.
        let bare = matches!(s.palette.view, View::Themes { .. });
        let mut section = col()
            .key(format!("palette-group-{}", group.to_lowercase()))
            .w_full()
            .gap(GAP)
            .pt(if bare { space::XS } else { 0.0 })
            .pb(if last { 0.0 } else { GROUP_PB })
            .role("group")
            .label(group);
        if !bare {
            section = section.child(header(group, k));
        }
        for (n, e) in rows[i..end].iter().enumerate() {
            section = section.child(memo_row(s, e, lit == Some(i + n), w, k));
        }
        let count = (end - i) as f32;
        content_h += if bare { 4.0 } else { HEADER_H + GAP } + count * ROW_H + (count - 1.0) * GAP + if last { 0.0 } else { GROUP_PB };
        results = results.child(section);
        i = end;
    }
    if rows.is_empty() {
        results = col().key("palette-results").w_full().child(
            col().key("palette-empty").w_full().h(EMPTY_H).justify_center().items_center().gap(10.0).child(style::icon_badge(&icons::SEARCH, 32.0, k)).child(
                text(format!("No themes match \u{201c}{query}\u{201d}")).font(ty::nav(k)).color(k.c.text_muted),
            ),
        );
        content_h = EMPTY_H;
    } else {
        content_h += 8.0;
    }
    let scroll_h = content_h.min(max_h - HEAD_H).max(0.0);
    let scroll = col().key("palette-scroll").role("listbox").w_full().h(scroll_h).scroll(ScrollSpec::default()).child(results);
    // The accent glow: brightest at the top edge's middle, gone by the rule under the field.
    let glow = el()
        .key("palette-glow")
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(FIELD_H + 24.0)
        .radial_gradient([0.5, 0.0], [w * 0.55, FIELD_H + 24.0], [(0.0, t.glow), (1.0, t.glow.alpha(0.0))])
        .a11y_hidden();
    let card = col()
        .key("palette")
        .role("dialog")
        .label("Command palette")
        .w(w)
        .h(HEAD_H + scroll_h)
        .radius(radius::CARD)
        .fill(k.c.bg_base)
        .border(1.0, k.alpha(t.accent, if t.dark { 0.24 } else { 0.28 }))
        .clip_soft(0.0)
        .transition(Transition::none())
        .child(glow)
        .child(field(s, k, rows.get(lit.unwrap_or(usize::MAX))))
        .child(hairline(t.card_edge).key("palette-divider").w_full().mb(4.0))
        .child(scroll)
        .modal(true, crate::shell::on_app(palette::close));
    k.elevate(card, &k.elevation.overlay)
}

/// The search row: the accent glass (or, in the themes, a back arrow), and the field in large type.
fn field(s: &App, k: &Kit, lit: Option<&Entry>) -> El {
    let t = Tint::of(k);
    let themes = matches!(s.palette.view, View::Themes { .. });
    let placeholder = if themes {
        "Search themes"
    } else if s.settings.mode == Mode::Twitch {
        "Search commands, settings and recent, or type a channel"
    } else {
        "Search commands, settings and recent"
    };
    let text_ink = k.c.text_strong;
    let mut input = rune::text_input(&s.palette.query, ty::input(k))
        .key("palette-input")
        .single_line()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .color(text_ink)
        .placeholder(placeholder, k.c.text_faint)
        .caret(t.accent, k.alpha(t.accent, 0.3))
        .label(placeholder)
        .on_edit(|s: &mut Shell| { let s = s.app_mut(); &mut s.palette.query })
        .on_input_change(|s: &mut Shell, _: &mut Tx| palette::edited(s))
        .on_input_key(palette::field_key);
    if let Some(e) = lit {
        input = input.active_descendant(format!("pal-{}", e.row.key));
    }
    let lead = if themes {
        row()
            .key("palette-back")
            .role("button")
            .label("Back to commands")
            .help("Back (Backspace)")
            .size(LEAD, LEAD)
            .radius(style::control(LEAD))
            .fill(t.badge)
            .justify_center()
            .items_center()
            .cursor(rune::Cursor::Pointer)
            .hover(t.wash)
            .on_press(crate::shell::on_app(palette::back))
            .child(icon(&icons::ARROW_LEFT, 16.0).color(t.accent))
    } else {
        row().size(LEAD, LEAD).justify_center().items_center().child(icon(&icons::SEARCH, 20.0).color(t.accent))
    };
    row().key("palette-field").w_full().h(FIELD_H).pl(16.0).pr(16.0).gap(10.0).items_center().child(lead).child(input)
}

/// A row, rebuilt only when what it draws changes.
fn memo_row(s: &App, e: &Entry, lit: bool, w: f32, k: &'static Kit) -> El {
    let r = &e.row;
    let mut h = DefaultHasher::new();
    (&r.key, &r.title, &r.detail, &r.marks, &r.detail_marks, lit, w.to_bits(), ghost_ui::theme::id(k)).hash(&mut h);
    (&r.lead, r.trail).hash(&mut h);
    if let Trail::Ago(at) = r.trail {
        palette::ago(media_core::now_ms(), at).hash(&mut h);
    }
    picture(s, &r.lead).hash(&mut h);
    rune::memo(format!("pal-{}", r.key), h.finish(), || entry_row(s, e, lit, w, k))
}

/// The picture a recent video's or stream's row leads with: its id (or URL), and whether its
/// pixels are in hand (for the memo).
fn picture(s: &App, lead: &Lead) -> Option<(String, bool)> {
    let thumbs = s.thumbs.as_ref();
    match lead {
        Lead::Thumbnail { id, .. } => Some((id.clone(), thumbs.is_some_and(|t| t.has(id)))),
        Lead::Avatar { url: Some(url), live: true, .. } => Some((url.clone(), thumbs.is_some_and(|t| t.has_image(Some(url))))),
        _ => None,
    }
}

/// A row: 40 tall, a pill; the lead and words 12 apart, the keys or age at the end. While
/// highlighted: the accent wash, the lead in the accent, and the return hint last.
fn entry_row(s: &App, e: &Entry, lit: bool, w: f32, k: &Kit) -> El {
    let t = Tint::of(k);
    let key = e.row.key.clone();
    let picked = (e.pick, e.row.clone());
    let mut r = row()
        .key(format!("pal-{}", e.row.key))
        .role("option")
        .label(e.row.title.clone())
        .focus_selected(lit)
        .w_full()
        .h(ROW_H)
        .pl(6.0)
        .pr(10.0)
        .gap(space::MD)
        .items_center()
        .radius(radius::NAV)
        .fill(if lit { t.selected } else { Color::TRANSPARENT })
        .cursor(rune::Cursor::Pointer)
        .transition(Transition::none())
        // Only a moving pointer takes the highlight (`SearchList`'s `onMouseMove`).
        .on_pointer_move_local(move |s: &mut Shell, ev: PointerEvent, tx: &mut Tx| {
            let s = s.app_mut();
            if !palette::pointed(s, &key, [ev.window_x, ev.window_y]) {
                tx.live_only();
            }
        })
        .on_press_tx(move |s: &mut Shell, tx: &mut Tx| palette::run(s, &Entry { pick: picked.0, row: picked.1.clone() }, tx));
    let lead = lead(s, &e.row.lead, lit, k);
    let lead_w = if matches!(e.row.lead, Lead::Thumbnail { .. }) { THUMB[0] } else { LEAD };
    r = r.child(lead);
    // The words get the row less its sides (16 in the dialog, 16 in the row), the lead and its gap.
    let words = palette_ui::words(&e.row.title, &e.row.marks, &e.row.detail, &e.row.detail_marks, lit, w - 32.0 - lead_w - 12.0, k);
    r = r.child(words);
    r = match e.row.trail {
        Trail::None => r,
        Trail::Keys(keys) => r.child(style::chips(keys, k)),
        Trail::Ago(at) => r.child(meta(palette::ago(media_core::now_ms(), at), k)),
        Trail::Note(note) => r.child(meta(note.to_owned(), k)),
    };
    if lit { r.child(style::enter_hint(k)) } else { r }
}

/// What a row leads with: an icon in a rounded well (the accent's wash while lit), a recent
/// video's thumbnail, a stream's or channel's avatar, or a theme's swatch.
fn lead(s: &App, lead: &Lead, lit: bool, k: &Kit) -> El {
    let t = Tint::of(k);
    match lead {
        Lead::Icon(g) => palette_ui::well(g, lit, k),
        Lead::Thumbnail { id, url } => {
            let px = s.thumbs.as_ref().and_then(|th| th.get(id, url.as_deref()));
            let frame = el().size(THUMB[0], THUMB[1]).radius(radius::SMALL - 1.0).a11y_hidden();
            match px {
                Some(px) => frame.fill(k.c.layer_02).pixels_fit(&px, SurfaceFit::Fill),
                None => row()
                    .size(THUMB[0], THUMB[1])
                    .radius(radius::SMALL - 1.0)
                    .fill(if lit { t.badge } else { t.well })
                    .justify_center()
                    .items_center()
                    .a11y_hidden()
                    .child(icon(&icons::PLAY, 11.0).color(if lit { t.accent } else { k.c.icon_muted })),
            }
            .border(1.0, if lit { t.edge } else { t.card_edge })
        }
        Lead::Avatar { url, name, live: true } => {
            let dot = el()
                .pin(None, None, Some(-1.0), Some(-1.0))
                .size(10.0, 10.0)
                .radius(5.0)
                .fill(ghost_ui::theme::Ink::of(k).live_dot)
                .border(2.0, if lit { k.c.bg_base.mix(t.accent, 0.15) } else { k.c.bg_base });
            el().size(LEAD, LEAD).a11y_hidden().child(super::avatar::round(s, url.as_deref(), name, LEAD, k)).child(dot)
        }
        Lead::Avatar { url, name, live: false } => super::avatar::round(s, url.as_deref(), name, LEAD, k),
        Lead::Swatch(id) => ghost_ui::theme::find(id).map_or_else(el, |th| {
            row().size(LEAD, LEAD).justify_center().items_center().a11y_hidden().child(swatch(th, ghost_ui::theme::is_dark(k), k))
        }),
    }
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{App, Overlay, scene_grid, scene_watch};
    use crate::shell::palette::View;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    fn runtime(scene: fn(&mut App)) -> Runtime<Shell> {
        let mut s = App::new();
        scene(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, (1440.0, 900.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn press(rt: &mut Runtime<Shell>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn ctrl(c: char) -> (Key, Mods) {
        (Key::Command(c), Mods { cmd: true, ctrl: true, ..Mods::default() })
    }

    fn open(scene: fn(&mut App)) -> Runtime<Shell> {
        let mut rt = runtime(scene);
        let (key, mods) = ctrl('k');
        press(&mut rt, key, mods);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        rt
    }

    fn typed(rt: &mut Runtime<Shell>, s: &str) {
        for c in s.chars() {
            press(rt, Key::Text(c.to_string()), Mods::default());
        }
    }

    fn lit(rt: &Runtime<Shell>) -> String {
        let rows = crate::shell::palette::entries(&rt.state);
        crate::shell::palette::lit(rt.state.app(), &rows).map(|i| rows[i].row.key.clone()).unwrap_or_default()
    }

    #[test]
    fn ctrl_k_opens_the_palette_focused_with_the_first_row_lit() {
        let rt = open(scene_grid);
        assert_eq!(rt.state.app().overlay, Overlay::Palette);
        assert_eq!(rt.presented_focus_key(), Some("palette-input"), "the field has focus");
        assert!(rt.find("palette-group-commands").is_some() && rt.find("pal-cmd-search").is_some());
        assert_eq!(lit(&rt), "cmd-search");
    }

    #[test]
    fn typing_filters_arrows_move_and_enter_runs_a_command() {
        let mut rt = open(scene_grid);
        typed(&mut rt, "sbscr");
        assert!(rt.find("pal-cmd-section-subscriptions").is_some());
        assert!(rt.find("pal-cmd-section-home").is_none(), "filtered out");
        assert!(rt.find("pal-search-for").is_some(), "the search row is last");
        press(&mut rt, Key::Escape, Mods::default());
        let mut rt = open(scene_grid);
        typed(&mut rt, "switch twitch");
        assert_eq!(lit(&rt), "cmd-switchmode-twitch");
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.app().overlay, Overlay::None, "running a command closes it");
        assert_eq!(rt.state.app().settings.mode, crate::platform::Mode::Twitch);
        let mut rt = open(scene_grid);
        press(&mut rt, Key::Down, Mods::default());
        assert_eq!(lit(&rt), "cmd-section-home");
        press(&mut rt, Key::Up, Mods::default());
        press(&mut rt, Key::Up, Mods::default());
        let last = crate::shell::palette::entries(&rt.state).last().map(|e| e.row.key.clone()).unwrap_or_default();
        assert_eq!(lit(&rt), last, "wraps to the last");
        press(&mut rt, Key::Escape, Mods::default());
        assert_eq!(rt.state.app().overlay, Overlay::None);
    }

    #[test]
    fn enter_applies_settings_and_themes_found_by_name() {
        let mut rt = open(scene_grid);
        typed(&mut rt, "nord");
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.app().settings.theme, "nord", "Enter applies the best match");
        for (query, check) in [
            ("bot", 0),
            ("catppuccin dark", 1),
            ("dark", 2),
            ("tkyngt", 3),
        ] {
            let before = rt.state.app().settings.account_on_bot_check;
            let (key, mods) = ctrl('k');
            press(&mut rt, key, mods);
            typed(&mut rt, query);
            press(&mut rt, Key::Enter, Mods::default());
            match check {
                0 => assert_ne!(rt.state.app().settings.account_on_bot_check, before, "the switch flips"),
                1 => assert_eq!(rt.state.app().settings.theme, "catppuccin", "the longest name match wins over \u{201c}dark\u{201d}"),
                2 => assert_eq!(rt.state.app().settings.appearance, crate::settings::Appearance::Dark, "the colour scheme takes the named choice"),
                _ => assert_eq!(rt.state.app().settings.theme, "tokyonight", "a fuzzy query applies its best match"),
            }
        }
    }

    #[test]
    fn the_theme_list_previews_live_escape_restores_and_enter_keeps() {
        let mut rt = open(scene_grid);
        typed(&mut rt, "change theme");
        press(&mut rt, Key::Enter, Mods::default());
        assert!(matches!(rt.state.app().palette.view, View::Themes { .. }));
        assert_eq!(rt.state.app().overlay, Overlay::Palette);
        let first = rt.state.app().settings.theme.clone();
        assert_eq!(lit(&rt), format!("theme-{first}"), "the current theme is lit");
        press(&mut rt, Key::Down, Mods::default());
        let previewed = rt.state.app().settings.theme.clone();
        assert_ne!(previewed, first, "the next theme shows at once");
        press(&mut rt, Key::Escape, Mods::default());
        assert_eq!(rt.state.app().settings.theme, first, "Escape puts the old one back");
        assert_eq!(rt.state.app().overlay, Overlay::None);
        // Backspace in the empty field goes back to the commands, the theme put back too.
        rt.update(|s, _| { let s = s.app_mut(); crate::shell::palette::open_themes(s) });
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::Backspace, Mods::default());
        assert_eq!(rt.state.app().palette.view, View::Commands);
        assert_eq!(rt.state.app().settings.theme, first);
        rt.update(|s, _| { let s = s.app_mut(); crate::shell::palette::open_themes(s) });
        rt.frame(1.0 / 60.0);
        typed(&mut rt, "nord");
        assert_eq!(rt.state.app().settings.theme, "nord", "typing previews the best match");
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.app().settings.theme, "nord", "Enter keeps it");
        assert_eq!(rt.state.app().overlay, Overlay::None);
    }

    #[test]
    fn a_click_runs_a_row_and_the_pointer_lights_rows() {
        let mut rt = open(scene_grid);
        let (x, y) = rt.find("pal-cmd-section-home").unwrap_or_default();
        rt.pointer_move(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(lit(&rt), "cmd-section-home");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.app().overlay, Overlay::None);
    }

    #[test]
    fn typing_in_the_palette_does_not_reach_the_player() {
        let mut rt = open(scene_watch);
        typed(&mut rt, "tfk m");
        assert_eq!(rt.state.app().palette.query.text, "tfk m");
        assert!(!rt.state.app().settings.theater);
        assert!(!rt.state.app().fullscreen);
        assert!(!rt.state.app().settings.muted);
        let (key, mods) = ctrl('k');
        press(&mut rt, key, mods);
        assert_eq!(rt.state.app().overlay, Overlay::None, "Ctrl+K still closes while typing");
    }
}