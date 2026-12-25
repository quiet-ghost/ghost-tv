//! The settings page (`Ctrl+P` / `Cmd+P`), laid out as opencode-rune's: a rail of grouped pages
//! and search beside cards of rows. Pages, sections and rows are the kernel's registries, shared
//! with the command palette.

use ghost_ui::palette::swatch;
use ghost_ui::info::info_icon;
use ghost_ui::settings::{FADE, back, keys, marked, small as style};
use crate::app::App;
use crate::shell::AppState;
use crate::shell::settings::{self, Item, THEMES};
use ghost_kernel::{AccountStatus, Control, SectionBody, SettingRow, SettingsSection, Shell};
use ghost_ui::style::{self, Tint, radius, space, ty};
use ghost_ui::theme::{self, Ink};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Key, KeyEvent, ScrollSpec, Shadow, Tx, col, el, icon, row, rule, text};
use rune_kit::{Button, ButtonVariant, Kit, Select, Switch};

/// The rail's rows and the search's results.
fn tab(k: &Kit) -> TextStyle {
    ty::nav(k)
}

/// The page, `width` points wide.
pub fn page(sh: &Shell, k: &'static Kit, width: f32, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
    let s = sh.app();
    let Some(st) = &s.settings_page else { return el() };
    let searching = !st.find.query.text.trim().is_empty();
    super::notices::layer(sh, k, cx.layout_size("app").unwrap_or([1440.0, 900.0]), layer);
    let close = |s: &mut Shell| s.app_mut().settings_page = None;
    if width > 0.0 && width < 800.0 {
        let bar = row()
            .key("settings-mobile-nav")
            .w_full()
            .px(16.0)
            .py(8.0)
            .items_center()
            .justify_between()
            .fill(k.c.bg_base)
            .sticky_top(0.0)
            .child(back(k, close))
            .child(page_menu(sh, k, layer));
        let mut search = col().key("settings-sidebar").w_full().px(16.0).py(8.0).gap(8.0).child(field(s, k));
        if searching {
            search = search.child(results(sh, k));
        }
        return col()
            .key("settings-scroll")
            .w_full()
            .h_full()
            .scroll(ScrollSpec::default())
            .child(bar)
            .child(search)
            .child(row().w_full().px(16.0).child(col().key("settings-content").w_full().min_w(0.0).child(body(sh, st.page, k, cx, layer))));
    }
    // Matches opencode-rune's breakpoints; the -4 lets the cards' shadows reach the gutter.
    let wide = width <= 0.0 || width >= 1008.0;
    let (rail_w, pad_start, pad_end, margin) = if wide { (256.0, 0.0, 12.0, (28.0, -4.0)) } else { (240.0, 16.0, 24.0, (0.0, 0.0)) };
    let rail = col()
        .key("settings-sidebar")
        .w(rail_w)
        .pt(50.0)
        .pb(48.0)
        .pl(pad_start)
        .pr(pad_end)
        .gap(16.0)
        .sticky_top(0.0)
        .child(back(k, close).mb(space::XXL))
        .child(field(s, k))
        .child(if searching { results(sh, k) } else { nav(sh, k) });
    let content = col()
        .key("settings-content")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .max_w(728.0)
        .ml(margin.0)
        .mr(margin.1)
        .child(body(sh, st.page, k, cx, layer));
    col()
        .key("settings-scroll")
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .child(row().w_full().px(24.0).justify_center().child(row().w_full().max_w(1056.0 - 48.0).items_start().child(rail).child(content)))
}

fn page_menu(sh: &Shell, k: &'static Kit, layer: &mut Vec<El>) -> El {
    let st = sh.app().settings_page.as_ref();
    let pages = sh.kernel.settings_pages();
    let labels: Vec<&str> = pages.iter().map(|p| p.tab).collect();
    let current = st.and_then(|st| pages.iter().find(|p| p.id == st.page)).map(|p| p.tab);
    Select::new("settings-page-menu", &labels)
        .current(current)
        .label("Settings page")
        .open(st.is_some_and(|st| st.menu_open))
        .on_toggle(|s: &mut Shell| {
            if let Some(p) = &mut s.app_mut().settings_page {
                p.menu_open = !p.menu_open;
            }
        })
        .on_close(|s: &mut Shell| {
            if let Some(p) = &mut s.app_mut().settings_page {
                p.menu_open = false;
            }
        })
        .on_choose(|s: &mut Shell, label: &str, tx: &mut Tx| {
            let page = s.kernel.settings_pages().iter().find(|p| p.tab == label).map(|p| p.id);
            if let Some(page) = page {
                settings::show(s.app_mut(), page);
                tx.scroll_to_instant("settings-scroll", 0.0, 0.0);
            }
        })
        .build(style::controls(k), layer)
}

