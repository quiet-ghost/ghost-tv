//! The account menu's head: the account on screen, large (its avatar, name and handle). The shell
//! builds the rest of the menu from the account providers (`apps/desktop/src/ui/account.rs`).

use rune::tok::TextStyle;
use rune::{El, col, row, text};
use rune_kit::{Kit, MenuItem};

/// The menu's width, as opencode's.
pub const MENU_W: f32 = 300.0;
/// The head's avatar.
pub const HEAD_AVATAR: f32 = 40.0;

/// The head: a row the arrows pass over; it does nothing when picked.
pub fn head(name: &str, secondary: &str, avatar: El, k: &Kit) -> MenuItem {
    let words = col()
        .shrink()
        .min_w(0.0)
        .max_w(MENU_W - HEAD_AVATAR - 52.0)
        .gap(1.0)
        .child(text(name.to_owned()).font(TextStyle { weight: 600.0, ..k.ty.ui }).color(k.c.text_strong).truncate())
        .child(text(secondary.to_owned()).font(k.ty.small).color(k.c.text_weak).truncate());
    // The item draws its label after `lead`; the head's text is in `lead`, so the label is
    // empty, and an empty description lets the row grow to the avatar (a plain row has a fixed
    // height).
    MenuItem::new("").key("account-header").a11y_label(format!("{name} · {secondary}")).description("").lead(row().gap(12.0).py(4.0).items_center().child(avatar).child(words))
}
