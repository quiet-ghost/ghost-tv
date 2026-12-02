//! Twitch's browse pages beyond Following: Browse (top categories as box-art cards), a
//! category's and Twitch's top live streams (the video grid, under a header with language
//! chips), the channels the account follows (live and offline), search results (channels, live
//! first, then categories), and a channel's page header. Every list is virtual rows, paged as
//! the "more" row comes into view, as the video grid is.

use crate::{FeedView, Page, state, window};
use ghost_images::Images;
use ghost_kernel::Shell;
use ghost_ui::theme::{self, Ink};
use ghost_ui::{style, surface};
use media_core::Paging;
use media_ui::grid::{self, GAP, PAD};
use rune::tok::TextStyle;
use rune::{Cx, El, GrowthSpec, ScrollSpec, SurfaceFit, col, el, memo, row, text};
use rune_kit::{Button, ButtonVariant, Kit};
use std::borrow::Cow;
use twitch_core::helix::{self, Category, ChannelEntry, ChannelProfile, Relation};

/// Box-art cards: at least this wide, at most this many a row; 3:4, as Twitch's.
const MIN_ART: f32 = 150.0;
const MAX_ART_COLS: usize = 10;
/// Channel tiles (Channels, search): at least this wide.
const MIN_TILE: f32 = 250.0;
const MAX_TILE_COLS: usize = 6;
const TILE_AVATAR: f32 = 48.0;
const ROW_GAP: f32 = 28.0;
/// A channel page's avatar and the art in a category's header.
const PAGE_AVATAR: f32 = 96.0;
const HEAD_ART: [f32; 2] = [90.0, 120.0];
/// The offline image as a banner, as YouTube's: about 6.2 : 1, at most this tall.
const BANNER_RATIO: f32 = 6.2;
const BANNER_MAX_H: f32 = 200.0;

fn images(s: &Shell) -> Option<&Images> {
    (window(s).images)(s)
}

fn columns(width: f32, min: f32, max: usize) -> (usize, f32) {
    let avail = (width - 2.0 * PAD).max(min);
    let count = (((avail + GAP) / (min + GAP)).floor() as usize).clamp(1, max);
    (count, ((avail - GAP * (count as f32 - 1.0)) / count as f32).floor())
}

fn heading_style(k: &Kit) -> TextStyle {
    TextStyle { size: 20.0, weight: 650.0, ..k.ty.body }
}

fn page_title(words: String, k: &Kit) -> El {
    text(words).font(heading_style(k)).color(k.c.text_strong).px(PAD).pt(8.0).pb(20.0)
}

/// One row of a sectioned page.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Title,
    Label(&'static str),
    /// Channel tiles `start..end` of the page's channels (live first).
    Channels(usize, usize),
    /// Category cards `start..end`.
    Categories(usize, usize),
    More,
}

/// The page's channels, live ones first (most viewers first), the rest in Twitch's order.
fn ordered(channels: &[ChannelEntry]) -> Vec<&ChannelEntry> {
    let mut out: Vec<&ChannelEntry> = channels.iter().collect();
    out.sort_by_key(|c| match &c.live {
        Some(on) => (0, std::cmp::Reverse(on.viewers.unwrap_or(0))),
        None => (1, std::cmp::Reverse(0)),
    });
    out
}

/// The rows of a Browse, Channels or search page at `tile_cols` and `art_cols` a row.
fn lines(feed: FeedView<'_>, tile_cols: usize, art_cols: usize) -> Vec<Line> {
    let mut out = vec![Line::Title];
    let (channels, categories) = (feed.listing.channels.len(), feed.listing.categories.len());
    let search = matches!(feed.page, Page::Search(_));
    if channels > 0 {
        if search {
            out.push(Line::Label("Channels"));
        }
        out.extend((0..channels).step_by(tile_cols).map(|i| Line::Channels(i, (i + tile_cols).min(channels))));
    }
    if categories > 0 {
        if search {
            out.push(Line::Label("Categories"));
        }
        out.extend((0..categories).step_by(art_cols).map(|i| Line::Categories(i, (i + art_cols).min(categories))));
    }
    if feed.has_more() {
        out.push(Line::More);
    }
    out
}

