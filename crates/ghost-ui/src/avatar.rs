//! Round avatars: the photo once its pixels are in hand; until then, or when there is none, the
//! name's initial on the accent's wash. Where the pixels come from (a thumbnail cache, an image
//! engine) is the caller's.

use crate::theme::Ink;
use rune::tok::TextStyle;
use rune::{El, Pixels, SurfaceFit, el, row, text};
use rune_kit::Kit;

/// A round avatar `size` points across: `px` when decoded, else `name`'s initial.
pub fn round(px: Option<Pixels>, name: &str, size: f32, k: &Kit) -> El {
    if let Some(px) = px {
        return el().size(size, size).radius(size / 2.0).a11y_hidden().fill(k.c.layer_02).pixels_fit(&px, SurfaceFit::Fill);
    }
    let tint = Ink::of(k);
    row().size(size, size).radius(size / 2.0).a11y_hidden().fill(tint.selected).justify_center().items_center().child(
        text(initial(name)).font(TextStyle { size: (size * 0.45).round(), weight: 600.0, line_height: size, ..k.ty.body }).color(tint.accent),
    )
}

/// The name's first letter or digit, upper-cased; "?" for a name without one.
pub fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

#[cfg(test)]
mod tests {
    use super::initial;

    #[test]
    fn initials_skip_symbols() {
        assert_eq!(initial("ahmpy"), "A");
        assert_eq!(initial("  @kev"), "K");
        assert_eq!(initial("—"), "?");
    }
}
