//! The running list (`bonus-hunt-table.tsx`): one compact row per bonus with its art, game and badge, the stake and
//! return in the hunt's currency (with the native amount beneath for a foreign bonus), the multiplier, and the row's
//! actions. Every amount is the service's formatted text. Beside the chat dock the return and multiplier share a
//! column so the game keeps its room.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{Align, Color, El, SurfaceFit, TextEdit, col, el, icon, row, text};
use rune_kit::{ButtonVariant, IconButton, IconButtonVariant, Kit, Select, TextInput};
use serde_json::json;
use stream_contract::{BonusGame, BonusHuntView, BonusHuntViewEntriesItem, BonusHuntViewPhase};

use super::{
    Picker, active, bonus, button, command, move_entry, preview_payout, select, shown, shuffle,
    sort, toggle,
};
use crate::app::state::State;
use crate::app::{icons, theme, ui};

/// The row's height: room for a two-line game cell beside its art.
const ROW_HEIGHT: f32 = 48.0;
const ART_WIDTH: f32 = 30.0;

/// Whether the page is narrowed by the chat dock.
pub(super) fn compact(s: &State) -> bool {
    s.chat.docked
}

/// A game's art at `width` points wide (the catalogue's portrait tiles), once its image has loaded; nothing is drawn
/// while it loads. A game without art (typed in by hand) shows a quiet controller glyph instead.
pub(super) fn art(s: &State, k: &Kit, game: &BonusGame, width: f32) -> El {
    let tile = el()
        .w(width)
        .h((width * 1.15).round())
        .radius(k.radius.md)
        .clip_soft(0.0);
    match game.image_url.as_deref() {
        Some(url) => match s.images.pixels(url) {
            Some(pixels) => tile.pixels_fit(&pixels, SurfaceFit::Fill),
            None => tile,
        },
        None => row()
            .w(width)
            .h((width * 1.15).round())
            .radius(k.radius.md)
            .fill(k.c.layer_02)
            .center()
            .child(icon(&icons::GAMEPAD, (width * 0.5).round()).color(k.c.icon_muted)),
    }
}

pub(super) fn matches_lineup(entry: &BonusHuntViewEntriesItem, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || [
            entry.title.as_str(),
            entry.provider.as_str(),
            entry.badge.as_deref().unwrap_or(""),
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(&query))
}

/// Search, Order by, Shuffle and Supers last (`bonus-hunt-workspace.tsx`).
fn tools(s: &State, hunt: &BonusHuntView, k: &Kit, layer: &mut Vec<El>) -> El {
    let busy = s.hunts.busy;
    let search = TextInput::new(&s.hunts.lineup)
        .placeholder("Search this lineup…")
        .leading_icon(k.glyph.search)
        .width(None)
        .on_edit(|s: &mut Shell| {
            let s = s.stream_mut();
            &mut s.hunts.lineup
        })
        .build(k)
        .key("lineup-search");
    let mut tools = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(col().grow(1.0).shrink().min_w(140.0).child(search));
    if !active(hunt) {
        return tools;
    }
    let orders: Vec<super::Order> = super::Order::ALL
        .into_iter()
        .filter(|order| order.ids(hunt).is_some())
        .collect();
    let labels: Vec<&str> = orders.iter().map(|order| order.label()).collect();
    tools = tools
        .child(
            Select::new("lineup-order", &labels)
                .placeholder("Order by…")
                .current(None)
                .width(150.0)
                .disabled(busy)
                .open(s.hunts.picker == Some(Picker::Order))
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    toggle(s, Picker::Order)
                })
                .on_close(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.hunts.picker = None
                })
                .on_choose(|s: &mut Shell, value: &str, _| {
                    let s = s.stream_mut();
                    s.hunts.picker = None;
                    let ids = shown(s).and_then(|hunt| {
                        super::Order::ALL
                            .into_iter()
                            .find(|order| order.label() == value)
                            .and_then(|order| order.ids(hunt))
                            .cloned()
                    });
                    if let Some(ids) = ids {
                        sort(s, &ids);
                    }
                })
                .build(k, layer),
        )
        .child(
            button(k, "Shuffle", ButtonVariant::Ghost, busy, |s: &mut Shell| {
                shuffle(s.stream_mut())
            })
            .key("shuffle"),
        )
        .child(
            button(k, "Supers last", ButtonVariant::Ghost, busy, |s| {
                let s = s.stream_mut();
                let ids = shown(s).map(|hunt| hunt.orders.supers_last.clone());
                if let Some(ids) = ids {
                    sort(s, &ids);
                }
            })
            .key("supers-last"),
        );
    tools
}

