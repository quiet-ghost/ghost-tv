//! The settings page's parts that draw no app state: the rail's Back button, a title with the
//! query's letters lit, and a key's chords. The shell assembles the two-pane page from them
//! (`apps/desktop/src/ui/settings.rs`).

use crate::style::{self, Tint, ty};
use rune::tok::TextStyle;
use rune::{Color, El, Span, icon, row, text};
use rune_kit::Kit;

/// Hovers' fade, as opencode-rune's settings rows.
pub const FADE: rune::Anim = rune::Anim::new(rune::Curve::tween(0.12, rune::Easing::EASE_IN_OUT));

/// A one-off style in the kit's family (small print: "or" between chords, the clear mark).
pub fn small(k: &Kit, size: f32, weight: f32, line: f32, tracking: f32) -> TextStyle {
    TextStyle { size, weight, line_height: line, tracking, ..k.ty.ui }
}

/// Back: a rounded button with the arrow, muted until the pointer is on it.
pub fn back<S: 'static>(k: &Kit, on_press: impl Fn(&mut S) + 'static) -> El {
    let t = Tint::of(k);
    row()
        .key("settings-back")
        .role("button")
        .label("Back")
        .help("Back (Esc)")
        .h(32.0)
        .pl(10.0)
        .pr(14.0)
        .gap(8.0)
        .items_center()
        .radius(style::control(32.0))
        .self_start()
        .cursor(rune::Cursor::Pointer)
        .fill(t.well)
        .hover(t.wash)
        .hover_motion(FADE, FADE)
        .on_press(on_press)
        .child(icon(&crate::icons::ARROW_LEFT, 16.0).color(k.c.icon_muted))
        .child(text("Back").font(ty::nav(k)).color(k.c.text_base))
}

/// `title` with the letters the query's `words` match (fuzzily) in the accent.
pub fn marked(title: &str, words: &[&str], font: TextStyle, color: Color, k: &Kit) -> El {
    let mut ranges: Vec<std::ops::Range<usize>> = words.iter().filter_map(|w| crate::fuzzy::Match::word(w, title)).flat_map(|m| m.ranges).collect();
    ranges.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut spans: Vec<Span> = Vec::new();
    let mut end = 0;
    for r in ranges {
        if r.start >= end {
            end = r.end;
            spans.push(Span::new(r.start, r.end).color(k.c.text_accent));
        }
    }
    text(title.to_owned()).font(font).color(color).spans(spans)
}

/// A key's chords, any of which works: chips, "or" between them.
pub fn keys(chords: &[&[&str]], k: &Kit) -> El {
    let mut keys = row().gap(6.0).items_center();
    for (at, chord) in chords.iter().enumerate() {
        if at > 0 {
            keys = keys.child(text("or").font(small(k, 12.0, 440.0, 16.0, 0.0)).color(k.c.text_faint));
        }
        // Each chord keyed by its place: `chips` keys its row "keys", so two chords would clash.
        keys = keys.child(style::chips(chord, k).key(format!("keys-{at}")));
    }
    keys
}