/// Browse, Channels and search results.
pub fn listing(feed: FeedView<'_>, cx: &mut Cx<Shell>, k: &'static Kit) -> El {
    let width = cx.layout_size("main").map_or(1200.0, |[w, _]| w);
    let (tile_cols, tile_w) = columns(width, MIN_TILE, MAX_TILE_COLS);
    let (art_cols, art_w) = columns(width, MIN_ART, MAX_ART_COLS);
    let count = lines(feed, tile_cols, art_cols).len();
    let estimate = (art_w * 4.0 / 3.0 + 40.0 + ROW_GAP).max(TILE_AVATAR + ROW_GAP);
    col().key(super::grid::scroll_key(feed.page)).grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec::default()).child(
        grid::reflowing(col()).key("rows").w_full().pt(16.0).growth(GrowthSpec::default()).virtual_rows(
            count,
            estimate,
            move |s: &Shell, i| {
                let Some(feed) = (window(s).feed)(s) else { return Cow::Borrowed("none") };
                match lines(feed, tile_cols, art_cols).get(i) {
                    Some(Line::Title) => Cow::Borrowed("title"),
                    Some(Line::Label(l)) => Cow::Owned(format!("label-{l}")),
                    // By their place in the section, as the video grid's rows (`grid.rs`).
                    Some(Line::Channels(a, _)) => Cow::Owned(format!("ch-{}", a / tile_cols)),
                    Some(Line::Categories(a, _)) => Cow::Owned(format!("cat-{}", a / art_cols)),
                    Some(Line::More) | None => Cow::Borrowed("more"),
                }
            },
            move |s: &Shell, i| {
                let Some(feed) = (window(s).feed)(s) else { return el() };
                let Some(line) = lines(feed, tile_cols, art_cols).get(i).cloned() else { return el() };
                let row_el = || grid::reflowing(row().w_full().px(PAD).pb(ROW_GAP).gap(GAP).items_start());
                match line {
                    Line::Title => page_title(feed.page.title(), k),
                    Line::Label(words) => text(words).font(TextStyle { size: 16.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong).px(PAD).pb(14.0),
                    Line::Channels(a, b) => row_el().children(ordered(&feed.listing.channels)[a..b].iter().map(|c| channel_tile(s, c, tile_w, k))),
                    Line::Categories(a, b) => row_el().children(feed.listing.categories[a..b].iter().map(|c| category_card(s, c, art_w, k))),
                    Line::More => grid::more_row(feed.paging, window(s).more, k),
                }
            },
        ),
    )
}

/// Box art at the pixels it's drawn at (its URL asks Twitch for that size).
fn art_url(s: &Shell, c: &Category, w: f32) -> String {
    let scale = images(s).map_or(2.0, Images::scale);
    // Twitch serves any size; round up to a 3:4 step of 30 px so nearby widths share a fetch.
    let px = ((w * scale / 30.0).ceil() * 30.0) as u32;
    c.art(px, px * 4 / 3)
}

/// A category: its box art, its name under it. Opens its live streams.
pub fn category_card(s: &Shell, c: &Category, w: f32, k: &'static Kit) -> El {
    let url = art_url(s, c, w);
    let ready = images(s).is_some_and(|t| t.has_image(Some(&url)));
    memo(format!("cat-{}", c.id), (ready, w.to_bits(), theme::id(k)), || {
        let h = (w * 4.0 / 3.0).round();
        let mut art = surface::thumb(el().key("art").w(w).h(h).radius(style::radius::THUMB).fill(k.c.layer_02), k);
        if let Some(px) = images(s).and_then(|t| t.image(Some(&url), w)) {
            art = art.pixels_fit(&px, SurfaceFit::Fill);
        }
        let (id, name) = (c.id.clone(), c.name.clone());
        col()
            .key(format!("cat-{}", c.id))
            .role("link")
            .label(c.name.clone())
            .w(w)
            .gap(8.0)
            .cursor(rune::Cursor::Pointer)
            .hover_group()
            .on_press_tx(move |s: &mut Shell, tx| {
                tx.blur();
                crate::open_category(s, &id, &name);
            })
            .child(surface::lifting(art, [w, h], style::radius::THUMB, k))
            .child(text(c.name.clone()).font(TextStyle { size: 14.0, weight: 600.0, line_height: 19.0, ..k.ty.body }).color(k.c.text_strong).group_color(Ink::of(k).accent).wrap().max_lines(2))
    })
}

