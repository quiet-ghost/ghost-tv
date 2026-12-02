//! YouTube's browse page: the grid of a feed's videos (or a channel's playlists), Shorts as
//! vertical cards, a channel's header, and what shows before a feed (signed out, loading).

mod channel;
mod shorts;

use crate::protocol::{Playlist, Section};
use crate::{Account, FeedView, Page, state, window};
use ghost_kernel::Shell;
use ghost_ui::theme::{self, Ink};
use ghost_ui::{icons, style, surface};
use media_core::Channel;
use media_ui::card::{card, channel_link, title_style};
use media_ui::grid::{Columns, GAP, PAD, ROW_GAP, columns, message, more_row, reflowing, skeleton};
use rune::tok::TextStyle;
use rune::{Cx, El, GrowthSpec, Pixels, ScrollSpec, SurfaceFit, col, el, memo, row, text};
use rune_kit::{Button, ButtonVariant, Kit};
use std::borrow::Cow;

/// The channel's avatar left of a card's title, as YouTube's grid has it.
const CARD_AVATAR: f32 = 36.0;

/// The page (`youtube.browse`): the feed on screen, or what shows before one.
pub fn page(s: &Shell, cx: &mut Cx<Shell>) -> El {
    let k = (window(s).kit)(s, cx);
    match (window(s).feed)(s) {
        Some(feed) => feed_page(s, feed, cx, k),
        None => empty(s, cx, k),
    }
}

/// Before any feed: signed out, the way to start; otherwise its loading cards.
pub fn empty(s: &Shell, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    match &state(s).account {
        Account::SignedOut { .. } => message("Try searching to get started", "Sign in to see your home feed, subscriptions, history and playlists.", k),
        _ => skeleton(cx, k),
    }
}

fn feed_page(s: &Shell, feed: FeedView<'_>, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    let body = match feed.paging {
        media_core::Paging::Loading { .. } if feed.page.is_shorts() => shorts::skeleton(cx, k),
        media_core::Paging::Loading { .. } => skeleton(cx, k),
        media_core::Paging::Failed(m) => message(&feed.page.title(), m, k),
        _ if feed.is_empty() => message(&feed.page.title(), "Nothing here yet.", k),
        _ if feed.page.is_shorts() && feed.playlists.is_empty() => return shorts::grid(feed, cx, k),
        _ => return grid(feed, cx, k),
    };
    // Loading, empty and failed pages keep the channel's header above them.
    let main_w = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    match header(s, feed, main_w, k) {
        Some(h) => col().key("page-scroll").grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec::default()).child(h).child(body),
        None => body,
    }
}