/// Column widths; the game takes what is left.
struct Columns {
    number: f32,
    stake: f32,
    /// The return, and beside it the multiplier; `None` puts the multiplier under the return.
    payout: f32,
    multiplier: Option<f32>,
    actions: f32,
}

impl Columns {
    fn new(compact: bool, phase: &BonusHuntViewPhase) -> Self {
        let actions = match phase {
            BonusHuntViewPhase::Collecting { .. } => 4.0 * 24.0 + 3.0 * 2.0,
            BonusHuntViewPhase::Opening { .. } => 24.0,
            BonusHuntViewPhase::Completed { .. } | BonusHuntViewPhase::Archived { .. } => 0.0,
        };
        if compact {
            Self {
                number: 22.0,
                stake: 100.0,
                payout: 128.0,
                multiplier: None,
                actions,
            }
        } else {
            Self {
                number: 28.0,
                stake: 124.0,
                payout: 124.0,
                multiplier: Some(84.0),
                actions,
            }
        }
    }
}

/// A right-aligned amount with an optional smaller line beneath it.
fn amount(k: &Kit, width: f32, main: String, color: Color, detail: Option<String>) -> El {
    let mut cell = col().w(width).gap(1.0).items_end().child(
        text(main)
            .font(k.ty.ui)
            .color(color)
            .align(Align::End)
            .truncate(),
    );
    if let Some(detail) = detail {
        cell = cell.child(
            text(detail)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .align(Align::End)
                .truncate(),
        );
    }
    cell
}

fn header(k: &Kit, hunt: &BonusHuntView, columns: &Columns) -> El {
    let muted = k.c.text_muted;
    let label = |copy: String, width: f32| {
        text(copy)
            .font(k.ty.small_medium)
            .color(muted)
            .w(width)
            .align(Align::End)
            .truncate()
    };
    let code = hunt.currency_code.to_string();
    let mut line = row()
        .key("lineup-header")
        .w_full()
        .gap(8.0)
        .px(8.0)
        .py(6.0)
        .center_y()
        .child(
            text("#")
                .font(k.ty.small_medium)
                .color(muted)
                .w(columns.number),
        )
        .child(
            text("Game / variant")
                .font(k.ty.small_medium)
                .color(muted)
                .grow(1.0)
                .ml(ART_WIDTH + 10.0),
        )
        .child(label(format!("Stake · {code}"), columns.stake));
    line = match columns.multiplier {
        Some(width) => line
            .child(label(format!("Return · {code}"), columns.payout))
            .child(label("Multiplier".into(), width)),
        None => line.child(label(format!("Return · {code}"), columns.payout)),
    };
    if columns.actions > 0.0 {
        line = line.child(el().w(columns.actions));
    }
    line
}

fn icon_action(
    k: &Kit,
    glyph: &'static rune::Icon,
    label: String,
    disabled: bool,
    f: impl Fn(&mut Shell) + 'static,
) -> El {
    IconButton::new(glyph)
        .variant(IconButtonVariant::GhostMuted)
        .label(label.clone())
        .help(label)
        .disabled(disabled)
        .on_press(f)
        .build(k)
}

