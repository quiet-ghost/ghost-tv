//! Settings › About: a centred column of short lines under the logo and wordmark.
//!
//! Modelled on opencode-rune's `features/settings` (MIT, see `crates/ghost-ui/LICENSE.opencode-rune`).

use crate::shell::AppState;
use crate::shell::settings::COPIED_FOR;
use ghost_kernel::Shell;
use ghost_ui::settings::{FADE, small};
use ghost_ui::style::Tint;
use ghost_ui::theme::Ink;
use rune::tok::TextStyle;
use rune::{Align, Cx, El, Link, LinkPaint, Pixels, Tx, col, el, row, text};
use rune_kit::Kit;
use std::time::Instant;

const SITE: &str = "https://ghost-tv.quietghost.dev";
const REPO: &str = "https://github.com/quiet-ghost/ghost-tv";
const ISSUES: &str = "https://github.com/quiet-ghost/ghost-tv/issues/new";
const OWNER: &str = "https://github.com/quiet-ghost";
const RUNE: &str = "https://github.com/anomalyco/rune";
const ANOMALY: &str = "https://anoma.ly";
/// Opens the dialog rather than a page.
const NOTICES: &str = "ghost-tv:notices";

/// Rasterized once at 3×, so it stays crisp on every display scale (smaller draws use its mips).
const LOGO_SVG: &[u8] = include_bytes!("../../../../assets/brand/right/logo.svg");
const LOGO_PT: f32 = 76.0;

thread_local! {
    static LOGO: Option<Pixels> = {
        // Synchronous, unlike `ImageCache::svg`: a few ms once, so the first frame has the logo.
        let px = (LOGO_PT * 3.0) as u32;
        match rune::image::svg_rgba(LOGO_SVG, px) {
            Ok((w, h, rgba)) => {
                let pixels = Pixels::new();
                pixels.set(w, h, rgba);
                Some(pixels)
            }
            Err(e) => {
                eprintln!("ghost-tv: the logo didn't draw ({e}); About shows the wordmark alone.");
                None
            }
        }
    };
}

fn body(k: &Kit) -> TextStyle {
    small(k, 13.0, 440.0, 20.0, -0.04)
}

/// `links`: labels found in `words`, and where they go.
fn line(key: &str, words: &str, links: &[(&str, &str)], faint: bool, k: &Kit) -> El {
    let hover = LinkPaint::new().color(k.c.text_strong).underline(k.c.text_strong);
    let mut el = text(words.to_owned()).key(key.to_owned()).font(body(k)).color(if faint { k.c.text_faint } else { k.c.text_muted }).wrap().align(Align::Center);
    let mut from = 0;
    for (label, url) in links {
        if let Some(at) = words[from..].find(label) {
            let start = from + at;
            let end = start + label.len();
            let role = if *url == NOTICES { "button" } else { "link" };
            let mut link = Link::new(start..end, *url).role(role).label(*label).hover(hover);
            if *url != NOTICES {
                link = link.href(*url);
            }
            el = el.link(link);
            from = end;
        }
    }
    if links.is_empty() {
        return el;
    }
    el.on_link(|s: &mut Shell, url: &str, _: &mut Tx| {
        if url == NOTICES {
            super::notices::open(s.app_mut());
        } else {
            ghost_module_twitch::open_url(url);
        }
    })
}

/// About's version line: a shipped build's names no channel.
fn version_label(channel: Option<&str>) -> String {
    match channel {
        Some(channel) => format!("Version {} ({channel} build)", env!("CARGO_PKG_VERSION")),
        None => format!("Version {}", env!("CARGO_PKG_VERSION")),
    }
}

fn version(sh: &Shell, k: &Kit) -> El {
    let t = Tint::of(k);
    let copied = sh.app().settings_page.as_ref().is_some_and(|p| p.copied_at.is_some());
    let label = version_label(crate::channel());
    let copy = label.clone();
    row()
        .key("setting-version")
        .role("button")
        .label(if copied { "Copied" } else { "Copy the version" })
        .help(if copied { "Copied" } else { "Copy" })
        .help_above()
        .help_open(copied)
        .h(24.0)
        .px(6.0)
        .radius(4.0)
        .items_center()
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .hover(t.wash)
        .hover_motion(FADE, FADE)
        .on_press_tx(move |s: &mut Shell, tx: &mut Tx| {
            tx.copy(copy.clone());
            if let Some(p) = &mut s.app_mut().settings_page {
                p.copied_at = Some(Instant::now());
            }
            tx.wake_after(COPIED_FOR);
        })
        .child(text(label).font(body(k)).color(k.c.text_muted).group_color(k.c.text_strong))
}

fn wordmark(k: &Kit) -> El {
    row()
        .key("settings-about-wordmark")
        .items_center()
        .child(text("ghost").font(TextStyle { size: 30.0, weight: 700.0, line_height: 36.0, ..k.ty.body }).color(k.c.text_strong))
        .child(text("tv").font(TextStyle { size: 30.0, weight: 400.0, line_height: 36.0, ..k.ty.body }).color(Ink::of(k).accent))
}

pub fn view(sh: &Shell, cx: &mut Cx<Shell>) -> El {
    let k = super::kit(sh, cx);
    let logo = LOGO.with(|logo| logo.as_ref().map(|p| el().key("settings-about-logo").size(LOGO_PT, LOGO_PT).pixels(p)));
    let brand = col().key("settings-about-brand").items_center().gap(10.0).children(logo).child(wordmark(k)).child(line(
        "settings-about-tagline",
        "YouTube and Twitch in one fast desktop app.",
        &[],
        false,
        k,
    ));
    let group = |key: &str| col().key(key.to_owned()).w_full().items_center().gap(8.0);
    let content = col()
        .key("settings-about-content")
        .w_full()
        .max_w(560.0)
        .pt(24.0)
        .pb(64.0)
        .gap(24.0)
        .items_center()
        .child(brand)
        .child(version(sh, k))
        .child(
            group("settings-about-credits")
                .child(line("settings-about-made", "Made by quietghost", &[("quietghost", OWNER)], false, k))
                .child(line("settings-about-built", "Built with Rune by Anomaly", &[("Rune", RUNE), ("Anomaly", ANOMALY)], false, k)),
        )
        .child(
            group("settings-about-links")
                .child(line("settings-about-site", "ghost-tv.quietghost.dev", &[("ghost-tv.quietghost.dev", SITE)], false, k))
                .child(line("settings-about-repo", "GitHub \u{00b7} Report an issue", &[("GitHub", REPO), ("Report an issue", ISSUES)], false, k)),
        )
        .child(
            group("settings-about-details")
                .child(line("settings-about-licence", "MIT licence \u{00b7} The ghost-tv name and logo aren't covered by the licence", &[], true, k))
                .child(line("settings-about-typefaces", "Set in Inter and IBM Plex Mono", &[], true, k))
                .child(line("setting-notices", "Third-party notices", &[("Third-party notices", NOTICES)], false, k)),
        )
        .child(line("settings-about-copyright", "\u{00a9} 2026 quietghost", &[], true, k));
    col().key("settings-about").w_full().items_center().child(content)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shipped_build_names_no_channel() {
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(super::version_label(crate::channel_for(None, false)), format!("Version {version}"));
        assert_eq!(super::version_label(Some("dev")), format!("Version {version} (dev build)"));
    }
}
