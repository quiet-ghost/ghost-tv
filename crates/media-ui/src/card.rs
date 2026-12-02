//! A video's card, as the grids show it: thumbnail (duration badge, Add to queue on hover), then
//! the channel's avatar beside the title, channel and facts.

use ghost_kernel::Shell;
use ghost_ui::theme::Ink;
use ghost_ui::{style, surface};
use media_core::{Channel, Video};
use rune::tok::TextStyle;
use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::Kit;

/// What a card does when pressed, hovered, queued or its channel opened: the owner's handlers.
#[derive(Clone, Copy)]
pub struct Cards {
    pub watch: fn(&mut Shell, Video, &mut Tx),
    /// The pointer entered (`true`) or left the card. Runs without a view commit (`Tx::live_only`).
    pub hover: fn(&mut Shell, &str, bool, &mut Tx),
    pub enqueue: fn(&mut Shell, Video),
    pub open_channel: fn(&mut Shell, &Channel),
}

pub fn title_style(k: &Kit) -> TextStyle {
    TextStyle { size: 15.0, weight: 600.0, line_height: 21.0, ..k.ty.body }
}

/// A video's card: the thumbnail, and under it the channel's `avatar` (when the page shows
/// them) beside the title, channel and facts.
pub fn card(v: &Video, w: f32, px: Option<Pixels>, channel_link: bool, avatar: Option<El>, cards: Cards, k: &'static Kit) -> El {
    let h = (w * 9.0 / 16.0).round();
    let video = v.clone();
    let hover_id = v.video_id.clone();
    let mut thumb = surface::thumb(col().key("thumb").w(w).h(h).radius(style::radius::THUMB).fill(k.c.layer_02), k)
        .justify_end()
        .items_end()
        .padding(8.0);
    if let Some(px) = px {
        thumb = thumb.pixels_fit(&px, SurfaceFit::Fill);
    }
    if !v.duration.is_empty() {
        thumb = thumb.child(badge(&v.duration, v.is_live(), k));
    }
    thumb = thumb.child(queue_button(v, cards, k));
    // Clipped, fading over its right padding.
    let words = col()
        .pr(8.0)
        .gap(4.0)
        .clip_fade(0.0, 0.0, 8.0, 0.0)
        .child(text(v.title.clone()).font(title_style(k)).color(k.c.text_strong).wrap().max_lines(2))
        .child(author_line(v, channel_link, cards, k))
        .child(text(v.metadata.clone()).font(k.ty.small).color(k.c.text_weak).truncate());
    col()
        .key(v.video_id.clone())
        .w(w)
        .gap(12.0)
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .on_press_tx(move |s: &mut Shell, tx| (cards.watch)(s, video.clone(), tx))
        .on_hover_change(move |s: &mut Shell, inside, tx| (cards.hover)(s, &hover_id, inside, tx))
        .child(surface::lifting(thumb, [w, h], style::radius::THUMB, k))
        .child(match avatar {
            Some(avatar) => row().w(w).gap(12.0).items_start().child(avatar).child(words.grow(1.0).min_w(0.0)),
            None => words.w(w),
        })
}

/// `el` as a link to `v`'s channel, when `link` and the feed names the channel.
pub fn channel_link(el: El, v: &Video, link: bool, cards: Cards) -> El {
    match v.channel().filter(|_| link) {
        Some(channel) => el.cursor(rune::Cursor::Pointer).on_press_tx(move |s: &mut Shell, tx| {
            tx.blur();
            (cards.open_channel)(s, &channel);
        }),
        None => el,
    }
}

/// The channel's name under a card: a link to the channel when the feed names it.
fn author_line(v: &Video, link: bool, cards: Cards, k: &Kit) -> El {
    if v.author.is_empty() {
        return el();
    }
    let name = text(v.author.clone()).font(k.ty.small).color(k.c.text_weak).truncate();
    match v.channel().filter(|_| link) {
        Some(channel) => row()
            .key("author")
            .hover_group()
            .child(name.group_color(Ink::of(k).accent))
            .cursor(rune::Cursor::Pointer)
            .role("link")
            .label(format!("Open {}", v.author))
            .on_press_tx(move |s: &mut Shell, tx| {
                tx.blur();
                (cards.open_channel)(s, &channel);
            }),
        None => name,
    }
}

/// "Add to queue", over the thumbnail's corner while the card is hovered (Rune paints the
/// reveal: no state, no commit).
pub fn queue_button(v: &Video, cards: Cards, k: &Kit) -> El {
    let video = v.clone();
    row()
        .key(format!("queue-add-{}", v.video_id))
        .role("button")
        .label("Add to queue")
        .help("Add to queue")
        .pin(None, Some(8.0), Some(8.0), None)
        .size(32.0, 32.0)
        .radius(style::radius::CONTROL)
        .center()
        .fill(rune::Color::BLACK.alpha(0.72))
        .hover_fill(Ink::of(k).fill)
        .group_opacity(0.0, 1.0)
        .on_press(move |s: &mut Shell| (cards.enqueue)(s, video.clone()))
        .child(rune::icon(&ghost_ui::icons::QUEUE_ADD, 18.0).color(rune::Color::WHITE))
}

fn badge(duration: &str, live: bool, k: &Kit) -> El {
    let tint = Ink::of(k);
    let fill = if live { tint.live } else { tint.badge };
    row()
        .px(5.0)
        .py(2.0)
        .radius(5.0)
        .fill(fill)
        .child(text(duration.to_owned()).font(TextStyle { size: 12.0, weight: 600.0, ..k.ty.small }).color(rune::Color::WHITE))
}
