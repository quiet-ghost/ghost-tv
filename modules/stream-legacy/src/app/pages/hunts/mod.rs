//! Bonus hunts (`/api/hunts`): create a hunt, collect and edit bonuses, arrange the lineup, open them and record
//! payouts, finish, and browse history. Every amount shown is formatted by the service (`BonusHuntView`,
//! `BonusHuntHistoryView`, `BonusHuntPreview`); the app only sends the decimal text typed into its fields, which the
//! service parses exactly. Commands name the hunt revision they were made against.

use crate::StreamState;
use ghost_kernel::Shell;
use std::collections::HashMap;

use rune::{Color, El, TextEdit, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Select, TextInput};
use serde_json::{Value, json};
use stream_contract::{
    BonusGame, BonusHuntHistoryItemStatus, BonusHuntHistoryView, BonusHuntMutation,
    BonusHuntPreview, BonusHuntView, BonusHuntViewEntriesItem, BonusHuntViewPhase,
    GameCatalogSearch, HuntOverlayManagementConfiguration, LedgerTone, PlayedGames, ToolGrant,
};

use crate::app::images;
use crate::app::pages::widgets;
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{theme, ui};
use crate::service::client::{Method, ServiceError, parse as parsed};

mod bonus;
mod lineup;

pub use bonus::{Detail, Editor, Source, open_add, open_edit, stake_preview_path};

/// The currencies the service accepts (`rainbetCurrencyCodes` in `packages/domain/src/bet-money.ts`).
pub const CURRENCIES: [&str; 18] = [
    "USD", "ARS", "AUD", "BRL", "CAD", "CHF", "CNY", "DKK", "EUR", "GBP", "HKD", "JPY", "MXN",
    "PHP", "RUB", "SEK", "SGD", "TRY",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Create,
    Command,
    /// Adding or saving the bonus in the dialog; `another` keeps the dialog open for the next one.
    Bonus {
        another: bool,
    },
    /// Opening another bonus; on success the payout field starts from its recorded payout.
    Select {
        payout: String,
    },
    Delete,
    History,
    View,
    /// A catalogue page asked for with this query; an answer for an older search is ignored.
    Search {
        query: String,
        page: u64,
    },
    Played {
        query: String,
    },
    /// A catalogue game's verified details, for its art and provider in the picker.
    Detail(String),
    /// The catalogue game chosen in the picker.
    Resolve(String),
    /// Reloading the Rainbet slot index.
    Refresh,
    /// A preview asked for at this path; an answer for older input is ignored.
    StakePreview(String),
    PayoutPreview(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    Currency,
    BonusCurrency,
    Order,
}

/// An opening order the lineup can be sorted by (`BonusHuntView.orders`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    Collected,
    Name,
    StakeAscending,
    StakeDescending,
}

impl Order {
    const ALL: [Order; 4] = [
        Order::Collected,
        Order::Name,
        Order::StakeAscending,
        Order::StakeDescending,
    ];

    fn label(self) -> &'static str {
        match self {
            Order::Collected => "Collected first",
            Order::Name => "Game name",
            Order::StakeAscending => "Smallest stake",
            Order::StakeDescending => "Largest stake",
        }
    }

    /// The bonus IDs in this order; stake orders are unavailable while a currency has no rate.
    fn ids(self, hunt: &BonusHuntView) -> Option<&Vec<uuid::Uuid>> {
        let orders = &hunt.orders;
        match self {
            Order::Collected => Some(&orders.collected),
            Order::Name => Some(&orders.name),
            Order::StakeAscending => orders.stake_ascending.as_ref(),
            Order::StakeDescending => orders.stake_descending.as_ref(),
        }
    }
}

/// A preview the service drew for the input at `path`.
type Preview = Option<(String, BonusHuntPreview)>;

pub struct HuntsPage {
    pub title: TextEdit,
    pub currency: String,
    pub target: TextEdit,
    pub date: TextEdit,
    pub fallback_x: TextEdit,
    pub picker: Option<Picker>,
    /// The add/edit bonus dialog, while it is open.
    pub editor: Option<Editor>,
    /// Where the dialog finds the game: the Rainbet catalogue, imported games, or typed in by hand.
    pub source: Source,
    pub search: TextEdit,
    /// The query and catalogue page last asked for; answers for anything else are ignored.
    pub searched: String,
    pub catalog_page: u64,
    pub catalog: Option<GameCatalogSearch>,
    pub played: Option<PlayedGames>,
    /// Catalogue games' details asked for by slug.
    pub details: HashMap<String, Detail>,
    pub chosen: Option<BonusGame>,
    pub manual_title: TextEdit,
    pub manual_provider: TextEdit,
    pub stake: TextEdit,
    pub bonus_currency: Option<String>,
    pub badge: usize,
    pub badge_label: TextEdit,
    pub note: TextEdit,
    pub stake_preview: Preview,
    pub payout: TextEdit,
    pub payout_preview: Preview,
    /// A recorded payout being corrected; otherwise the payout field is for the current bonus.
    pub correcting: Option<String>,
    /// Filters the lineup on screen by game, provider or badge.
    pub lineup: TextEdit,
    pub settings: Option<(TextEdit, TextEdit, TextEdit)>,
    pub history: Option<BonusHuntHistoryView>,
    pub history_page: u64,
    /// A history hunt being viewed instead of the active one.
    pub selected: Option<BonusHuntView>,
    pub confirm_delete: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub warning: Option<String>,
}

impl Default for HuntsPage {
    fn default() -> Self {
        Self {
            title: TextEdit::default(),
            currency: "USD".into(),
            target: TextEdit::default(),
            date: TextEdit::new(today()),
            fallback_x: TextEdit::new("100"),
            picker: None,
            editor: None,
            source: Source::Rainbet,
            search: TextEdit::default(),
            searched: String::new(),
            catalog_page: 1,
            catalog: None,
            played: None,
            details: HashMap::new(),
            chosen: None,
            manual_title: TextEdit::default(),
            manual_provider: TextEdit::default(),
            stake: TextEdit::default(),
            bonus_currency: None,
            badge: 0,
            badge_label: TextEdit::default(),
            note: TextEdit::default(),
            stake_preview: None,
            payout: TextEdit::default(),
            payout_preview: None,
            correcting: None,
            lineup: TextEdit::default(),
            settings: None,
            history: None,
            history_page: 1,
            selected: None,
            confirm_delete: false,
            busy: false,
            error: None,
            warning: None,
        }
    }
}

impl HuntsPage {
    /// Empties the bonus fields for the next bonus; the bet currency and the search stay.
    fn clear_bonus(&mut self) {
        self.chosen = None;
        self.manual_title = TextEdit::default();
        self.manual_provider = TextEdit::default();
        self.stake = TextEdit::default();
        self.badge = 0;
        self.badge_label = TextEdit::default();
        self.note = TextEdit::default();
        self.stake_preview = None;
        if self.source == Source::Manual {
            self.source = Source::Rainbet;
        }
    }

