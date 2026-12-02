//! The account (`/api/wallet/view`): funding totals, the balance-based check, the balance window's wallet movements, and
//! the balance settings (`PUT /api/wallet/settings`). Transfers track funding, not gaming profit; missing balances or
//! coverage stay unavailable rather than zero, and the service decides when the balance check is ready. The service
//! also filters and pages the movements, so the client never matches or counts formatted amounts.

use crate::StreamState;
use ghost_kernel::Shell;
use std::collections::HashMap;

use rune::tok::TextStyle;
use rune::{Color, El, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, SegmentedControl, Select, TextInput};
use serde_json::Value;
use stream_contract::{
    Currency, LedgerTone, ToolGrant, WalletMovementView, WalletSettings,
    WalletSettingsBalancesVariant1, WalletSettingsWithdrawals, WalletTotalsView, WalletView,
    WalletViewCombined,
};

use super::hunts::CURRENCIES;
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::ui;
use crate::service::client::{Method, ServiceError, parse};

const TABS: [&str; 3] = ["Movements", "Native totals", "Balance settings"];
const KINDS: [&str; 4] = ["All", "Deposits", "Withdrawals", "Rewards"];
/// The `kind` query value for each of `KINDS`.
const KIND_QUERY: [&str; 4] = ["all", "deposit", "withdrawal", "reward"];
const COVERAGE: [&str; 3] = ["Unknown", "None through a date", "All imported"];
const SETTINGS_TAB: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The view at this path; a reply for a path the filters no longer ask for is dropped.
    Load(String),
    Save,
    Rates,
}

/// Fetching reference rates, which the combined USD estimate needs.
#[derive(Default)]
pub enum Rates {
    #[default]
    Idle,
    Loading,
    Done,
    Failed(String),
}

/// One currency's balance checkpoint, as typed. Both blank means unknown, not zero.
pub struct BalanceRow {
    pub currency: Currency,
    pub opening: TextEdit,
    pub closing: TextEdit,
}

/// The balance settings form, starting from what the service saved.
pub struct BalanceForm {
    pub rewards_are_cash: bool,
    pub coverage: usize,
    pub through: TextEdit,
    pub checkpoints: bool,
    pub from: TextEdit,
    pub to: TextEdit,
    pub rows: Vec<BalanceRow>,
    pub complete: bool,
    pub adding: bool,
}

impl BalanceForm {
    /// The saved settings, with a row for each of `currencies` (those with activity or saved balances).
    fn from(settings: &WalletSettings, currencies: &[Currency]) -> Self {
        let (coverage, through) = match &settings.withdrawals {
            WalletSettingsWithdrawals::Unknown => (0, String::new()),
            WalletSettingsWithdrawals::NoneThrough(date) => (1, date.to_string()),
            WalletSettingsWithdrawals::Imported => (2, String::new()),
        };
        fn saved<V: std::ops::Deref<Target = String>>(
            side: Option<&HashMap<Currency, V>>,
            currency: &Currency,
        ) -> String {
            side.and_then(|amounts| amounts.get(currency))
                .map(|amount| amount.as_str().to_string())
                .unwrap_or_default()
        }
        let balances = settings.balances.as_ref();
        Self {
            rewards_are_cash: settings.rewards_are_cash,
            coverage,
            through: TextEdit::new(through),
            checkpoints: balances.is_some(),
            from: TextEdit::new(balances.map(|b| b.from.to_string()).unwrap_or_default()),
            to: TextEdit::new(balances.map(|b| b.to.to_string()).unwrap_or_default()),
            rows: currencies
                .iter()
                .map(|currency| BalanceRow {
                    currency: *currency,
                    opening: TextEdit::new(saved(balances.map(|b| &b.opening), currency)),
                    closing: TextEdit::new(saved(balances.map(|b| &b.closing), currency)),
                })
                .collect(),
            complete: balances.is_some_and(|b| b.complete_coverage),
            adding: false,
        }
    }