/// The rail's search: a 36-point field in the well, ringed in the accent while focused.
fn field(s: &App, k: &Kit) -> El {
    let Some(st) = &s.settings_page else { return el() };
    let t = Tint::of(k);
    let q = &st.find.query;
    let mut f = row()
        .key("settings-search")
        .w_full()
        .h(36.0)
        .pl(12.0)
        .pr(8.0)
        .gap(8.0)
        .items_center()
        .radius(style::control(36.0))
        .fill(if q.focused { k.c.bg_base } else { t.well })
        .hover(t.wash)
        .hover_motion(FADE, FADE);
    f = if q.focused {
        f.border(1.0, t.accent).box_shadow(Shadow { spread: 3.0, color: t.selected, ..Shadow::default() })
    } else {
        f.border(1.0, t.card_edge)
    };
    let input = rune::text_input(q, ty::field(k))
        .key("settings-search-input")
        .single_line()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .color(k.c.text_strong)
        .placeholder("Search settings", k.c.text_faint)
        .caret(t.accent, k.alpha(t.accent, 0.3))
        .label("Search settings")
        .on_edit(|s: &mut Shell| &mut find(s.app_mut()).query)
        .on_input_change(|s: &mut Shell, tx: &mut Tx| {
            find(s.app_mut()).pick = None;
            tx.scroll_to_instant("settings-results-scroll", 0.0, 0.0);
        })
        .on_input_key(search_key);
    let glass = if q.focused || !q.text.is_empty() { t.accent } else { k.c.icon_muted };
    f = f.child(icon(&ghost_ui::icons::SEARCH, 16.0).color(glass)).child(input);
    if !q.text.is_empty() {
        f = f.child(
            row()
                .key("settings-search-clear")
                .role("button")
                .label("Clear")
                .size(22.0, 22.0)
                .justify_center()
                .items_center()
                .radius(radius::SMALL)
                .fill(t.well)
                .cursor(rune::Cursor::Pointer)
                .hover(t.wash)
                .on_press(|s: &mut Shell| find(s.app_mut()).clear())
                .child(text("\u{00d7}").font(style(k, 14.0, 500.0, 16.0, 0.0)).color(k.c.icon_muted)),
        );
    }
    f
}

/// The open page's search. Only its own handlers ask, so the page is open.
fn find(s: &mut App) -> &mut settings::Find {
    &mut s.settings_page.get_or_insert_with(Default::default).find
}

/// What the search shows: every match, in page order.
fn found(s: &Shell) -> Vec<Item> {
    s.app().settings_page.as_ref().map(|p| settings::shown(&s.kernel, p.find.query.text.trim())).unwrap_or_default()
}

fn picked(s: &App, n: usize) -> usize {
    s.settings_page.as_ref().and_then(|p| p.find.pick).unwrap_or(0).min(n.saturating_sub(1))
}

/// The field's keys: ↑/↓ move through the results, Enter opens the lit one, Escape clears the
/// query, and with nothing typed, leaves Settings.
fn search_key(s: &mut Shell, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt || ev.mods.shift {
        return false;
    }
    let typed = s.app().settings_page.as_ref().is_some_and(|p| !p.find.query.text.trim().is_empty());
    if ev.key == Key::Escape {
        if typed {
            find(s.app_mut()).clear();
        } else {
            s.app_mut().settings_page = None;
            tx.blur();
        }
        return true;
    }
    if !typed {
        return false;
    }
    let items = found(s);
    let n = items.len();
    if n == 0 {
        return false;
    }
    let at = picked(s.app(), n);
    let next = match ev.key {
        Key::Down => (at + 1) % n,
        Key::Up => (at + n - 1) % n,
        Key::Enter => {
            reveal(s.app_mut(), items[at], tx);
            return true;
        }
        _ => return false,
    };
    find(s.app_mut()).pick = Some(next);
    tx.scroll_into_view(format!("settings-result-{}", items[next].key()));
    true
}

/// Opens `item`'s page with it marked, leaving the search.
fn reveal(s: &mut App, item: Item, tx: &mut Tx) {
    let key = item.key();
    settings::show(s, item.page());
    if let Some(p) = &mut s.settings_page {
        p.mark(key.clone());
    }
    tx.blur();
    tx.scroll_into_view(key);
}

fn nav(sh: &Shell, k: &Kit) -> El {
    let t = Tint::of(k);
    let on = sh.app().settings_page.as_ref().map(|p| p.page);
    let pages = sh.kernel.settings_pages();
    let mut list = col().key("settings-nav").role("tablist").w_full().gap(10.0);
    for (g, group) in pages.chunk_by(|a, b| a.group == b.group).enumerate() {
        if g > 0 {
            list = list.child(row().key(format!("settings-nav-rule-{g}")).w_full().px(12.0).child(rule(1.0, t.card_edge)));
        }
        let mut items = col().key(format!("settings-nav-group-{g}")).w_full().gap(2.0);
        for p in group {
            let selected = on == Some(p.id);
            let (ink, glyph, font) =
                if selected { (t.accent, t.accent, ty::nav_on(k)) } else { (k.c.text_base, k.c.icon_muted, ty::nav(k)) };
            let id = p.id;
            items = items.child(
                row()
                    .key(format!("settings-nav-{id}"))
                    .role("tab")
                    .label(p.tab)
                    .focusable(true)
                    .focus_selected(selected)
                    .w_full()
                    .h(36.0)
                    .px(12.0)
                    .gap(10.0)
                    .items_center()
                    .radius(radius::NAV)
                    .cursor(rune::Cursor::Pointer)
                    .fill(if selected { t.selected } else { Color::TRANSPARENT })
                    .hover(if selected { Color::TRANSPARENT } else { t.wash })
                    .hover_motion(FADE, FADE)
                    .on_press_tx(move |s: &mut Shell, tx: &mut Tx| {
                        settings::show(s.app_mut(), id);
                        tx.scroll_to_instant("settings-scroll", 0.0, 0.0);
                    })
                    .child(icon(p.icon, 16.0).color(glyph))
                    .child(text(p.tab).font(font).color(ink).truncate()),
            );
        }
        list = list.child(items);
    }
    list
}