    /// Closes the bonus dialog and forgets what it held.
    fn close_editor(&mut self) {
        self.clear_bonus();
        self.editor = None;
        self.bonus_currency = None;
        self.picker = None;
    }
}

/// Today's UTC date as `YYYY-MM-DD` (civil-from-days, Howard Hinnant's algorithm).
fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The hunt on screen: a selected history hunt, else the active one from the stream.
pub fn shown(s: &State) -> Option<&BonusHuntView> {
    s.hunts
        .selected
        .as_ref()
        .or_else(|| s.live.as_ref()?.hunt.as_ref()?.active.as_ref())
}

fn active(hunt: &BonusHuntView) -> bool {
    matches!(
        hunt.phase,
        BonusHuntViewPhase::Collecting { .. } | BonusHuntViewPhase::Opening { .. }
    )
}

fn send(s: &mut State, purpose: Purpose, method: Method, path: String, body: Option<Value>) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Hunts(purpose),
        method,
        path,
        body,
    }));
}

fn command_as(s: &mut State, purpose: Purpose, command: Value) {
    let Some(hunt) = shown(s) else { return };
    let path = format!("/api/hunts/{}/commands", hunt.id);
    let revision = hunt.revision;
    s.hunts.busy = true;
    s.hunts.error = None;
    s.hunts.warning = None;
    send(
        s,
        purpose,
        Method::Post,
        path,
        Some(json!({ "revision": revision, "command": command })),
    );
}

fn command(s: &mut State, command: Value) {
    command_as(s, Purpose::Command, command);
}

fn create(s: &mut State) {
    let page = &s.hunts;
    let title = page.title.text.trim();
    if title.is_empty() {
        s.hunts.error = Some("Give the hunt a title.".into());
        return;
    }
    let fallback = page.fallback_x.text.trim();
    let body = json!({
        "title": title,
        "currency": page.currency,
        "startTarget": page.target.text.trim(),
        "date": page.date.text.trim(),
        "fallbackExpectedX": if fallback.is_empty() { Value::Null } else { json!(fallback) },
    });
    s.hunts.busy = true;
    s.hunts.error = None;
    send(
        s,
        Purpose::Create,
        Method::Post,
        "/api/hunts".into(),
        Some(body),
    );
}

/// The bonus the payout field is for: one being corrected, else the current one while opening.
fn payout_target(s: &State, hunt: &BonusHuntView) -> Option<String> {
    s.hunts.correcting.clone().or_else(|| match &hunt.phase {
        BonusHuntViewPhase::Opening { current_entry_id } => Some(current_entry_id.to_string()),
        _ => None,
    })
}

/// The payout preview for the typed amount; none while the field is empty.
pub fn payout_preview_path(s: &State) -> Option<String> {
    let hunt = shown(s)?;
    let entry = payout_target(s, hunt)?;
    let amount = s.hunts.payout.text.trim();
    if amount.is_empty() {
        return None;
    }
    Some(format!(
        "/api/hunts/{}/preview?kind=payout&entryId={entry}&amount={}",
        hunt.id,
        ui::encode(amount)
    ))
}

fn preview_payout(s: &mut State) {
    let Some(path) = payout_preview_path(s) else {
        return;
    };
    if matches!(&s.hunts.payout_preview, Some((done, _)) if *done == path) {
        return;
    }
    send(
        s,
        Purpose::PayoutPreview(path.clone()),
        Method::Get,
        path,
        None,
    );
}

/// A stored preview, when it answers the input on screen now.
fn current(preview: &Preview, path: Option<String>) -> Option<&BonusHuntPreview> {
    let (done, preview) = preview.as_ref()?;
    (Some(done) == path.as_ref()).then_some(preview)
}

fn save_payout(s: &mut State) {
    let Some(hunt) = shown(s) else { return };
    let Some(entry) = payout_target(s, hunt) else {
        return;
    };
    let payout = s.hunts.payout.text.trim().to_string();
    command(
        s,
        json!({ "kind": "payout", "entryId": entry, "payout": payout }),
    );
}

/// Opens another bonus; its recorded payout, if any, fills the payout field once the service agrees.
fn select(s: &mut State, entry: &BonusHuntViewEntriesItem) {
    s.hunts.correcting = None;
    let payout = entry.payout_text.clone().unwrap_or_default();
    command_as(
        s,
        Purpose::Select { payout },
        json!({ "kind": "select", "entryId": entry.id.to_string() }),
    );
}

fn reorder(s: &mut State, ids: Vec<String>) {
    command(s, json!({ "kind": "order", "entryIds": ids }));
}

fn move_entry(s: &mut State, index: usize, up: bool) {
    let Some(hunt) = shown(s) else { return };
    let mut order: Vec<String> = hunt
        .entries
        .iter()
        .map(|entry| entry.id.to_string())
        .collect();
    let other = if up {
        index.checked_sub(1)
    } else {
        Some(index + 1).filter(|next| *next < order.len())
    };
    let Some(other) = other else { return };
    order.swap(index, other);
    reorder(s, order);
}

/// A Fisher–Yates shuffle; `pick(n)` returns a position below `n`.
fn shuffled<T>(mut items: Vec<T>, mut pick: impl FnMut(usize) -> usize) -> Vec<T> {
    for index in (1..items.len()).rev() {
        items.swap(index, pick(index + 1) % (index + 1));
    }
    items
}

fn shuffle(s: &mut State) {
    let Some(hunt) = shown(s) else { return };
    let ids = hunt
        .entries
        .iter()
        .map(|entry| entry.id.to_string())
        .collect();
    // Random UUIDs are the app's source of randomness; the order needs no stronger guarantee.
    let order = shuffled(ids, |n| {
        (uuid::Uuid::new_v4().as_u128() % n as u128) as usize
    });
    reorder(s, order);
}

fn sort(s: &mut State, ids: &[uuid::Uuid]) {
    reorder(s, ids.iter().map(uuid::Uuid::to_string).collect());
}

fn save_settings(s: &mut State) {
    let Some((title, target, fallback)) = &s.hunts.settings else {
        return;
    };
    let fallback = fallback.text.trim();
    let body = json!({
        "kind": "settings",
        "title": title.text.trim(),
        "startTarget": target.text.trim(),
        "fallbackExpectedX": if fallback.is_empty() { Value::Null } else { json!(fallback) },
    });
    command(s, body);
}

fn delete(s: &mut State) {
    let Some(hunt) = shown(s) else { return };
    let path = format!("/api/hunts/{}", hunt.id);
    let revision = hunt.revision;
    s.hunts.busy = true;
    send(
        s,
        Purpose::Delete,
        Method::Delete,
        path,
        Some(json!({ "revision": revision })),
    );
}

pub fn load_history(s: &mut State) {
    let page = s.hunts.history_page.max(1);
    send(
        s,
        Purpose::History,
        Method::Get,
        format!("/api/hunts/history?page={page}"),
        None,
    );
}

