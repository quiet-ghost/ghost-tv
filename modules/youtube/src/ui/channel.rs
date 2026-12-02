//! A channel page's header, as YouTube lays it out: banner, avatar, name, handle and counts,
//! description, then the tabs and (for uploads) Latest / Popular / Oldest.

use crate::protocol::{ChannelInfo, ChannelSort, ChannelTab};
use crate::{ChannelPage, FeedView, Page, Remote, state, window};
use ghost_ui::theme::Ink;
use rune::tok::TextStyle;
use rune::{El, SurfaceFit, col, el, row, text};
use rune_kit::Kit;
use ghost_kernel::Shell;

const PAD: f32 = 24.0;
const AVATAR: f32 = 128.0;
/// YouTube's desktop banner is about 6.2 : 1, at most this tall.
const BANNER_RATIO: f32 = 6.2;
const BANNER_MAX_H: f32 = 220.0;

/// `main_w` is the page's width (the view reads it; rows rebuilt while scrolling reuse it).
pub fn header(s: &Shell, feed: FeedView<'_>, tab: ChannelTab, sort: ChannelSort, main_w: f32, k: &'static Kit) -> El {
    let width = main_w - 2.0 * PAD;
    let page: Option<&ChannelPage> = state(s).channel.as_ref();
    let images = (window(s).images)(s);
    let info = page.and_then(|p| p.info.ready());
    let mut head = col().key("channel-header").w_full().px(PAD).pt(8.0).gap(16.0);
    if let Some(banner) = info.and_then(|i| i.banner_url.as_deref()) {
        let h = (width / BANNER_RATIO).min(BANNER_MAX_H).round();
        let mut b = ghost_ui::surface::thumb(el().key("banner").w_full().h(h).radius(ghost_ui::style::radius::CARD).fill(k.c.layer_02), k);
        if let Some(px) = images.and_then(|t| t.image(Some(banner), width.min(1600.0))) {
            b = b.pixels_fit(&px, SurfaceFit::Fill);
        }
        head = head.child(b);
    }
    head = head.child(match (info, page.map(|p| &p.info)) {
        (Some(info), _) => identity(images, info, k),
        (None, Some(Remote::Failed(m))) => text(m.clone()).font(k.ty.small).color(k.c.danger.fg).wrap(),
        _ => row().gap(24.0).items_center().child(el().size(AVATAR, AVATAR).radius(AVATAR / 2.0).fill(k.c.layer_01)).child(
            col().gap(10.0).child(el().w(260.0).h(28.0).radius(6.0).fill(k.c.layer_01)).child(el().w(180.0).h(14.0).radius(4.0).fill(k.c.layer_01)),
        ),
    });
    let tabs = info.map_or_else(|| vec![ChannelTab::Videos], |i| i.tabs.clone());
    head = head.child(tab_bar(&tabs, tab, k));
    if tab.sortable()
        && let Some(sorting) = feed.sorting
        && sorting.options.len() > 1
    {
        head = head.child(sort_chips(&sorting.options, sort, tab, k));
    }
    head.child(el().h(4.0))
}

fn identity(images: Option<&ghost_images::Images>, info: &ChannelInfo, k: &Kit) -> El {
    let mut avatar = ghost_ui::surface::thumb(el().key("avatar").size(AVATAR, AVATAR).radius(AVATAR / 2.0).fill(k.c.layer_02), k);
    if let Some(px) = images.and_then(|t| t.image(info.avatar_url.as_deref(), AVATAR)) {
        avatar = avatar.pixels_fit(&px, SurfaceFit::Fill);
    }
    let facts = [info.handle.as_str(), info.subscribers.as_str(), info.video_count.as_str()]
        .into_iter()
        .filter(|f| !f.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .child(text(info.title.clone()).font(TextStyle { size: 34.0, weight: 700.0, line_height: 40.0, ..k.ty.body }).color(k.c.text_strong).truncate())
        .child(text(facts).font(k.ty.body).color(k.c.text_weak).truncate());
    if !info.description.is_empty() {
        let first = info.description.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_owned();
        about = about.child(text(first).font(k.ty.body).color(k.c.text_weak).truncate());
    }
    row().w_full().gap(24.0).items_center().child(avatar).child(about)
}

fn tab_bar(tabs: &[ChannelTab], current: ChannelTab, k: &Kit) -> El {
    let accent = Ink::of(k).accent;
    col()
        .key("channel-tabs")
        .w_full()
        .child(
            row().gap(24.0).children(tabs.iter().map(|&tab| {
                let selected = tab == current;
                col()
                    .key(format!("tab-{}", tab.label()))
                    .role("tab")
                    .label(tab.label())
                    .checked(selected)
                    .focusable(true)
                    .cursor(rune::Cursor::Pointer)
                    .gap(10.0)
                    .pt(6.0)
                    .on_press(move |s: &mut Shell| set_view(s, tab, ChannelSort::Newest))
                    .child(
                        text(tab.label())
                            .font(TextStyle { size: 15.0, weight: if selected { 650.0 } else { 500.0 }, ..k.ty.body })
                            .color(if selected { k.c.text_strong } else { k.c.text_weak }),
                    )
                    .child(el().w_full().h(2.0).radius(1.0).fill(if selected { accent } else { rune::Color::TRANSPARENT }))
            })),
        )
        .child(el().w_full().h(1.0).fill(k.c.border_weak))
}

/// YouTube's chips over a channel's uploads, in its order (Latest, Popular, Oldest), only those
/// the channel offers.
fn sort_chips(options: &[ChannelSort], current: ChannelSort, tab: ChannelTab, k: &Kit) -> El {
    let tint = Ink::of(k);
    row().key("sort-chips").gap(10.0).children(ChannelSort::ALL.into_iter().filter(|o| options.contains(o)).map(|sort| {
        let selected = sort == current;
        row()
            .key(format!("sort-{}", sort.label()))
            .role("radio")
            .label(sort.label())
            .checked(selected)
            .focusable(true)
            .px(12.0)
            .h(32.0)
            .items_center()
            .radius(ghost_ui::style::radius::CONTROL)
            .cursor(rune::Cursor::Pointer)
            .fill(if selected { tint.fill } else { k.c.layer_02 })
            .hover_fill(if selected { tint.fill } else { k.c.layer_03 })
            .on_press(move |s: &mut Shell| set_view(s, tab, sort))
            .child(text(sort.label()).font(k.ty.ui_medium).color(if selected { tint.on_fill } else { k.c.text_strong }))
    }))
}

/// Another tab or order of the channel on screen (a tab's page replaces the last: no step to Back).
fn set_view(s: &mut Shell, tab: ChannelTab, sort: ChannelSort) {
    let w = window(s);
    let Some(Page::Channel { channel_id, .. }) = (w.feed)(s).map(|f| f.page.clone()) else { return };
    (w.open)(s, Page::Channel { channel_id, tab, sort: if tab.sortable() { sort } else { ChannelSort::Newest } });
}