/// The search's results in the rail: by page under sticky section labels, 36-point pills; the
/// lit one in the accent's wash.
fn results(sh: &Shell, k: &Kit) -> El {
    let s = sh.app();
    let query = s.settings_page.as_ref().map(|p| p.find.query.text.trim().to_owned()).unwrap_or_default();
    let items = found(sh);
    if items.is_empty() {
        return row()
            .key("settings-results")
            .w_full()
            .h(120.0)
            .justify_center()
            .items_center()
            .gap(4.0)
            .child(text("No results for").font(tab(k)).color(k.c.text_muted))
            .child(text(format!("\u{201c}{query}\u{201d}")).font(tab(k)).color(k.c.text_base).truncate().shrink().min_w(0.0));
    }
    let at = picked(s, items.len());
    let t = Tint::of(k);
    let words = settings::words(&query);
    let mut list = col().key("settings-results").w_full().px(6.0).pb(8.0);
    let mut i = 0;
    while i < items.len() {
        let page = items[i].page();
        let title = sh.kernel.settings_page(page).map_or("", |p| p.title);
        let end = items[i..].iter().position(|x| x.page() != page).map_or(items.len(), |n| i + n);
        let mut group = col().key(format!("settings-results-{page}")).w_full().gap(1.0).pb(16.0).child(
            row().key("header").w_full().h(30.0).mx(-6.0).px(12.0).items_center().fill(k.c.bg_base).sticky_top(0.0).child(style::section_label(title, k)),
        );
        for (n, item) in items[i..end].iter().copied().enumerate() {
            let lit = i + n == at;
            let index = i + n;
            let mut r = row()
                .key(format!("settings-result-{}", item.key()))
                .role("option")
                .label(item.title())
                .focus_selected(lit)
                .w_full()
                .h(36.0)
                .px(12.0)
                .gap(8.0)
                .items_center()
                .radius(radius::NAV)
                .cursor(rune::Cursor::Pointer)
                .hover_motion(FADE, FADE)
                .on_hover_change(move |s: &mut Shell, inside, _: &mut Tx| {
                    if inside {
                        find(s.app_mut()).pick = Some(index);
                    }
                })
                .on_press_tx(move |s: &mut Shell, tx: &mut Tx| reveal(s.app_mut(), item, tx));
            if lit {
                r = r.fill(t.selected);
            }
            if let Item::Theme(t, _) = item {
                r = r.child(swatch(t, theme::is_dark(k), k));
            }
            r = r.child(marked(item.title(), &words, tab(k), k.c.text_base, k).truncate().shrink().min_w(0.0));
            if let Some(h) = item.section().heading.filter(|_| item.section().id != THEMES) {
                r = r.child(text(h).font(tab(k)).color(k.c.text_muted).truncate().shrink().min_w(0.0));
            }
            group = group.child(r);
        }
        list = list.child(group);
        i = end;
    }
    col().key("settings-results-scroll").w_full().max_h(560.0).scroll(ScrollSpec::default()).child(list)
}

/// The open page: its sticky header (the page's icon in an accent badge, its title large and
/// bold over a line of description) over its sections, each under a section label.
fn body(sh: &Shell, page: &'static str, k: &'static Kit, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
    let Some(entry) = sh.kernel.settings_page(page).copied() else { return el() };
    let header = row()
        .key("settings-tab-header-band")
        .w_full()
        .pt(44.0)
        .pb(12.0)
        .gap(space::LG)
        .items_center()
        .fill(k.c.bg_base)
        .sticky_top(0.0)
        .child(style::icon_badge(entry.icon, 44.0, k))
        .child(
            col()
                .key("settings-tab-header")
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(entry.title).font(ty::title(k)).color(k.c.text_strong))
                .child(text(entry.description).font(ty::subtitle(k)).color(k.c.text_muted).wrap()),
        );
    let mut sections = col().key(format!("settings-{page}-page")).w_full().gap(36.0).pt(20.0).pb(80.0);
    let kernel = sh.kernel.clone();
    for section in kernel.sections().iter().filter(|x| x.page == page) {
        let content = match section.body {
            SectionBody::Custom(view) => view(sh, cx),
            SectionBody::Rows => card(sh, section, k, cx, layer),
        };
        let mut group = col().key(format!("section-{}", section.title.to_lowercase().replace(' ', "-"))).w_full().gap(14.0);
        if let Some(h) = section.heading {
            group = group.child(row().pl(4.0).child(style::section_label(h, k)));
        }
        sections = sections.child(group.child(content));
    }
    col().key("settings-page").w_full().px(4.0).child(header).child(sections)
}

/// A section's rows in a card (`style::card`), 20 in from each side, split by hairlines.
fn card(sh: &Shell, section: &SettingsSection, k: &'static Kit, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
    let t = Tint::of(k);
    let reveal = sh.app().settings_page.as_ref().and_then(|p| p.reveal.clone());
    let rows: Vec<SettingRow> = sh.kernel.rows().iter().filter(|r| r.section == section.id).copied().collect();
    let n = rows.len();
    let mut list = style::card(col().key(format!("card-{}", section.title.to_lowercase().replace(' ', "-"))).w_full().px(space::XL), k);
    for (at, r) in rows.into_iter().enumerate() {
        let lit = reveal.as_deref() == Some(format!("setting-{}", r.id).as_str());
        list = list.child(setting(sh, &r, lit, k, cx, layer));
        if at + 1 < n {
            list = list.child(rule(1.0, t.card_edge));
        }
    }
    list
}