/// The row's actions (`bonus-hunt-table.tsx`): reorder, edit and remove while collecting an unopened bonus; correct a
/// recorded payout or open another bonus while opening.
fn actions(s: &State, hunt: &BonusHuntView, k: &Kit, index: usize, columns: &Columns) -> El {
    let busy = s.hunts.busy;
    let entry = &hunt.entries[index];
    let id = entry.id.to_string();
    let title = entry.title.clone();
    let mut cell = row().w(columns.actions).gap(2.0).center_y();
    match &hunt.phase {
        BonusHuntViewPhase::Collecting { .. } => {
            let searching = !s.hunts.lineup.text.trim().is_empty();
            cell = cell
                .child(icon_action(
                    k,
                    k.glyph.chevron_up,
                    format!("Move {title} up"),
                    busy || searching || index == 0,
                    move |s| {
                        let s = s.stream_mut();
                        move_entry(s, index, true)
                    },
                ))
                .child(icon_action(
                    k,
                    k.glyph.chevron_down,
                    format!("Move {title} down"),
                    busy || searching || index + 1 == hunt.entries.len(),
                    move |s| {
                        let s = s.stream_mut();
                        move_entry(s, index, false)
                    },
                ));
            if entry.opened {
                // A recorded bonus is corrected while opening; its slots stay so the arrows line up.
                cell = cell.child(el().w(24.0)).child(el().w(24.0));
            } else {
                let edited = entry.clone();
                cell = cell
                    .child(
                        icon_action(k, &icons::PENCIL, format!("Edit {title}"), busy, move |s| {
                            let s = s.stream_mut();
                            bonus::open_edit(s, &edited)
                        })
                        .key(format!("edit-{id}")),
                    )
                    .child(
                        icon_action(
                            k,
                            &icons::TRASH,
                            format!("Remove {title}"),
                            busy,
                            move |s| {
                                let s = s.stream_mut();
                                command(s, json!({ "kind": "remove", "entryId": id }))
                            },
                        )
                        .key(format!("remove-{}", entry.id)),
                    );
            }
        }
        BonusHuntViewPhase::Opening { current_entry_id } => {
            if entry.opened {
                let text = entry.payout_text.clone().unwrap_or_default();
                cell = cell.child(icon_action(
                    k,
                    &icons::PENCIL,
                    format!("Edit payout for {title}"),
                    busy,
                    move |s| {
                        let s = s.stream_mut();
                        s.hunts.correcting = Some(id.clone());
                        s.hunts.payout = TextEdit::new(text.clone());
                        preview_payout(s);
                    },
                ));
            } else if *current_entry_id != entry.id {
                // Unopened bonuses after the current one can be opened next.
                let next = entry.clone();
                cell = cell.child(icon_action(
                    k,
                    &icons::PLAY,
                    format!("Open {title}"),
                    busy,
                    move |s| {
                        let s = s.stream_mut();
                        select(s, &next)
                    },
                ));
            }
        }
        BonusHuntViewPhase::Completed { .. } | BonusHuntViewPhase::Archived { .. } => {}
    }
    cell
}

fn entry_row(s: &State, hunt: &BonusHuntView, k: &Kit, index: usize, columns: &Columns) -> El {
    let entry = &hunt.entries[index];
    let r = theme::rose();
    let current = matches!(&hunt.phase, BonusHuntViewPhase::Opening { current_entry_id } if *current_entry_id == entry.id);
    let foreign = entry.currency != hunt.currency_code;
    let number: El = if current {
        icon(&icons::PLAY, 12.0).color(r.foam).w(columns.number)
    } else {
        text(format!("{}", index + 1))
            .font(k.ty.small)
            .color(k.c.text_muted)
            .w(columns.number)
    };
    let mut name = row().gap(6.0).center_y().child(
        text(entry.title.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .truncate()
            .shrink()
            .help_when_truncated(entry.title.clone()),
    );
    if let Some(badge) = &entry.badge {
        name = name.child(
            row()
                .px(6.0)
                .py(1.0)
                .radius(999.0)
                .border(1.0, k.alpha(r.iris, 0.5))
                .child(
                    text(badge.clone())
                        .font(k.ty.small_medium)
                        .color(r.iris)
                        .truncate(),
                )
                .max_w(110.0),
        );
    }
    if !entry.note.is_empty() {
        name = name.child(
            text("Note")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .help(entry.note.clone()),
        );
    }
    let game = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(10.0)
        .center_y()
        .child(art(s, k, &entry.game, ART_WIDTH))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(name)
                .child(
                    text(entry.provider.clone())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate(),
                ),
        );
    let stake = amount(
        k,
        columns.stake,
        entry.converted_stake.clone(),
        k.c.text_base,
        foreign.then(|| entry.stake.clone()),
    );
    let (payout, payout_detail) = match &entry.payout {
        Some(payout) => (
            payout.clone(),
            entry.native_payout.clone().filter(|_| foreign),
        ),
        None => (
            "—".to_string(),
            entry
                .expected
                .as_ref()
                .map(|expected| format!("exp. {expected}")),
        ),
    };
    let multiplier = entry.multiplier.clone().unwrap_or_else(|| "—".into());
    let multiplier_color = if entry.opened { r.iris } else { k.c.text_muted };
    let mut line = row()
        .key(format!("bonus-{}", entry.id))
        .w_full()
        .h(ROW_HEIGHT)
        .gap(8.0)
        .px(8.0)
        .center_y()
        .radius(k.radius.md)
        .child(number)
        .child(game)
        .child(stake);
    line = match columns.multiplier {
        Some(width) => line
            .child(amount(
                k,
                columns.payout,
                payout,
                k.c.text_base,
                payout_detail,
            ))
            .child(
                row()
                    .w(width)
                    .gap(4.0)
                    .center_y()
                    .justify_end()
                    .child(if entry.opened {
                        icon(k.glyph.check_small, 12.0).color(k.c.success.fg)
                    } else {
                        el()
                    })
                    .child(text(multiplier).font(k.ty.ui).color(multiplier_color)),
            ),
        // Beside the dock the multiplier reads under the return.
        None => line.child(amount(
            k,
            columns.payout,
            payout,
            k.c.text_base,
            Some(if entry.opened {
                format!("✓ {multiplier}")
            } else {
                payout_detail.unwrap_or(multiplier)
            }),
        )),
    };
    if columns.actions > 0.0 {
        line = line.child(actions(s, hunt, k, index, columns));
    }
    if current {
        line.fill(k.alpha(r.foam, 0.10))
            .border(1.0, k.alpha(r.foam, 0.35))
    } else if entry.opened {
        line.fill(k.alpha(k.c.layer_02, 0.5))
    } else {
        line
    }
}

