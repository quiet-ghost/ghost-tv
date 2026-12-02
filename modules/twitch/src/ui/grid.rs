//! Twitch's grid of streams (Following, Live streams, a category, a channel's): responsive
//! columns, only on-screen rows built (`virtual_rows`), each card memoized by id and thumbnail
//! readiness, so scrolling commits nothing.

use crate::{FeedView, Page, window};
use ghost_kernel::Shell;
use ghost_ui::theme;
use media_core::{Channel, Paging, Platform, Video};
use media_ui::card::{card, channel_link};
use media_ui::grid::{Columns, GAP, PAD, ROW_GAP, columns, message, more_row, reflowing, skeleton};
use rune::tok::TextStyle;
use rune::{Cx, El, GrowthSpec, ScrollSpec, col, el, memo, row, text};
use rune_kit::Kit;
use std::borrow::Cow;

/// The channel's avatar left of a card's title, as YouTube's grid has it.
pub const CARD_AVATAR: f32 = 36.0;

/// The page of a feed of streams: loading, failed and empty pages keep their header.
pub fn page(s: &Shell, feed: FeedView<'_>, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    let body = match feed.paging {
        Paging::Loading { .. } => skeleton(cx, k),
        Paging::Failed(m) => message(&feed.page.title(), m, k),
        _ if feed.is_empty() => message(&feed.page.title(), "Nothing here yet.", k),
        _ => return grid(feed, cx, k),
    };
    // Loading, empty and failed pages keep the channel's header above them.
    let main_w = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    col().key("page-scroll").grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec::default()).child(header(s, feed, main_w, k)).child(body)
}

/// What sits above the streams: a category's or channel's header, else the page's title.
fn header(s: &Shell, feed: FeedView<'_>, main_w: f32, k: &'static Kit) -> El {
    match feed.page {
        Page::Category { .. } | Page::Streams { .. } | Page::Channel { .. } => super::pages::header(s, feed, main_w, k),
        _ => text(feed.page.title()).font(TextStyle { size: 20.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong).px(PAD).pt(8.0).pb(20.0),
    }
}

/// The avatar a card shows for its channel: a Twitch channel's from Helix, sized.
fn card_avatar(s: &Shell, v: &Video) -> Option<String> {
    match &v.platform {
        Platform::TwitchLive { login } => super::avatar_url(s, login, CARD_AVATAR),
        Platform::YouTube => v.channel_avatar.clone(),
    }
}

/// The key a page's scroll keeps its place under: a new page starts at the top.
pub fn scroll_key(page: &Page) -> String {
    format!("feed-scroll-{page:?}")
}

fn grid(feed: FeedView<'_>, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    let width = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    let Columns { count: cols, card_w } = columns(width);
    let items = feed.videos.len();
    let item_rows = items.div_ceil(cols);
    let tail = usize::from(feed.has_more());
    let thumb_h = (card_w * 9.0 / 16.0).round();
    let estimate = thumb_h + 12.0 + 42.0 + 44.0 + ROW_GAP;
    // On a channel's own page its name is the header, not a link on every card.
    let channel_page = match feed.page {
        Page::Channel { login } => Some(Channel::Twitch(login.clone())),
        _ => None,
    };
    col()
        .key(scroll_key(feed.page))
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec::default())
        .child(
            reflowing(col())
                .key("rows")
                .w_full()
                .pt(16.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    1 + item_rows + tail,
                    estimate,
                    move |s: &Shell, i| {
                        if i == 0 {
                            return Cow::Borrowed("header");
                        }
                        // By its place, not its cards or the columns: the guide gliding changes how
                        // many fit across, and a row keyed by those would leave as its cards come
                        // back in a new row below, gliding up. Same place, same row; its
                        // cards (memoized by id) move between rows in place.
                        match (window(s).feed)(s).is_some_and(|f| (i - 1) * cols < f.videos.len()) {
                            true => Cow::Owned(format!("row-{}", i - 1)),
                            false => Cow::Borrowed("more"),
                        }
                    },
                    move |s: &Shell, i| {
                        let w = window(s);
                        let Some(feed) = (w.feed)(s) else { return el() };
                        if i == 0 {
                            return header(s, feed, width, k);
                        }
                        let start = (i - 1) * cols;
                        if start >= items {
                            return more_row(feed.paging, w.more, k);
                        }
                        let end = (start + cols).min(items);
                        let images = (w.images)(s);
                        // The guide docking resizes the cards once, at the start of its glide (the app's `ui::browse`).
                        let row_el = reflowing(row().w_full().px(PAD).pb(ROW_GAP).gap(GAP).items_start());
                        row_el.children(feed.videos[start..end].iter().map(|v| {
                            let ready = images.is_some_and(|t| t.has(&v.video_id));
                            let link = v.channel().filter(|c| channel_page.as_ref() != Some(c)).is_some();
                            // A channel's own page names it in its header, not by an avatar on every card.
                            let avatar_url = channel_page.is_none().then(|| card_avatar(s, v));
                            let avatar_ready = images.is_some_and(|t| t.has_image(avatar_url.as_ref().and_then(Option::as_deref)));
                            let avatar_state = (avatar_url.as_ref().map(Option::is_some), avatar_ready);
                            memo(&v.video_id, (ready, card_w.to_bits(), link, avatar_state, theme::id(k)), || {
                                let px = images.and_then(|t| t.get(&v.video_id, v.thumbnail_url.as_deref()));
                                let avatar = avatar_url.as_ref().map(|url| {
                                    let avatar = media_ui::avatar::round(images, url.as_deref(), &v.author, CARD_AVATAR, k);
                                    channel_link(avatar.key("card-avatar"), v, link, w.cards)
                                });
                                card(v, card_w, px, link, avatar, w.cards, k)
                            })
                        }))
                    },
                ),
        )
}