fn go_history(s: &mut State, page: u64) {
    s.hunts.history_page = page;
    load_history(s);
}

fn open_view(s: &mut State, id: String) {
    send(
        s,
        Purpose::View,
        Method::Get,
        format!("/api/hunts/{id}/view"),
        None,
    );
}

/// Shows a saved hunt; the active one comes from the stream instead.
fn open_saved(s: &mut State, id: uuid::Uuid) {
    s.hunts.confirm_delete = false;
    s.hunts.settings = None;
    s.hunts.correcting = None;
    s.hunts.close_editor();
    if s.hunts.history.as_ref().and_then(|page| page.active_id) == Some(id) {
        s.hunts.selected = None;
    } else {
        open_view(s, id.to_string());
    }
}

/// Asks for the game art the page can show: the hunt's bonuses, the picker's games and the chosen one. Requests
/// are made once per address; only the catalogue's image CDN is fetched.
pub fn request_art(s: &mut State) {
    let mut urls: Vec<String> = shown(s)
        .map(|hunt| {
            hunt.entries
                .iter()
                .filter_map(|entry| entry.game.image_url.as_deref().cloned())
                .collect()
        })
        .unwrap_or_default();
    if s.hunts.editor.is_some() {
        urls.extend(bonus::art(&s.hunts));
    }
    for url in urls {
        images::request(s, url);
    }
}

/// A command the service applied: forms reset, and history and a viewed history hunt are re-read (the stream
/// refreshes the active hunt).
fn applied(s: &mut State, result: Result<Value, ServiceError>) -> bool {
    s.hunts.busy = false;
    match parsed::<BonusHuntMutation>(result) {
        Ok(mutation) => {
            s.hunts.warning = mutation.warning.map(|warning| warning.message);
            s.hunts.payout = TextEdit::default();
            s.hunts.payout_preview = None;
            s.hunts.correcting = None;
            s.hunts.settings = None;
            if let Some(selected) = &s.hunts.selected {
                let id = selected.id.to_string();
                open_view(s, id);
            }
            load_history(s);
            true
        }
        Err(error) => {
            s.hunts.error = Some(error.message());
            false
        }
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Create => {
            s.hunts.busy = false;
            match result {
                Ok(_) => {
                    s.hunts.title = TextEdit::default();
                    s.hunts.selected = None;
                    load_history(s);
                }
                Err(error) => s.hunts.error = Some(error.message()),
            }
        }
        Purpose::Command => {
            applied(s, result);
        }
        Purpose::Select { payout } => {
            if applied(s, result) {
                s.hunts.payout = TextEdit::new(payout);
            }
        }
        Purpose::Delete => {
            s.hunts.busy = false;
            s.hunts.confirm_delete = false;
            match result {
                Ok(_) => {
                    s.hunts.selected = None;
                    load_history(s);
                }
                Err(error) => s.hunts.error = Some(error.message()),
            }
        }
        Purpose::History => match parsed(result) {
            Ok(page) => s.hunts.history = Some(page),
            Err(error) => s.hunts.error = Some(error.message()),
        },
        Purpose::View => match parsed(result) {
            Ok(view) => {
                s.hunts.selected = Some(view);
                request_art(s);
            }
            Err(error) => s.hunts.error = Some(error.message()),
        },
        Purpose::Bonus { another } => {
            if applied(s, result) {
                if another {
                    s.hunts.clear_bonus();
                } else {
                    s.hunts.close_editor();
                }
            }
        }
        Purpose::Search { query, page } => bonus::searched(s, &query, page, result),
        Purpose::Played { query } => bonus::played(s, &query, result),
        Purpose::Detail(slug) => bonus::detailed(s, slug, result),
        Purpose::Resolve(slug) => bonus::resolved(s, slug, result),
        Purpose::Refresh => bonus::refreshed(s, result),
        Purpose::StakePreview(path) => match parsed(result) {
            Ok(preview) => s.hunts.stake_preview = Some((path, preview)),
            Err(error) => s.hunts.error = Some(error.message()),
        },
        Purpose::PayoutPreview(path) => match parsed(result) {
            Ok(preview) => s.hunts.payout_preview = Some((path, preview)),
            Err(error) => s.hunts.error = Some(error.message()),
        },
    }
}

/// A small muted line that wraps to its column.
fn note(k: &Kit, key: &'static str, copy: impl Into<String>) -> El {
    text(copy.into())
        .key(key)
        .wrap()
        .w_full()
        .font(k.ty.small)
        .color(k.c.text_muted)
}

fn button<F: Fn(&mut Shell) + 'static>(
    k: &Kit,
    label: &str,
    variant: ButtonVariant,
    disabled: bool,
    f: F,
) -> El {
    Button::new(label)
        .variant(variant)
        .disabled(disabled)
        .on_press(f)
        .build(k)
}

fn input(
    k: &Kit,
    label: &str,
    edit: &TextEdit,
    placeholder: &str,
    f: fn(&mut State) -> &mut TextEdit,
) -> El {
    ui::labelled(
        k,
        label,
        TextInput::new(edit)
            .placeholder(placeholder)
            .on_edit(move |s: &mut Shell| f(s.stream_mut()))
            .build(k),
    )
}

fn currency_select(s: &State, k: &Kit, layer: &mut Vec<El>, picker: Picker, current: &str) -> El {
    Select::new(format!("{picker:?}"), &CURRENCIES)
        .current(Some(current))
        .open(s.hunts.picker == Some(picker))
        .on_toggle(move |s: &mut Shell| {
            let s = s.stream_mut();
            toggle(s, picker)
        })
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.hunts.picker = None
        })
        .on_choose(move |s: &mut Shell, value: &str, _| {
            let s = s.stream_mut();
            match picker {
                Picker::Currency => s.hunts.currency = value.to_string(),
                Picker::BonusCurrency => {
                    s.hunts.bonus_currency = Some(value.to_string());
                    bonus::preview_stake(s);
                }
                Picker::Order => {}
            }
            s.hunts.picker = None;
        })
        .build(k, layer)
}

fn toggle(s: &mut State, picker: Picker) {
    s.hunts.picker = if s.hunts.picker == Some(picker) {
        None
    } else {
        Some(picker)
    };
}

fn tone(k: &Kit, value: &str) -> Color {
    if value.starts_with('−') || value.starts_with('-') {
        k.c.danger.fg
    } else {
        k.c.success.fg
    }
}

fn create_form(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    ui::panel(k)
        .key("hunt-create")
        .child(ui::section(k, "Start a bonus hunt"))
        .child(input(
            k,
            "Title",
            &s.hunts.title,
            "Saturday collection",
            |s| &mut s.hunts.title,
        ))
        .child(ui::labelled(
            k,
            "Currency",
            currency_select(s, k, layer, Picker::Currency, &s.hunts.currency),
        ))
        .child(input(k, "Start target", &s.hunts.target, "2000", |s| {
            &mut s.hunts.target
        }))
        .child(input(
            k,
            "Date (reference rates)",
            &s.hunts.date,
            "2026-11-10",
            |s| &mut s.hunts.date,
        ))
        .child(input(
            k,
            "Fallback expected multiplier",
            &s.hunts.fallback_x,
            "100",
            |s| &mut s.hunts.fallback_x,
        ))
        .child(
            button(
                k,
                "Create hunt",
                ButtonVariant::Contrast,
                s.hunts.busy,
                |s: &mut Shell| create(s.stream_mut()),
            )
            .key("create-hunt"),
        )
}