/// A channel: avatar, name, and live (title, category, viewers) or offline. Opens its page.
fn channel_tile(s: &Shell, c: &ChannelEntry, w: f32, k: &'static Kit) -> El {
    let url = super::avatar_url(s, &c.login, TILE_AVATAR);
    let ready = images(s).is_some_and(|t| t.has_image(url.as_deref()));
    let live = c.live.as_ref().map(|l| (l.viewers, l.title.clone(), l.game.clone()));
    memo(format!("chan-{}", c.login), (ready, url.is_some(), live, w.to_bits(), theme::id(k)), || {
        let tint = Ink::of(k);
        let avatar = media_ui::avatar::round(images(s), url.as_deref(), &c.name, TILE_AVATAR, k);
        // A live channel's avatar is ringed in the live red, as Twitch's.
        let avatar = match &c.live {
            Some(_) => el().size(TILE_AVATAR + 6.0, TILE_AVATAR + 6.0).radius((TILE_AVATAR + 6.0) / 2.0).border(2.0, tint.live).center().child(avatar),
            None => el().size(TILE_AVATAR + 6.0, TILE_AVATAR + 6.0).center().child(avatar),
        };
        let mut words = col().grow(1.0).min_w(0.0).gap(3.0).child(text(c.name.clone()).font(TextStyle { size: 15.0, weight: 600.0, ..k.ty.body }).color(k.c.text_strong).group_color(tint.accent).truncate());
        words = match &c.live {
            Some(on) => {
                let mut facts = vec!["Live".to_owned()];
                facts.extend(on.viewers.map(|v| format!("{} viewers", helix::compact(v))));
                if !on.game.is_empty() {
                    facts.push(on.game.clone());
                }
                words
                    .child(
                        row()
                            .gap(6.0)
                            .items_center()
                            .child(el().size(7.0, 7.0).radius(3.5).fill(tint.live_dot))
                            .child(text(facts.join(" · ")).font(k.ty.small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0)),
                    )
                    .child(text(on.title.clone()).font(k.ty.small).color(k.c.text_weak).truncate())
            }
            None => words.child(text("Offline").font(k.ty.small).color(k.c.text_weak)),
        };
        let login = c.login.clone();
        row()
            .key(format!("chan-{}", c.login))
            .role("link")
            .label(format!("Open {}", c.name))
            .w(w)
            .padding(8.0)
            .gap(12.0)
            .items_center()
            .radius(style::radius::TILE)
            .cursor(rune::Cursor::Pointer)
            .hover(k.c.surface_hover)
            .hover_group()
            .on_press_tx(move |s: &mut Shell, tx| {
                tx.blur();
                crate::open_channel(s, &login);
            })
            .child(avatar)
            .child(words)
    })
}

