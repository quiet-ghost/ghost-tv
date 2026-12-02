//! About's third-party notices dialog. The file is read at run time, so a release shows what it
//! actually ships; it's read once, off the UI thread, when the dialog first opens.
//!
//! Modelled on opencode-rune's `features/settings` (MIT, see `crates/ghost-ui/LICENSE.opencode-rune`).

use crate::app::App;
use crate::shell::AppState;
use crate::shell::settings::Notices;
use ghost_kernel::Shell;
use ghost_ui::notices::{Block, Inline, Section};
use ghost_ui::settings::{FADE, small};
use ghost_ui::style::{Tint, radius, space, ty};
use rune::tok::TextStyle;
use rune::{El, Link, LinkPaint, ScrollSpec, Tx, col, el, row, rule, text};
use rune_kit::{IconButton, IconButtonVariant, Kit};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub const FILE: &str = "THIRD_PARTY_NOTICES.md";
const HOW: &str = "https://github.com/quiet-ghost/ghost-tv/blob/master/docs/development.md#licences-and-third-party-notices";
const WIDTH: f32 = 720.0;

/// `None` inside: the build has no file.
static LOADED: OnceLock<Option<Arc<Vec<Section>>>> = OnceLock::new();
static READING: AtomicBool = AtomicBool::new(false);

/// Beside the exe (Windows), the AppImage's `usr/share/licenses/ghost-tv/`, and in debug builds
/// `target/`, where `scripts/notices` writes it.
pub fn locations(exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else { return Vec::new() };
    let mut out = vec![dir.join(FILE)];
    if let Some(up) = dir.parent() {
        out.push(up.join("share").join("licenses").join(crate::APP_ID).join(FILE));
        if cfg!(debug_assertions) {
            out.push(up.join(FILE));
        }
    }
    out
}

fn read() -> Option<Arc<Vec<Section>>> {
    let exe = std::env::current_exe().ok()?;
    let text = locations(&exe).into_iter().find_map(|p| std::fs::read_to_string(p).ok())?;
    Some(Arc::new(ghost_ui::notices::parse(&text)))
}

pub fn open(s: &mut App) {
    if !READING.swap(true, Ordering::SeqCst) {
        let waker = s.waker.clone();
        let started = std::thread::Builder::new().name("ghost-tv notices".into()).spawn(move || {
            LOADED.set(read()).ok();
            if let Some(wake) = waker {
                wake();
            }
        });
        if let Err(e) = started {
            eprintln!("ghost-tv: couldn't read the third-party notices ({e}).");
            LOADED.set(None).ok();
        }
    }
    if let Some(p) = &mut s.settings_page {
        p.notices = Some(Notices::default());
    }
}

pub fn close(s: &mut App) {
    if let Some(p) = &mut s.settings_page {
        p.notices = None;
    }
}

fn toggle(s: &mut Shell, id: usize) {
    if let Some(n) = s.app_mut().settings_page.as_mut().and_then(|p| p.notices.as_mut())
        && !n.expanded.remove(&id)
    {
        n.expanded.insert(id);
    }
}

fn body(k: &Kit) -> TextStyle {
    small(k, 13.0, 440.0, 20.0, -0.04)
}

fn heading(k: &Kit) -> TextStyle {
    small(k, 13.0, 560.0, 20.0, -0.04)
}

fn pre(k: &Kit) -> TextStyle {
    TextStyle { size: 11.0, weight: 440.0, line_height: 16.0, ..k.ty.mono }
}

fn linked(inline: &Inline, font: TextStyle, color: rune::Color, k: &Kit) -> El {
    let hover = LinkPaint::new().color(k.c.text_strong).underline(k.c.text_strong);
    let mut el = text(inline.text.clone()).font(font).color(color).wrap().w_full();
    if inline.links.is_empty() {
        return el;
    }
    for (range, url) in &inline.links {
        el = el.link(Link::new(range.clone(), url.clone()).href(url.clone()).hover(hover));
    }
    el.on_link(|_: &mut Shell, url: &str, _: &mut Tx| ghost_module_twitch::open_url(url))
}