    /// The settings to save, or what to fix first. Rows left blank are unknown and not sent. The service checks again.
    fn settings(&self) -> Result<WalletSettings, String> {
        fn field<T: std::str::FromStr>(
            edit: &TextEdit,
            problem: impl Fn() -> String,
        ) -> Result<T, String> {
            edit.text.trim().parse().map_err(|_| problem())
        }
        let withdrawals = match self.coverage {
            1 => WalletSettingsWithdrawals::NoneThrough(field(&self.through, || {
                "Enter the date withdrawals are confirmed through, as YYYY-MM-DD.".into()
            })?),
            2 => WalletSettingsWithdrawals::Imported,
            _ => WalletSettingsWithdrawals::Unknown,
        };
        let balances = if self.checkpoints {
            let mut opening = HashMap::new();
            let mut closing = HashMap::new();
            for row in &self.rows {
                let blank = |edit: &TextEdit| edit.text.trim().is_empty();
                match (blank(&row.opening), blank(&row.closing)) {
                    (true, true) => continue,
                    (false, false) => {}
                    _ => {
                        return Err(format!(
                            "Enter both opening and closing {} balances, or leave both blank if unknown.",
                            row.currency
                        ));
                    }
                }
                let amount = |label: &str| {
                    format!(
                        "Enter the {label} {} balance as a number, or 0 if none.",
                        row.currency
                    )
                };
                opening.insert(row.currency, field(&row.opening, || amount("opening"))?);
                closing.insert(row.currency, field(&row.closing, || amount("closing"))?);
            }
            if opening.is_empty() {
                return Err("Enter opening and closing balances for at least one currency.".into());
            }
            let date = |label: &'static str| move || format!("Enter the {label} as YYYY-MM-DD.");
            Some(WalletSettingsBalancesVariant1 {
                from: field(&self.from, date("first day"))?,
                to: field(&self.to, date("last day"))?,
                opening,
                closing,
                complete_coverage: self.complete,
            })
        } else {
            None
        };
        Ok(WalletSettings {
            withdrawals,
            rewards_are_cash: self.rewards_are_cash,
            balances,
        })
    }
}

#[derive(Default)]
pub struct WalletPage {
    pub view: Option<WalletView>,
    pub form: Option<BalanceForm>,
    pub tab: usize,
    pub kind: usize,
    pub search: TextEdit,
    /// The requested movements page, from 0; the service clamps it to the pages there are.
    pub movements_page: usize,
    /// The movement whose details are shown, by ID.
    pub open: Option<String>,
    pub rates: Rates,
    pub busy: bool,
    pub saved: bool,
    pub error: Option<String>,
}

fn send(s: &mut State, purpose: Purpose, method: Method, path: &str, body: Option<Value>) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Wallet(purpose),
        method,
        path: path.into(),
        body,
    }));
}

/// The view's path for the current movement filters.
pub fn path(page: &WalletPage) -> String {
    let mut path = String::from("/api/wallet/view?profile=owner");
    if let Some(kind) = KIND_QUERY.get(page.kind).filter(|kind| **kind != "all") {
        path.push_str(&format!("&kind={kind}"));
    }
    let search = page.search.text.trim();
    if !search.is_empty() {
        path.push_str(&format!("&search={}", ui::encode(search)));
    }
    if page.movements_page > 0 {
        path.push_str(&format!("&page={}", page.movements_page + 1));
    }
    path
}

pub fn load(s: &mut State) {
    let path = path(&s.wallet);
    send(s, Purpose::Load(path.clone()), Method::Get, &path, None);
}

/// New filters start from the first page.
fn refilter(s: &mut State) {
    s.wallet.movements_page = 0;
    load(s);
}

fn clear_filters(s: &mut State) {
    s.wallet.kind = 0;
    s.wallet.search = TextEdit::default();
    refilter(s);
}

fn update_rates(s: &mut State) {
    s.wallet.rates = Rates::Loading;
    send(
        s,
        Purpose::Rates,
        Method::Post,
        "/api/fx/refresh?profile=owner",
        None,
    );
}