/// "All" and the languages, the page's picked.
fn language_chips(s: &Shell, current: Option<&str>, k: &Kit) -> El {
    let tint = Ink::of(k);
    let chip = |key: String, label: String, lang: Option<String>, selected: bool| {
        row()
            .key(key)
            .role("radio")
            .label(label.clone())
            .checked(selected)
            .focusable(true)
            .px(12.0)
            .h(30.0)
            .items_center()
            .radius(style::control(30.0))
            .cursor(rune::Cursor::Pointer)
            .fill(if selected { tint.fill } else { k.c.layer_02 })
            .hover_fill(if selected { tint.fill } else { k.c.layer_03 })
            .on_press(move |s: &mut Shell| crate::set_language(s, lang.clone()))
            .child(text(label).font(k.ty.ui_medium).color(if selected { tint.on_fill } else { k.c.text_strong }))
    };
    let mut chips = row().key("language-chips").gap(8.0).flex_wrap().child(chip("lang-all".into(), "All languages".into(), None, current.is_none()));
    for (code, name) in crate::lang::chip_languages(state(s).own_language.as_deref()) {
        let selected = current == Some(code.as_str());
        chips = chips.child(chip(format!("lang-{code}"), name, Some(code), selected));
    }
    chips
}

/// The header of Streams, a category and a channel page.
pub fn header(s: &Shell, feed: FeedView<'_>, main_w: f32, k: &'static Kit) -> El {
    match feed.page {
        Page::Streams { language } => col()
            .key("twitch-header")
            .w_full()
            .px(PAD)
            .pt(8.0)
            .pb(20.0)
            .gap(14.0)
            .child(text("Live streams").font(heading_style(k)).color(k.c.text_strong))
            .child(language_chips(s, language.as_deref(), k)),
        Page::Category { id, name, language } => {
            let art = Category { id: id.clone(), name: name.clone(), box_art_url: String::new() };
            let url = art_url(s, &art, HEAD_ART[0]);
            let mut boxed = surface::thumb(el().key("category-art").size(HEAD_ART[0], HEAD_ART[1]).radius(style::radius::TILE).fill(k.c.layer_02), k);
            if let Some(px) = images(s).and_then(|t| t.image(Some(&url), HEAD_ART[0])) {
                boxed = boxed.pixels_fit(&px, SurfaceFit::Fill);
            }
            let count = match feed.paging {
                Paging::Loading { .. } => String::new(),
                _ if feed.has_more() => format!("{}+ live channels, most watched first", feed.videos.len()),
                _ => format!("{} live {}", feed.videos.len(), if feed.videos.len() == 1 { "channel" } else { "channels" }),
            };
            col()
                .key("twitch-header")
                .w_full()
                .px(PAD)
                .pt(8.0)
                .pb(20.0)
                .gap(16.0)
                .child(
                    row().gap(20.0).items_end().child(boxed).child(
                        col()
                            .gap(6.0)
                            .min_w(0.0)
                            .child(text(name.clone()).font(TextStyle { size: 30.0, weight: 700.0, line_height: 36.0, ..k.ty.body }).color(k.c.text_strong).truncate())
                            .child(text(count).font(k.ty.body).color(k.c.text_weak)),
                    ),
                )
                .child(language_chips(s, language.as_deref(), k))
        }
        Page::Channel { login } => channel_header(s, feed, login, main_w, k),
        _ => page_title(feed.page.title(), k),
    }
}

