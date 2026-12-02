//! The mode switch at the top of the guide (YouTube | Twitch, and Stream with streamer tools on):
//! one segmented control, or folded into the rail one button that switches to the next mode. Its
//! modes are the kernel's registry, those shown now.

use ghost_kernel::Shell;
use ghost_ui::theme::Ink;
use rune::{El, el, row, text};
use rune_kit::Kit;

/// The modes (YouTube | Twitch), as one segmented control. Folded into the rail, it's one button
/// as tall, the current mode's mark, that switches to the next mode.
pub fn mode_switch(sh: &Shell, open: bool, k: &Kit) -> El {
    let tint = Ink::of(k);
    let modes: Vec<&ghost_kernel::ModeEntry> = sh.kernel.modes().iter().filter(|m| m.shown(sh)).collect();
    let current = sh.host_ref().mode();
    let at = modes.iter().position(|m| m.id == current).unwrap_or(0);
    if !open {
        let (Some(here), Some(next)) = (modes.get(at), modes.get((at + 1) % modes.len().max(1))) else { return el() };
        let other = next.id;
        return row()
            .key("mode-switch")
            .h(34.0)
            .w_full()
            .mb(8.0)
            .radius(ghost_ui::style::radius::CONTROL)
            .justify_center()
            .items_center()
            .fill(k.c.layer_01)
            .hover(k.c.surface_hover)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label(format!("Switch to {}", next.label))
            .help(format!("{} · switch to {}", here.label, next.label))
            .on_press(move |s: &mut Shell| s.host().set_mode(other))
            .child(rune::icon(here.icon, 18.0).color(tint.accent));
    }
    row().key("mode-switch").w_full().h(34.0).mb(8.0).padding(3.0).gap(3.0).radius(ghost_ui::style::radius::CONTROL).fill(k.c.layer_01).children(
        modes.iter().map(|mode| {
            let selected = mode.id == current;
            let id = mode.id;
            let seg = row()
                .key(format!("mode-{id}"))
                .grow(1.0)
                .h_full()
                .radius(ghost_ui::style::radius::CONTROL - 3.0)
                .justify_center()
                .items_center()
                .cursor(rune::Cursor::Pointer)
                .role("tab")
                .label(mode.label)
                .on_press(move |s: &mut Shell| s.host().set_mode(id))
                // Faded in with the guide's labels as it expands from the rail.
                .min_w(0.0)
                .child(super::unfolds(
                    text(mode.label)
                        .font(if selected { k.ty.small_medium } else { k.ty.small })
                        .color(if selected { tint.accent } else { k.c.text_base })
                        .key("words"),
                ));
            if selected { seg.fill(tint.selected) } else { seg.hover(k.c.surface_hover) }
        }),
    )
}