fn save(s: &mut State) {
    let Some(form) = &s.wallet.form else { return };
    let body = form
        .settings()
        .and_then(|settings| serde_json::to_value(settings).map_err(|error| error.to_string()));
    match body {
        Ok(body) => {
            s.wallet.busy = true;
            s.wallet.saved = false;
            s.wallet.error = None;
            send(
                s,
                Purpose::Save,
                Method::Put,
                "/api/wallet/settings?profile=owner",
                Some(body),
            );
        }
        Err(message) => s.wallet.error = Some(message),
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Load(asked) if asked == path(&s.wallet) => match parse::<WalletView>(result) {
            Ok(view) => {
                // A form with unsaved edits is kept; otherwise it follows what was saved.
                if s.wallet.form.is_none() || s.wallet.saved {
                    s.wallet.form =
                        Some(BalanceForm::from(&view.settings, &view.balance_currencies));
                }
                s.wallet.movements_page = (view.movements.page.get() as usize).saturating_sub(1);
                s.wallet.error = None;
                s.wallet.view = Some(view);
            }
            Err(error) => s.wallet.error = Some(error.message()),
        },
        // Filters changed while this was on its way; the newer request answers.
        Purpose::Load(_) => {}
        Purpose::Save => {
            s.wallet.busy = false;
            match result {
                Ok(_) => {
                    s.wallet.saved = true;
                    load(s);
                }
                Err(error) => s.wallet.error = Some(error.message()),
            }
        }
        Purpose::Rates => match result {
            Ok(_) => {
                s.wallet.rates = Rates::Done;
                load(s);
            }
            Err(error) => s.wallet.rates = Rates::Failed(error.message()),
        },
    }
}

fn form_mut(s: &mut State) -> &mut BalanceForm {
    s.wallet.form.get_or_insert_with(|| {
        BalanceForm::from(
            &WalletSettings {
                withdrawals: WalletSettingsWithdrawals::Unknown,
                rewards_are_cash: false,
                balances: None,
            },
            &[Currency::Usd],
        )
    })
}

/// "1 deposit", "3 deposits".
fn plural(count: i64, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn tone_color(k: &Kit, tone: &LedgerTone) -> Color {
    match tone {
        LedgerTone::Profit => k.c.success.fg,
        LedgerTone::Loss => k.c.danger.fg,
        LedgerTone::Even => k.c.text_muted,
    }
}

/// Green when confirmed, amber while it still needs something.
fn state_color(k: &Kit, ok: bool) -> Color {
    if ok { k.c.success.fg } else { k.c.warning.fg }
}

fn totals_rows(k: &Kit, totals: &WalletTotalsView) -> El {
    let unavailable = "Unavailable";
    [
        ("Deposits", totals.deposits.as_str()),
        ("Withdrawals", totals.withdrawals.as_str()),
        ("Rewards", totals.rewards.as_str()),
        ("Net funding", totals.net_funding.as_str()),
        ("Gaming result", totals.gaming_pnl.as_str()),
        (
            "Gaming + cash rewards",
            totals.rewards_inclusive.as_deref().unwrap_or(unavailable),
        ),
        (
            "Balance-based result",
            totals.balance_result.as_deref().unwrap_or(unavailable),
        ),
        (
            "Unexplained difference",
            totals.difference.as_deref().unwrap_or(unavailable),
        ),
    ]
    .iter()
    .fold(col().w_full().gap(6.0), |column, (label, value)| {
        column.child(ui::field(k, label, *value))
    })
}

/// The headline result over the account period, as a USD reference estimate.
fn headline(view: &WalletView, k: &Kit) -> El {
    let (label, amount, color) = match &view.combined {
        WalletViewCombined::Ready { headline, .. } => (
            headline.label.as_str(),
            headline.amount.as_str(),
            tone_color(k, &headline.tone),
        ),
        WalletViewCombined::Unavailable { .. } => {
            let label = if view.coverage.cash_rewards {
                "Gaming + cash rewards"
            } else {
                "Gaming PnL"
            };
            (label, "Rates needed", k.c.text_muted)
        }
    };
    ui::panel(k)
        .key("wallet-headline")
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text("ACCOUNT PERFORMANCE")
                        .font(k.ty.small_medium)
                        .color(crate::app::theme::rose().rose),
                )
                .child(ui::badge(k, "USD reference estimate", k.c.text_muted)),
        )
        .child(ui::caption(k, label))
        .child(
            text(amount)
                .key("wallet-result")
                .font(
                    TextStyle {
                        size: 36.0,
                        ..k.ty.body_medium
                    }
                    .lh(44.0),
                )
                .color(color),
        )
        .child(
            text(format!("Period: {}", view.period))
                .key("wallet-period")
                .font(k.ty.ui)
                .color(k.c.text_base),
        )
        .child(
            text("Account windows cover complete exported days and do not inherit game filters. Updated At is the wallet timing proxy; exact posting time is unspecified. These are historical estimates over imported coverage, not the live Rainbet balance.")
                .wrap()
                .w_full()
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

/// What the balance check still needs, and the way to supply it.
fn coverage(view: &WalletView, k: &Kit) -> El {
    let fact = |label: &str, value: &str, color: Color| {
        ui::item(
            text(label).font(k.ty.ui).color(k.c.text_muted),
            text(value).font(k.ty.ui_medium).color(color),
        )
    };
    let balance_result = match &view.combined {
        WalletViewCombined::Ready { totals, .. } => totals.balance_result.as_deref(),
        WalletViewCombined::Unavailable { .. } => None,
    };
    let mut panel = ui::panel(k)
        .key("wallet-coverage")
        .child(ui::section(k, "Coverage"))
        .child(fact(
            "Balance check",
            if view.balance_ready {
                "Checkpoints supplied"
            } else {
                "Needs balances / coverage"
            },
            state_color(k, view.balance_ready),
        ))
        .child(fact(
            "Withdrawals",
            &view.coverage.withdrawals,
            k.c.text_base,
        ))
        .child(fact(
            "Cash rewards",
            if view.coverage.cash_rewards {
                "Confirmed"
            } else {
                "Not confirmed"
            },
            state_color(k, view.coverage.cash_rewards),
        ))
        .child(fact(
            "Balance-based result",
            balance_result.unwrap_or("Unavailable"),
            if balance_result.is_some() {
                k.c.text_base
            } else {
                k.c.text_muted
            },
        ));
    if view.unresolved > 0 {
        panel = panel.child(
            text(format!(
                "{} unresolved (pending or not cash) left out of the totals; the balance check waits.",
                plural(view.unresolved, "movement")
            ))
            .key("wallet-unresolved")
            .wrap()
            .w_full()
            .font(k.ty.small)
            .color(k.c.warning.fg),
        );
    }
    let imported = view.imported.deposits + view.imported.withdrawals + view.imported.rewards;
    panel
        .child(ui::caption(
            k,
            format!(
                "Imported {}: {}, {}, {}.",
                plural(imported, "movement"),
                plural(view.imported.deposits, "deposit"),
                plural(view.imported.withdrawals, "withdrawal"),
                plural(view.imported.rewards, "reward")
            ),
        ))
        .child(
            Button::new("Review balance settings")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.wallet.tab = SETTINGS_TAB
                })
                .build(k)
                .key("review-balance-settings"),
        )
}