fn channel_header(s: &Shell, feed: FeedView<'_>, login: &str, main_w: f32, k: &'static Kit) -> El {
    let mut head = col().key("channel-header").w_full().px(PAD).pt(8.0).pb(8.0).gap(18.0);
    let Some(p) = feed.listing.profile.as_deref() else {
        // Loading (or failed: the page's message follows): the name it was opened by.
        return head.child(
            row()
                .gap(20.0)
                .items_center()
                .child(el().size(PAGE_AVATAR, PAGE_AVATAR).radius(PAGE_AVATAR / 2.0).fill(k.c.layer_01))
                .child(text(login.to_owned()).font(TextStyle { size: 30.0, weight: 700.0, line_height: 36.0, ..k.ty.body }).color(k.c.text_strong)),
        );
    };
    let width = main_w - 2.0 * PAD;
    if !p.user.offline_image_url.is_empty() {
        let h = (width / BANNER_RATIO).min(BANNER_MAX_H).round();
        let mut banner = surface::thumb(el().key("banner").w_full().h(h).radius(style::radius::CARD).fill(k.c.layer_02), k);
        if let Some(px) = images(s).and_then(|t| t.image(Some(&p.user.offline_image_url), width.min(1600.0))) {
            banner = banner.pixels_fit(&px, SurfaceFit::Fill);
        }
        head = head.child(banner);
    }
    let scale = images(s).map_or(2.0, Images::scale);
    let avatar_url = (!p.user.profile_image_url.is_empty()).then(|| helix::avatar_sized(&p.user.profile_image_url, PAGE_AVATAR * scale));
    let tint = Ink::of(k);
    let avatar = media_ui::avatar::round(images(s), avatar_url.as_deref(), p.name(), PAGE_AVATAR, k).key("channel-avatar");
    let avatar = match &p.live {
        Some(_) => el().size(PAGE_AVATAR + 8.0, PAGE_AVATAR + 8.0).radius((PAGE_AVATAR + 8.0) / 2.0).border(3.0, tint.live).center().child(avatar),
        None => avatar,
    };
    let mut facts: Vec<String> = Vec::new();
    if let Some(n) = p.followers {
        facts.push(format!("{} {}", helix::compact(n), if n == 1 { "follower" } else { "followers" }));
    }
    match p.user.broadcaster_type.as_str() {
        "partner" => facts.push("Partner".into()),
        "affiliate" => facts.push("Affiliate".into()),
        _ => {}
    }
    let mut name_row = row().gap(12.0).items_center().child(
        text(p.name().to_owned()).font(TextStyle { size: 30.0, weight: 700.0, line_height: 36.0, ..k.ty.body }).color(k.c.text_strong).truncate().shrink().min_w(0.0),
    );
    if let Some(live) = &p.live {
        name_row = name_row.child(
            row()
                .px(6.0)
                .py(2.0)
                .radius(style::radius::CHIP)
                .fill(tint.live)
                .child(text("LIVE").font(TextStyle { size: 12.0, weight: 650.0, ..k.ty.small }).color(rune::Color::WHITE)),
        );
        facts.push(format!("{} watching", helix::compact(live.viewer_count)));
    }
    let mut about = col().grow(1.0).min_w(0.0).gap(6.0).child(name_row).child(text(facts.join(" · ")).font(k.ty.body).color(k.c.text_weak).truncate());
    if !p.user.description.is_empty() {
        about = about.child(text(p.user.description.clone()).font(k.ty.body).color(k.c.text_base).wrap().max_lines(2).max_w(760.0));
    }
    head = head.child(row().w_full().gap(20.0).items_center().child(avatar).child(about).child(actions(p, k)));
    // What it streams (now, or last): the title, and the category as a link.
    let status = if p.live.is_some() { "Live now" } else { "Offline" };
    let mut now = row().key("channel-status").gap(10.0).items_center().child(text(status).font(TextStyle { size: 16.0, weight: 650.0, ..k.ty.body }).color(k.c.text_strong));
    if p.live.is_none() && !p.title.is_empty() {
        now = now.child(text(format!("Last streamed: {}", p.title)).font(k.ty.body).color(k.c.text_weak).truncate().shrink().min_w(0.0));
    }
    if !p.game.is_empty() && !p.game_id.is_empty() {
        let (id, name) = (p.game_id.clone(), p.game.clone());
        now = now.child(
            row()
                .key("channel-category")
                .role("link")
                .label(format!("Open {}", p.game))
                .px(10.0)
                .h(28.0)
                .items_center()
                .radius(style::control(28.0))
                .fill(k.c.layer_02)
                .hover_fill(k.c.layer_03)
                .cursor(rune::Cursor::Pointer)
                .on_press_tx(move |s: &mut Shell, tx| {
                    tx.blur();
                    crate::open_category(s, &id, &name);
                })
                .child(text(p.game.clone()).font(k.ty.ui_medium).color(tint.accent)),
        );
    }
    head = head.child(el().w_full().h(1.0).fill(k.c.border_weak)).child(now);
    if p.live.is_none() {
        // Streamlink waits for the stream to start, and plays it then.
        let video = twitch_core::channel_video(&p.user.login);
        head = head.child(row().child(
            Button::new("Wait for the stream")
                .icon(&ghost_ui::icons::PLAY)
                .variant(ButtonVariant::Outline)
                .help("Plays as soon as the channel goes live")
                .on_press_tx(move |s: &mut Shell, tx| (window(s).cards.watch)(s, video.clone(), tx))
                .build(k)
                .key("channel-wait"),
        ));
    }
    head
}