/// How much of the start target the winnings cover (`bonus-hunt-summary.tsx`); the width is the only float.
fn recovery(hunt: &BonusHuntView, k: &Kit) -> El {
    let sum = &hunt.summary;
    let share = (sum.recovery_percent / 100.0).clamp(0.0, 1.0) as f32;
    ui::panel(k)
        .key("hunt-recovery")
        .gap(8.0)
        .child(
            row()
                .key("recovery-track")
                .w_full()
                .h(6.0)
                .radius(999.0)
                .fill(k.c.layer_02)
                .clip_soft(0.0)
                .child(
                    el().key("recovery-fill")
                        .h_full()
                        .w_frac(share)
                        .radius(999.0)
                        .fill(k.c.success.fg),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(ui::caption(
                    k,
                    format!(
                        "{} / {} opened · {} remaining",
                        sum.opened, sum.collected, sum.remaining
                    ),
                ))
                .child(ui::caption(k, format!("{} to recover", sum.break_even))),
        )
}

fn summary(s: &State, hunt: &BonusHuntView, k: &Kit) -> El {
    let sum = &hunt.summary;
    let r = theme::rose();
    let compact = lineup::compact(s);
    let mut cards = vec![
        ui::stat(k, "Start target", sum.start_target.clone(), k.c.text_base),
        ui::stat(k, "Winnings", sum.winnings.clone(), k.c.text_base),
        ui::stat(k, "Profit / loss", sum.pnl.clone(), tone(k, &sum.pnl)),
        ui::stat(k, "Break even", sum.break_even.clone(), k.c.text_base),
        ui::stat(
            k,
            "Avg required",
            sum.required_average.clone(),
            k.c.text_base,
        ),
        ui::stat(k, "Required X", sum.required_x.clone(), r.gold),
        ui::stat(k, "Current avg", sum.current_average.clone(), k.c.text_base),
        ui::stat(k, "Current avg X", sum.current_average_x.clone(), r.iris),
        ui::stat(k, "Cumulative X", sum.total_x.clone(), k.c.text_base),
    ];
    // Beside the chat dock the cards go three across; the counts stay under the recovery bar.
    if !compact {
        cards.push(ui::stat(
            k,
            "Collected",
            format!("{} · {} to open", sum.collected, sum.remaining),
            k.c.text_base,
        ));
    }
    let mut column = col()
        .key("hunt-summary")
        .w_full()
        .gap(12.0)
        .child(ui::stats(if compact { 3 } else { 5 }, cards))
        .child(recovery(hunt, k));
    if !sum.missing_currencies.is_empty() {
        column = column.child(ui::error_text(
            k,
            "hunt-missing-rates",
            &format!(
                "No reference rate for {} on {}; those bonuses stay unvalued. Refresh rates or change the date.",
                sum.missing_currencies.join(", "),
                hunt.date
            ),
        ));
    }
    column
}

/// The forecast and the notable results, below the running list.
fn outlook(hunt: &BonusHuntView, k: &Kit) -> El {
    let sum = &hunt.summary;
    let r = theme::rose();
    let mut outlook = ui::panel(k)
        .key("hunt-outlook")
        .child(ui::section(k, "Hunt outlook"))
        .child(
            row()
                .w_full()
                .gap(24.0)
                .child(ui::titled(
                    k,
                    sum.projected_winnings.clone(),
                    "Projected winnings",
                ))
                .child(ui::titled(
                    k,
                    sum.projected_pnl.clone(),
                    "Projected profit / loss",
                )),
        );
    if let Some(text) = &sum.outlook {
        outlook = outlook.child(ui::caption(k, text.clone()));
    }
    let mut column = col().w_full().gap(12.0).child(outlook);
    let highlights: Vec<El> = [
        ("Highest win", &sum.highest_win, r.foam),
        ("Highest multiplier", &sum.highest_multiplier, r.iris),
        ("Lowest multiplier", &sum.lowest_multiplier, r.love),
    ]
    .into_iter()
    .filter_map(|(label, highlight, tone)| {
        highlight.as_ref().map(|highlight| {
            ui::stat(k, label, highlight.value.clone(), tone)
                .child(ui::caption(k, highlight.game.clone()))
        })
    })
    .collect();
    if !highlights.is_empty() {
        column = column.child(ui::stats(3, highlights));
    }
    column
}

/// The reference rates saved with the hunt (`bonus-hunt-statistics.tsx`).
fn rates(hunt: &BonusHuntView, k: &Kit) -> Option<El> {
    if hunt.rates.is_empty() {
        return None;
    }
    let panel = ui::panel(k).key("hunt-rates").gap(6.0).child(ui::section(
        k,
        &format!("Saved reference rates · {}", hunt.date),
    ));
    Some(hunt.rates.iter().fold(panel, |panel, rate| {
        panel.child(ui::caption(k, rate.text.clone()))
    }))
}

/// The bonus being opened (`bonus-hunt-opening.tsx`): previous/next, the live multiplier and converted payout
/// for the typed amount (drawn by the service), and the forecast baseline.
fn opening_panel(s: &State, hunt: &BonusHuntView, k: &Kit) -> Option<El> {
    let target = payout_target(s, hunt)?;
    let position = hunt
        .entries
        .iter()
        .position(|entry| entry.id.to_string() == target)?;
    let entry = &hunt.entries[position];
    let busy = s.hunts.busy;
    let neighbour = |offset: isize| {
        position
            .checked_add_signed(offset)
            .and_then(|index| hunt.entries.get(index))
            .cloned()
    };
    let step = |label: &str, key: &'static str, offset: isize| {
        let other = neighbour(offset);
        let disabled = busy || other.is_none();
        button(k, label, ButtonVariant::Ghost, disabled, move |s| {
            let s = s.stream_mut();
            if let Some(other) = &other {
                select(s, other);
            }
        })
        .key(key)
    };
    let correcting = s.hunts.correcting.is_some();
    let preview = current(&s.hunts.payout_preview, payout_preview_path(s));
    let r = theme::rose();
    let mut badges = row()
        .gap(6.0)
        .child(ui::badge(k, format!("{} stake", entry.stake), r.subtle))
        .child(ui::badge(
            k,
            entry.badge.clone().unwrap_or_else(|| "Regular".into()),
            r.iris,
        ));
    if entry.opened {
        badges = badges.child(ui::badge(k, "Recorded", r.foam));
    }
    let mut about = col()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(lineup::art(s, k, &entry.game, 44.0))
                .child(ui::titled(k, entry.title.clone(), entry.provider.clone()).grow(1.0)),
        )
        .child(badges);
    if !entry.note.is_empty() {
        about = about.child(ui::paragraph(k, &entry.note));
    }
    about = about.child(note(k, "baseline", entry.baseline.clone()));
    let mut payout = col()
        .gap(10.0)
        .child(ui::labelled(
            k,
            &format!("Payout ({})", entry.currency),
            TextInput::new(&s.hunts.payout)
                .placeholder("Enter actual return")
                .width(None)
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.hunts.payout
                })
                .on_change(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    preview_payout(s)
                })
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    save_payout(s)
                })
                .build(k)
                .key("payout"),
        ))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_end()
                .child(ui::caption(k, "Bonus multiplier").grow(1.0))
                .child(
                    text(
                        preview
                            .and_then(|preview| preview.multiplier.clone())
                            .unwrap_or_else(|| "—".into()),
                    )
                    .key("live-multiplier")
                    .font(rune::tok::TextStyle {
                        size: 22.0,
                        ..k.ty.body_medium
                    })
                    .color(r.iris),
                ),
        );
    if let Some(conversion) = preview.and_then(|preview| preview.conversion.clone()) {
        payout = payout.child(note(k, "payout-conversion", conversion));
    }
    let mut actions = row().gap(8.0).child(
        button(
            k,
            if entry.opened {
                "Save payout"
            } else {
                "Save payout & continue"
            },
            ButtonVariant::Contrast,
            busy,
            |s: &mut Shell| save_payout(s.stream_mut()),
        )
        .key("save-payout"),
    );
    if correcting {
        actions = actions.child(button(k, "Cancel", ButtonVariant::Ghost, false, |s| {
            let s = s.stream_mut();
            s.hunts.correcting = None;
            s.hunts.payout = TextEdit::default();
        }));
    }
    payout = payout.child(actions).child(ui::caption(
        k,
        "Enter 0 for a zero return. Blank stays unopened.",
    ));
    // Side by side on a wide page; stacked beside the chat dock.
    let body = if lineup::compact(s) {
        col()
            .w_full()
            .gap(16.0)
            .child(about.w_full())
            .child(payout.w_full())
    } else {
        row()
            .w_full()
            .gap(24.0)
            .items_start()
            .child(about.grow(1.0).shrink())
            .child(payout.w(340.0))
    };
    Some(
        ui::panel(k)
            .key("hunt-opening")
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(ui::caption(
                        k,
                        format!(
                            "Bonus {} / {}{}",
                            position + 1,
                            hunt.entries.len(),
                            if correcting { " · Correct payout" } else { "" }
                        ),
                    ))
                    .child(
                        row()
                            .gap(4.0)
                            .child(step("Previous", "previous-bonus", -1))
                            .child(step("Next", "next-bonus", 1)),
                    ),
            )
            .child(body),
    )
}