/// A row: its title over a line of description, its control at the end. Marked in the accent's
/// wash and edge when search or the palette led here.
fn setting(sh: &Shell, r: &SettingRow, lit: bool, k: &'static Kit, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
    let t = Tint::of(k);
    let shortcut = r.is_shortcut();
    let description = r.describe.map_or_else(|| r.description.to_owned(), |f| f(sh));
    let mut words = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(3.0)
        .child(title(sh, r, k, layer));
    if !description.is_empty() {
        words = words.child(text(description).key("about").font(ty::detail(k)).color(k.c.text_muted).wrap());
    }
    if let Some(note) = r.note.and_then(|f| f(sh)) {
        words = words.child(text(note).key("note").role("status").font(ty::detail(k)).color(k.c.text_base).wrap());
    }
    let control = match r.control {
        Control::None => el(),
        Control::Keys(chords) => keys(chords, style::controls(k)),
        Control::View(view) => view(sh, cx, layer),
    };
    let out = row()
        .key(format!("setting-{}", r.id))
        .w_full()
        .py(if shortcut { space::MD } else { 18.0 })
        .gap(space::XL)
        .items_center()
        .child(words)
        .child(row().key("control").justify_end().items_center().child(control));
    if !lit {
        return out;
    }
    let mark =
        el().key("search-reveal").pin(Some(-12.0), Some(4.0), Some(-12.0), Some(4.0)).radius(radius::TILE).fill(t.selected).border(1.0, t.edge);
    col().w_full().child(mark).child(out)
}

/// A row's title, with its info icon when it has more to say.
fn title(sh: &Shell, r: &SettingRow, k: &Kit, layer: &mut Vec<El>) -> El {
    let title = text(r.title).key("title").font(if r.is_shortcut() { ty::nav(k) } else { ty::heading(k) }).color(k.c.text_strong).wrap();
    let Some(info) = r.info else { return title };
    let open = sh.app().settings_page.as_ref().is_some_and(|p| p.info_open(r.id));
    let id = r.id;
    let on_open = move |s: &mut Shell, by, on| {
        if let Some(p) = &mut s.app_mut().settings_page {
            p.reach_info(id, by, on);
        }
    };
    row().gap(space::XS).items_center().child(title.shrink().min_w(0.0)).child(info_icon(id, r.title, info, open, on_open, k, layer))
}

pub fn on_off(on: bool) -> String {
    if on { "On" } else { "Off" }.into()
}

/// An account row's description: who's signed in, else what the account is for.
pub fn identity(s: &Shell, provider: &str, description: &str) -> String {
    let Some(p) = s.kernel.account(provider) else { return description.to_owned() };
    match (p.status)(s) {
        // Twitch's line goes on to the perks; its secondary is only "Twitch".
        AccountStatus::SignedIn(profile) if p.id == "twitch" => format!("Signed in as {}", profile.name),
        AccountStatus::SignedIn(profile) => format!("Signed in as {} \u{00b7} {}", profile.name, profile.secondary),
        AccountStatus::Busy { .. } => "Signing in\u{2026}".into(),
        AccountStatus::SignedOut => description.into(),
    }
}

/// Sign in, Sign out, or how signing in is going, for `provider`'s account.
pub fn account_button(sh: &Shell, provider: &str, cx: &mut Cx<Shell>) -> El {
    let k = style::controls(super::kit(sh, cx));
    let Some(p) = sh.kernel.account(provider).copied() else { return el() };
    let key = format!("settings-account-{}", p.id);
    match (p.status)(sh) {
        AccountStatus::SignedIn(_) => Button::new("Sign out").variant(ButtonVariant::Neutral).on_press(move |s: &mut Shell| (p.sign_out)(s)).build(k).key(key),
        AccountStatus::SignedOut => {
            let accent = Ink::of(k).accent;
            Button::new("Sign in")
                .variant(ButtonVariant::Outline)
                .label_with(move |font, _| text("Sign in").font(font).color(accent))
                .on_press(move |s: &mut Shell| (p.sign_in)(s))
                .build(theme::accented(k))
                .key(key)
        }
        AccountStatus::Busy { cancellable: true } => {
            Button::new("Cancel").variant(ButtonVariant::Outline).on_press(move |s: &mut Shell| (p.cancel)(s)).build(k).key(key)
        }
        AccountStatus::Busy { cancellable: false } => Button::new("Signing in\u{2026}").variant(ButtonVariant::Loading).build(k).key(key),
    }
}

/// The rows' controls, as the modules register them: ghost-tv's control shapes (pill buttons, a
/// round-knobbed switch, accent segmented pills).
pub mod controls {
    use super::*;
    use crate::settings::{Appearance, MiniFps};
    use media_core::Quality;
    use rune_kit::{SegmentedControl, Select};

    fn kits(sh: &Shell, cx: &Cx<Shell>) -> (&'static Kit, &'static Kit) {
        let k = super::super::kit(sh, cx);
        (style::segmented(k), style::controls(k))
    }

    fn switch(on: bool, title: &'static str) -> Switch {
        Switch::new(on).label(title).hide_label()
    }

    fn button(label: &'static str, disabled: bool) -> Button {
        Button::new(label).variant(ButtonVariant::Neutral).disabled(disabled)
    }

    pub fn mode(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (seg, _) = kits(sh, cx);
        let modes = sh.kernel.modes();
        let labels: Vec<&str> = modes.iter().map(|m| m.label).collect();
        let current = sh.app().settings.mode.id();
        SegmentedControl::new(&labels, modes.iter().position(|m| m.id == current))
            .label("Service")
            .on_pick(|s: &mut Shell, i, _| {
                if let Some(id) = s.kernel.modes().get(i).map(|m| m.id) {
                    s.host().set_mode(id);
                }
            })
            .build(seg)
    }

    pub fn appearance(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (seg, _) = kits(sh, cx);
        SegmentedControl::new(&Appearance::ALL.map(Appearance::label), Appearance::ALL.iter().position(|a| *a == sh.app().settings.appearance))
            .label("Color scheme")
            .on_pick(|s: &mut Shell, i, _| {
                if let Some(a) = Appearance::ALL.get(i) {
                    s.app_mut().set_appearance(*a);
                }
            })
            .build(seg)
    }

