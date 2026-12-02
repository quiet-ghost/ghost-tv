//! Depth, as opencode-rune draws it: the window in `bg_deep`, the page a `bg_base` panel lifted by
//! `--v2-elevation-raised` (`apps/desktop/src/shell/view/mod.rs` `surface`), fields and buttons
//! on their own elevations, menus and popovers on `--v2-elevation-floating`. The kit carries those
//! elevations (`Kit::elevation`, from rune-theme-opencode): translucent black and white, so every
//! theme's tiers show through them. One place for the recipes, so nothing repeats the numbers.

use rune::{Color, El, Shadow, el};
use rune_kit::Kit;

/// The page panel's corners and its gap to the window's edge (opencode-rune's 10, eased to 8 to
/// match the app's modest corners, and 8).
pub const PANEL_RADIUS: f32 = 8.0;
pub const PANEL_INSET: f32 = 8.0;

/// The page: `bg_base`, rounded, raised off the window's `bg_deep`.
pub fn panel(e: El, k: &Kit) -> El {
    k.elevate(e.radius(PANEL_RADIUS).fill(k.c.bg_base), &k.elevation.raised)
}

/// A raised field (search): the kit's field paints its own ring and top edge, or the focus ring
/// in their place; this adds raised's soft drops under it, as the composer sits in opencode-rune.
pub fn field(e: El, k: &Kit) -> El {
    k.elevate(e, &drops(&k.elevation.raised))
}

/// A popover attached to something raised (search suggestions): floating, as opencode's menus.
pub fn popover(e: El, k: &Kit) -> El {
    k.elevate(e.fill(k.c.surface_raised), &k.elevation.floating)
}

/// A thumbnail (or its placeholder) sitting on the page: raised's ring just outside its edge and
/// its two soft drops. The ring is translucent, so it reads on a photo and on the page alike.
pub fn thumb(e: El, k: &Kit) -> El {
    k.elevate(e, &k.elevation.raised)
}

/// `thumb` (`size` points, `radius` corners) over the lift it takes while its card, the enclosing
/// hover group, is under the pointer: a brighter 1 pt edge just outside it and floating's deeper
/// drops, faded in by the group (no state, no commit, no layout shift). They hang off a box
/// under the thumbnail, so the drops only show outside it, as a CSS box-shadow's do.
pub fn lifting(thumb: El, size: [f32; 2], radius: f32, k: &Kit) -> El {
    let edge = k.alpha(k.c.text_strong, if crate::theme::is_dark(k) { 0.24 } else { 0.12 });
    let mut layers = vec![Shadow { spread: 1.0, color: edge, ..Shadow::default() }];
    layers.extend(drops(&k.elevation.floating));
    let lift = k
        .elevate(el().pin(Some(0.0), Some(0.0), None, None).size(size[0], size[1]).radius(radius), &layers)
        .group_opacity(0.0, 1.0);
    el().size(size[0], size[1]).child(lift).child(thumb)
}

/// An elevation's drop shadows alone, without its ring and lit edge (for a surface that already
/// draws its own edge).
fn drops(layers: &[Shadow]) -> Vec<Shadow> {
    layers.iter().copied().filter(|s| !s.inset && s.blur > 0.0 && s.color != Color::TRANSPARENT).collect()
}
