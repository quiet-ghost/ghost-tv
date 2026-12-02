//! The list under the search field ([`crate::suggest`]): entries under small section labels, the
//! letters the query matched in the accent, the lit entry washed in it, and the keys it takes.
//! It floats over the page (`raise`) at the field's width, and a press on it keeps the field
//! focused, so a click runs an entry instead of first closing the list.

use crate::app::App;
use crate::suggest::{self, Action, Entry, Group};
use ghost_ui::theme::Ink;
use rune::tok::TextStyle;
use rune::{El, Icon, Span, col, icon, row, text};
use rune_kit::{Keybind, KeybindVariant, Kit};
use crate::shell::AppState;
use ghost_kernel::Shell;

/// Below the 40-point field, with a small gap.
const TOP: f32 = 46.0;

/// The list while it shows, else `None`. A child of the element the field sits in.
pub fn dropdown(s: &App, k: &Kit) -> Option<El> {
    if !suggest::visible(s) {
        return None;
    }
    let entries = suggest::entries(s);
    if entries.is_empty() {
        return None;
    }
    let lit = suggest::lit(s, &entries);
    let mut list = col().w_full().padding(6.0);
    let mut group = None;
    for (at, entry) in entries.iter().enumerate() {
        if group != Some(entry.group) {
            group = Some(entry.group);
            list = list.child(
                text(entry.group.label()).font(k.ty.small_medium).color(k.c.text_weak).px(10.0).pt(if at == 0 { 4.0 } else { 10.0 }).pb(4.0),
            );
        }
        list = list.child(entry_row(entry, at, lit == Some(at), k));
    }
    list = list.child(hints(entries.iter().any(|e| e.group == Group::Recent), k));
    Some(
        ghost_ui::surface::popover(list.radius(ghost_ui::style::radius::CARD), k)
            .key("search-suggest")
            .role("listbox")
            .label("Search suggestions")
            .pin(Some(0.0), Some(TOP), Some(0.0), None)
            .raise()
            .preserve_focus_on_press(true),
    )
}

/// The key of entry `at`, for `active_descendant` and tests.
pub fn entry_key(at: usize) -> String {
    format!("suggest-{at}")
}

fn glyph(group: Group) -> &'static Icon {
    match group {
        Group::Recent => &ghost_ui::icons::HISTORY,
        Group::Pages => &ghost_ui::icons::HOME,
        Group::Channels => &ghost_ui::icons::USER,
        Group::Videos => &ghost_ui::icons::PLAY,
        Group::Categories => &ghost_ui::icons::BROWSE,
        Group::Suggestions => &ghost_ui::icons::SEARCH,
    }
}

fn entry_row(entry: &Entry, at: usize, on: bool, k: &Kit) -> El {
    let tint = Ink::of(k);
    let spans: Vec<Span> = entry.lit.iter().map(|r| Span::new(r.start, r.end).color(tint.accent).weight(650.0)).collect();
    let mut words = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(
        text(entry.label.clone()).font(k.ty.ui).color(k.c.text_strong).spans(spans).truncate(),
    );
    if !entry.detail.is_empty() {
        words = words.child(text(entry.detail.clone()).font(k.ty.small).color(k.c.text_weak).truncate());
    }
    let action: Action = entry.action.clone();
    let out = row()
        .key(entry_key(at))
        .role("option")
        .label(entry.label.clone())
        .w_full()
        .min_h(36.0)
        .px(10.0)
        .py(4.0)
        .gap(12.0)
        .items_center()
        .radius(ghost_ui::style::radius::NAV)
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(move |s: &mut Shell, tx| { let s = s.app_mut(); suggest::run(s, action.clone(), tx) });
    let out = if on { out.fill(tint.selected).hover_fill(tint.selected_hover) } else { out.hover(k.c.surface_hover) }
        .child(icon(glyph(entry.group), 16.0).color(if on { tint.accent } else { k.c.icon_weaker }))
        .child(words);
    match &entry.action {
        Action::Search(query) if entry.group == Group::Recent => out.child(forget(query, at, k)),
        _ => out,
    }
}

/// The cross that forgets a recent search. Not focusable, so the field keeps focus.
fn forget(query: &str, at: usize, k: &Kit) -> El {
    let query = query.to_owned();
    row()
        .key(format!("suggest-forget-{at}"))
        .role("button")
        .label("Remove from recent searches")
        .help("Remove (Shift+Delete)")
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .cursor(rune::Cursor::Pointer)
        .hover(k.c.surface_hover)
        .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.forget_search(&query) })
        .child(icon(&rune_kit::glyphs::CLOSE, 12.0).color(k.c.icon_weaker))
}

/// The keys the list takes, in a quiet line under it.
fn hints(recent: bool, k: &Kit) -> El {
    let hint = |keys: &[&str], what: &'static str| {
        row()
            .gap(5.0)
            .items_center()
            .child(Keybind::new(keys).variant(KeybindVariant::Neutral).build(k))
            .child(text(what).font(TextStyle { size: 11.0, line_height: 14.0, ..k.ty.small }).color(k.c.text_faint))
    };
    let mut out = row()
        .w_full()
        .px(10.0)
        .pt(8.0)
        .pb(2.0)
        .gap(12.0)
        .items_center()
        .child(hint(&["↑", "↓"], "Move"))
        .child(hint(&["Enter"], "Go"))
        .child(hint(&["Tab"], "Complete"));
    if recent {
        out = out.child(hint(&["Shift", "Del"], "Remove"));
    }
    out
}
