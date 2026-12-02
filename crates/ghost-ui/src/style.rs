//! ghost-tv's own look, as tokens laid over whichever theme's kit is in use: a type scale (big,
//! bold page titles; small tracked capitals for section labels), radii (modest rounded
//! rectangles throughout; circles only for what's round: avatars, a switch's knob, the live dot),
//! spacing, and surfaces tinted toward the theme's accent. Colours all come from
//! the kit's roles and `theme::Ink`, so every theme and both appearances get the same look.
//! The settings page and the command palette paint with these; the rest of the app can follow.

use crate::theme::{self, Ink};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Shadow, col, el, icon, row, text};
use rune_kit::{BySize, ButtonMetrics, Kit, SegmentedMetrics, SwitchLook, SwitchMetrics};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Corners: modest rounded rectangles, a step tighter the smaller the box. Nothing is a pill;
/// what's round by nature (avatars, a switch's knob, the live dot) draws its own circle.
pub mod radius {
    /// A settings card, a dialog (the palette, Connect), a popover.
    pub const CARD: f32 = 10.0;
    /// A video's thumbnail on the page, a banner.
    pub const THUMB: f32 = 8.0;
    /// A tile inside a card or a row: an icon badge, a theme preview, a dialog's list row.
    pub const TILE: f32 = 7.0;
    /// A control: a button, a field, a segmented control, a small chip with an avatar.
    pub const CONTROL: f32 = 7.0;
    /// A navigation or list row, and its picked wash (guide, settings tabs, palette rows).
    pub const NAV: f32 = 6.0;
    /// A small square: a palette row's icon well, a small thumbnail, a clear button.
    pub const SMALL: f32 = 5.0;
    /// A keybind chip.
    pub const CHIP: f32 = 4.0;
}

/// A control's corners for a box `h` tall: [`radius::CONTROL`], tighter on a small box so it
/// never reads as a pill.
pub fn control(h: f32) -> f32 {
    radius::CONTROL.min((h * 0.3).round())
}

/// Spacing steps, in points.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 28.0;
}

/// The type scale, in the kit's family.
pub mod ty {
    use super::{Kit, TextStyle};

    fn style(k: &Kit, size: f32, weight: f32, line_height: f32, tracking: f32) -> TextStyle {
        TextStyle { size, weight, line_height, tracking, ..k.ty.ui }
    }

    /// A page's title: 24/30 bold, set tight.
    pub fn title(k: &Kit) -> TextStyle {
        style(k, 24.0, 700.0, 30.0, -0.5)
    }
    /// The line under a title.
    pub fn subtitle(k: &Kit) -> TextStyle {
        style(k, 13.5, 440.0, 20.0, 0.0)
    }
    /// A section label: 10.5 semibold, widely tracked; written in capitals ([`super::section_label`]).
    pub fn label(k: &Kit) -> TextStyle {
        style(k, 10.5, 650.0, 14.0, 1.1)
    }
    /// A row's title in a card.
    pub fn heading(k: &Kit) -> TextStyle {
        style(k, 14.0, 560.0, 20.0, -0.1)
    }
    /// A row's description, and other secondary copy.
    pub fn detail(k: &Kit) -> TextStyle {
        style(k, 12.5, 440.0, 18.0, 0.0)
    }
    /// Navigation and list rows.
    pub fn nav(k: &Kit) -> TextStyle {
        style(k, 13.5, 500.0, 18.0, -0.1)
    }
    /// The same, picked.
    pub fn nav_on(k: &Kit) -> TextStyle {
        style(k, 13.5, 620.0, 18.0, -0.1)
    }
    /// A prominent input (the palette's search).
    pub fn input(k: &Kit) -> TextStyle {
        style(k, 16.0, 450.0, 22.0, -0.2)
    }
    /// A small field's text (the settings search).
    pub fn field(k: &Kit) -> TextStyle {
        style(k, 13.0, 450.0, 18.0, 0.0)
    }
    /// Small figures at a row's end: an age, a note. Tabular.
    pub fn meta(k: &Kit) -> TextStyle {
        TextStyle { features: "\"tnum\"", ..style(k, 11.5, 500.0, 16.0, 0.1) }
    }
    /// A keybind chip's key.
    pub fn chip(k: &Kit) -> TextStyle {
        TextStyle { features: "\"tnum\"", ..style(k, 10.5, 620.0, 12.0, 0.2) }
    }
}