    pub fn quality(sh: &Shell, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        let s = sh.app();
        let open = s.settings_page.as_ref().is_some_and(|p| p.quality_open);
        Select::new("settings-quality", &Quality::ALL.map(Quality::label))
            .current(Some(s.settings.quality.label()))
            .label("Video quality")
            .open(open)
            .on_toggle(|s: &mut Shell| {
                if let Some(p) = &mut s.app_mut().settings_page {
                    p.quality_open = !p.quality_open;
                }
            })
            .on_close(|s: &mut Shell| {
                if let Some(p) = &mut s.app_mut().settings_page {
                    p.quality_open = false;
                }
            })
            .on_choose(|s: &mut Shell, label: &str, _: &mut Tx| {
                let s = s.app_mut();
                if let Some(q) = Quality::ALL.into_iter().find(|q| q.label() == label) {
                    s.set_quality(q);
                }
                if let Some(p) = &mut s.settings_page {
                    p.quality_open = false;
                }
            })
            .build(k, layer)
    }

    pub fn theater(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        switch(sh.app().settings.theater, "Theater mode").on_toggle(|s: &mut Shell| s.app_mut().toggle_theater()).build(k).key("switch-theater")
    }

    pub fn mini_fps(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (seg, _) = kits(sh, cx);
        SegmentedControl::new(&MiniFps::ALL.map(MiniFps::label), MiniFps::ALL.iter().position(|f| *f == sh.app().settings.mini_fps))
            .label("Mini-player frame rate")
            .on_pick(|s: &mut Shell, i, _| {
                if let Some(f) = MiniFps::ALL.get(i) {
                    s.app_mut().set_mini_fps(*f);
                }
            })
            .build(seg)
            .key("settings-mini-fps")
    }

    /// With a Restart beside it while that's what it takes.
    pub fn direct_video(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        let now = crate::shell::native_video::row(sh.app());
        let switch = switch(now.on, "Direct video")
            .disabled(now.locked)
            .on_toggle(|s: &mut Shell| crate::shell::native_video::toggle(s.app_mut()))
            .build(k)
            .key("switch-direct-video");
        if !now.restart {
            return switch;
        }
        let restart = Button::new("Restart").variant(ButtonVariant::Neutral).on_press_tx(crate::shell::update::restart).build(k).key("restart-direct-video");
        row().gap(space::MD).items_center().child(restart).child(switch)
    }

    pub fn account_on_bot_check(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        switch(sh.app().settings.account_on_bot_check, "Use my account if YouTube asks")
            .on_toggle(|s: &mut Shell| s.app_mut().toggle_account_on_bot_check())
            .build(k)
            .key("switch-account-on-bot-check")
    }

    /// Development builds always report: the switch shows that, and can't be turned off.
    pub fn error_reports(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        switch(sh.app().settings.error_reports || crate::telemetry::dev(), "Send crash and error reports")
            .disabled(crate::telemetry::dev())
            .on_toggle(|s: &mut Shell| s.app_mut().toggle_error_reports())
            .build(k)
            .key("switch-error-reports")
    }

    #[cfg(feature = "streamer-tools")]
    pub fn streamer_tools(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        switch(sh.app().settings.streamer_tools, "Streamer tools")
            .on_toggle(|s: &mut Shell| s.app_mut().toggle_streamer_tools())
            .build(k)
            .key("switch-streamer-tools")
    }

    pub fn clear_searches(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        button("Clear", sh.app().suggest.recent.is_empty())
            .on_press(|s: &mut Shell| {
                let s = s.app_mut();
                for q in s.suggest.recent.clone() {
                    s.forget_search(&q);
                }
            })
            .build(k)
            .key("clear-searches")
    }

    pub fn clear_visits(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        button("Clear", sh.app().visits.is_empty()).on_press(|s: &mut Shell| s.app_mut().clear_visits()).build(k).key("clear-visits")
    }

    pub fn accent(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
        let (_, k) = kits(sh, cx);
        accents(sh.app(), k)
    }
}

/// The accent's choices as swatches in the ink each paints: the theme's own, a hairline, then
/// the other hues in its palette. The picked one is ringed; a click picks.
fn accents(s: &App, k: &Kit) -> El {

    let Some(th) = theme::find(theme::chosen(&s.settings)) else { return el() };
    let t = Tint::of(k);
    let dark = theme::is_dark(k);
    let others = theme::accent_choices(th, dark);
    let picked = theme::accent_choice(&s.settings).filter(|h| others.iter().any(|(x, _)| x == h));
    let own = theme::kit_for(&th.id, dark).c.text_accent;
    let mut list = row().key("accent-swatches").role("radiogroup").label("Accent colour").gap(6.0).items_center();
    for (at, (hue, color)) in std::iter::once((None, own)).chain(others.into_iter().map(|(h, c)| (Some(h), c))).enumerate() {
        if at == 1 {
            list = list.child(el().w(1.0).h(16.0).mx(4.0).fill(t.card_edge));
        }
        let name = hue.map_or("Theme default", theme::Hue::label);
        let on = hue == picked;
        let mut dot = row()
            .key(format!("accent-{}", hue.map_or("default", theme::Hue::id)))
            .role("radio")
            .label(name)
            .help(name)
            .checked(on)
            .focusable(true)
            .size(22.0, 22.0)
            .radius(11.0)
            .fill(color)
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.set_accent(hue) });
        dot = if on {
            dot.border(2.0, t.card).box_shadow(Shadow { spread: 2.0, color: k.c.text_strong.alpha(0.85), ..Shadow::default() })
        } else {
            dot.border(1.0, k.alpha(k.c.text_strong, 0.14))
        };
        list = list.child(dot);
    }
    list
}




