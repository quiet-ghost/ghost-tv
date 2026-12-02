//! The OBS hunt overlay drawn natively, from the service's formatted `HuntOverlayView`. Sizes follow the browser
//! source's 1200 px board (`apps/overlay/src/hunt-overlay.css`) and scale to the width given, so the preview matches
//! what viewers see.

use rune::tok::TextStyle;
use rune::{Color, El, col, row, text};
use rune_kit::Kit;
use stream_contract::{
    HuntOverlayCard, HuntOverlayRow, HuntOverlayView, HuntOverlayViewDisplay,
    HuntOverlayViewDisplayHuntSectionsItem as Section,
};

/// The browser source's board width, which every size below is relative to.
const BOARD: f32 = 1200.0;
const ROW: f32 = 56.0;

struct Paint<'a> {
    k: &'a Kit,
    /// Points per board pixel.
    f: f32,
    scale: f32,
    background: Color,
    panel: Color,
    text: Color,
    muted: Color,
    accent: Color,
}

impl Paint<'_> {
    fn style(&self, px: f32, weight: f32) -> TextStyle {
        TextStyle {
            size: px * self.f,
            weight,
            line_height: px * self.f * 1.35,
            ..self.k.ty.ui
        }
    }

    fn words(&self, copy: impl Into<String>, px: f32, weight: f32, color: Color) -> El {
        text(copy.into()).font(self.style(px, weight)).color(color)
    }

    fn panel(&self) -> El {
        col()
            .w_full()
            .radius(17.0 * self.f)
            .px(24.0 * self.f)
            .py(22.0 * self.f)
            .fill(self.panel)
    }

    fn badge(&self, label: &str) -> El {
        row()
            .px(8.0 * self.f)
            .py(4.0 * self.f)
            .radius(6.0 * self.f)
            .fill(self.accent.alpha(0.12))
            .border(1.0, self.accent.alpha(0.55))
            .child(
                self.words(label, 15.0 * self.scale, 750.0, self.accent)
                    .truncate(),
            )
    }

    fn card(&self, card: &HuntOverlayCard) -> El {
        let mut copy = col().grow(1.0).gap(2.0 * self.f).child(self.words(
            card.label.as_str(),
            16.0,
            600.0,
            self.accent,
        ));
        let mut name = row().gap(10.0 * self.f).center_y().child(
            self.words(card.title.as_str(), 25.0 * self.scale, 700.0, self.text)
                .truncate()
                .shrink(),
        );
        if let Some(badge) = &card.badge {
            name = name.child(self.badge(badge));
        }
        copy = copy.child(name);
        if let Some(value) = &card.value {
            copy = copy.child(
                self.words(value.as_str(), 22.0 * self.scale, 400.0, self.text)
                    .wrap()
                    .w_full(),
            );
        }
        if let Some(bet) = &card.bet {
            copy = copy.child(self.words(bet.as_str(), 17.0, 400.0, self.muted));
        }
        if let Some(detail) = &card.detail {
            copy = copy.child(
                self.words(detail.as_str(), 16.0, 400.0, self.muted)
                    .truncate(),
            );
        }
        let mut line = row().w_full().gap(16.0 * self.f).center_y();
        if let Some(initial) = &card.initial {
            line = line.child(
                row()
                    .w(76.0 * self.f)
                    .h(90.0 * self.f)
                    .center_y()
                    .justify_center()
                    .radius(10.0 * self.f)
                    .fill(self.background)
                    .child(self.words(initial.as_str(), 40.0, 700.0, self.accent)),
            );
        }
        line.child(copy)
    }

    fn games(&self, rows: &[HuntOverlayRow], footer: &str, row_count: usize) -> El {
        // Column shares of the table, as the overlay's grid sets them (6%, 46%, 24%, 24%).
        let inner = (BOARD - 2.0 * 24.0 - 2.0 * 24.0) * self.f;
        let widths = [inner * 0.06, inner * 0.46, inner * 0.24, inner * 0.24];
        let cell = |width: f32, right: bool, content: El| {
            let cell = row().w(width).center_y().child(content);
            if right { cell.justify_end() } else { cell }
        };
        let head = |label: &str, index: usize| {
            cell(
                widths[index],
                index >= 2,
                self.words(label, 21.0, 450.0, self.muted),
            )
        };
        let mut table = col().w_full().child(
            row()
                .pb(12.0 * self.f)
                .child(head("#", 0))
                .child(head("Game", 1))
                .child(head("Bet size", 2))
                .child(head("Payout", 3)),
        );
        let mut body = col().w_full().h(row_count as f32 * ROW * self.f);
        if rows.is_empty() {
            body = body
                .center_y()
                .items_center()
                .justify_center()
                .child(self.words(
                    "Add games to your hunt to fill the opening queue.",
                    21.0,
                    400.0,
                    self.muted,
                ));
        }
        for game in rows.iter().take(row_count) {
            let ink = if game.current { self.accent } else { self.text };
            let mut name = row().gap(10.0 * self.f).center_y().child(
                self.words(
                    game.title.as_str(),
                    25.0 * self.scale,
                    if game.current { 700.0 } else { 400.0 },
                    ink,
                )
                .truncate()
                .shrink(),
            );
            if let Some(badge) = &game.badge {
                name = name.child(self.badge(badge));
            }
            let payout = match (&game.payout, &game.multiplier) {
                (Some(payout), Some(multiplier)) => col()
                    .items_end()
                    .child(self.words(payout.as_str(), 24.0 * self.scale, 400.0, ink))
                    .child(self.words(multiplier.as_str(), 14.0, 400.0, self.muted)),
                _ => col().child(self.words("—", 24.0 * self.scale, 400.0, ink)),
            };
            let mut line = row()
                .w_full()
                .h(ROW * self.f)
                .center_y()
                .child(
                    cell(
                        widths[0],
                        false,
                        self.words(
                            game.position.to_string(),
                            25.0 * self.scale,
                            400.0,
                            self.muted,
                        ),
                    )
                    .pl(8.0 * self.f),
                )
                .child(cell(widths[1], false, name).pr(14.0 * self.f))
                .child(cell(
                    widths[2],
                    true,
                    self.words(game.bet.as_str(), 24.0 * self.scale, 400.0, ink),
                ))
                .child(cell(widths[3], true, payout));
            if game.current {
                line = line.radius(7.0 * self.f).fill(self.accent.alpha(0.12));
            }
            body = body.child(line);
        }
        table = table.child(body);
        self.panel()
            .pt(16.0 * self.f)
            .pb(12.0 * self.f)
            .child(table)
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .pt(10.0 * self.f)
                    .child(self.words(footer, 14.0, 400.0, self.muted)),
            )
    }
}