/// The lineup panel: heading with Add game while collecting, the arranging tools, and the table.
pub(super) fn lineup(s: &State, hunt: &BonusHuntView, k: &Kit, layer: &mut Vec<El>) -> El {
    let collecting = matches!(hunt.phase, BonusHuntViewPhase::Collecting { .. });
    let hint = match hunt.phase {
        BonusHuntViewPhase::Collecting { .. } => "Arrange the opening order with the arrows.",
        BonusHuntViewPhase::Opening { .. } => {
            "The highlighted bonus is being opened; press play to open another."
        }
        BonusHuntViewPhase::Completed { .. } | BonusHuntViewPhase::Archived { .. } => {
            "Every result as it was recorded."
        }
    };
    let mut heading = row().w_full().gap(12.0).center_y().child(
        col()
            .grow(1.0)
            .gap(2.0)
            .child(ui::section(k, &format!("Bonuses ({})", hunt.entries.len())))
            .child(ui::caption(k, hint)),
    );
    if collecting {
        heading = heading.child(
            rune_kit::Button::new("Add game")
                .icon(&icons::PLUS)
                .variant(ButtonVariant::Contrast)
                .disabled(s.hunts.busy)
                .on_press(|s: &mut Shell| bonus::open_add(s.stream_mut()))
                .build(k)
                .key("add-game"),
        );
    }
    let mut panel = ui::panel(k).key("hunt-entries").child(heading);
    if hunt.entries.is_empty() {
        return panel.child(ui::paragraph(
            k,
            "No bonuses collected yet. Add a game from the full Rainbet catalogue to start the lineup.",
        ));
    }
    let columns = Columns::new(compact(s), &hunt.phase);
    panel = panel.child(tools(s, hunt, k, layer));
    let mut table = col()
        .key("lineup-table")
        .w_full()
        .gap(2.0)
        .child(header(k, hunt, &columns))
        .child(ui::divider(k));
    let mut listed = 0;
    for index in 0..hunt.entries.len() {
        if !matches_lineup(&hunt.entries[index], &s.hunts.lineup.text) {
            continue;
        }
        listed += 1;
        table = table.child(entry_row(s, hunt, k, index, &columns));
    }
    if listed == 0 {
        table = table.child(ui::paragraph(k, "No bonuses match this search."));
    }
    panel = panel.child(table);
    if collecting && !s.hunts.lineup.text.trim().is_empty() {
        panel = panel.child(ui::caption(
            k,
            "Clear the search to reorder the full lineup.",
        ));
    }
    panel
}
