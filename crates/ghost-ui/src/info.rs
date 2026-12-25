//! The info icon: a small circled "i" beside a label whose tooltip explains it.

use crate::icons;
use crate::style::{Tint, radius, ty};
use rune::{El, Tx, icon, row};
use rune_kit::{Kit, Placement, Tooltip, TooltipAppearance, TooltipStyle};

/// The icon and what's around it to point at.
const ICON: f32 = 15.0;
const TARGET: f32 = 24.0;

/// What has the tooltip open: the pointer resting on the icon, or the keyboard's focus or a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoBy {
    Pointer,
    Focus,
}

/// An info icon. `label` is what it's about, for screen readers, which read `words` as its description whether or
/// not the tooltip is open. `open` is the caller's state, which `on_open` hears changes for: open it while either
/// [`InfoBy`] says so. The tooltip goes into `layer`, and stays inside the window at any size. Its element is
/// `<key>-info`, the tooltip's `<key>-tooltip`.
pub fn info_icon<S: 'static>(key: &str, label: &str, words: &str, open: bool, on_open: impl Fn(&mut S, InfoBy, bool) + Clone + 'static, k: &Kit, layer: &mut Vec<El>) -> El {
    let t = Tint::of(k);
    let (hovered, focused, pressed) = (on_open.clone(), on_open.clone(), on_open);
    let button = row()
        .key(format!("{key}-info"))
        .role("button")
        .label(format!("About {label}"))
        .description(words)
        .focusable(true)
        .size(TARGET, TARGET)
        // The row it's in keeps its text's height.
        .my(-4.0)
        .justify_center()
        .items_center()
        .radius(radius::NAV)
        .hover(t.wash)
        .on_hover_change(move |s: &mut S, inside, _: &mut Tx| hovered(s, InfoBy::Pointer, inside))
        .on_focus_change(move |s: &mut S, on, tx: &mut Tx| focused(s, InfoBy::Focus, on && tx.focus_visible()))
        // A touch screen has neither hover nor keys.
        .on_press(move |s: &mut S| pressed(s, InfoBy::Focus, true))
        .child(icon(&icons::INFO, ICON).color(if open { t.accent } else { k.c.text_muted }));
    let look = TooltipStyle::from_kit(k, TooltipAppearance::Compact)
        .max_width(300.0)
        .padding(12.0, 9.0)
        .radius(radius::CONTROL)
        .border(1.0, t.card_edge)
        .font(ty::detail(k))
        .ink(k.c.text_base);
    Tooltip::new(key).trigger(button).label(words).open(open).placement(Placement::Top).render(&look, layer)
}

#[cfg(test)]
mod tests {
    use crate::theme::{all, contrast, kit_for};

    #[test]
    fn the_tooltip_and_the_icon_are_readable_in_every_theme() {
        let mut hard = Vec::new();
        for theme in all() {
            for dark in [false, true] {
                let c = &kit_for(&theme.id, dark).c;
                let (words, icon) = (contrast(c.text_base, c.layer_01), contrast(c.text_muted, c.layer_01));
                if words < 4.5 || icon < 3.0 {
                    hard.push(format!("{} (dark {dark}): words {words:.1}, icon {icon:.1}", theme.id));
                }
            }
        }
        assert!(hard.is_empty(), "{hard:#?}");
    }
}
