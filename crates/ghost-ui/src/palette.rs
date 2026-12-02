//! The command palette's parts that draw no app state: a group's sticky header, a row's words
//! with the query's letters lit, an icon well, a theme's swatch and a row's trailing figures. The
//! shell assembles the dialog from them (`apps/desktop/src/ui/palette.rs`).

use crate::style::{self, Tint, ty};
use crate::theme::{self, Theme};
use rune::{Color, El, Icon, Span, col, el, icon, row, text};
use rune_kit::Kit;
use std::ops::Range;

/// A group header's height.
pub const HEADER_H: f32 = 32.0;
/// A row's lead: icon wells and avatars are 28 square.
pub const LEAD: f32 = 28.0;

/// A group's header: the section label, stuck while its rows scroll.
pub fn header(group: &str, k: &Kit) -> El {
    row()
        .key("header")
        .w_full()
        .h(HEADER_H)
        .pt(12.0)
        .pb(4.0)
        .px(10.0)
        .items_center()
        .fill(k.c.bg_base)
        .sticky_top(0.0)
        .a11y_hidden()
        .child(style::section_label(group, k))
}

/// The title, and 8 after it the detail in the faint ink taking what's left (the title keeps at
/// most 60% of `w` then); both cut with an ellipsis, the query's letters (`marks`) in the accent.
pub fn words(title: &str, marks: &[Range<usize>], detail: &str, detail_marks: &[Range<usize>], lit: bool, w: f32, k: &Kit) -> El {
    let accent = Tint::of(k).accent;
    let marked = |s: &str, marks: &[Range<usize>], ink: Color| {
        let spans: Vec<Span> = marks.iter().map(|m| Span::new(m.start, m.end).color(accent)).collect();
        text(s.to_owned()).font(ty::nav(k)).color(ink).spans(spans).truncate().shrink().min_w(0.0)
    };
    let title = marked(title, marks, if lit { k.c.text_strong } else { k.c.text_base });
    let out = row().key("words").grow(1.0).shrink().min_w(0.0).gap(8.0).items_center();
    if detail.is_empty() {
        return out.child(title);
    }
    out.child(row().max_w((w * 0.6).max(0.0)).shrink().min_w(0.0).items_center().child(title))
        .child(marked(detail, detail_marks, k.c.text_faint).grow(1.0))
}

/// An icon in a rounded well, the accent's wash while `lit`.
pub fn well(glyph: &'static Icon, lit: bool, k: &Kit) -> El {
    let t = Tint::of(k);
    row()
        .size(LEAD, LEAD)
        .radius(style::control(LEAD))
        .fill(if lit { t.badge } else { t.well })
        .justify_center()
        .items_center()
        .a11y_hidden()
        .child(icon(glyph, 15.0).color(if lit { t.accent } else { k.c.icon_muted }))
}

/// A theme in 20 points: its page, ringed in its ink, with its accent as a dot over a line of
/// its text.
pub fn swatch(t: &Theme, dark: bool, k: &Kit) -> El {
    let [bg, _, ink, accent] = theme::swatch(t, dark);
    col()
        .size(20.0, 20.0)
        .radius(6.0)
        .fill(bg)
        .border(1.0, k.alpha(ink, 0.22))
        .gap(2.0)
        .justify_center()
        .items_center()
        .a11y_hidden()
        .child(el().size(8.0, 8.0).radius(4.0).fill(accent))
        .child(el().size(10.0, 2.0).radius(1.0).fill(ink.alpha(0.6)))
}

/// A row's small figures at the end: an age, a note.
pub fn meta(words: String, k: &Kit) -> El {
    text(words).key("meta").font(ty::meta(k)).color(k.c.text_muted)
}