/// Funding over the period: these are transfers, not gaming profit or loss.
fn funding(view: &WalletView, k: &Kit) -> El {
    let totals = match &view.combined {
        WalletViewCombined::Ready { totals, .. } => Some(totals),
        WalletViewCombined::Unavailable { .. } => None,
    };
    let value = |pick: fn(&WalletTotalsView) -> &str| totals.map_or("—", pick);
    let base = k.c.text_base;
    let cards = [
        ("Deposits", value(|t| &t.deposits)),
        ("Withdrawals", value(|t| &t.withdrawals)),
        ("Rewards", value(|t| &t.rewards)),
        ("Net funding", value(|t| &t.net_funding)),
    ];
    ui::stats(
        4,
        cards
            .iter()
            .map(|(label, amount)| ui::stat(k, label, *amount, base)),
    )
    .key("wallet-funding")
}

/// Shown while the combined estimate waits for rates: why, and the way to fetch them.
fn rates(s: &State, k: &Kit, message: Option<&str>) -> El {
    let loading = matches!(s.wallet.rates, Rates::Loading);
    let mut panel = ui::panel(k).key("wallet-rates");
    if let Some(message) = message {
        panel = panel.child(
            text(message)
                .key("wallet-unavailable")
                .wrap()
                .w_full()
                .font(k.ty.ui)
                .color(k.c.warning.fg),
        );
    }
    panel = panel.child(ui::item(
        ui::titled(
            k,
            "Reference FX · USD base",
            "Each movement and bet is valued in USD with historical central-bank reference rates (BCRA; ECB for MXN and PHP). They are reference estimates, not Rainbet's own exchange rates.",
        ),
        Button::new(if loading {
            "Loading rates…"
        } else {
            "Update rates"
        })
        .variant(ButtonVariant::Outline)
        .disabled(loading)
        .on_press(|s: &mut Shell| update_rates(s.stream_mut()))
        .build(k)
        .key("update-rates"),
    ));
    match &s.wallet.rates {
        Rates::Done => panel.child(
            text("Reference rates updated.")
                .font(k.ty.small)
                .color(k.c.success.fg),
        ),
        Rates::Failed(error) => panel.child(ui::error_text(k, "rates-error", error)),
        Rates::Idle | Rates::Loading => panel,
    }
}