pub fn layer(sh: &Shell, k: &'static Kit, win: [f32; 2], layer: &mut Vec<El>) {
    let Some(state) = sh.app().settings_page.as_ref().and_then(|p| p.notices.as_ref()) else { return };
    let t = Tint::of(k);
    let [win_w, win_h] = win;
    let max_h = (win_h - 96.0).max(240.0);
    let close_button = IconButton::new(k.glyph.close)
        .variant(IconButtonVariant::Ghost)
        .label("Close")
        .on_press(|s: &mut Shell| close(s.app_mut()))
        .build(k)
        .key("about-notices-close");
    let header = row()
        .key("about-notices-header")
        .w_full()
        .px(20.0)
        .pt(18.0)
        .pb(12.0)
        .gap(8.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(4.0)
                .child(text("Third-party notices").font(small(k, 15.0, 560.0, 20.0, -0.13)).color(k.c.text_strong))
                .child(
                    text("The open-source code and fonts ghost-tv includes, and their licences.")
                        .font(body(k))
                        .color(k.c.text_muted)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(close_button);
    let sections = state.sample.clone().or_else(|| LOADED.get().cloned().flatten());
    let list = match (sections, LOADED.get()) {
        (Some(sections), _) => notices(&sections, state, k),
        (None, Some(None)) => missing(k),
        (None, _) => col().key("settings-notices").w_full().px(20.0).pb(20.0).child(text("Reading the notices\u{2026}").font(body(k)).color(k.c.text_muted)),
    };
    let scroll = col().key("settings-notices-scroll").w_full().grow(1.0).shrink().min_h(0.0).scroll(ScrollSpec::default()).child(list);
    let card = k
        .elevate(
            col()
                .key("about-notices-card")
                .role("dialog")
                .label("Third-party notices")
                .w(WIDTH.min(win_w - 32.0))
                .h(max_h)
                .radius(radius::CARD)
                .fill(t.card)
                .border(1.0, t.card_edge)
                .clip_rounded(radius::CARD)
                .child(header)
                .child(scroll)
                .token_motion(k.motion.overlay),
            &k.elevation.overlay,
        )
        .modal(true, |s: &mut Shell| close(s.app_mut()));
    let top = ((win_h - max_h) / 2.0).max(32.0);
    layer.push(el().key("about-notices-scrim").absolute(0.0, 0.0).w_full().h_full().fill(k.c.scrim).token_motion(k.motion.overlay).a11y_hidden());
    layer.push(col().key("about-notices-layer").absolute(0.0, 0.0).w_full().h_full().items_center().pt(top).child(card));
}

fn missing(k: &Kit) -> El {
    let words = "See how they're made";
    let hover = LinkPaint::new().color(k.c.text_strong).underline(k.c.text_strong);
    col()
        .key("settings-notices")
        .w_full()
        .px(20.0)
        .pb(24.0)
        .gap(6.0)
        .child(text("Notices ship with releases: each download carries THIRD_PARTY_NOTICES.md beside the app.").font(body(k)).color(k.c.text_muted).wrap().w_full())
        .child(
            text(words)
                .key("about-notices-how")
                .font(body(k))
                .color(k.c.text_base)
                .link(Link::new(0..words.len(), HOW).href(HOW).hover(hover))
                .on_link(|_: &mut Shell, url: &str, _: &mut Tx| ghost_module_twitch::open_url(url)),
        )
}

fn notices(sections: &[Section], state: &Notices, k: &Kit) -> El {
    let t = Tint::of(k);
    let mut list = col().key("settings-notices").w_full().px(20.0).pb(20.0).gap(20.0);
    for (at, section) in sections.iter().enumerate() {
        if at > 0 {
            list = list.child(rule(1.0, t.card_edge));
        }
        let mut out = col().key(format!("notice-sec-{at}")).w_full().gap(8.0).child(text(section.title.clone()).font(ty::heading(k)).color(k.c.text_strong).wrap().w_full());
        for block in &section.blocks {
            out = out.child(match block {
                Block::Heading(h) => linked(h, heading(k), k.c.text_strong, k).mt(6.0),
                Block::Paragraph(p) => linked(p, body(k), k.c.text_muted, k),
                Block::Bullet(b) => row().w_full().gap(8.0).items_start().child(text("\u{2022}").font(body(k)).color(k.c.text_faint)).child(linked(b, body(k), k.c.text_muted, k).shrink().min_w(0.0)),
                Block::Table(rows) => table(rows, k),
                Block::Pre(words) => well(words, k),
                Block::Disclosure { id, title, text } => disclosure(*id, title, text, state.expanded.contains(id), k),
            });
        }
        list = list.child(out);
    }
    list
}

fn table(rows: &[Vec<Inline>], k: &Kit) -> El {
    let compact = small(k, 13.0, 440.0, 18.0, -0.04);
    let mut out = col().w_full().gap(2.0);
    for cells in rows {
        let mut r = row().w_full().gap(12.0).items_start();
        for (at, cell) in cells.iter().enumerate() {
            let color = if at == 0 { k.c.text_base } else { k.c.text_faint };
            let c = linked(cell, compact, color, k);
            r = r.child(if at == 0 { c.grow(1.0).shrink().min_w(0.0) } else { c.w(120.0).shrink() });
        }
        out = out.child(r);
    }
    out
}

fn well(words: &str, k: &Kit) -> El {
    let t = Tint::of(k);
    col().w_full().px(12.0).py(10.0).radius(radius::TILE).fill(t.well).child(text(words.to_owned()).font(pre(k)).color(k.c.text_muted).wrap_anywhere().w_full())
}

fn disclosure(id: usize, title: &str, licence: &str, open: bool, k: &Kit) -> El {
    let t = Tint::of(k);
    let summary = row()
        .key(format!("notice-disclosure-{id}"))
        .role("button")
        .label(title.to_owned())
        .expanded(open)
        .self_start()
        .px(6.0)
        .mx(-6.0)
        .h(24.0)
        .items_center()
        .radius(4.0)
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .hover(t.wash)
        .hover_motion(FADE, FADE)
        .on_press(move |s: &mut Shell| toggle(s, id))
        .child(text(format!("{} {title}", if open { "\u{25be}" } else { "\u{25b8}" })).font(body(k)).color(k.c.text_faint).group_color(k.c.text_strong));
    let mut out = col().w_full().gap(space::SM).child(summary);
    if open {
        out = out.child(well(licence, k).key(format!("notice-license-{id}")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_beside_the_exe_the_appimage_share_folder_and_target() {
        let found = locations(Path::new("/tmp/.mount_x/usr/bin/ghost-tv"));
        assert_eq!(found[0], PathBuf::from("/tmp/.mount_x/usr/bin/THIRD_PARTY_NOTICES.md"));
        assert_eq!(found[1], PathBuf::from("/tmp/.mount_x/usr/share/licenses/ghost-tv/THIRD_PARTY_NOTICES.md"));
        assert_eq!(found.len(), if cfg!(debug_assertions) { 3 } else { 2 });
    }
}