/// Accent-tinted surfaces and inks, derived from the kit: what the look paints with beyond the
/// kit's own roles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tint {
    /// Accent ink: a picked item's text and icon, section ticks, focus.
    pub accent: Color,
    /// What the washes below mix from (`theme::Ink::wash_from`): the accent, quieter for some
    /// themes.
    pub wash_from: Color,
    /// A faint accent wash: under the pointer.
    pub wash: Color,
    /// A picked item's wash, and the same under the pointer.
    pub selected: Color,
    pub selected_hover: Color,
    /// A soft accent edge: around a picked item, a focused field.
    pub edge: Color,
    /// A card: the raised layer, nudged toward the accent (opaque).
    pub card: Color,
    /// A card's hairline ring.
    pub card_edge: Color,
    /// A recessed well inside a card or dialog: a field, a control's track, an icon's square.
    pub well: Color,
    /// An icon badge's fill (accent icon on it).
    pub badge: Color,
    /// The palette's top glow, fading to nothing.
    pub glow: Color,
    /// Muted copy and icons.
    pub muted: Color,
    pub dark: bool,
}

impl Tint {
    pub fn of(k: &Kit) -> Tint {
        let ink = Ink::of(k);
        let dark = theme::is_dark(k);
        let a = ink.wash_from;
        let c = &k.c;
        Tint {
            accent: ink.accent,
            wash_from: a,
            wash: k.alpha(a, if dark { 0.08 } else { 0.06 }),
            selected: ink.selected,
            selected_hover: ink.selected_hover,
            edge: ink.edge,
            card: theme::tint(c.layer_01, a, if dark { 0.035 } else { 0.02 }),
            card_edge: k.alpha(c.text_strong, if dark { 0.08 } else { 0.09 }),
            well: k.alpha(c.text_strong, if dark { 0.05 } else { 0.045 }),
            badge: k.alpha(a, if dark { 0.16 } else { 0.12 }),
            glow: k.alpha(a, if dark { 0.13 } else { 0.09 }),
            muted: c.text_muted,
            dark,
        }
    }
}

/// A section's label: a short accent tick, then the words in tracked capitals.
pub fn section_label(words: &str, k: &Kit) -> El {
    let t = Tint::of(k);
    row()
        .key("section-label")
        .gap(space::SM)
        .items_center()
        .child(el().size(3.0, 12.0).radius(1.5).fill(t.accent))
        .child(text(words.to_uppercase()).font(ty::label(k)).color(t.muted))
}

/// `glyph` in accent on an accent wash, in a `size`-point rounded square.
pub fn icon_badge(glyph: &'static Icon, size: f32, k: &Kit) -> El {
    let t = Tint::of(k);
    row()
        .size(size, size)
        .radius(if size >= 32.0 { radius::TILE + 1.0 } else { radius::SMALL + 1.0 })
        .fill(t.badge)
        .border(1.0, k.alpha(t.accent, if t.dark { 0.18 } else { 0.14 }))
        .justify_center()
        .items_center()
        .a11y_hidden()
        .child(icon(glyph, (size * 0.5).round()).color(t.accent))
}

/// A card: the tinted raised surface, rounded corners, a hairline ring and a faint drop.
pub fn card(e: El, k: &Kit) -> El {
    let t = Tint::of(k);
    e.radius(radius::CARD).fill(t.card).border(1.0, t.card_edge).box_shadow(Shadow {
        y: 1.0,
        blur: 3.0,
        color: Color::BLACK.alpha(if t.dark { 0.18 } else { 0.04 }),
        ..Shadow::default()
    })
}

/// A key as a chip: rounded, on the well, its label in capitals.
pub fn chip(key: &str, k: &Kit) -> El {
    let t = Tint::of(k);
    row()
        .h(18.0)
        .min_w(18.0)
        .px(5.0)
        .justify_center()
        .items_center()
        .radius(radius::CHIP)
        .fill(t.well)
        .border(1.0, t.card_edge)
        .child(text(key.to_uppercase()).font(ty::chip(k)).color(k.c.text_base))
}

/// A chord as chips, 3 apart.
pub fn chips(keys: &[&str], k: &Kit) -> El {
    keys.iter().fold(row().key("keys").gap(3.0).items_center(), |r, key| r.child(chip(key, k)))
}

/// The return key's hint at a lit row's end, in the accent.
pub fn enter_hint(k: &Kit) -> El {
    let t = Tint::of(k);
    row()
        .key("enter-hint")
        .h(18.0)
        .min_w(22.0)
        .px(5.0)
        .justify_center()
        .items_center()
        .radius(radius::CHIP)
        .fill(t.badge)
        .a11y_hidden()
        .child(text("\u{21b5}").font(ty::chip(k)).color(t.accent))
}

