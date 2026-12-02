//! Small view helpers shared by every page, so text styles and failure messages look the same everywhere.

use rune::tok::TextStyle;
use rune::{Color, El, Icon, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::theme;

/// The title at the top of every page: its icon on a tinted tile, the name, and one line about it.
pub fn page_header(k: &Kit, glyph: &'static Icon, title: &str, description: &str) -> El {
    let accent = theme::rose().rose;
    row()
        .w_full()
        .gap(14.0)
        .center_y()
        .child(
            row()
                .w(40.0)
                .h(40.0)
                .center_y()
                .justify_center()
                .radius(k.radius.lg)
                .fill(k.alpha(accent, 0.14))
                .child(icon(glyph, 20.0).color(accent)),
        )
        .child(
            col()
                .grow(1.0)
                .gap(2.0)
                .child(
                    text(title)
                        .key("heading")
                        .font(TextStyle {
                            size: 20.0,
                            ..k.ty.body_medium
                        })
                        .color(k.c.text_base),
                )
                .child(
                    text(description)
                        .wrap()
                        .w_full()
                        .font(k.ty.ui)
                        .color(k.c.text_muted),
                ),
        )
}

/// A metric on its own card: a small label over a large value in `tone`.
pub fn stat(k: &Kit, label: &str, value: impl Into<String>, tone: Color) -> El {
    col()
        .w_full()
        .gap(6.0)
        .padding(14.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(text(label).font(k.ty.small).color(k.c.text_muted))
        .child(
            text(value.into())
                .font(TextStyle {
                    size: 18.0,
                    ..k.ty.body_medium
                })
                .color(tone),
        )
}

/// Stat cards in `columns` equal columns, as many rows as they need.
pub fn stats(columns: usize, cards: impl IntoIterator<Item = El>) -> El {
    cards.into_iter().fold(
        row().w_full().equal_columns(columns).gap(12.0),
        |grid, card| grid.child(card),
    )
}

/// A small pill: status, role or count, in `tone`.
pub fn badge(k: &Kit, label: impl Into<String>, tone: Color) -> El {
    row()
        .px(8.0)
        .py(2.0)
        .radius(999.0)
        .fill(k.alpha(tone, 0.14))
        .border(1.0, k.alpha(tone, 0.4))
        .child(text(label.into()).font(k.ty.small_medium).color(tone))
}

/// One line of a list: `main` takes the room left over and wraps, `trailing` (buttons, values) keeps its size.
pub fn item(main: El, trailing: El) -> El {
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(main.grow(1.0))
        .child(trailing)
}

/// A title and its explanation stacked, for `item`'s main part.
pub fn titled(k: &Kit, title: impl Into<String>, detail: impl Into<String>) -> El {
    col()
        .gap(2.0)
        .child(
            text(title.into())
                .wrap()
                .w_full()
                .font(k.ty.ui)
                .color(k.c.text_base),
        )
        .child(
            text(detail.into())
                .wrap()
                .w_full()
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

pub fn heading(k: &Kit, title: &str) -> El {
    text(title)
        .key("heading")
        .font(k.ty.body_medium)
        .color(k.c.text_base)
}

pub fn section(k: &Kit, title: &str) -> El {
    text(title).font(k.ty.ui_medium).color(k.c.text_base)
}

/// Muted explanatory copy, wrapped to its column.
pub fn paragraph(k: &Kit, copy: &str) -> El {
    text(copy)
        .wrap()
        .w_full()
        .font(k.ty.ui)
        .color(k.c.text_muted)
}

/// Body text that wraps. Beside buttons in a row it takes only the room left over (`shrink`), so they stay visible.
pub fn line(k: &Kit, key: &'static str, copy: impl Into<String>) -> El {
    text(copy.into())
        .key(key)
        .wrap()
        .w_full()
        .shrink()
        .font(k.ty.ui)
        .color(k.c.text_base)
}

pub fn caption(k: &Kit, copy: impl Into<String>) -> El {
    text(copy.into()).font(k.ty.small).color(k.c.text_muted)
}

/// A muted sentence that wraps to its column, for explanations and empty states in panels of any width.
pub fn note(k: &Kit, copy: impl Into<String>) -> El {
    caption(k, copy).wrap().w_full()
}

/// Failures stay readable and copyable, wrapped to the column.
pub fn error_text(k: &Kit, key: &'static str, message: &str) -> El {
    text(message)
        .key(key)
        .selectable(true)
        .wrap()
        .w_full()
        .font(k.ty.ui)
        .color(k.c.danger.fg)
}

/// A hairline between stacked parts of a panel.
pub fn divider(k: &Kit) -> El {
    row().w_full().h(1.0).fill(k.c.border_weak)
}

/// A bordered block grouping one part of a page.
pub fn panel(k: &Kit) -> El {
    col()
        .w_full()
        .gap(12.0)
        .padding(20.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .items_start()
}

/// A visible label above a field (kit inputs' `.label` names them for assistive technology only).
pub fn labelled(k: &Kit, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(caption(k, label))
        .child(input)
}

/// A label on the left, a value on the right.
pub fn field(k: &Kit, label: &str, value: impl Into<String>) -> El {
    item(
        text(label).wrap().font(k.ty.ui).color(k.c.text_muted),
        text(value.into()).font(k.ty.ui_medium).color(k.c.text_base),
    )
}

/// "Previous / page n of m / Next" for paged lists; nothing when everything fits on one page.
pub fn pager<S: 'static>(
    k: &Kit,
    key: &'static str,
    page: u64,
    pages: u64,
    go: fn(&mut S, u64),
) -> El {
    // One page needs no controls.
    if page <= 1 && pages <= 1 {
        return row().key(key);
    }
    row()
        .key(key)
        .gap(8.0)
        .center_y()
        .child(
            Button::new("Previous")
                .variant(ButtonVariant::Ghost)
                .disabled(page <= 1)
                .on_press(move |s: &mut S| go(s, page - 1))
                .build(k),
        )
        .child(caption(k, format!("Page {page} of {}", pages.max(1))))
        .child(
            Button::new("Next")
                .variant(ButtonVariant::Ghost)
                .disabled(page >= pages)
                .on_press(move |s: &mut S| go(s, page + 1))
                .build(k),
        )
}

/// Percent-encodes text for a URL query value.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// `YYYY-MM-DD HH:MM UTC` from an RFC 3339 time, for things older than today.
pub fn moment(at: &str) -> String {
    match at.split_once('T') {
        Some((date, time)) if time.len() >= 5 => format!("{date} {} UTC", &time[..5]),
        _ => at.to_string(),
    }
}

/// `HH:MM:SS UTC` from an RFC 3339 time, as the service sends them.
pub fn clock(at: &str) -> String {
    match at.split_once('T') {
        Some((_, time)) if time.len() >= 8 => format!("{} UTC", &time[..8]),
        _ => at.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shows_the_time_of_day() {
        assert_eq!(
            super::clock("2026-11-10T12:34:56.000000000Z"),
            "12:34:56 UTC"
        );
        assert_eq!(super::clock("unparsed"), "unparsed");
    }

    #[test]
    fn encodes_query_values() {
        assert_eq!(
            super::encode("Gates of Olympus & co"),
            "Gates%20of%20Olympus%20%26%20co"
        );
    }
}