/// The widget target as the service last reported it; `None` while the widget settings are loading or hidden.
fn widget_target(s: &State) -> Option<Option<uuid::Uuid>> {
    if !s
        .live
        .as_ref()
        .is_some_and(|live| live.can(ToolGrant::Widgets))
    {
        return None;
    }
    Some(match &s.widgets.management.as_ref()?.configuration {
        HuntOverlayManagementConfiguration::Configured { target_hunt_id, .. } => *target_hunt_id,
        HuntOverlayManagementConfiguration::Unconfigured { .. } => None,
    })
}

/// Shows or hides this hunt on the stream widget, revision-checked through `/api/hunt-overlay/target`; hiding
/// clears only the target and keeps the source link.
fn widget_toggle(s: &State, k: &Kit, id: uuid::Uuid) -> Option<El> {
    let target = widget_target(s)?;
    let on = target == Some(id);
    Some(
        button(
            k,
            if on { "Hide widget" } else { "Show widget" },
            ButtonVariant::Outline,
            s.widgets.busy,
            move |s| {
                let s = s.stream_mut();
                widgets::show(s, (!on).then(|| id.to_string()))
            },
        )
        .key("hunt-widget"),
    )
}

fn phase_actions(s: &State, hunt: &BonusHuntView, k: &Kit) -> El {
    let busy = s.hunts.busy;
    let act = |label: &str, kind: &'static str, variant: ButtonVariant, disabled: bool| {
        button(k, label, variant, busy || disabled, move |s| {
            let s = s.stream_mut();
            command(s, json!({ "kind": kind }))
        })
        .key(kind)
    };
    let mut actions = row().gap(8.0).flex_wrap();
    actions = match &hunt.phase {
        BonusHuntViewPhase::Collecting { resume_entry_id } => actions.child(act(
            if resume_entry_id.is_some() {
                "Resume opening"
            } else {
                "Start opening"
            },
            "start",
            ButtonVariant::Contrast,
            hunt.entries.is_empty(),
        )),
        BonusHuntViewPhase::Opening { .. } => actions
            .child(act(
                "Finish hunt",
                "finish",
                ButtonVariant::Contrast,
                hunt.summary.remaining > 0,
            ))
            .child(act(
                "Back to collecting",
                "collect",
                ButtonVariant::Outline,
                false,
            )),
        BonusHuntViewPhase::Completed { .. } | BonusHuntViewPhase::Archived { .. } => {
            actions.child(act("Reopen", "reopen", ButtonVariant::Outline, false))
        }
    };
    // Only an active hunt takes corrections; a finished one is reopened first.
    if active(hunt) {
        actions = actions
            .child(act("Refresh rates", "rates", ButtonVariant::Ghost, false))
            .child(button(k, "Settings", ButtonVariant::Ghost, busy, {
                let (title, target, fallback) = (
                    hunt.title.clone(),
                    hunt.settings.start_target.clone(),
                    hunt.settings
                        .fallback_expected_x
                        .clone()
                        .unwrap_or_default(),
                );
                move |s| {
                    let s = s.stream_mut();
                    s.hunts.settings = Some((
                        TextEdit::new(title.clone()),
                        TextEdit::new(target.clone()),
                        TextEdit::new(fallback.clone()),
                    ))
                }
            }))
            .child(act("Archive hunt", "archive", ButtonVariant::Ghost, false));
    }
    if let Some(toggle) = widget_toggle(s, k, hunt.id) {
        actions = actions.child(toggle);
    }
    if !s.hunts.confirm_delete {
        return row()
            .w_full()
            .center_y()
            .child(actions.grow(1.0).shrink())
            .child(
                button(k, "Delete hunt", ButtonVariant::Ghost, busy, |s| {
                    let s = s.stream_mut();
                    s.hunts.confirm_delete = true
                })
                .key("delete-hunt"),
            );
    }
    col().w_full().gap(8.0).items_start().child(actions).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                ui::error_text(
                    k,
                    "delete-warning",
                    "Delete this hunt and all its bonuses for good? Imported bets are kept.",
                )
                .grow(1.0),
            )
            .child(
                button(k, "Delete", ButtonVariant::Danger, busy, |s: &mut Shell| {
                    delete(s.stream_mut())
                })
                .key("confirm-delete"),
            )
            .child(button(k, "Keep", ButtonVariant::Ghost, false, |s| {
                let s = s.stream_mut();
                s.hunts.confirm_delete = false
            })),
    )
}