/// What sits above the cards: a channel's banner, name and tabs; a search's or playlist's title;
/// nothing on Home.
fn header(s: &Shell, feed: FeedView<'_>, main_w: f32, k: &'static Kit) -> Option<El> {
    match feed.page {
        Page::Section(Section::Home) => None,
        Page::Channel { tab, sort, .. } => Some(channel::header(s, feed, *tab, *sort, main_w, k)),
        page => Some(text(page.title()).font(TextStyle { size: 20.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong).px(PAD).pt(8.0).pb(20.0)),
    }
}

/// The key a page's scroll keeps its place under: a new page starts at the top.
fn scroll_key(page: &Page) -> String {
    format!("feed-scroll-{page:?}")
}

fn grid(feed: FeedView<'_>, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    let width = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    let Columns { count: cols, card_w } = columns(width);
    let playlists = !feed.playlists.is_empty();
    let items = if playlists { feed.playlists.len() } else { feed.videos.len() };
    let item_rows = items.div_ceil(cols);
    let tail = usize::from(feed.has_more());
    let thumb_h = (card_w * 9.0 / 16.0).round();
    let estimate = thumb_h + 12.0 + 42.0 + 44.0 + ROW_GAP;
    let head = usize::from(!matches!(feed.page, Page::Section(Section::Home)));
    // On a channel's own page its name is the header, not a link on every card.
    let channel_page = match feed.page {
        Page::Channel { channel_id, .. } => Some(Channel::YouTube(channel_id.clone())),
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
                    head + item_rows + tail,
                    estimate,
                    move |s: &Shell, i| {
                        if head == 1 && i == 0 {
                            return Cow::Borrowed("header");
                        }
                        // By its place, not its cards or the columns: the guide gliding changes how
                        // many fit across, and a row keyed by those would leave as its cards come
                        // back in a new row below, gliding up. Same place, same row; its
                        // cards (memoized by id) move between rows in place.
                        match (window(s).feed)(s).is_some_and(|f| (i - head) * cols < if playlists { f.playlists.len() } else { f.videos.len() }) {
                            true => Cow::Owned(format!("row-{}", i - head)),
                            false => Cow::Borrowed("more"),
                        }
                    },
                    move |s: &Shell, i| {
                        let w = window(s);
                        let Some(feed) = (w.feed)(s) else { return el() };
                        if head == 1 && i == 0 {
                            return header(s, feed, width, k).unwrap_or_else(el);
                        }
                        let start = (i - head) * cols;
                        if start >= items {
                            return more_row(feed.paging, w.more, k);
                        }
                        let end = (start + cols).min(items);
                        let images = (w.images)(s);
                        // The guide docking resizes the cards once, at the start of its glide.
                        let row_el = reflowing(row().w_full().px(PAD).pb(ROW_GAP).gap(GAP).items_start());
                        if playlists {
                            return row_el.children(feed.playlists[start..end].iter().map(|p| {
                                let ready = images.is_some_and(|t| t.has(&p.playlist_id));
                                memo(&p.playlist_id, (ready, card_w.to_bits(), theme::id(k)), || {
                                    let px = images.and_then(|t| t.get(&p.playlist_id, p.thumbnail_url.as_deref()));
                                    playlist_card(p, card_w, px, k)
                                })
                            }));
                        }
                        row_el.children(feed.videos[start..end].iter().map(|v| {
                            let ready = images.is_some_and(|t| t.has(&v.video_id));
                            let link = v.channel().filter(|c| channel_page.as_ref() != Some(c)).is_some();
                            // A channel's own page names it in its header, not by an avatar on every card.
                            let avatar_url = channel_page.is_none().then(|| v.channel_avatar.clone());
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

/// A playlist (a channel's Playlists tab): its first video's thumbnail with a playlist mark.
fn playlist_card(p: &Playlist, w: f32, px: Option<Pixels>, k: &'static Kit) -> El {
    let h = (w * 9.0 / 16.0).round();
    let (id, title) = (p.playlist_id.clone(), p.title.clone());
    let mut thumb = surface::thumb(col().key("thumb").w(w).h(h).radius(style::radius::THUMB).fill(k.c.layer_02), k)
        .justify_end()
        .items_end()
        .padding(8.0);
    if let Some(px) = px {
        thumb = thumb.pixels_fit(&px, SurfaceFit::Fill);
    }
    thumb = thumb.child(
        row()
            .px(6.0)
            .py(2.0)
            .gap(4.0)
            .radius(5.0)
            .items_center()
            .fill(Ink::of(k).badge)
            .child(rune::icon(&ghost_ui::icons::QUEUE, 12.0).color(rune::Color::WHITE))
            .child(text("Playlist").font(TextStyle { size: 12.0, weight: 600.0, ..k.ty.small }).color(rune::Color::WHITE)),
    );
    col()
        .key(p.playlist_id.clone())
        .w(w)
        .gap(12.0)
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .on_press_tx(move |s: &mut Shell, tx| {
            tx.blur();
            (window(s).open)(s, Page::Playlist { playlist_id: id.clone(), title: title.clone() });
        })
        .child(surface::lifting(thumb, [w, h], style::radius::THUMB, k))
        .child(
            col()
                .w(w)
                .pr(8.0)
                .gap(4.0)
                .child(text(p.title.clone()).font(title_style(k)).color(k.c.text_strong).wrap().max_lines(2))
                .child(text(p.metadata.clone()).font(k.ty.small).color(k.c.text_weak).truncate()),
        )
}

/// YouTube's button while it isn't signed in: Sign in, or how signing in is going.
pub fn account_button(s: &Shell, k: &'static Kit) -> El {
    match &state(s).account {
        Account::SigningIn { .. } | Account::Importing { .. } => {
            Button::new("Cancel sign-in").variant(ButtonVariant::Outline).on_press(|s: &mut Shell| (window(s).cancel_sign_in)(s)).build(k)
        }
        Account::Connecting { .. } | Account::Restoring { .. } => Button::new("Signing in…").variant(ButtonVariant::Loading).build(k),
        Account::SignedIn { .. } | Account::SignedOut { .. } => {
            // The one call to action: its icon, ring and label in the accent.
            let accent = Ink::of(k).accent;
            Button::new("Sign in")
                .icon(&icons::USER)
                .variant(ButtonVariant::Outline)
                .label_with(move |font, _| text("Sign in").font(font).color(accent))
                .on_press(|s: &mut Shell| (window(s).connect)(s))
                .build(theme::accented(k))
                .key("sign-in")
        }
    }
}
