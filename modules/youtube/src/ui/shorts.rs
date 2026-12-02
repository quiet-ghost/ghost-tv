//! Shorts: vertical (9:16) cards in a denser grid than videos', as YouTube's Shorts shelves.
//! Virtualized and memoized like the video grid, whose header and paging row it uses.

use super::{header, scroll_key};
use crate::{FeedView, window};
use ghost_ui::{surface, theme};
use media_core::Video;
use media_ui::card::{Cards, queue_button};
use media_ui::grid::{GAP, PAD, more_row, reflowing};
use rune::tok::TextStyle;
use rune::{Cx, El, GrowthSpec, Pixels, ScrollSpec, SurfaceFit, col, el, memo, row, text};
use rune_kit::Kit;
use std::borrow::Cow;
use ghost_kernel::Shell;

const ROW_GAP: f32 = 28.0;
const MIN_CARD: f32 = 180.0;
const MAX_COLS: usize = 7;
/// Decode width in points: the widest Short card.
const DECODE_PT: f32 = 300.0;

/// How many Shorts fit across `width`, and how wide each is.
pub fn columns(width: f32) -> (usize, f32) {
    let avail = (width - 2.0 * PAD).max(MIN_CARD);
    let count = (((avail + GAP) / (MIN_CARD + GAP)).floor() as usize).clamp(2, MAX_COLS);
    let card_w = ((avail - GAP * (count as f32 - 1.0)) / count as f32).floor();
    (count, card_w)
}

fn thumb_h(w: f32) -> f32 {
    (w * 16.0 / 9.0).round()
}

pub fn grid(feed: FeedView<'_>, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    let width = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    let (cols, card_w) = columns(width);
    let items = feed.videos.len();
    let tail = usize::from(feed.has_more());
    let estimate = thumb_h(card_w) + 10.0 + 40.0 + 20.0 + ROW_GAP;
    // Row 0 is the header: the section's title, or the channel's banner and tabs.
    col()
        .key(scroll_key(feed.page))
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec::default())
        .child(
            reflowing(col()).key("rows").w_full().pt(16.0).growth(GrowthSpec::default()).virtual_rows(
                1 + items.div_ceil(cols) + tail,
                estimate,
                move |s: &Shell, i| {
                    if i == 0 {
                        return Cow::Borrowed("header");
                    }
                    // By its place, as the video grid's rows.
                    match (window(s).feed)(s).is_some_and(|f| (i - 1) * cols < f.videos.len()) {
                        true => Cow::Owned(format!("short-row-{}", i - 1)),
                        false => Cow::Borrowed("more"),
                    }
                },
                move |s: &Shell, i| {
                    let w = window(s);
                    let Some(feed) = (w.feed)(s) else { return el() };
                    if i == 0 {
                        return header(s, feed, width, k).unwrap_or_else(el);
                    }
                    let start = (i - 1) * cols;
                    if start >= items {
                        return more_row(feed.paging, w.more, k);
                    }
                    let end = (start + cols).min(items);
                    let images = (w.images)(s);
                    reflowing(row().w_full().px(PAD).pb(ROW_GAP).gap(GAP).items_start()).children(feed.videos[start..end].iter().map(|v| {
                        // By URL, not video id: a Short's id may already have a 16:9 image on disk.
                        let px = images.and_then(|t| t.image(v.thumbnail_url.as_deref(), DECODE_PT));
                        memo(&v.video_id, (px.is_some(), card_w.to_bits(), theme::id(k)), || card(v, card_w, px, w.cards, k))
                    }))
                },
            ),
        )
}

/// A Short: its vertical thumbnail, then title and views, as YouTube's Shorts shelf shows them.
pub fn card(v: &Video, w: f32, px: Option<Pixels>, cards: Cards, k: &'static Kit) -> El {
    let video = v.clone();
    let hover_id = v.video_id.clone();
    let mut thumb = surface::thumb(col().key("thumb").w(w).h(thumb_h(w)).radius(ghost_ui::style::radius::THUMB).fill(k.c.layer_02), k);
    if let Some(px) = px {
        thumb = thumb.pixels_fit(&px, SurfaceFit::Fill);
    }
    col()
        .key(v.video_id.clone())
        .w(w)
        .gap(10.0)
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .on_press_tx(move |s: &mut Shell, tx| (cards.watch)(s, video.clone(), tx))
        .on_hover_change(move |s: &mut Shell, inside, tx| (cards.hover)(s, &hover_id, inside, tx))
        .child(surface::lifting(thumb.child(queue_button(v, cards, k)), [w, thumb_h(w)], ghost_ui::style::radius::THUMB, k))
        .child(
            // Clipped, as `grid::card`'s words: they wrap at the new width while the card springs.
            col()
                .w(w)
                .pr(4.0)
                .gap(4.0)
                .clip_fade(0.0, 0.0, 4.0, 0.0)
                .child(
                    text(v.title.clone())
                        .font(TextStyle { size: 14.0, weight: 600.0, line_height: 20.0, ..k.ty.body })
                        .color(k.c.text_strong)
                        .wrap()
                        .max_lines(2),
                )
                .child(text(v.metadata.clone()).font(k.ty.small).color(k.c.text_weak).truncate()),
        )
}

/// Placeholder Shorts while the first page loads, at the grid's real size.
pub fn skeleton(cx: &mut Cx<Shell>, k: &Kit) -> El {
    let width = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    let (count, card_w) = columns(width);
    let card = |i: usize| {
        col()
            .key(format!("sk{i}"))
            .w(card_w)
            .gap(10.0)
            .child(surface::thumb(el().w(card_w).h(thumb_h(card_w)).radius(ghost_ui::style::radius::THUMB).fill(k.c.layer_01), k))
            .child(el().w(card_w * 0.85).h(16.0).radius(4.0).fill(k.c.layer_01))
            .child(el().w(card_w * 0.4).h(12.0).radius(4.0).fill(k.c.layer_01))
    };
    col().key("skeleton").w_full().pt(16.0).child(row().w_full().px(PAD).gap(GAP).children((0..count).map(card)))
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn shorts_fit_five_or_six_across_a_desktop_window() {
        // 1440 wide less the open guide (232): YouTube shows five or six there.
        assert_eq!(columns(1208.0).0, 6);
        assert_eq!(columns(400.0).0, 2, "never fewer than two");
        assert_eq!(columns(6000.0).0, 7);
        let (n, w) = columns(1208.0);
        assert!(w * n as f32 + 16.0 * (n as f32 - 1.0) <= 1208.0 - 48.0);
    }
}