/// What a movement's detail shows: its ID, the exact Rainbet amount, the export time and any linked transfer.
fn detail(k: &Kit, movement: &WalletMovementView) -> El {
    let mut lines = vec![
        format!("ID: {}", movement.id),
        format!(
            "Rainbet amount: {} ({})",
            movement.amount, movement.currency
        ),
        format!("Updated: {} (export time)", movement.at),
    ];
    if let Some(transfer) = &movement.transfer {
        lines.push(match &transfer.external {
            Some(external) => format!(
                "Method: {}. External transfer: {external} (provenance, not counted again).",
                transfer.method
            ),
            None => format!("Method: {}.", transfer.method),
        });
    }
    lines.push(
        if movement.counted {
            "Counted in the account totals."
        } else {
            "Not counted: pending, or not a cash reward type."
        }
        .into(),
    );
    lines.into_iter().fold(
        col()
            .key("movement-detail")
            .w_full()
            .gap(4.0)
            .padding(12.0)
            .radius(k.radius.md)
            .fill(k.c.layer_02),
        |column, line| {
            column.child(
                text(line)
                    .selectable(true)
                    .wrap()
                    .w_full()
                    .font(k.ty.small)
                    .color(k.c.text_base),
            )
        },
    )
}

fn movement_row(s: &State, k: &Kit, movement: &WalletMovementView) -> El {
    let mut summary = format!("{} · {}", movement.at, movement.status);
    if let Some(transfer) = &movement.transfer {
        summary.push_str(&format!(" · {}", transfer.method));
        if let Some(external) = &transfer.external {
            summary.push_str(&format!(" ({external})"));
        }
    }
    if !movement.counted {
        summary.push_str(" · not counted");
    }
    let open = s.wallet.open.as_deref() == Some(movement.id.as_str());
    let id = movement.id.clone();
    let line = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .gap(2.0)
                .child(ui::line(k, "movement", movement.type_.clone()))
                .child(ui::caption(k, summary)),
        )
        .child(
            text(movement.amount.clone())
                .font(k.ty.ui)
                .color(if movement.counted {
                    k.c.text_base
                } else {
                    k.c.text_muted
                }),
        )
        .child(
            Button::new(if open { "Hide details" } else { "Details" })
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    s.wallet.open = if s.wallet.open.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id.clone())
                    };
                })
                .build(k),
        );
    if open {
        col()
            .w_full()
            .gap(6.0)
            .child(line)
            .child(detail(k, movement))
    } else {
        line
    }
}

fn movements(s: &State, view: &WalletView, k: &Kit) -> El {
    let list = &view.movements;
    let mut panel = ui::panel(k)
        .key("wallet-movements")
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(ui::section(
                    k,
                    &format!("Account movements · {}", list.total),
                ))
                .child(rune::spacer())
                .child(
                    TextInput::new(&s.wallet.search)
                        .placeholder("Search movements…")
                        .label("Search wallet movements")
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.wallet.search
                        })
                        .on_change(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            refilter(s)
                        })
                        .build(k)
                        .key("wallet-search"),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    SegmentedControl::new(&KINDS, Some(s.wallet.kind))
                        .on_pick(|s: &mut Shell, index, _| {
                            let s = s.stream_mut();
                            s.wallet.kind = index;
                            refilter(s);
                        })
                        .fit()
                        .build(k),
                )
                .child(
                    Button::new("Clear filters")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut Shell| clear_filters(s.stream_mut()))
                        .build(k)
                        .key("clear-wallet-filters"),
                ),
        );
    if list.rows.is_empty() {
        return panel.child(ui::paragraph(
            k,
            if list.in_period > 0 {
                "No movements match these filters."
            } else {
                "No wallet movements in this period. Add deposit, withdrawal and reward exports in Imports."
            },
        ));
    }
    for movement in &list.rows {
        panel = panel.child(movement_row(s, k, movement));
    }
    let size = list.page_size.get();
    let pages = (list.total.max(0) as u64).div_ceil(size).max(1);
    panel
        .child(ui::caption(k, plural(list.total, "record")))
        .child(ui::pager(
            k,
            "movements-pager",
            list.page.get(),
            pages,
            |s: &mut Shell, page| {
                let s = s.stream_mut();
                s.wallet.movements_page = page.saturating_sub(1) as usize;
                load(s);
            },
        ))
}