/// The kit with ghost-tv's control shapes: buttons and segmented controls as modest rounded
/// rectangles ([`control`]), a flat capsule switch with a round knob. Colours stay the kit's. Built once per kit.
pub fn controls(k: &'static Kit) -> &'static Kit {
    derived(k, 0, |k| {
        let mut a = k.clone();
        let base = ButtonMetrics::kit(k);
        let shape = |m: ButtonMetrics| ButtonMetrics { radius: control(m.height), padding_x: m.padding_x + 2.0, ..m };
        a.metrics.button = Some(BySize {
            mini: shape(base.mini),
            small: shape(base.small),
            regular: shape(base.regular),
            large: shape(base.large),
            extra_large: shape(base.extra_large),
        });
        let sw = |track_width, track_height, knob| SwitchMetrics { track_width, track_height, knob_width: knob, knob_height: knob, inset: 2.0 };
        a.metrics.switch = Some(BySize {
            mini: sw(34.0, 20.0, 16.0),
            small: sw(40.0, 24.0, 20.0),
            regular: sw(46.0, 26.0, 22.0),
            large: sw(52.0, 30.0, 26.0),
            extra_large: sw(64.0, 36.0, 32.0),
        });
        a.metrics.switch_look = Some(SwitchLook { track_border: 1.0, track_border_off: k.c.border_base, ..SwitchLook::flat(k) });
        a.metrics.segmented = Some(SegmentedMetrics { height: 32.0, padding_x: 14.0, radius: radius::CONTROL, inset: 3.0, gap: 2.0 });
        a
    })
}

/// [`controls`] for a segmented control: the track in the well, the picked segment an accent
/// wash with accent words.
pub fn segmented(k: &'static Kit) -> &'static Kit {
    derived(k, 1, |k| {
        let t = Tint::of(k);
        let mut a = controls(k).clone();
        // The kit paints the track `layer_01` ringed in `border_base`, the picked pill `bg_base`
        // ringed in `border_strong` with `text_base` words; others `text_muted`.
        a.c.layer_01 = k.c.bg_base.mix(k.c.text_strong, if t.dark { 0.04 } else { 0.035 });
        a.c.border_base = t.card_edge;
        a.c.bg_base = theme::tint(k.c.bg_base, t.wash_from, if t.dark { 0.2 } else { 0.13 });
        a.c.border_strong = t.edge;
        a.c.text_base = t.accent;
        a
    })
}

/// A kit derived from `k` by `make`, built once per kit and `variant`.
fn derived(k: &'static Kit, variant: u8, make: impl FnOnce(&'static Kit) -> Kit) -> &'static Kit {
    static KITS: OnceLock<Mutex<HashMap<(usize, u8), &'static Kit>>> = OnceLock::new();
    let key = (theme::id(k), variant);
    if let Some(a) = KITS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return a;
    }
    // Built outside the lock: `segmented` builds `controls` first. Bounded: one per kit and variant.
    let a: &'static Kit = Box::leak(Box::new(make(k)));
    KITS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).entry(key).or_insert(a)
}

/// A theme's look in miniature, as wide as its parent and `h` tall: its window, a guide down
/// the left with the picked item in its accent, a row of cards (one in the accent), drawn with
/// the theme's own kit.
pub fn preview(t: &theme::Theme, dark: bool, h: f32) -> El {
    let k = theme::kit_for(&t.id, dark);
    let c = &k.c;
    let ink = Ink::of(k);
    let guide_w = 34.0;
    let line = |width: f32, color: Color| el().w(width).h(3.0).radius(1.5).fill(color);
    let guide = col()
        .w(guide_w)
        .h_full()
        .pt(8.0)
        .px(5.0)
        .gap(5.0)
        .fill(c.bg_deep)
        .child(row().w_full().h(6.0).radius(3.0).fill(ink.selected).child(el().w(3.0).h(6.0).radius(1.5).fill(ink.accent)))
        .child(line(guide_w - 14.0, k.alpha(c.text_strong, 0.3)))
        .child(line(guide_w - 18.0, k.alpha(c.text_strong, 0.2)));
    let tile = |lit: bool| {
        col()
            .grow(1.0)
            .gap(3.0)
            .child(el().w_full().h(((h - 26.0) * 0.6).max(8.0)).radius(3.0).fill(if lit { ink.fill } else { c.layer_02 }))
            .child(el().w_full().h(3.0).radius(1.5).fill(k.alpha(c.text_strong, 0.45)))
    };
    let page = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .padding(7.0)
        .gap(7.0)
        .fill(c.bg_base)
        .child(
            row()
                .w_full()
                .gap(2.0)
                .items_center()
                .child(el().w(18.0).h(4.0).radius(2.0).fill(c.text_strong))
                .child(el().w(8.0).h(4.0).radius(2.0).fill(ink.accent)),
        )
        .child(row().w_full().gap(5.0).child(tile(true)).child(tile(false)).child(tile(false)));
    row()
        .w_full()
        .h(h)
        .radius(radius::SMALL)
        .border(1.0, k.alpha(c.text_strong, 0.1))
        .clip_soft(0.0)
        .a11y_hidden()
        .child(guide)
        .child(page)
}