fn colour(hex: &str, fallback: Color) -> Color {
    rune::color::hex(hex).unwrap_or(fallback)
}

/// The overlay at `width` points wide (the board keeps the browser source's proportions).
pub fn view(k: &Kit, overlay: &HuntOverlayView, width: f32) -> El {
    let colors = &overlay.colors;
    let opacity = overlay.opacity as f32;
    let paint = Paint {
        k,
        f: width / BOARD,
        scale: overlay.text_scale as f32,
        background: colour(&colors.background, k.c.page).alpha(opacity),
        panel: colour(&colors.panel, k.c.layer_01).alpha(opacity),
        text: colour(&colors.text, k.c.text_base),
        muted: colour(&colors.muted, k.c.text_muted),
        accent: colour(&colors.accent, k.c.text_accent),
    };
    let f = paint.f;
    let HuntOverlayViewDisplay::Hunt {
        metrics,
        missing_rates,
        sections,
        ..
    } = &overlay.display
    else {
        return col()
            .w(width)
            .h(width * 0.4)
            .center_y()
            .items_center()
            .justify_center()
            .radius(22.0 * f)
            .border(1.0, k.c.border_weak)
            .child(
                text("Hidden: the browser source is transparent.")
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            );
    };
    let mut board = col()
        .key("overlay-board")
        .w(width)
        .padding(24.0 * f)
        .gap(16.0 * f)
        .radius(22.0 * f)
        .fill(paint.background);
    if !metrics.is_empty() {
        let mut grid = row().w_full().equal_columns(2).gaps(12.0 * f, 32.0 * f);
        for metric in metrics {
            let size = 30.0
                * paint
                    .scale
                    .min(16.0 / metric.value.chars().count().max(1) as f32);
            grid = grid.child(
                row()
                    .w_full()
                    .gap(16.0 * f)
                    .center_y()
                    .child(
                        paint
                            .words(
                                metric.label.as_str(),
                                24.0 * paint.scale,
                                400.0,
                                paint.muted,
                            )
                            .truncate()
                            .grow(1.0),
                    )
                    .child(paint.words(metric.value.as_str(), size, 700.0, paint.text)),
            );
        }
        board = board.child(paint.panel().child(grid));
    }
    if let Some(missing) = missing_rates {
        board = board.child(
            paint
                .words(missing.as_str(), 18.0, 400.0, paint.accent)
                .px(16.0 * f),
        );
    }
    // Current game and previous win share a row; highlights and the lineup take the full width.
    let mut halves: Vec<El> = Vec::new();
    let flush = |board: El, halves: &mut Vec<El>| {
        if halves.is_empty() {
            return board;
        }
        let pair = halves
            .drain(..)
            .fold(row().w_full().gap(16.0 * f), |line, half| {
                line.child(half.grow(1.0))
            });
        board.child(pair)
    };
    for section in sections {
        match section {
            Section::Card { card } => {
                halves.push(paint.panel().child(paint.card(card)));
                if halves.len() == 2 {
                    board = flush(board, &mut halves);
                }
            }
            Section::Pair { cards } => {
                board = flush(board, &mut halves);
                board = board.child(
                    paint.panel().child(
                        row()
                            .w_full()
                            .gap(32.0 * f)
                            .child(paint.card(&cards[0]).grow(1.0))
                            .child(paint.card(&cards[1]).grow(1.0)),
                    ),
                );
            }
            Section::Games { rows, footer } => {
                board = flush(board, &mut halves);
                board = board.child(paint.games(rows, footer, overlay.row_count.get() as usize));
            }
        }
    }
    flush(board, &mut halves)
}
