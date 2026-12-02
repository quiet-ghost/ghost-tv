//! A short confirmation at the bottom of the window ("Added to queue"): the accent's fill, white
//! words, over everything but dialogs.

use crate::style;
use crate::theme::Ink;
use rune::{El, row, text};
use rune_kit::Kit;

/// The toast saying `message`, pinned to the window's bottom centre.
pub fn view(message: &str, k: &Kit) -> El {
    let tint = Ink::of(k);
    row()
        .key("toast")
        .pin(Some(0.0), None, Some(0.0), Some(28.0))
        .justify_center()
        .child(
            row()
                .px(16.0)
                .py(10.0)
                .radius(style::radius::TILE + 1.0)
                .fill(tint.fill)
                .shadow(0.0, 16.0, rune::Color::BLACK.alpha(0.25))
                .child(text(message.to_owned()).font(k.ty.ui_medium).color(tint.on_fill)),
        )
}