fn settings_form(s: &State, k: &Kit) -> Option<El> {
    let (title, target, fallback) = s.hunts.settings.as_ref()?;
    Some(
        ui::panel(k)
            .key("hunt-settings")
            .child(ui::section(k, "Hunt settings"))
            .child(input(k, "Title", title, "", |s| &mut settings(s).0))
            .child(input(k, "Start target", target, "", |s| &mut settings(s).1))
            .child(input(
                k,
                "Fallback expected multiplier",
                fallback,
                "",
                |s| &mut settings(s).2,
            ))
            .child(
                row()
                    .gap(8.0)
                    .child(button(
                        k,
                        "Save settings",
                        ButtonVariant::Contrast,
                        s.hunts.busy,
                        |s: &mut Shell| save_settings(s.stream_mut()),
                    ))
                    .child(button(k, "Cancel", ButtonVariant::Ghost, false, |s| {
                        let s = s.stream_mut();
                        s.hunts.settings = None
                    })),
            ),
    )
}

/// The settings form's fields; the form exists whenever its inputs are on screen.
fn settings(s: &mut State) -> &mut (TextEdit, TextEdit, TextEdit) {
    s.hunts.settings.get_or_insert_with(Default::default)
}

fn phase_label(phase: &BonusHuntViewPhase) -> &'static str {
    match phase {
        BonusHuntViewPhase::Collecting { .. } => "Collecting",
        BonusHuntViewPhase::Opening { .. } => "Opening",
        BonusHuntViewPhase::Completed { .. } => "Finished",
        BonusHuntViewPhase::Archived { .. } => "Archived",
    }
}

fn status_badge(k: &Kit, status: &BonusHuntHistoryItemStatus) -> El {
    let r = theme::rose();
    let (label, tone) = match status {
        BonusHuntHistoryItemStatus::Collecting => ("Collecting", r.gold),
        BonusHuntHistoryItemStatus::Opening => ("Opening", r.foam),
        BonusHuntHistoryItemStatus::Completed => ("Finished", r.iris),
        BonusHuntHistoryItemStatus::Archived => ("Archived", r.muted),
    };
    ui::badge(k, label, tone)
}

fn tone_color(k: &Kit, tone: Option<&LedgerTone>) -> Color {
    match tone {
        Some(LedgerTone::Profit) => k.c.success.fg,
        Some(LedgerTone::Loss) => k.c.danger.fg,
        Some(LedgerTone::Even) | None => k.c.text_muted,
    }
}

fn cell(k: &Kit, value: impl Into<String>, width: f32, color: Color) -> El {
    text(value.into()).font(k.ty.ui).color(color).w(width)
}

/// Saved hunts as a table (`bonus-hunts.tsx`), each with its stream-widget toggle.
fn history(s: &State, k: &Kit) -> El {
    let mut panel = ui::panel(k).key("hunt-history").child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(ui::section(k, "History"))
            .child(button(
                k,
                "Reload",
                ButtonVariant::Ghost,
                false,
                |s: &mut Shell| load_history(s.stream_mut()),
            )),
    );
    let Some(page) = &s.hunts.history else {
        return panel.child(ui::paragraph(k, "Loading saved hunts…"));
    };
    if !page.can_edit {
        panel = panel.child(ui::caption(k, "Read-only history: finished hunts only."));
    }
    if page.items.is_empty() {
        return panel.child(ui::paragraph(
            k,
            "No hunts yet. Create one to collect bonuses and record their results.",
        ));
    }
    let widgets = widget_target(s).is_some();
    let muted = k.c.text_muted;
    let heading = |label: &str, width: f32| text(label).font(k.ty.small).color(muted).w(width);
    let mut header = row()
        .w_full()
        .gap(8.0)
        .child(text("Hunt").font(k.ty.small).color(muted).grow(1.0))
        .child(heading("Status", 96.0))
        .child(heading("Opened", 64.0))
        .child(heading("Start cost", 130.0))
        .child(heading("Winnings", 130.0))
        .child(heading("Profit / loss", 130.0));
    if widgets {
        header = header.child(heading("Stream widget", 120.0));
    }
    panel = panel.child(header);
    for item in &page.items {
        let id = item.id;
        let mut line = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .gap(2.0)
                    .items_start()
                    .child(
                        Button::new(item.title.as_str())
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut Shell| {
                                let s = s.stream_mut();
                                open_saved(s, id)
                            })
                            .build(k),
                    )
                    .child(ui::caption(k, format!("{} · {}", item.date, item.currency))),
            )
            .child(row().w(96.0).child(status_badge(k, &item.status)))
            .child(cell(k, item.opened.as_str(), 64.0, k.c.text_base))
            .child(cell(k, item.start_cost.as_str(), 130.0, k.c.text_base))
            .child(cell(k, item.winnings.as_str(), 130.0, k.c.text_base))
            .child(cell(
                k,
                item.pnl.as_str(),
                130.0,
                tone_color(k, item.pnl_tone.as_ref()),
            ));
        if let Some(toggle) = widget_toggle(s, k, id) {
            line = line.child(row().w(120.0).child(toggle));
        }
        panel = panel.child(line);
    }
    panel.child(ui::pager(
        k,
        "hunts-pager",
        page.page.get(),
        page.pages.get(),
        go_history,
    ))
}

fn phase_badge(k: &Kit, phase: &BonusHuntViewPhase) -> El {
    let r = theme::rose();
    let tone = match phase {
        BonusHuntViewPhase::Collecting { .. } => r.gold,
        BonusHuntViewPhase::Opening { .. } => r.foam,
        BonusHuntViewPhase::Completed { .. } => r.iris,
        BonusHuntViewPhase::Archived { .. } => r.muted,
    };
    ui::badge(k, phase_label(phase), tone)
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut page = col().w_full().gap(20.0);
    match shown(s) {
        None => page = page.child(create_form(s, k, layer)),
        Some(hunt) => {
            let viewing_history = s.hunts.selected.is_some();
            let mut title = row()
                .gap(10.0)
                .center_y()
                .child(
                    rune::text(hunt.title.clone())
                        .font(k.ty.body_medium)
                        .color(k.c.text_base),
                )
                .child(phase_badge(k, &hunt.phase))
                .child(ui::badge(
                    k,
                    hunt.currency_code.to_string(),
                    theme::rose().subtle,
                ));
            if viewing_history {
                title = title.child(button(
                    k,
                    "Back to active hunt",
                    ButtonVariant::Ghost,
                    false,
                    |s| {
                        let s = s.stream_mut();
                        s.hunts.selected = None
                    },
                ));
            }
            page = page.child(
                col()
                    .w_full()
                    .gap(12.0)
                    .child(title)
                    .child(phase_actions(s, hunt, k)),
            );
            if let Some(form) = settings_form(s, k) {
                page = page.child(form);
            }
            page = page.child(summary(s, hunt, k));
            if let Some(warning) = &s.hunts.warning {
                page = page.child(ui::error_text(k, "hunt-warning", warning));
            }
            // The bonus being opened sits above the running list, as on the dashboard.
            if let Some(opening) = opening_panel(s, hunt, k) {
                page = page.child(opening);
            }
            page = page
                .child(lineup::lineup(s, hunt, k, layer))
                .child(outlook(hunt, k));
            bonus::dialog(s, hunt, k, layer);
            if let Some(rates) = rates(hunt, k) {
                page = page.child(rates);
            }
            if !viewing_history {
                page = page.child(widgets::preview(s, k));
            }
        }
    }
    // While the bonus dialog is open, it shows the failure itself.
    if let Some(error) = &s.hunts.error
        && s.hunts.editor.is_none()
    {
        page = page.child(ui::error_text(k, "hunt-error", error));
    }
    if let Some(error) = &s.widgets.error {
        page = page.child(ui::error_text(k, "hunt-widget-error", error));
    }
    page.child(history(s, k))
}