/// Follow and Subscribe: Helix can only read them, so they open the channel on twitch.tv.
fn actions(p: &ChannelProfile, k: &'static Kit) -> El {
    let login = p.user.login.clone();
    let follow = match &p.following {
        Relation::Yes(_) => Button::new("Following").variant(ButtonVariant::Neutral),
        Relation::No => Button::new("Follow").variant(ButtonVariant::Submit),
        Relation::Unknown => Button::new("Follow").variant(ButtonVariant::Outline),
    };
    let sub = match &p.subscription {
        Relation::Yes(tier) => Button::new(format!("Subscribed · {tier}")).variant(ButtonVariant::Neutral),
        Relation::No | Relation::Unknown => Button::new("Subscribe").variant(ButtonVariant::Outline),
    };
    let channel_url = format!("https://www.twitch.tv/{login}");
    let subs_url = format!("https://www.twitch.tv/subs/{login}");
    row()
        .key("channel-actions")
        .gap(8.0)
        .items_center()
        .child(
            follow
                .icon(&ghost_ui::icons::EXTERNAL)
                .help("Opens the channel on twitch.tv: Twitch's API can't follow or unfollow")
                .on_press(move |_: &mut Shell| crate::open_url(&channel_url))
                .build(k)
                .key("channel-follow"),
        )
        .child(
            sub.icon(&ghost_ui::icons::EXTERNAL)
                .help("Opens subscribing (and gifting) on twitch.tv: Twitch's API can't subscribe")
                .on_press(move |_: &mut Shell| crate::open_url(&subs_url))
                .build(k)
                .key("channel-subscribe"),
        )
}

#[cfg(test)]
mod tests {
    use super::{Line, lines, ordered};
    use crate::{FeedView, Listing, Page};
    use media_core::Paging;
    use twitch_core::helix::{Category, ChannelEntry, OnAir};

    fn chan(id: &str, viewers: Option<u64>) -> ChannelEntry {
        ChannelEntry { id: id.into(), login: id.into(), name: id.into(), live: viewers.map(|v| OnAir { viewers: Some(v), ..OnAir::default() }), avatar: None }
    }

    #[test]
    fn search_lists_channels_live_first_then_categories_and_ends_on_more_while_it_has_more() {
        let categories = (0..3).map(|i| Category { id: i.to_string(), name: format!("c{i}"), box_art_url: String::new() }).collect();
        let listing = Listing { channels: vec![chan("off", None), chan("small", Some(5)), chan("big", Some(500))], categories, profile: None };
        let (search, more) = (Page::Search("x".into()), Paging::Ready { cursor: Some("n".into()) });
        let f = FeedView { page: &search, videos: &[], listing: &listing, paging: &more };
        assert_eq!(ordered(&f.listing.channels).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["big", "small", "off"]);
        assert_eq!(
            lines(f, 2, 2),
            [Line::Title, Line::Label("Channels"), Line::Channels(0, 2), Line::Channels(2, 3), Line::Label("Categories"), Line::Categories(0, 2), Line::Categories(2, 3), Line::More]
        );
        let browse_listing = Listing { categories: vec![Category::default()], ..Listing::default() };
        let (browse, done) = (Page::Browse, Paging::Ready { cursor: None });
        let browse = FeedView { page: &browse, videos: &[], listing: &browse_listing, paging: &done };
        assert_eq!(lines(browse, 4, 4), [Line::Title, Line::Categories(0, 1)], "no labels outside search, no more row at the end");
    }
}