fn native(view: &WalletView, k: &Kit) -> El {
    if view.native.is_empty() {
        return ui::panel(k)
            .key("wallet-native")
            .child(ui::paragraph(k, "No currency records in this period."));
    }
    view.native.iter().fold(
        col().key("wallet-native").w_full().gap(12.0),
        |column, row| {
            column.child(
                ui::panel(k)
                    .child(ui::section(k, &format!("{} totals", row.currency)))
                    .child(totals_rows(k, &row.totals)),
            )
        },
    )
}

fn input(
    k: &Kit,
    edit: &TextEdit,
    placeholder: &str,
    width: f32,
    f: impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static,
) -> El {
    TextInput::new(edit)
        .placeholder(placeholder)
        .on_edit(move |s: &mut Shell| f(s.stream_mut()))
        .build(k)
        .w(width)
}

fn settings(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut panel = ui::panel(k)
        .key("wallet-settings")
        .child(ui::section(k, "Balances & coverage"));
    if !s
        .live
        .as_ref()
        .is_some_and(|live| live.can(ToolGrant::Imports))
    {
        return panel.child(ui::paragraph(
            k,
            "Changing account settings needs the Imports tool.",
        ));
    }
    let Some(form) = &s.wallet.form else {
        return panel;
    };
    panel = panel
        .child(ui::paragraph(
            k,
            "Enter actual Rainbet holdings once per currency. The opening balance is at the start of the first day, the closing balance at the end of the last day. Leave both blank when unknown; enter 0 when confirmed empty.",
        ))
        .child(
            Checkbox::new(form.rewards_are_cash)
                .label("Completed cash reward categories (rakeback and similar) credit my Rainbet balance")
                .on_toggle(|s: &mut Shell| { let s = s.stream_mut(); form_mut(s).rewards_are_cash = !form_mut(s).rewards_are_cash })
                .build(k),
        )
        .child(ui::labelled(
            k,
            "Withdrawal coverage",
            SegmentedControl::new(&COVERAGE, Some(form.coverage))
                .on_pick(|s: &mut Shell, index, _| { let s = s.stream_mut(); form_mut(s).coverage = index })
                .fit()
                .build(k),
        ));
    if form.coverage == 1 {
        panel = panel.child(ui::labelled(
            k,
            "Confirmed through",
            input(k, &form.through, "YYYY-MM-DD", 160.0, |s| {
                &mut form_mut(s).through
            }),
        ));
    }
    panel = panel.child(
        Checkbox::new(form.checkpoints)
            .label("Use balance checkpoints")
            .on_toggle(|s: &mut Shell| {
                let s = s.stream_mut();
                form_mut(s).checkpoints = !form_mut(s).checkpoints
            })
            .build(k),
    );
    if form.checkpoints {
        panel = panel.child(
            row()
                .gap(12.0)
                .child(
                    ui::labelled(
                        k,
                        "First day",
                        input(k, &form.from, "YYYY-MM-DD", 160.0, |s| {
                            &mut form_mut(s).from
                        }),
                    )
                    .w(160.0),
                )
                .child(
                    ui::labelled(
                        k,
                        "Last day",
                        input(k, &form.to, "YYYY-MM-DD", 160.0, |s| &mut form_mut(s).to),
                    )
                    .w(160.0),
                ),
        );
        for (index, balance) in form.rows.iter().enumerate() {
            panel = panel.child(
                row()
                    .gap(12.0)
                    .items_end()
                    .child(
                        text(balance.currency.to_string())
                            .font(k.ty.ui_medium)
                            .color(k.c.text_base)
                            .w(48.0),
                    )
                    .child(
                        ui::labelled(
                            k,
                            "Opening",
                            input(
                                k,
                                &balance.opening,
                                "Amount, or 0 if none",
                                180.0,
                                move |s| &mut form_mut(s).rows[index].opening,
                            ),
                        )
                        .w(180.0),
                    )
                    .child(
                        ui::labelled(
                            k,
                            "Closing",
                            input(
                                k,
                                &balance.closing,
                                "Amount, or 0 if none",
                                180.0,
                                move |s| &mut form_mut(s).rows[index].closing,
                            ),
                        )
                        .w(180.0),
                    )
                    .child(
                        Button::new("Remove")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut Shell| {
                                let s = s.stream_mut();
                                form_mut(s).rows.remove(index);
                            })
                            .build(k),
                    ),
            );
        }
        let available: Vec<&str> = CURRENCIES
            .iter()
            .copied()
            .filter(|code| {
                !form
                    .rows
                    .iter()
                    .any(|row| row.currency.to_string() == *code)
            })
            .collect();
        if !available.is_empty() {
            panel = panel.child(ui::labelled(
                k,
                "Add a currency",
                Select::new("wallet-add-currency", &available)
                    .current(None)
                    .placeholder("Choose a currency")
                    .label("Add a currency")
                    .open(form.adding)
                    .on_toggle(|s: &mut Shell| {
                        let s = s.stream_mut();
                        form_mut(s).adding = !form_mut(s).adding
                    })
                    .on_close(|s: &mut Shell| {
                        let s = s.stream_mut();
                        form_mut(s).adding = false
                    })
                    .on_choose(|s: &mut Shell, value: &str, _| {
                        let s = s.stream_mut();
                        let form = form_mut(s);
                        form.adding = false;
                        if let Ok(currency) = value.parse::<Currency>() {
                            form.rows.push(BalanceRow {
                                currency,
                                opening: TextEdit::default(),
                                closing: TextEdit::default(),
                            });
                        }
                    })
                    .build(k, layer)
                    .w(160.0),
            ));
        }
        panel = panel.child(
            Checkbox::new(form.complete)
                .label("All deposits and withdrawals for this window are accounted for")
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    form_mut(s).complete = !form_mut(s).complete
                })
                .build(k),
        );
    }
    let mut actions = row().gap(8.0).center_y().child(
        Button::new(if s.wallet.busy {
            "Saving…"
        } else {
            "Save settings"
        })
        .variant(ButtonVariant::Contrast)
        .disabled(s.wallet.busy)
        .on_press(|s: &mut Shell| save(s.stream_mut()))
        .build(k)
        .key("save-wallet"),
    );
    actions = actions.child(
        Button::new("Discard changes")
            .variant(ButtonVariant::Ghost)
            .disabled(s.wallet.busy)
            .on_press(|s: &mut Shell| {
                let s = s.stream_mut();
                s.wallet.form = s
                    .wallet
                    .view
                    .as_ref()
                    .map(|view| BalanceForm::from(&view.settings, &view.balance_currencies));
                s.wallet.error = None;
            })
            .build(k),
    );
    if s.wallet.saved {
        actions = actions.child(ui::caption(k, "Saved."));
    }
    panel.child(actions)
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut page = col().w_full().gap(16.0).child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(rune::spacer())
            .child(
                Button::new("Refresh")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut Shell| load(s.stream_mut()))
                    .build(k),
            ),
    );
    let Some(view) = &s.wallet.view else {
        page = page.child(ui::paragraph(k, "Loading the account…"));
        return match &s.wallet.error {
            Some(error) => page.child(ui::error_text(k, "wallet-error", error)),
            None => page,
        };
    };
    page = page
        .child(
            row()
                .w_full()
                .equal_columns(2)
                .gap(12.0)
                .child(headline(view, k))
                .child(coverage(view, k)),
        )
        .child(funding(view, k));
    if let WalletViewCombined::Unavailable { message } = &view.combined {
        page = page.child(rates(s, k, Some(message)));
    }
    page = page.child(
        SegmentedControl::new(&TABS, Some(s.wallet.tab))
            .on_pick(|s: &mut Shell, index, _| {
                let s = s.stream_mut();
                s.wallet.tab = index
            })
            .fit()
            .build(k),
    );
    page = match s.wallet.tab {
        1 => page.child(native(view, k)),
        SETTINGS_TAB => {
            page = page.child(settings(s, k, layer));
            match &view.combined {
                WalletViewCombined::Ready { .. } => page.child(rates(s, k, None)),
                WalletViewCombined::Unavailable { .. } => page,
            }
        }
        _ => page.child(movements(s, view, k)),
    };
    match &s.wallet.error {
        Some(error) => page.child(ui::error_text(k, "wallet-error", error)),
        None => page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/wallet-view.json");

    fn fixture() -> Result<Value, ServiceError> {
        serde_json::from_str(VIEW).map_err(|error| ServiceError::Protocol(error.to_string()))
    }

    fn loaded() -> State {
        let mut s = State::default();
        let asked = path(&s.wallet);
        receive(&mut s, Purpose::Load(asked), fixture());
        s
    }

    fn last_path(s: &State) -> Option<String> {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => Some(call.path.clone()),
            _ => None,
        }
    }

    #[test]
    fn the_form_round_trips_the_saved_settings() {
        let s = loaded();
        let form = s.wallet.form.as_ref().expect("form");
        assert_eq!(form.rows.len(), 1);
        let settings = form.settings().expect("valid");
        let saved = &s.wallet.view.as_ref().expect("view").settings;
        assert_eq!(
            serde_json::to_value(&settings).ok(),
            serde_json::to_value(saved).ok()
        );
    }

    #[test]
    fn invalid_fields_are_named_and_nothing_is_sent() {
        let mut s = loaded();
        form_mut(&mut s).rows[0].closing = TextEdit::new("lots");
        save(&mut s);
        assert!(
            s.wallet
                .error
                .as_deref()
                .is_some_and(|error| error.contains("closing USD"))
        );
        assert!(s.commands.sent.is_empty());
        form_mut(&mut s).rows[0].closing = TextEdit::new("80");
        save(&mut s);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Put, "/api/wallet/settings?profile=owner")
        );
        assert_eq!(
            call.body
                .as_ref()
                .map(|body| body["balances"]["closing"]["USD"].clone()),
            Some("80".into())
        );
    }

    #[test]
    fn the_form_starts_with_the_currencies_present_and_leaves_unknown_ones_out() {
        let settings = WalletSettings {
            withdrawals: WalletSettingsWithdrawals::Unknown,
            rewards_are_cash: false,
            balances: None,
        };
        let mut form = BalanceForm::from(&settings, &[Currency::Usd, Currency::Ars]);
        assert_eq!(
            form.rows.iter().map(|row| row.currency).collect::<Vec<_>>(),
            [Currency::Usd, Currency::Ars]
        );
        form.checkpoints = true;
        form.from = TextEdit::new("2026-11-01");
        form.to = TextEdit::new("2026-11-10");
        assert!(
            form.settings()
                .is_err_and(|error| error.contains("at least one"))
        );
        form.rows[1].opening = TextEdit::new("5");
        assert!(
            form.settings()
                .is_err_and(|error| error.contains("both opening and closing ARS"))
        );
        form.rows[1].closing = TextEdit::new("0");
        let balances = form.settings().ok().and_then(|settings| settings.balances);
        assert_eq!(
            balances.map(|b| (
                b.opening.len(),
                b.closing
                    .get(&Currency::Ars)
                    .map(|amount| amount.as_str().to_string())
            )),
            Some((1, Some("0".into())))
        );
    }

    #[test]
    fn filters_ask_the_service_and_stale_replies_are_dropped() {
        let mut s = loaded();
        s.wallet.kind = 1;
        s.wallet.search = TextEdit::new(" weekly bonus ");
        s.wallet.movements_page = 3;
        refilter(&mut s);
        assert_eq!(
            last_path(&s).as_deref(),
            Some("/api/wallet/view?profile=owner&kind=deposit&search=weekly%20bonus")
        );
        // The reply to the unfiltered request arrives late and is ignored.
        s.wallet.view = None;
        receive(
            &mut s,
            Purpose::Load("/api/wallet/view?profile=owner".into()),
            fixture(),
        );
        assert!(s.wallet.view.is_none());
        let asked = path(&s.wallet);
        receive(&mut s, Purpose::Load(asked), fixture());
        assert!(s.wallet.view.is_some());
        clear_filters(&mut s);
        assert_eq!(
            last_path(&s).as_deref(),
            Some("/api/wallet/view?profile=owner")
        );
    }

    #[test]
    fn rates_reload_the_account_once_updated() {
        let mut s = loaded();
        update_rates(&mut s);
        assert!(matches!(s.wallet.rates, Rates::Loading));
        assert_eq!(
            last_path(&s).as_deref(),
            Some("/api/fx/refresh?profile=owner")
        );
        receive(
            &mut s,
            Purpose::Rates,
            Ok(serde_json::json!({ "quotes": 4 })),
        );
        assert!(matches!(s.wallet.rates, Rates::Done));
        assert_eq!(
            last_path(&s).as_deref(),
            Some("/api/wallet/view?profile=owner")
        );
    }
}
