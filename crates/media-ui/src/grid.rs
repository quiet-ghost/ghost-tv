//! A grid of cards: responsive columns, only on-screen rows built (Rune's `virtual_rows`), rows keyed
//! by their place so cards move between them in place as the columns change.

use ghost_kernel::Shell;
use ghost_ui::{style, surface};
use media_core::Paging;
use rune::{Cx, El, Transition, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

pub const PAD: f32 = 24.0;
pub const GAP: f32 = 16.0;
pub const ROW_GAP: f32 = 40.0;
const MIN_CARD: f32 = 270.0;
const MAX_COLS: usize = 6;

pub struct Columns {
    pub count: usize,
    pub card_w: f32,
}

pub fn columns(width: f32) -> Columns {
    let avail = (width - 2.0 * PAD).max(MIN_CARD);
    let count = (((avail + GAP) / (MIN_CARD + GAP)).floor() as usize).clamp(1, MAX_COLS);
    let card_w = ((avail - GAP * (count as f32 - 1.0)) / count as f32).floor();
    Columns { count, card_w }
}

/// A grid's rows, or a row's cards, in a grid whose rows are keyed by their place. When
/// the page's width changes how many cards fit across, a card moves to another row and shows
/// there at once, and the last rows may no longer be needed: what leaves goes at once too,
/// rather than fading where it was beside the card's new place.
pub fn reflowing(e: El) -> El {
    e.child_exit(Transition::none())
}

/// A page's message in place of its cards: why there's nothing (yet), or what to do.
pub fn message(title: &str, detail: &str, k: &Kit) -> El {
    col()
        .w_full()
        .pt(96.0)
        .gap(8.0)
        .items_center()
        .child(text(title.to_owned()).font(rune::tok::TextStyle { size: 18.0, weight: 600.0, ..k.ty.body }).color(k.c.text_strong))
        .child(text(detail.to_owned()).font(k.ty.body).color(k.c.text_weak).wrap().max_w(520.0))
}

/// What the paging row does: ask for the next page (Retry, and while the row stays on screen),
/// and say whether it's on screen.
#[derive(Clone, Copy)]
pub struct More {
    pub load: fn(&mut Shell),
    pub visible: fn(&mut Shell, bool),
}

/// The row under the last cards: loading more, or why the next page failed and Retry.
pub fn more_row(paging: &Paging, more: More, k: &'static Kit) -> El {
    let body = match paging {
        Paging::MoreFailed { message, .. } => col()
            .gap(10.0)
            .items_center()
            .child(text(message.clone()).font(k.ty.small).color(k.c.text_weak).wrap().max_w(520.0))
            .child(Button::new("Retry").variant(ButtonVariant::Outline).on_press(move |s: &mut Shell| (more.load)(s)).build(k)),
        _ => col().child(text("Loading more…").font(k.ty.small).color(k.c.text_weak)),
    };
    row()
        .w_full()
        .py(24.0)
        .justify_center()
        .on_visible(move |s: &mut Shell, visible, _| {
            (more.visible)(s, visible);
            if visible {
                (more.load)(s);
            }
        })
        .child(body)
}

/// Placeholder cards while the first page loads, at the grid's real size.
pub fn skeleton(cx: &mut Cx<Shell>, k: &Kit) -> El {
    let width = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    let Columns { count, card_w } = columns(width);
    let h = (card_w * 9.0 / 16.0).round();
    let card = |i: usize| {
        col()
            .key(format!("sk{i}"))
            .w(card_w)
            .gap(12.0)
            .child(surface::thumb(el().w(card_w).h(h).radius(style::radius::THUMB).fill(k.c.layer_01), k))
            .child(el().w(card_w * 0.85).h(16.0).radius(4.0).fill(k.c.layer_01))
            .child(el().w(card_w * 0.5).h(12.0).radius(4.0).fill(k.c.layer_01))
    };
    col().key("skeleton").w_full().pt(16.0).gap(ROW_GAP).children((0..2).map(|r| {
        row().w_full().px(PAD).gap(GAP).children((0..count).map(move |c| card(r * count + c)))
    }))
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn columns_fill_the_width_between_one_and_six() {
        let c = columns(1400.0);
        assert_eq!(c.count, 4);
        assert!(c.card_w >= 270.0);
        assert_eq!(columns(500.0).count, 1);
        assert_eq!(columns(5000.0).count, 6);
        let w = 1400.0 - 48.0;
        assert!((c.card_w * 4.0 + 16.0 * 3.0) <= w);
    }
}