/// The themes as a gallery of small cards: each a miniature of the app in that theme over its
/// name; the current one ringed in the accent with a check. A click applies one.
pub fn themes(s: &App, k: &Kit) -> El {
    let reveal = s.settings_page.as_ref().and_then(|p| p.reveal.clone());
    let dark = theme::is_dark(k);
    let t = Tint::of(k);
    let ink = Ink::of(k);
    let current = theme::chosen(&s.settings).to_owned();
    let cells: Vec<El> = theme::all()
        .iter()
        .map(|th| {
            let on = th.id == current;
            let key = format!("theme-{}", th.id);
            let id = th.id.clone();
            let mut name = row().w_full().h(20.0).px(4.0).gap(6.0).items_center().child(
                text(th.name.clone())
                    .font(if on { ty::nav_on(k) } else { ty::nav(k) })
                    .color(if on { t.accent } else { k.c.text_base })
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            );
            if on {
                name = name.child(
                    row()
                        .size(16.0, 16.0)
                        .radius(8.0)
                        .fill(ink.fill)
                        .justify_center()
                        .items_center()
                        .child(text("\u{2713}").font(style(k, 10.0, 700.0, 12.0, 0.0)).color(ink.on_fill)),
                );
            }
            let mut cell = col()
                .key(key.clone())
                .role("radio")
                .label(th.name.clone())
                .checked(on)
                .focusable(true)
                .padding(6.0)
                .pb(8.0)
                .gap(8.0)
                .radius(radius::TILE + 1.0)
                .fill(t.card)
                .border(1.0, t.card_edge)
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.set_theme(&id) })
                .child(style::preview(th, dark, 64.0))
                .child(name);
            if on {
                cell = cell.fill(theme::tint(k.c.bg_base, t.wash_from, if t.dark { 0.1 } else { 0.06 })).box_shadow(Shadow { spread: 2.0, color: t.accent, ..Shadow::default() });
            } else if reveal.as_deref() == Some(key.as_str()) {
                cell = cell.fill(t.selected).box_shadow(Shadow { spread: 2.0, color: t.edge, ..Shadow::default() }).hover(t.wash);
            } else {
                cell = cell.hover(t.wash);
            }
            cell
        })
        .collect();
    col().key("themes").w_full().child(el().w_full().gap(12.0).auto_fill_columns(148.0).children(cells))
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{App, Overlay, scene_grid, scene_watch};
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

    fn settle(rt: &mut Runtime<Shell>) {
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn press(rt: &mut Runtime<Shell>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn click(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn typed(rt: &mut Runtime<Shell>, s: &str) {
        for c in s.chars() {
            press(rt, Key::Text(c.to_string()), Mods::default());
        }
    }

    fn ctrl_p(rt: &mut Runtime<Shell>) {
        press(rt, Key::Command('p'), Mods { cmd: true, ctrl: true, ..Mods::default() });
        settle(rt);
    }

    fn page(rt: &Runtime<Shell>) -> Option<&'static str> {
        rt.state.app().settings_page.as_ref().map(|p| p.page)
    }

    #[test]
    fn ctrl_p_opens_the_page_the_rail_switches_pages_and_escape_closes() {
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        assert_eq!(page(&rt), Some("general"));
        assert!(rt.find("settings-nav-appearance").is_some() && rt.find("setting-mode").is_some());
        assert!(rt.find("nav-Home").is_none(), "the page takes the guide's place");
        click(&mut rt, "settings-nav-appearance");
        assert_eq!(page(&rt), Some("appearance"));
        // The theme gallery runs past the fold: bring Nord's card up first.
        rt.update(|_, tx| tx.scroll_into_view("theme-nord"));
        settle(&mut rt);
        click(&mut rt, "theme-nord");
        assert_eq!(rt.state.app().settings.theme, "nord");
        click(&mut rt, "settings-nav-playback");
        let before = rt.state.app().settings.account_on_bot_check;
        click(&mut rt, "switch-account-on-bot-check");
        assert_ne!(rt.state.app().settings.account_on_bot_check, before, "the switch flips");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.app().settings_page.is_none(), "Escape closes it");
        ctrl_p(&mut rt);
        assert_eq!(page(&rt), Some("general"), "it opens where it was left only while open");
        ctrl_p(&mut rt);
        assert!(rt.state.app().settings_page.is_none(), "Ctrl+P toggles");
    }

    #[test]
    fn the_rail_search_lists_matches_and_enter_opens_the_row_marked() {
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        click(&mut rt, "settings-search-input");
        typed(&mut rt, "nord mute");
        assert!(rt.find("settings-result-theme-nord").is_some() && rt.find("settings-result-setting-mute").is_some());
        assert!(rt.find("settings-nav").is_none(), "results take the pages' place");
        press(&mut rt, Key::Enter, Mods::default());
        settle(&mut rt);
        assert_eq!(page(&rt), Some("appearance"));
        assert_eq!(rt.state.app().settings_page.as_ref().and_then(|p| p.reveal.clone()).as_deref(), Some("theme-nord"));
        assert!(rt.find("settings-nav").is_some(), "the search is left");
        click(&mut rt, "settings-search-input");
        typed(&mut rt, "zzz");
        assert!(rt.find("settings-results").is_some());
        press(&mut rt, Key::Escape, Mods::default());
        assert_eq!(rt.state.app().settings_page.as_ref().map(|p| p.find.query.text.clone()).as_deref(), Some(""), "Escape clears first");
        assert!(rt.state.app().settings_page.is_some());
    }

    #[test]
    fn an_accent_swatch_picks_the_themes_accent_and_default_restores_it() {
        let mut rt = runtime(crate::app::scene_settings);
        rt.state.app_mut().settings.theme = "rosepine".into();
        settle(&mut rt);
        click(&mut rt, "accent-purple");
        assert_eq!(rt.state.app().settings.accents.get("rosepine").map(String::as_str), Some("purple"));
        assert!(rt.find("accent-red").is_none(), "the theme's own hue is the default swatch");
        click(&mut rt, "accent-default");
        assert!(rt.state.app().settings.accents.is_empty());
    }

    #[test]
    fn the_mini_player_frame_rate_is_picked_on_playback_found_by_search_and_kept() {
        use crate::settings::MiniFps;
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        click(&mut rt, "settings-nav-playback");
        assert!(rt.find("setting-mini-fps").is_some());
        assert_eq!(rt.state.app().settings.mini_fps, MiniFps::Sixty, "every frame by default");
        click(&mut rt, "settings-mini-fps/segment1");
        assert_eq!(rt.state.app().settings.mini_fps, MiniFps::Thirty);
        click(&mut rt, "settings-search-input");
        typed(&mut rt, "fps");
        assert!(rt.find("settings-result-setting-mini-fps").is_some(), "search finds it");
        // The palette sets it too, by the rate named or to the other one.
        let item = crate::shell::settings::shown(&rt.state.kernel, "fps").into_iter().find(|i| i.key() == "setting-mini-fps").expect("found");
        assert!(item.acts());
        crate::shell::settings::apply(&mut rt.state, item, "mini 60");
        assert_eq!(rt.state.app().settings.mini_fps, MiniFps::Sixty);
        crate::shell::settings::apply(&mut rt.state, item, "fps");
        assert_eq!(rt.state.app().settings.mini_fps, MiniFps::Thirty);
    }

    /// Settings' Playback page, open.
    fn playback() -> Runtime<Shell> {
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        click(&mut rt, "settings-nav-playback");
        rt
    }

    #[test]
    fn direct_video_is_switched_on_playback_found_by_search_and_kept() {
        let mut rt = playback();
        let default = crate::shell::native_video::row(rt.state.app()).on;
        assert_eq!(rt.state.app().settings.direct_video, None, "not chosen");
        assert!(rt.find("setting-direct-video").is_some() && rt.find("setting-direct-video/note").is_none(), "nothing to say where it works");
        click(&mut rt, "switch-direct-video");
        assert_eq!(rt.state.app().settings.direct_video, Some(!default));
        click(&mut rt, "switch-direct-video");
        assert_eq!(rt.state.app().settings.direct_video, Some(default));
        click(&mut rt, "settings-search-input");
        typed(&mut rt, "flickers");
        assert!(rt.find("settings-result-setting-direct-video").is_some(), "search looks in the tooltip's words too");
        let item = crate::shell::settings::shown(&rt.state.kernel, "direct video").into_iter().find(|i| i.key() == "setting-direct-video").expect("found");
        assert!(item.acts(), "the palette switches it");
        crate::shell::settings::apply(&mut rt.state, item, "direct video");
        assert_eq!(rt.state.app().settings.direct_video, Some(!default));
    }

    #[test]
    fn direct_video_s_row_says_what_stops_it_and_offers_a_restart_only_where_that_helps() {
        use crate::shell::native_video::{Asked, Standing};
        use ghost_player::Unusable;
        let mut rt = playback();
        rt.state.app_mut().settings.direct_video = Some(true);
        for (standing, restart) in [(Standing::Unusable(Unusable::NotWayland), false), (Standing::NeedsRestart, true), (Standing::Guarded, false)] {
            rt.update(|s, _| s.app_mut().direct_video.standing = standing);
            settle(&mut rt);
            assert!(rt.find("note").is_some(), "{standing:?}");
            assert_eq!(rt.find("restart-direct-video").is_some(), restart, "{standing:?}");
        }
        rt.update(|s, _| s.app_mut().direct_video.asked = Asked::Offscreen);
        settle(&mut rt);
        click(&mut rt, "switch-direct-video");
        assert_eq!(rt.state.app().settings.direct_video, Some(true), "the variable decides, so the switch stays");
        assert!(rt.find("note").is_some(), "and the row says so");
    }

    #[test]
    fn the_info_icon_opens_for_the_pointer_the_keyboard_and_a_press_and_escape_closes_it_first() {
        let mut rt = playback();
        let icon = "direct-video-info";
        let open = |rt: &Runtime<Shell>| rt.find("direct-video-tooltip").is_some();
        let (x, y) = rt.find(icon).expect("the icon");
        assert!(!open(&rt));
        rt.pointer_move(x, y);
        settle(&mut rt);
        assert!(open(&rt), "resting the pointer on it");
        rt.pointer_move(x, y + 200.0);
        settle(&mut rt);
        assert!(!open(&rt), "until it leaves");
        rt.update(|_, tx| tx.focus(icon, true));
        press(&mut rt, Key::Tab, Mods::default());
        press(&mut rt, Key::Tab, Mods { shift: true, ..Mods::default() });
        settle(&mut rt);
        assert!(open(&rt), "the keyboard on it");
        press(&mut rt, Key::Escape, Mods::default());
        settle(&mut rt);
        assert!(!open(&rt) && rt.state.app().settings_page.is_some(), "Escape closes the tooltip, not Settings");
        click(&mut rt, icon);
        assert!(open(&rt), "a press");
        press(&mut rt, Key::Escape, Mods::default());
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.app().settings_page.is_none(), "the next Escape leaves Settings");
    }

    #[test]
    fn the_info_icon_s_words_are_read_out_whether_or_not_it_s_open() {
        let mut rt = playback();
        let words = rt.state.kernel.row("direct-video").and_then(|r| r.info).expect("its words");
        for _ in 0..2 {
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains("About Direct video") && tree.contains(words), "{tree}");
            let (x, y) = rt.find("direct-video-info").expect("the icon");
            rt.pointer_move(x, y);
            settle(&mut rt);
        }
    }

    #[test]
    fn the_info_icon_s_tooltip_stays_inside_every_window() {
        for (size, scale) in [((720.0, 480.0), 1.0), ((720.0, 480.0), 1.5), ((760.0, 500.0), 2.0), ((1440.0, 900.0), 1.25)] {
            let mut s = App::new();
            crate::app::settings::direct_video_info_dark(&mut s);
            let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, size, Env::new(true, scale));
            rt.frame(0.0);
            rt.update(|_, tx| tx.scroll_into_view("setting-direct-video"));
            settle(&mut rt);
            let [x, y, w, h] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("direct-video-tooltip")).expect("open").rect;
            assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1, "{size:?} at {scale}: {:?}", [x, y, w, h]);
            assert!(w <= 325.0 && h > 40.0, "wrapped: {w} x {h}");
        }
    }

    #[test]
    fn the_rail_groups_preferences_accounts_and_about() {
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        let pages = rt.state.kernel.settings_pages();
        let groups: Vec<Vec<&str>> = pages.chunk_by(|a, b| a.group == b.group).map(|g| g.iter().map(|p| p.id).collect()).collect();
        assert_eq!(groups, [vec!["general", "appearance", "playback", "shortcuts"], vec!["accounts"], vec!["about"]]);
        assert!(rt.find("settings-nav-rule-1").is_some() && rt.find("settings-nav-rule-2").is_some(), "a hairline between groups");
        assert!(rt.find("settings-mobile-nav").is_none(), "wide: the rail, no bar");
    }

    #[test]
    fn a_narrow_window_has_a_bar_with_back_and_a_page_menu() {
        let mut s = App::new();
        scene_grid(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, (760.0, 800.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        ctrl_p(&mut rt);
        assert!(rt.find("settings-mobile-nav").is_some() && rt.find("settings-nav").is_none(), "the bar instead of the rail");
        click(&mut rt, "settings-page-menu-trigger");
        assert!(rt.state.app().settings_page.as_ref().is_some_and(|p| p.menu_open));
        // The menu lists the pages in the rail's order; About is the sixth.
        click(&mut rt, "option5");
        assert_eq!(page(&rt), Some("about"));
        click(&mut rt, "settings-back");
        assert!(rt.state.app().settings_page.is_none(), "Back leaves settings");
    }

    #[test]
    fn escape_clears_the_search_then_leaves_settings_and_ctrl_f_finds() {
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        press(&mut rt, Key::Command('f'), Mods { cmd: true, ctrl: true, ..Mods::default() });
        settle(&mut rt);
        typed(&mut rt, "mute");
        assert_eq!(rt.state.app().settings_page.as_ref().map(|p| p.find.query.text.clone()).as_deref(), Some("mute"), "Ctrl+F put the keys in the search");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.app().settings_page.is_some(), "the first Escape clears");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.app().settings_page.is_none(), "the next leaves Settings");
    }

    #[test]
    fn a_found_row_is_marked_for_a_moment() {
        use crate::shell::settings::{MARK_FOR, tick};
        let mut rt = runtime(scene_grid);
        rt.update(|s, _| crate::shell::settings::reveal(s, "setting-mute"));
        settle(&mut rt);
        assert!(rt.find("search-reveal").is_some(), "marked");
        rt.update(|s, tx| {
            let p = s.app_mut().settings_page.as_mut().expect("open");
            assert!(p.marked_at.is_some());
            p.marked_at = std::time::Instant::now().checked_sub(MARK_FOR);
            assert!(tick(s.app_mut(), tx), "its time is up");
        });
        settle(&mut rt);
        assert!(rt.find("search-reveal").is_none(), "unmarked after 1.8 s");
    }

    #[test]
    fn about_copies_the_version_and_opens_the_notices() {
        let mut rt = runtime(scene_grid);
        ctrl_p(&mut rt);
        click(&mut rt, "settings-nav-about");
        for key in ["settings-about-logo", "settings-about-wordmark", "settings-about-made", "settings-about-site", "settings-about-licence", "settings-about-copyright"] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        click(&mut rt, "setting-version");
        assert!(rt.state.app().settings_page.as_ref().is_some_and(|p| p.copied_at.is_some()), "copied");
        click(&mut rt, "setting-notices");
        assert!(rt.state.app().settings_page.as_ref().is_some_and(|p| p.notices.is_some()), "the dialog opens");
        assert!(rt.find("about-notices-card").is_some());
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.app().settings_page.as_ref().is_some_and(|p| p.notices.is_none()), "Escape closes the dialog, not Settings");
        // Nothing about updates on About; it's in General.
        assert!(rt.state.kernel.rows().iter().filter(|r| r.section == "about").all(|r| !r.keywords.contains("update")));
    }

    #[test]
    fn player_keys_wait_while_settings_are_open_over_the_watch_page() {
        let mut rt = runtime(scene_watch);
        ctrl_p(&mut rt);
        typed(&mut rt, "tfm");
        assert!(!rt.state.app().settings.theater && !rt.state.app().fullscreen && !rt.state.app().settings.muted);
        assert_eq!(rt.state.app().overlay, Overlay::None);
        assert!(rt.state.app().watching().is_some(), "the video stays");
    }
}