#[cfg(test)]
mod tests {
    use super::bonus::save;
    use super::lineup::matches_lineup;
    use super::*;
    use crate::app::scenes;

    fn home() -> State {
        let mut s = State::default();
        scenes::home(&mut s);
        s
    }

    /// The hunts scene: a hunt part-way through opening, with history and the widget settings loaded.
    fn opening() -> State {
        let mut s = State::default();
        scenes::hunts(&mut s);
        s
    }

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("expected a call, got {other:?}"),
        }
    }

    fn hunt(s: &State) -> BonusHuntView {
        shown(s).expect("a hunt on screen").clone()
    }

    #[test]
    fn every_currency_is_one_the_service_accepts() {
        for code in CURRENCIES {
            assert!(
                serde_json::from_value::<stream_contract::Currency>(json!(code)).is_ok(),
                "{code}"
            );
        }
    }

    #[test]
    fn today_is_a_calendar_date() {
        let date = today();
        assert_eq!(date.len(), 10);
        assert_eq!(&date[4..5], "-");
    }

    #[test]
    fn commands_name_the_active_hunt_and_its_revision() {
        let mut s = home();
        let hunt = hunt(&s);
        command(&mut s, json!({ "kind": "start" }));
        let call = last_call(&s);
        assert_eq!(call.path, format!("/api/hunts/{}/commands", hunt.id));
        assert_eq!(call.body.expect("body")["revision"], hunt.revision);
    }

    #[test]
    fn adds_a_chosen_game_with_the_typed_bet() {
        let mut s = home();
        open_add(&mut s);
        save(&mut s, false);
        assert!(s.hunts.error.is_some(), "a game must be chosen first");
        s.hunts.chosen = Some(
            serde_json::from_value(json!({
                "key": "catalog:gates", "source": "catalog", "title": "Gates", "provider": "Pragmatic", "imageUrl": null
            }))
            .expect("game"),
        );
        s.hunts.stake = TextEdit::new(" 0.40 ");
        s.hunts.badge = 1;
        save(&mut s, false);
        let body = last_call(&s).body.expect("body");
        assert_eq!(body["command"]["kind"], "add");
        assert_eq!(body["command"]["entry"]["stake"], "0.40");
        assert_eq!(body["command"]["entry"]["currency"], "ARS");
        assert_eq!(
            body["command"]["entry"]["badge"],
            json!({ "kind": "super" })
        );
    }

    #[test]
    fn a_manual_game_is_keyed_like_the_dashboard() {
        let mut s = home();
        open_add(&mut s);
        s.hunts.source = Source::Manual;
        s.hunts.manual_title = TextEdit::new(" Book of Dead ");
        save(&mut s, false);
        assert!(s.hunts.error.is_some(), "the provider is required");
        s.hunts.manual_provider = TextEdit::new("Play'n GO");
        s.hunts.stake = TextEdit::new("1");
        save(&mut s, false);
        let body = last_call(&s).body.expect("body");
        assert_eq!(
            body["command"]["entry"]["game"],
            json!({
                "key": r#"["Play'n GO","Book of Dead"]"#, "source": "manual", "title": "Book of Dead",
                "provider": "Play'n GO", "imageUrl": null
            })
        );
    }

    #[test]
    fn editing_a_bonus_starts_from_it_and_sends_an_edit() {
        let mut s = opening();
        let hunt = hunt(&s);
        // Editing happens while collecting; the scene's opening hunt still carries every saved field.
        let entry = hunt
            .entries
            .iter()
            .find(|entry| entry.currency.to_string() == "USD")
            .expect("a dollar bonus")
            .clone();
        open_edit(&mut s, &entry);
        assert_eq!(s.hunts.editor, Some(Editor::Edit(entry.id.to_string())));
        assert_eq!(s.hunts.stake.text, entry.stake_text);
        // The bonus is in another currency, so its converted stake is asked for.
        assert!(
            last_call(&s)
                .path
                .contains("/preview?kind=stake&currency=USD&amount=2")
        );
        save(&mut s, false);
        let body = last_call(&s).body.expect("body");
        assert_eq!(body["command"]["kind"], "edit");
        assert_eq!(body["command"]["entryId"], entry.id.to_string());
        assert_eq!(body["command"]["entry"]["game"]["title"], entry.title);
        assert_eq!(body["command"]["entry"]["currency"], "USD");
        assert_eq!(body["command"]["entry"]["badge"], json!({ "kind": "none" }));
        s.hunts.close_editor();
        assert!(s.hunts.editor.is_none() && s.hunts.chosen.is_none());
    }

    #[test]
    fn a_preview_only_shows_for_the_input_it_answers() {
        let mut s = opening();
        s.hunts.payout = TextEdit::new("12");
        preview_payout(&mut s);
        let Call { purpose, path, .. } = last_call(&s);
        assert!(path.contains("kind=payout") && path.ends_with("amount=12"));
        let answer =
            json!({ "multiplier": "6.00×", "conversion": "AR$12,000.00 at the saved hunt rate" });
        let AppPurpose::Hunts(purpose) = purpose else {
            panic!("a hunts call")
        };
        receive(&mut s, purpose, Ok(answer));
        let now = current(&s.hunts.payout_preview, payout_preview_path(&s));
        assert_eq!(
            now.and_then(|preview| preview.multiplier.as_deref()),
            Some("6.00×")
        );
        s.hunts.payout = TextEdit::new("120");
        assert!(current(&s.hunts.payout_preview, payout_preview_path(&s)).is_none());
    }

    #[test]
    fn lineup_orders_come_from_the_service_and_shuffle_keeps_every_bonus() {
        let mut s = opening();
        let hunt = hunt(&s);
        sort(&mut s, &hunt.orders.supers_last);
        let body = last_call(&s).body.expect("body");
        let sent: Vec<String> = hunt
            .orders
            .supers_last
            .iter()
            .map(|id| id.to_string())
            .collect();
        assert_eq!(
            body["command"],
            json!({ "kind": "order", "entryIds": sent })
        );
        assert_eq!(shuffled(vec![1, 2, 3, 4], |_| 0), vec![2, 3, 4, 1]);
        let mut again = shuffled((0..20).collect::<Vec<_>>(), |n| n / 2);
        again.sort_unstable();
        assert_eq!(again, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn lineup_search_matches_game_provider_and_badge() {
        let s = opening();
        let hunt = hunt(&s);
        let names = |query: &str| -> Vec<&str> {
            hunt.entries
                .iter()
                .filter(|entry| matches_lineup(entry, query))
                .map(|entry| entry.title.as_str())
                .collect()
        };
        assert_eq!(names("hacksaw"), vec!["Wanted Dead or a Wild", "Le Bandit"]);
        assert_eq!(names("SUPER"), vec!["Sweet Bonanza"]);
        assert_eq!(names(" ").len(), hunt.entries.len());
    }

    #[test]
    fn previous_and_next_select_a_neighbour_and_restore_its_payout() {
        let mut s = opening();
        let hunt = hunt(&s);
        let BonusHuntViewPhase::Opening { current_entry_id } = &hunt.phase else {
            panic!("the scene is opening")
        };
        let index = hunt
            .entries
            .iter()
            .position(|entry| entry.id == *current_entry_id)
            .expect("current bonus");
        let previous = hunt.entries[index - 1].clone();
        select(&mut s, &previous);
        let call = last_call(&s);
        assert_eq!(
            call.body.expect("body")["command"],
            json!({ "kind": "select", "entryId": previous.id.to_string() })
        );
        let AppPurpose::Hunts(purpose) = call.purpose else {
            panic!("a hunts call")
        };
        // A refused selection keeps the field as typed.
        s.hunts.payout = TextEdit::new("5");
        receive(
            &mut s,
            purpose.clone(),
            Err(ServiceError::Protocol("refused".into())),
        );
        assert_eq!(s.hunts.payout.text, "5");
        assert!(s.hunts.error.is_some());
        assert_eq!(
            purpose,
            Purpose::Select {
                payout: previous.payout_text.clone().unwrap_or_default()
            }
        );
    }

    #[test]
    fn history_rows_toggle_the_stream_widget_with_its_revision() {
        let mut s = opening();
        let history = s.hunts.history.clone().expect("history");
        let finished = history
            .items
            .iter()
            .find(|item| matches!(item.status, BonusHuntHistoryItemStatus::Completed))
            .expect("a finished hunt");
        widgets::show(&mut s, Some(finished.id.to_string()));
        let call = last_call(&s);
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Put, "/api/hunt-overlay/target")
        );
        let body = call.body.expect("body");
        assert_eq!(body["huntId"], finished.id.to_string());
        assert_eq!(
            body["expected"],
            json!({ "kind": "configured", "revision": 3 })
        );
        assert_eq!(widget_target(&s), Some(history.active_id));
    }

    #[test]
    fn only_an_active_hunt_offers_archive_and_corrections() {
        let s = opening();
        let hunt = hunt(&s);
        assert!(active(&hunt));
        let mut finished = hunt.clone();
        finished.phase = serde_json::from_value(
            json!({ "kind": "completed", "closedAt": "2026-11-10T12:00:00.000Z" }),
        )
        .expect("phase");
        assert!(!active(&finished));
    }

    #[test]
    fn creates_a_hunt_from_the_form() {
        let mut s = State::default();
        s.hunts.title = TextEdit::new("Friday");
        s.hunts.target = TextEdit::new("1500");
        create(&mut s);
        let call = last_call(&s);
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Post, "/api/hunts")
        );
        let body = call.body.expect("body");
        assert_eq!(body["title"], "Friday");
        assert_eq!(body["startTarget"], "1500");
        assert_eq!(body["fallbackExpectedX"], "100");
    }

    #[test]
    fn history_is_read_from_its_formatted_view() {
        let mut s = State::default();
        go_history(&mut s, 2);
        assert_eq!(last_call(&s).path, "/api/hunts/history?page=2");
    }

    fn press(rt: &mut rune::Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn add_game_opens_the_picker_dialog_and_edit_reuses_it() {
        let mut rt = rune::Runtime::new(
            crate::testing::shell(bonus::tests::collecting()),
            crate::testing::shelled!(crate::app::view::view),
            (1240.0, 2400.0),
            rune::Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert!(rt.find("bonus-dialog").is_none(), "no form until asked for");
        press(&mut rt, "add-game");
        assert_eq!(rt.state.stream().hunts.editor, Some(Editor::Add));
        assert!(rt.find("bonus-dialog").is_some());
        assert_eq!(
            last_call(rt.state.stream()).path,
            "/api/hunts/catalog?query=&page=1"
        );
        rt.update(|s, _| {
            let s = s.stream_mut();
            bonus::searched(
                s,
                "",
                1,
                Ok(bonus::tests::page(
                    &["sweet-bonanza"],
                    &["big-bass-bonanza"],
                )),
            )
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("add-another").is_some());
        press(&mut rt, "choice-0");
        assert_eq!(
            rt.state
                .stream()
                .hunts
                .chosen
                .as_ref()
                .map(|game| game.title.to_string()),
            Some("Sweet Bonanza".into())
        );
        assert!(rt.find("bet-size").is_some() && rt.find("chosen-game").is_some());
        press(&mut rt, "bonus-cancel");
        assert!(rt.state.stream().hunts.editor.is_none() && rt.find("bonus-dialog").is_none());
        let entry = hunt(rt.state.stream()).entries[3].clone();
        press(&mut rt, &format!("edit-{}", entry.id));
        assert_eq!(
            rt.state.stream().hunts.editor,
            Some(Editor::Edit(entry.id.to_string()))
        );
        assert!(rt.find("add-another").is_none(), "editing saves one bonus");
        press(&mut rt, "save-bonus");
        let body = last_call(rt.state.stream()).body.expect("body");
        assert_eq!(body["command"]["kind"], "edit");
    }

    #[test]
    fn the_lineup_reads_as_a_table_with_the_current_bonus_marked() {
        let mut rt = rune::Runtime::new(
            crate::testing::shell(opening()),
            crate::testing::shelled!(crate::app::view::view),
            (1240.0, 2400.0),
            rune::Env::new(true, 2.0),
        );
        rt.frame(0.0);
        let hunt = hunt(rt.state.stream());
        for entry in &hunt.entries {
            assert!(rt.find(&format!("bonus-{}", entry.id)).is_some());
        }
        assert!(rt.find("lineup-header").is_some());
        assert!(
            rt.find("add-game").is_none(),
            "bonuses are added while collecting"
        );
    }
}
