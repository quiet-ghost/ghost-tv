//! Reports and bet history (`/api/report/view`, `/api/history/view`, `/api/game-timeline/view`,
//! `/api/currencies/view`): filters, summary metrics, the overview chart (cumulative or daily profit, or RTP, with a
//! readout of the day under the pointer), a chosen game's bet-by-bet timeline,
//! hot and cold games, native currency totals, per-game results and paged source bets. The service formats every
//! amount; chart floats are only coordinates. Responses are matched to the request that asked for them, so a slow old
//! answer never replaces a new one.

use crate::StreamState;
use chrono::{Days, Local, NaiveDate};
use ghost_kernel::Shell;
use rune::{
    Color, El, FileDialogOptions, PointerEvent, Shape, TextEdit, Tx, canvas, col, row, text,
};
use rune_kit::{Button, ButtonVariant, Kit, SegmentedControl, Select, TextInput};
use serde_json::Value;
use stream_contract::{
    LedgerChartAxis, LedgerCurrencyTotalsView, LedgerFailureCode, LedgerFormGames,
    LedgerGameExport, LedgerGameTimelineView, LedgerHistoryView, LedgerReportView,
    LedgerReportViewGamesItem, LedgerReportViewSeriesItem, LedgerTimelineCheckpoint, LedgerTone,
    LedgerWorkspace,
};

use super::hunts::CURRENCIES;
use crate::app::state::{Call, Command, Page, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// Games shown per page of the game table (the report carries every game).
const GAMES_PER_PAGE: usize = 25;
const STATUSES: [(&str, &str); 4] = [
    ("all", "All"),
    ("complete", "Complete"),
    ("pending", "Pending"),
    ("rollback", "Rolled back"),
];
const SORTS: [(&str, &str); 8] = [
    ("date", "Date"),
    ("game", "Game"),
    ("currency", "Currency"),
    ("stake", "Stake"),
    ("payout", "Payout"),
    ("multiplier", "Multiplier"),
    ("pnl", "Profit / loss"),
    ("status", "Status"),
];
const ALL_CURRENCIES: &str = "All currencies";
const ALL_PROVIDERS: &str = "All providers";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Workspace,
    /// The report for the filter generation that asked.
    Report(u64),
    History(u64),
    /// Native currency totals for the filter generation that asked.
    Currencies(u64),
    /// The game timeline for the timeline request that asked (zooming re-asks without changing the filters).
    Timeline(u64),
    Rates,
    /// The game table's CSV, to write to the chosen file.
    Export(std::path::PathBuf),
}

/// The game table's sortable columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameColumn {
    Game,
    Bets,
    Wagered,
    Pnl,
    Rtp,
    LastPlayed,
}

impl GameColumn {
    /// The service's name for the column (`gameTableColumnSchema`).
    fn key(self) -> &'static str {
        match self {
            GameColumn::Game => "game",
            GameColumn::Bets => "bets",
            GameColumn::Wagered => "wagered",
            GameColumn::Pnl => "pnl",
            GameColumn::Rtp => "rtp",
            GameColumn::LastPlayed => "lastPlayed",
        }
    }

    /// The row's position in ascending order, as the service ranked it from exact amounts.
    fn rank(self, game: &LedgerReportViewGamesItem) -> u64 {
        let ranks = &game.ranks;
        let rank = match self {
            GameColumn::Game => ranks.game,
            GameColumn::Bets => ranks.bets,
            GameColumn::Wagered => ranks.wagered,
            GameColumn::Pnl => ranks.pnl,
            GameColumn::Rtp => ranks.rtp,
            GameColumn::LastPlayed => ranks.last_played,
        };
        u64::try_from(rank).unwrap_or(0)
    }
}

/// The game table's form filter: (service key, label).
const FORMS: [(&str, &str); 6] = [
    ("all", "All historical form"),
    ("hot", "Hot"),
    ("cold", "Cold"),
    ("break-even", "Break-even"),
    ("small-sample", "Small sample"),
    ("unsettled", "No settled bets"),
];

/// What the game timeline plots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    RunningPnl,
    BetResult,
    RunningRtp,
}

const METRICS: [(Metric, &str); 3] = [
    (Metric::RunningPnl, "Running profit / loss"),
    (Metric::BetResult, "Bet result"),
    (Metric::RunningRtp, "Running RTP"),
];

/// What the overview chart plots per export day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartMode {
    Cumulative,
    Daily,
    Rtp,
}

const CHART_MODES: [(ChartMode, &str); 3] = [
    (ChartMode::Cumulative, "Cumulative"),
    (ChartMode::Daily, "Daily"),
    (ChartMode::Rtp, "RTP"),
];

impl ChartMode {
    fn title(self) -> &'static str {
        match self {
            ChartMode::Cumulative => "Cumulative profit / loss",
            ChartMode::Daily => "Daily profit / loss",
            ChartMode::Rtp => "Observed RTP by day",
        }
    }

    /// The day's plotted value; `None` for an RTP the day has none of.
    fn value(self, point: &LedgerReportViewSeriesItem) -> Option<f64> {
        match self {
            ChartMode::Cumulative => Some(point.cumulative_value),
            ChartMode::Daily => Some(point.pnl_value),
            ChartMode::Rtp => point.rtp_value,
        }
    }

    fn axis(self, report: &LedgerReportView) -> &LedgerChartAxis {
        match self {
            ChartMode::Cumulative => &report.axes.cumulative,
            ChartMode::Daily => &report.axes.daily,
            ChartMode::Rtp => &report.axes.rtp,
        }
    }
}

/// Which of the game's completed bets the timeline shows; running totals always start at the period's first bet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BetRange {
    All,
    /// Bets `from..=to` by chronological number.
    Bets {
        from: u64,
        to: u64,
    },
}

impl BetRange {
    /// The last `count` of `total` bets, or every bet when there are none.
    fn recent(total: u64, count: u64) -> Self {
        if total == 0 {
            return Self::All;
        }
        Self::Bets {
            from: total.saturating_sub(count).saturating_add(1).max(1),
            to: total,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    Display,
    Source,
    Provider,
    Sort,
    Form,
}

pub struct ReportsPage {
    pub search: TextEdit,
    /// Display currency: amounts are valued in it.
    pub currency: String,
    /// Bet currency filter; `None` is every currency.
    pub source: Option<String>,
    pub from: TextEdit,
    pub to: TextEdit,
    /// A game chosen from the table: (game, provider).
    pub game: Option<(String, String)>,
    /// A provider filter without a game; a chosen game's provider takes its place.
    pub provider: Option<String>,
    pub picker: Option<Picker>,
    pub status: usize,
    pub sort: usize,
    pub ascending: bool,
    pub history_page: u64,
    pub games_page: usize,
    /// The game table's order: a column and whether it ascends; `None` keeps the report's order.
    pub game_sort: Option<(GameColumn, bool)>,
    /// Index into `FORMS`.
    pub game_form: usize,
    /// An export is being fetched.
    pub exporting: bool,
    /// Where the last export was written.
    pub exported: Option<String>,
    /// Bumped by every filter change; only answers for the current one apply.
    pub generation: u64,
    pub workspace: Option<LedgerWorkspace>,
    pub report: Option<LedgerReportView>,
    pub history: Option<LedgerHistoryView>,
    /// Native per-currency totals, or why they could not load.
    pub currencies: Option<Result<LedgerCurrencyTotalsView, String>>,
    /// The chosen game's timeline, or why it could not load.
    pub timeline: Option<Result<LedgerGameTimelineView, String>>,
    pub metric: Metric,
    pub chart: ChartMode,
    /// The overview chart's day under the pointer.
    pub chart_hover: Option<usize>,
    /// The overview chart's laid-out width, so the pointer maps to a day and shapes keep their proportions.
    pub chart_width: f32,
    /// Bet IDs shown in the history rows.
    pub show_bet_ids: bool,
    pub range: BetRange,
    /// Bumped by every timeline request; only the latest one's answer applies.
    pub timeline_request: u64,
    pub loading: bool,
    /// The report needs reference rates the service has not fetched yet.
    pub needs_rates: bool,
    pub error: Option<String>,
}

impl Default for ReportsPage {
    fn default() -> Self {
        Self {
            search: TextEdit::default(),
            currency: "USD".into(),
            source: None,
            from: TextEdit::default(),
            to: TextEdit::default(),
            game: None,
            provider: None,
            picker: None,
            status: 0,
            sort: 0,
            ascending: false,
            history_page: 1,
            games_page: 0,
            game_sort: None,
            game_form: 0,
            exporting: false,
            exported: None,
            generation: 0,
            workspace: None,
            report: None,
            history: None,
            currencies: None,
            timeline: None,
            metric: Metric::RunningPnl,
            chart: ChartMode::Cumulative,
            chart_hover: None,
            chart_width: 0.0,
            show_bet_ids: false,
            range: BetRange::All,
            timeline_request: 0,
            loading: false,
            needs_rates: false,
            error: None,
        }
    }
}

fn send(s: &mut State, purpose: Purpose, method: Method, path: String) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Reports(purpose),
        method,
        path,
        body: None,
    }));
}

/// The shared report/history filters as a query string.
fn filters(page: &ReportsPage) -> String {
    let (game, provider) = page
        .game
        .clone()
        .unwrap_or_else(|| (String::new(), page.provider.clone().unwrap_or_default()));
    let pairs = [
        ("profile", "owner".to_string()),
        ("currency", page.currency.clone()),
        (
            "sourceCurrency",
            page.source.clone().unwrap_or_else(|| "all".into()),
        ),
        ("from", page.from.text.trim().to_string()),
        ("to", page.to.text.trim().to_string()),
        ("query", page.search.text.trim().to_string()),
        ("game", game),
        ("provider", provider),
    ];
    pairs
        .iter()
        .filter(|(key, value)| !value.is_empty() || *key == "profile")
        .map(|(key, value)| format!("{key}={}", ui::encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn history_query(page: &ReportsPage) -> String {
    format!(
        "{}&status={}&sort={}&direction={}&page={}",
        filters(page),
        STATUSES[page.status].0,
        SORTS[page.sort].0,
        if page.ascending { "asc" } else { "desc" },
        page.history_page.max(1)
    )
}

/// Opening the page: the workspace's date range, then the report and history.
pub fn load(s: &mut State) {
    send(
        s,
        Purpose::Workspace,
        Method::Get,
        "/api/workspace?profile=owner".into(),
    );
    reload(s);
}

/// Filters changed: re-read the report from the first page of everything.
pub fn reload(s: &mut State) {
    s.reports.history_page = 1;
    s.reports.games_page = 0;
    s.reports.picker = None;
    s.reports.generation += 1;
    s.reports.loading = true;
    s.reports.error = None;
    s.reports.range = BetRange::All;
    s.reports.chart_hover = None;
    let generation = s.reports.generation;
    let report = format!("/api/report/view?{}", filters(&s.reports));
    send(s, Purpose::Report(generation), Method::Get, report);
    load_history(s);
    let currencies = format!("/api/currencies/view?{}", filters(&s.reports));
    send(s, Purpose::Currencies(generation), Method::Get, currencies);
    load_timeline(s);
}

/// The chosen game's timeline in the current bet range; nothing without a chosen game.
fn timeline_path(page: &ReportsPage) -> Option<String> {
    page.game.as_ref()?;
    let range = match page.range {
        BetRange::All => String::new(),
        BetRange::Bets { from, to } => format!("&fromBet={from}&toBet={to}"),
    };
    Some(format!("/api/game-timeline/view?{}{range}", filters(page)))
}

fn load_timeline(s: &mut State) {
    s.reports.timeline_request += 1;
    let Some(path) = timeline_path(&s.reports) else {
        s.reports.timeline = None;
        return;
    };
    let request = s.reports.timeline_request;
    send(s, Purpose::Timeline(request), Method::Get, path);
}

fn zoom(s: &mut State, range: BetRange) {
    s.reports.range = range;
    load_timeline(s);
}

/// The chosen game's completed bets, once its timeline has loaded.
fn timeline_bets(page: &ReportsPage) -> u64 {
    match &page.timeline {
        Some(Ok(timeline)) => timeline.total_bets.max(0) as u64,
        _ => 0,
    }
}

fn choose_game(s: &mut State, game: (String, String)) {
    s.reports.game = Some(game);
    reload(s);
}

fn load_history(s: &mut State) {
    let generation = s.reports.generation;
    let history = format!("/api/history/view?{}", history_query(&s.reports));
    send(s, Purpose::History(generation), Method::Get, history);
}

fn go_history(s: &mut State, page: u64) {
    s.reports.history_page = page;
    load_history(s);
}

fn go_games(s: &mut State, page: u64) {
    s.reports.games_page = page.saturating_sub(1) as usize;
}

fn refresh_rates(s: &mut State) {
    s.reports.loading = true;
    send(
        s,
        Purpose::Rates,
        Method::Post,
        "/api/fx/refresh?profile=owner".into(),
    );
}

/// Both date fields to the same `days`-long window ending at `end`.
fn window(s: &mut State, end: NaiveDate, days: u64) {
    let start = end
        .checked_sub_days(Days::new(days.saturating_sub(1)))
        .unwrap_or(end);
    s.reports.from = TextEdit::new(start.format("%Y-%m-%d").to_string());
    s.reports.to = TextEdit::new(end.format("%Y-%m-%d").to_string());
    reload(s);
}

/// The latest imported date: "Last 7/30 days" end there, not today (exports lag behind).
fn last_date(s: &State) -> Option<NaiveDate> {
    let to = s.reports.workspace.as_ref()?.to.as_ref()?;
    NaiveDate::parse_from_str(to.get(..10)?, "%Y-%m-%d").ok()
}

fn last_days(s: &mut State, days: u64) {
    if let Some(end) = last_date(s) {
        window(s, end, days);
    }
}

fn clear_filters(s: &mut State) {
    let page = &mut s.reports;
    page.search = TextEdit::default();
    page.source = None;
    page.from = TextEdit::default();
    page.to = TextEdit::default();
    page.game = None;
    page.provider = None;
    reload(s);
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let page = &mut s.reports;
    match purpose {
        Purpose::Workspace => match parse(result) {
            Ok(workspace) => page.workspace = Some(workspace),
            Err(error) => page.error = Some(error.message()),
        },
        Purpose::Report(generation) if generation == page.generation => {
            page.loading = false;
            page.needs_rates = false;
            match parse(result) {
                Ok(report) => page.report = Some(report),
                Err(error) => {
                    page.needs_rates = matches!(&error, ServiceError::Refused(failure) if failure.code == LedgerFailureCode::MissingRates);
                    page.report = None;
                    page.error = Some(error.message());
                }
            }
        }
        Purpose::History(generation) if generation == page.generation => match parse(result) {
            Ok(history) => page.history = Some(history),
            Err(error) => page.error = Some(error.message()),
        },
        Purpose::Currencies(generation) if generation == page.generation => {
            page.currencies = Some(parse(result).map_err(|error| error.message()));
        }
        Purpose::Timeline(request) if request == page.timeline_request => {
            page.timeline = Some(parse(result).map_err(|error| error.message()));
        }
        // An answer for filters (or a timeline range) that have since changed.
        Purpose::Report(_)
        | Purpose::History(_)
        | Purpose::Currencies(_)
        | Purpose::Timeline(_) => {}
        Purpose::Export(path) => {
            page.exporting = false;
            match parse::<LedgerGameExport>(result) {
                Ok(export) => match std::fs::write(&path, export.csv) {
                    Ok(()) => page.exported = Some(format!("Exported to {}", path.display())),
                    Err(error) => {
                        page.error = Some(format!(
                            "Could not write {} ({error}). Nothing else changed; choose another folder and export again.",
                            path.display()
                        ))
                    }
                },
                Err(error) => page.error = Some(error.message()),
            }
        }
        Purpose::Rates => match result {
            Ok(_) => reload(s),
            Err(error) => {
                page.loading = false;
                page.error = Some(error.message());
            }
        },
    }
}

fn tone_color(k: &Kit, tone: &LedgerTone) -> Color {
    match tone {
        LedgerTone::Profit => k.c.success.fg,
        LedgerTone::Loss => k.c.danger.fg,
        LedgerTone::Even => k.c.text_muted,
    }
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

fn picker(
    s: &State,
    k: &Kit,
    layer: &mut Vec<El>,
    which: Picker,
    options: &[&str],
    current: &str,
) -> El {
    // A chosen game fixes the provider.
    let disabled = which == Picker::Provider && s.reports.game.is_some();
    Select::new(format!("reports-{which:?}"), options)
        .current(Some(current))
        .disabled(disabled)
        .open(s.reports.picker == Some(which) && !disabled)
        .on_toggle(move |s: &mut Shell| {
            let s = s.stream_mut();
            s.reports.picker = if s.reports.picker == Some(which) {
                None
            } else {
                Some(which)
            }
        })
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.reports.picker = None
        })
        .on_choose(move |s: &mut Shell, value: &str, _| {
            let s = s.stream_mut();
            match which {
                Picker::Display => s.reports.currency = value.to_string(),
                Picker::Source => {
                    s.reports.source = (value != ALL_CURRENCIES).then(|| value.to_string())
                }
                Picker::Provider => {
                    s.reports.provider = (value != ALL_PROVIDERS).then(|| value.to_string())
                }
                Picker::Form => {
                    s.reports.game_form = FORMS
                        .iter()
                        .position(|(_, label)| *label == value)
                        .unwrap_or(0);
                    s.reports.picker = None;
                    s.reports.games_page = 0;
                    return;
                }
                Picker::Sort => {
                    s.reports.sort = SORTS
                        .iter()
                        .position(|(_, label)| *label == value)
                        .unwrap_or(0);
                    s.reports.picker = None;
                    s.reports.history_page = 1;
                    return load_history(s);
                }
            }
            reload(s);
        })
        .build(k, layer)
        .w(170.0)
}

fn filter_panel(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let page = &s.reports;
    let sources: Vec<&str> = std::iter::once(ALL_CURRENCIES).chain(CURRENCIES).collect();
    let providers: Vec<&str> = std::iter::once(ALL_PROVIDERS)
        .chain(
            page.workspace
                .iter()
                .flat_map(|workspace| workspace.providers.iter().map(String::as_str)),
        )
        .collect();
    // A chosen game fixes its provider; "Show all games" returns to the provider filter.
    let provider = match &page.game {
        Some((_, provider)) => provider.as_str(),
        None => page.provider.as_deref().unwrap_or(ALL_PROVIDERS),
    };
    let today = Local::now().date_naive();
    let date = |label: &str, edit: &TextEdit, f: fn(&mut State) -> &mut TextEdit| {
        ui::labelled(
            k,
            label,
            TextInput::new(edit)
                .placeholder("YYYY-MM-DD")
                .on_edit(move |s: &mut Shell| f(s.stream_mut()))
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    reload(s)
                })
                .build(k)
                .w(140.0),
        )
        .w(140.0)
    };
    let mut panel = ui::panel(k)
        .key("report-filters")
        .child(
            TextInput::new(&page.search)
                .placeholder("Search games or providers…")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.reports.search
                })
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    reload(s)
                })
                .build(k)
                .key("report-search"),
        )
        .child(
            row()
                .gap(12.0)
                .child(
                    ui::labelled(
                        k,
                        "Bet currency",
                        picker(
                            s,
                            k,
                            layer,
                            Picker::Source,
                            &sources,
                            page.source.as_deref().unwrap_or(ALL_CURRENCIES),
                        ),
                    )
                    .w(170.0),
                )
                .child(
                    ui::labelled(
                        k,
                        "Provider",
                        picker(s, k, layer, Picker::Provider, &providers, provider),
                    )
                    .w(170.0),
                )
                .child(
                    ui::labelled(
                        k,
                        "Display currency",
                        picker(s, k, layer, Picker::Display, &CURRENCIES, &page.currency),
                    )
                    .w(170.0),
                ),
        )
        .child(
            row()
                .gap(12.0)
                .items_end()
                .child(date("From", &page.from, |s| &mut s.reports.from))
                .child(date("To", &page.to, |s| &mut s.reports.to))
                .child(
                    button(
                        k,
                        "Apply",
                        ButtonVariant::Outline,
                        false,
                        |s: &mut Shell| reload(s.stream_mut()),
                    )
                    .key("apply-dates"),
                ),
        );
    let known = last_date(s).is_some();
    panel = panel.child(
        row()
            .gap(8.0)
            .child(
                button(k, "Today", ButtonVariant::Ghost, false, move |s| {
                    let s = s.stream_mut();
                    window(s, today, 1)
                })
                .key("today"),
            )
            .child(
                button(k, "Last 7 days", ButtonVariant::Ghost, !known, |s| {
                    let s = s.stream_mut();
                    last_days(s, 7)
                })
                .key("last-7"),
            )
            .child(button(
                k,
                "Last 30 days",
                ButtonVariant::Ghost,
                !known,
                |s| {
                    let s = s.stream_mut();
                    last_days(s, 30)
                },
            ))
            .child(button(k, "All time", ButtonVariant::Ghost, false, |s| {
                let s = s.stream_mut();
                s.reports.from = TextEdit::default();
                s.reports.to = TextEdit::default();
                reload(s);
            }))
            .child(button(
                k,
                "Reset filters",
                ButtonVariant::Ghost,
                false,
                |s: &mut Shell| clear_filters(s.stream_mut()),
            )),
    );
    panel = panel.child(ui::caption(
        k,
        "Dates follow the export's clock. Today is your local date; Last 7/30 days end at the latest imported date.",
    ));
    if let Some((game, provider)) = &page.game {
        panel = panel.child(
            row()
                .gap(8.0)
                .center_y()
                .child(ui::line(
                    k,
                    "report-game",
                    format!("Game: {game} ({provider})"),
                ))
                .child(button(
                    k,
                    "Show all games",
                    ButtonVariant::Ghost,
                    false,
                    |s| {
                        let s = s.stream_mut();
                        s.reports.game = None;
                        reload(s);
                    },
                )),
        );
    }
    panel
}

/// Nothing imported yet: where to start.
fn empty(k: &Kit) -> El {
    ui::panel(k)
        .key("report-empty")
        .items_center()
        .padding(40.0)
        .child(empty_icon(k))
        .child(
            text("Know your numbers.")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text("Import a Rainbet bets-page export to see your profit / loss, observed RTP and game-by-game results. CSV and TXT exports both work.")
                .wrap()
                .max_w(440.0)
                .font(k.ty.ui)
                .color(k.c.text_muted),
        )
        .child(
            Button::new("Go to Imports")
                .icon(&icons::UPLOAD)
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut Shell| { let s = s.stream_mut(); s.open(Page::Imports) })
                .build(k)
                .key("go-imports"),
        )
        .child(ui::caption(
            k,
            "Stored locally. Repeated imports stay deduplicated.",
        ))
}

fn empty_icon(k: &Kit) -> El {
    let accent = theme::rose().rose;
    row()
        .w(56.0)
        .h(56.0)
        .center_y()
        .justify_center()
        .radius(k.radius.lg)
        .fill(k.alpha(accent, 0.14))
        .child(rune::icon(&icons::UPLOAD, 26.0).color(accent))
}

fn summary(report: &LedgerReportView, k: &Kit) -> El {
    let sum = &report.summary;
    let base = k.c.text_base;
    let cards = [
        (
            "Profit / loss",
            sum.pnl.as_str(),
            tone_color(k, &sum.pnl_tone),
        ),
        ("RTP", sum.rtp.as_str(), base),
        ("Wagered", sum.wagered.as_str(), base),
        ("Returned", sum.returned.as_str(), base),
        ("Bets", sum.bets.as_str(), base),
        ("Hit rate", sum.hit_rate.as_str(), base),
        ("Profitable bets", sum.profitable_rate.as_str(), base),
        ("Average stake", sum.average_stake.as_str(), base),
        ("Largest payout", sum.largest_payout.as_str(), base),
        ("Best multiplier", sum.max_multiplier.as_str(), base),
    ];
    let grid = ui::stats(
        5,
        cards
            .iter()
            .map(|(label, value, color)| ui::stat(k, label, *value, *color)),
    )
    .key("report-metrics");
    let range = match (&report.coverage.from, &report.coverage.to) {
        (Some(from), Some(to)) => format!(" · {from} to {to}"),
        _ => String::new(),
    };
    let mut column = col()
        .w_full()
        .gap(8.0)
        .child(ui::caption(
            k,
            format!(
                "{} records{range} · {} games · {} providers · {}",
                report.coverage.records, sum.games, sum.providers, report.valuation
            ),
        ))
        .child(grid);
    if sum.pending > 0 || sum.rollback > 0 {
        column = column.child(ui::caption(
            k,
            format!(
                "{} pending and {} rolled-back bets are counted but excluded from profit and RTP until they complete.",
                sum.pending, sum.rollback
            ),
        ));
    }
    column
}

/// A line through `points` (x, y), scaled to fill the canvas, over a reference line at `baseline`. Coordinates only;
/// a single point is drawn level across the chart.
fn plot(k: &Kit, key: &'static str, points: &[[f64; 2]], baseline: f64, color: Color) -> El {
    let (width, height) = (640.0_f32, 180.0_f32);
    let low = points.iter().map(|point| point[1]).fold(baseline, f64::min);
    let high = points.iter().map(|point| point[1]).fold(baseline, f64::max);
    let span = (high - low).max(f64::EPSILON);
    let y = |value: f64| (height - 8.0) - ((value - low) / span) as f32 * (height - 16.0);
    let start = points.first().map_or(0.0, |point| point[0]);
    let end = points.last().map_or(0.0, |point| point[0]);
    let x = |value: f64| {
        if end > start {
            ((value - start) / (end - start)) as f32 * width
        } else {
            0.0
        }
    };
    let mut line: Vec<[f32; 2]> = points
        .iter()
        .map(|point| [x(point[0]), y(point[1])])
        .collect();
    let level = match line.as_slice() {
        [only] => Some(only[1]),
        _ => None,
    };
    if let Some(level) = level {
        line = vec![[0.0, level], [width, level]];
    }
    let shape = Shape::new()
        .view_box(width, height)
        .stroke(
            vec![[0.0, y(baseline)], [width, y(baseline)]],
            1.0,
            k.c.border_weak,
        )
        .stroke(line, 2.0, color);
    canvas(shape).key(key).w_full().h(height)
}

/// The overview chart's drawing height, in points.
const CHART_HEIGHT: f32 = 200.0;
/// Its width until the first layout reports one.
const CHART_FALLBACK_WIDTH: f32 = 640.0;
/// Room above and below the plotted range, in points.
const CHART_INSET: f32 = 8.0;
/// The value axis labels' column.
const AXIS_WIDTH: f32 = 104.0;

/// Where `value` sits on `axis`, in points from the chart's top.
fn axis_y(axis: &LedgerChartAxis, value: f64) -> f32 {
    let span = (axis.high - axis.low).max(f64::EPSILON);
    (CHART_HEIGHT - CHART_INSET)
        - ((value - axis.low) / span) as f32 * (CHART_HEIGHT - 2.0 * CHART_INSET)
}

/// The x of day `index` of `days`: lines run edge to edge, bars sit in the middle of equal slots.
fn day_x(mode: ChartMode, index: usize, days: usize, width: f32) -> f32 {
    match mode {
        ChartMode::Daily => (index as f32 + 0.5) * width / days.max(1) as f32,
        _ if days > 1 => index as f32 * width / (days - 1) as f32,
        _ => width / 2.0,
    }
}

/// The day nearest a pointer `x` points from the chart's left.
fn hovered_day(mode: ChartMode, x: f32, days: usize, width: f32) -> Option<usize> {
    if days == 0 || width <= 0.0 {
        return None;
    }
    let fraction = (x / width).clamp(0.0, 1.0);
    let index = match mode {
        ChartMode::Daily => (fraction * days as f32).floor() as usize,
        _ => (fraction * (days - 1) as f32).round() as usize,
    };
    Some(index.min(days - 1))
}

/// A dot of `radius` points at `center`.
fn dot(center: [f32; 2], radius: f32) -> Vec<[f32; 2]> {
    (0..16)
        .map(|step| {
            let angle = step as f32 * std::f32::consts::TAU / 16.0;
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// The overview chart's lines or bars over its baseline, with a guide at the hovered day. Coordinates only.
fn overview_shape(
    k: &Kit,
    report: &LedgerReportView,
    mode: ChartMode,
    width: f32,
    hover: Option<usize>,
) -> Shape {
    let axis = mode.axis(report);
    let series = &report.series;
    let days = series.len();
    let base = axis_y(axis, axis.baseline);
    let mut shape = Shape::new().view_box(width, CHART_HEIGHT).stroke(
        vec![[0.0, base], [width, base]],
        1.0,
        k.c.border_weak,
    );
    if let Some(index) = hover {
        let x = day_x(mode, index, days, width);
        shape = shape.stroke(vec![[x, 0.0], [x, CHART_HEIGHT]], 1.0, k.c.border_strong);
    }
    let color = match mode {
        ChartMode::Cumulative => series
            .last()
            .map_or(k.c.text_muted, |last| tone_color(k, &last.cumulative_tone)),
        ChartMode::Daily => k.c.text_muted,
        ChartMode::Rtp => theme::rose().iris,
    };
    if mode == ChartMode::Daily {
        let half = (width / days.max(1) as f32 * 0.35).clamp(0.5, 14.0);
        for (index, point) in series.iter().enumerate() {
            let x = day_x(mode, index, days, width);
            let top = axis_y(axis, point.pnl_value);
            shape = shape.fill(
                vec![
                    [x - half, top],
                    [x + half, top],
                    [x + half, base],
                    [x - half, base],
                ],
                tone_color(k, &point.pnl_tone),
            );
        }
        return shape;
    }
    // Days without a value (an RTP with nothing wagered) break the line.
    let mut runs: Vec<Vec<[f32; 2]>> = vec![Vec::new()];
    for (index, point) in series.iter().enumerate() {
        match (mode.value(point), runs.last_mut()) {
            (Some(value), Some(run)) => {
                run.push([day_x(mode, index, days, width), axis_y(axis, value)])
            }
            (None, _) => runs.push(Vec::new()),
            (Some(_), None) => {}
        }
    }
    for run in runs {
        shape = match run.as_slice() {
            [] => shape,
            // A single day is drawn level across the chart.
            [only] if days == 1 => shape.stroke(vec![[0.0, only[1]], [width, only[1]]], 2.0, color),
            [only] => shape.fill(dot(*only, 2.0), color),
            _ => shape.stroke(run, 2.0, color),
        };
    }
    if let Some(index) = hover {
        let value = series.get(index).and_then(|point| mode.value(point));
        if let Some(value) = value {
            let center = [day_x(mode, index, days, width), axis_y(axis, value)];
            shape = shape
                .fill(dot(center, 5.0), k.c.layer_01)
                .fill(dot(center, 3.5), color);
        }
    }
    shape
}

/// The value axis: its highest and lowest values, and the baseline when it stands clear of both.
fn axis_labels(k: &Kit, axis: &LedgerChartAxis) -> El {
    let label = |copy: &str, value: f64| {
        let top = (axis_y(axis, value) - 8.0).clamp(0.0, CHART_HEIGHT - 16.0);
        text(copy)
            .font(k.ty.small)
            .color(k.c.text_muted)
            .pin(None, Some(top), Some(10.0), None)
    };
    let mut column = col()
        .w(AXIS_WIDTH)
        .h(CHART_HEIGHT)
        .child(label(&axis.high_label, axis.high));
    if axis.low < axis.high {
        column = column.child(label(&axis.low_label, axis.low));
    }
    let base = axis_y(axis, axis.baseline);
    let clear = |value: f64| (axis_y(axis, value) - base).abs() >= 18.0;
    if clear(axis.high) && clear(axis.low) {
        column = column.child(label(&axis.baseline_label, axis.baseline));
    }
    column
}

/// The day under the pointer, or the latest one, as the service formatted it.
fn readout(k: &Kit, mode: ChartMode, point: &LedgerReportViewSeriesItem, hovered: bool) -> El {
    let value = |label: &str, copy: &str, color: Color, plotted: bool| {
        col().gap(2.0).child(ui::caption(k, label)).child(
            text(copy)
                .font(if plotted { k.ty.ui_medium } else { k.ty.ui })
                .color(color),
        )
    };
    let base = k.c.text_base;
    row()
        .key("report-chart-readout")
        .w_full()
        .gap(24.0)
        .child(value(
            if hovered { "Day" } else { "Latest day" },
            &point.label,
            base,
            false,
        ))
        .child(value(
            "Profit / loss",
            &point.pnl,
            tone_color(k, &point.pnl_tone),
            mode == ChartMode::Daily,
        ))
        .child(value(
            "Cumulative",
            &point.cumulative_pnl,
            tone_color(k, &point.cumulative_tone),
            mode == ChartMode::Cumulative,
        ))
        .child(value("RTP", &point.rtp, base, mode == ChartMode::Rtp))
        .child(value("Bets", &point.bets, base, false))
        .child(value("Wagered", &point.wagered, base, false))
        .child(value("Returned", &point.returned, base, false))
}

/// Profit or RTP by export day: cumulative, daily bars, or observed RTP, over the break-even baseline. The service
/// formats every label; floats only place things.
fn chart(s: &State, report: &LedgerReportView, k: &Kit) -> El {
    let page = &s.reports;
    let mode = page.chart;
    let modes: Vec<&str> = CHART_MODES.iter().map(|(_, label)| *label).collect();
    let mut panel = ui::panel(k).key("report-chart").child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(ui::section(k, mode.title()))
            .child(rune::spacer())
            .child(
                SegmentedControl::new(
                    &modes,
                    CHART_MODES
                        .iter()
                        .position(|(candidate, _)| *candidate == mode),
                )
                .on_pick(|s: &mut Shell, index, _| {
                    let s = s.stream_mut();
                    if let Some((mode, _)) = CHART_MODES.get(index) {
                        s.reports.chart = *mode;
                    }
                })
                .fit()
                .build(k),
            ),
    );
    let points = &report.series;
    let hover = page.chart_hover.filter(|index| *index < points.len());
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return panel.child(ui::paragraph(k, "No completed bets in this selection."));
    };
    let shown = hover.and_then(|index| points.get(index)).unwrap_or(last);
    let width = if page.chart_width > 0.0 {
        page.chart_width
    } else {
        CHART_FALLBACK_WIDTH
    };
    let plot = canvas(overview_shape(k, report, mode, width, hover))
        .key("report-chart-line")
        .w_full()
        .h(CHART_HEIGHT)
        .on_layout_tx(|s: &mut Shell, [_, _, width, _], tx: &mut Tx| {
            let s = s.stream_mut();
            if (s.reports.chart_width - width).abs() < 0.5 {
                tx.live_only();
            } else {
                s.reports.chart_width = width;
            }
        })
        .on_pointer_move_local(|s: &mut Shell, pointer: PointerEvent, tx: &mut Tx| {
            let s = s.stream_mut();
            let page = &mut s.reports;
            let days = page.report.as_ref().map_or(0, |report| report.series.len());
            let width = if page.chart_width > 0.0 {
                page.chart_width
            } else {
                CHART_FALLBACK_WIDTH
            };
            let day = hovered_day(page.chart, pointer.x, days, width);
            if day == page.chart_hover {
                tx.live_only();
            } else {
                page.chart_hover = day;
            }
        })
        .on_hover_change(|s: &mut Shell, inside, tx: &mut Tx| {
            let s = s.stream_mut();
            if inside || s.reports.chart_hover.is_none() {
                tx.live_only();
            } else {
                s.reports.chart_hover = None;
            }
        });
    panel = panel
        .child(readout(k, mode, shown, hover.is_some()))
        .child(
            row()
                .w_full()
                .child(axis_labels(k, mode.axis(report)))
                .child(col().grow(1.0).child(plot)),
        )
        .child(
            row().w_full().child(row().w(AXIS_WIDTH)).child(
                row()
                    .grow(1.0)
                    .justify_between()
                    .child(ui::caption(k, first.label.clone()))
                    .child(ui::caption(k, last.label.clone())),
            ),
        )
        .child(ui::caption(
            k,
            format!(
                "Completed bets by export day · {} · 100% RTP is break-even",
                report.valuation
            ),
        ));
    panel
}

/// The plotted value and its formatted label at one checkpoint.
fn checkpoint_label(metric: Metric, point: &LedgerTimelineCheckpoint) -> &str {
    match metric {
        Metric::RunningPnl => &point.running_pnl,
        Metric::BetResult => &point.bet_pnl,
        Metric::RunningRtp => &point.running_rtp,
    }
}

fn range_button(s: &State, k: &Kit, label: &str, count: Option<u64>) -> El {
    let total = timeline_bets(&s.reports);
    let range = count.map_or(BetRange::All, |count| BetRange::recent(total, count));
    let variant = if s.reports.range == range {
        ButtonVariant::Outline
    } else {
        ButtonVariant::Ghost
    };
    button(k, label, variant, count.is_some() && total == 0, move |s| {
        let s = s.stream_mut();
        let total = timeline_bets(&s.reports);
        zoom(
            s,
            count.map_or(BetRange::All, |count| BetRange::recent(total, count)),
        );
    })
}

/// The chosen game's bet-by-bet running totals (`/api/game-timeline/view`), with metric and range controls.
fn timeline(s: &State, k: &Kit, game: &str, provider: &str) -> El {
    let page = &s.reports;
    let metrics: Vec<&str> = METRICS.iter().map(|(_, label)| *label).collect();
    let mut panel = ui::panel(k)
        .key("report-timeline")
        .child(ui::section(k, &format!("Bet-by-bet: {game}")))
        .child(ui::caption(
            k,
            format!(
                "{provider} · running totals start at the selected period's first bet, even when zoomed"
            ),
        ))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    SegmentedControl::new(
                        &metrics,
                        METRICS.iter().position(|(metric, _)| *metric == page.metric),
                    )
                    .on_pick(|s: &mut Shell, index, _| { let s = s.stream_mut();
                        if let Some((metric, _)) = METRICS.get(index) {
                            s.reports.metric = *metric;
                        }
                    })
                    .fit()
                    .build(k),
                )
                .child(rune::spacer())
                .child(range_button(s, k, "All bets", None))
                .child(range_button(s, k, "Last 500", Some(500)))
                .child(range_button(s, k, "Last 100", Some(100))),
        );
    let view = match &page.timeline {
        None => return panel.child(ui::caption(k, "Loading the timeline…")),
        Some(Err(message)) => return panel.child(ui::error_text(k, "timeline-error", message)),
        Some(Ok(view)) => view,
    };
    let (Some(first), Some(last)) = (&view.first, &view.last) else {
        return panel.child(ui::paragraph(k, &view.range));
    };
    let values: Vec<[f64; 2]> = view
        .points
        .iter()
        .map(|point| {
            let value = match page.metric {
                Metric::RunningPnl => point.running_pnl,
                Metric::BetResult => point.bet_pnl,
                Metric::RunningRtp => point.running_rtp,
            };
            [point.sequence.get() as f64, value]
        })
        .collect();
    let (baseline, color) = match page.metric {
        Metric::RunningPnl => (0.0, tone_color(k, &last.running_pnl_tone)),
        Metric::BetResult => (0.0, theme::rose().gold),
        Metric::RunningRtp => (100.0, theme::rose().iris),
    };
    panel = panel
        .child(plot(k, "report-timeline-line", &values, baseline, color))
        .child(
            row()
                .w_full()
                .justify_between()
                .child(ui::caption(
                    k,
                    format!(
                        "Bet {} · {}",
                        first.bet,
                        checkpoint_label(page.metric, first)
                    ),
                ))
                .child(ui::caption(
                    k,
                    format!("Bet {} · {}", last.bet, checkpoint_label(page.metric, last)),
                )),
        )
        .child(ui::caption(k, format!("{} {}", view.range, view.valuation)));
    panel.child(ui::caption(
        k,
        format!(
            "Through bet {}: wagered {} · returned {} · profit / loss {} · RTP {}",
            last.bet,
            last.running_wagered,
            last.running_returned,
            last.running_pnl,
            last.running_rtp
        ),
    ))
}

#[derive(Clone, Copy)]
enum Form {
    Hot,
    Cold,
}

/// One form's best-ranked games; choosing one narrows the report to it.
fn form_panel(k: &Kit, form: Form, list: &LedgerFormGames, minimum: u64) -> El {
    let (label, order, color) = match form {
        Form::Hot => ("Hot", "Highest", k.c.success.fg),
        Form::Cold => ("Cold", "Lowest", k.c.danger.fg),
    };
    let mut panel = ui::panel(k)
        .child(
            text(format!("{label} · {}", list.count))
                .font(k.ty.ui_medium)
                .color(color),
        )
        .child(ui::caption(
            k,
            format!("{order} observed RTP · {minimum}+ bets"),
        ));
    if list.games.is_empty() {
        return panel.child(ui::caption(
            k,
            format!(
                "No qualifying {} games in this selection.",
                label.to_lowercase()
            ),
        ));
    }
    for game in &list.games {
        let chosen = (game.game.clone(), game.provider.clone());
        panel = panel.child(ui::item(
            col()
                .gap(2.0)
                .items_start()
                .child(
                    Button::new(game.game.as_str())
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            choose_game(s, chosen.clone())
                        })
                        .build(k),
                )
                .child(ui::caption(
                    k,
                    format!(
                        "{} · {} bets · {} payout rate",
                        game.provider, game.bets, game.hit_rate
                    ),
                )),
            text(game.rtp.as_str()).font(k.ty.ui_medium).color(color),
        ));
    }
    panel
}

/// Hot and cold games over the selected period, beside why "due" games cannot be estimated.
fn temperature(report: &LedgerReportView, k: &Kit) -> El {
    let form = &report.temperature;
    let minimum = form.minimum_bets.get();
    let due = ui::panel(k)
        .child(ui::section(k, "Due for a win?"))
        .child(ui::line(k, "due", "Not estimable from history"))
        .child(ui::paragraph(
            k,
            "A losing run does not increase the next spin's chance of winning. These imports cannot establish when a game will pay.",
        ))
        .child(ui::divider(k))
        .child(ui::paragraph(
            k,
            &format!(
                "{} games with fewer than {minimum} completed bets are marked Small sample.",
                form.small_samples
            ),
        ));
    col()
        .w_full()
        .gap(8.0)
        .key("report-temperature")
        .child(ui::section(k, "Hot & cold games"))
        .child(ui::caption(
            k,
            "Observed RTP above 100% is hot, below is cold; 100% is break-even, not the game's advertised RTP. Imported results only: past spins do not make a game more likely to pay next.",
        ))
        .child(
            row()
                .w_full()
                .equal_columns(3)
                .gap(12.0)
                .child(form_panel(k, Form::Hot, &form.hot, minimum))
                .child(form_panel(k, Form::Cold, &form.cold, minimum))
                .child(due),
        )
}

/// Exact totals per bet currency (`/api/currencies/view`), each in its own currency.
fn currency_totals(s: &State, k: &Kit) -> El {
    let panel = ui::panel(k)
        .key("report-currencies")
        .child(ui::section(k, "Native currency totals"))
        .child(ui::caption(
            k,
            "Each row is in its bets' own currency with no conversion; the bet-currency filter does not apply.",
        ));
    let totals = match &s.reports.currencies {
        None => return panel.child(ui::caption(k, "Loading currency totals…")),
        Some(Err(message)) => return panel.child(ui::error_text(k, "currencies-error", message)),
        Some(Ok(totals)) if totals.currencies.is_empty() => {
            return panel.child(ui::paragraph(k, "No bets match this selection."));
        }
        Some(Ok(totals)) => totals,
    };
    let muted = k.c.text_muted;
    let heading = |label: &str, width: f32| text(label).font(k.ty.small).color(muted).w(width);
    let mut panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .child(text("Bet currency").font(k.ty.small).color(muted).grow(1.0))
            .child(heading("Bets", 100.0))
            .child(heading("Wagered", 110.0))
            .child(heading("Returned", 110.0))
            .child(heading("Profit / loss", 110.0))
            .child(heading("RTP", 80.0))
            .child(heading("Latest", 60.0))
            .child(heading("", 90.0)),
    );
    for total in &totals.currencies {
        let currency = total.currency.clone();
        panel = panel.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(total.currency.as_str())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .grow(1.0),
                )
                .child(
                    col()
                        .w(100.0)
                        .gap(2.0)
                        .child(
                            text(total.records.as_str())
                                .font(k.ty.ui)
                                .color(k.c.text_base),
                        )
                        .child(ui::caption(k, format!("{} completed", total.completed))),
                )
                .child(cell(k, total.wagered.as_str(), 110.0, k.c.text_base))
                .child(cell(k, total.returned.as_str(), 110.0, k.c.text_base))
                .child(cell(
                    k,
                    total.pnl.as_str(),
                    110.0,
                    tone_color(k, &total.pnl_tone),
                ))
                .child(cell(k, total.rtp.as_str(), 80.0, k.c.text_base))
                .child(cell(k, total.latest.as_str(), 60.0, muted))
                .child(
                    button(k, "View bets", ButtonVariant::Ghost, false, move |s| {
                        let s = s.stream_mut();
                        s.reports.source = Some(currency.clone());
                        reload(s);
                    })
                    .w(90.0),
                ),
        );
    }
    panel
}

fn cell(k: &Kit, value: impl Into<String>, width: f32, color: Color) -> El {
    text(value.into()).font(k.ty.ui).color(color).w(width)
}

/// The rows the form filter keeps, in the chosen order.
fn shown_games<'a>(
    page: &ReportsPage,
    report: &'a LedgerReportView,
) -> Vec<&'a LedgerReportViewGamesItem> {
    let form = FORMS[page.game_form.min(FORMS.len() - 1)].0;
    let mut rows: Vec<_> = report
        .games
        .iter()
        .filter(|game| form == "all" || game.form_key.to_string() == form)
        .collect();
    if let Some((column, ascending)) = page.game_sort {
        rows.sort_by_key(|game| column.rank(game));
        if !ascending {
            rows.reverse();
        }
    }
    rows
}

/// A header click sorts by that column, then flips its direction; names start A–Z, numbers largest first.
fn sort_games(s: &mut State, column: GameColumn) {
    s.reports.game_sort = match s.reports.game_sort {
        Some((current, ascending)) if current == column => Some((column, !ascending)),
        _ => Some((column, column == GameColumn::Game)),
    };
    s.reports.games_page = 0;
}

fn export_path(page: &ReportsPage) -> String {
    let (column, ascending) = page.game_sort.unwrap_or((GameColumn::Pnl, false));
    format!(
        "/api/report/games/export?{}&form={}&sort={}&direction={}",
        filters(page),
        FORMS[page.game_form.min(FORMS.len() - 1)].0,
        column.key(),
        if ascending { "asc" } else { "desc" }
    )
}

/// Asks where to save, then fetches the table's exact-amount CSV from the service and writes it there.
fn export_games(s: &mut State, tx: &mut rune::Tx) {
    let options = FileDialogOptions {
        title: "Export the game table".into(),
        file_name: Some(format!("rainbet-games-{}.csv", s.reports.currency)),
        ..Default::default()
    }
    .filter("CSV", &["csv"]);
    tx.save_file(options, |s: &mut Shell, result, _| {
        let s = s.stream_mut();
        match result {
            Ok(Some(path)) => {
                s.reports.exporting = true;
                s.reports.exported = None;
                let query = export_path(&s.reports);
                send(s, Purpose::Export(path), Method::Get, query);
            }
            Ok(None) => {}
            Err(error) => {
                s.reports.error = Some(format!(
                    "Could not open the save dialog ({error}). Nothing was exported."
                ))
            }
        }
    });
}

fn sort_header(s: &State, k: &Kit, label: &str, column: GameColumn, width: Option<f32>) -> El {
    let arrow = match s.reports.game_sort {
        Some((current, true)) if current == column => " ↑",
        Some((current, false)) if current == column => " ↓",
        _ => "",
    };
    let color = if arrow.is_empty() {
        k.c.text_muted
    } else {
        k.c.text_base
    };
    // A plain label, pressable, so it lines up with the column's values below it.
    let header = k
        .interactive(
            row().radius(k.radius.sm).child(
                text(format!("{label}{arrow}"))
                    .font(k.ty.small)
                    .color(color),
            ),
        )
        .key(format!("games-sort-{}", column.key()))
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            sort_games(s, column)
        });
    match width {
        Some(width) => row().w(width).child(header),
        None => row().grow(1.0).child(header),
    }
}

fn games(s: &State, report: &LedgerReportView, k: &Kit, layer: &mut Vec<El>) -> El {
    let page = &s.reports;
    let rows = shown_games(page, report);
    let forms: Vec<&str> = FORMS.iter().map(|(_, label)| *label).collect();
    let current_form = FORMS[page.game_form.min(FORMS.len() - 1)].1;
    let mut controls = row()
        .gap(8.0)
        .center_y()
        .child(picker(s, k, layer, Picker::Form, &forms, current_form))
        .child(
            Button::new(if page.exporting {
                "Exporting…"
            } else {
                "Export table"
            })
            .icon(&icons::DOWNLOAD)
            .variant(ButtonVariant::Ghost)
            .disabled(page.exporting || rows.is_empty())
            .on_press_tx(|s: &mut Shell, a0| export_games(s.stream_mut(), a0))
            .build(k)
            .key("games-export"),
        );
    if let Some(exported) = &page.exported {
        controls = controls.child(ui::caption(k, exported.clone()));
    }
    let mut panel = ui::panel(k).key("report-games").child(ui::item(
        col()
            .gap(2.0)
            .child(ui::section(k, "Game performance"))
            .child(ui::caption(
                k,
                format!("{} games · amounts in {}", rows.len(), report.currency),
            )),
        controls,
    ));
    if rows.is_empty() {
        return panel.child(ui::paragraph(k, "No games match these filters."));
    }
    let muted = k.c.text_muted;
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(sort_header(s, k, "Game / provider", GameColumn::Game, None))
            .child(sort_header(s, k, "Bets", GameColumn::Bets, Some(70.0)))
            .child(text("Form").font(k.ty.small).color(muted).w(90.0))
            .child(sort_header(
                s,
                k,
                "Wagered",
                GameColumn::Wagered,
                Some(110.0),
            ))
            .child(sort_header(
                s,
                k,
                "Profit / loss",
                GameColumn::Pnl,
                Some(110.0),
            ))
            .child(sort_header(s, k, "RTP", GameColumn::Rtp, Some(80.0)))
            .child(sort_header(
                s,
                k,
                "Last played",
                GameColumn::LastPlayed,
                Some(100.0),
            )),
    );
    let r = theme::rose();
    let pages = rows.len().div_ceil(GAMES_PER_PAGE);
    let start = page.games_page.min(pages.saturating_sub(1)) * GAMES_PER_PAGE;
    for game in rows.iter().skip(start).take(GAMES_PER_PAGE) {
        let chosen = (game.game.clone(), game.provider.clone());
        let form_color = match game.form_key.to_string().as_str() {
            "hot" => r.foam,
            "cold" => r.love,
            _ => muted,
        };
        panel = panel.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .items_start()
                        .child(
                            Button::new(game.game.as_str())
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut Shell| {
                                    let s = s.stream_mut();
                                    choose_game(s, chosen.clone())
                                })
                                .build(k),
                        )
                        .child(ui::caption(k, game.provider.clone()).px(12.0)),
                )
                .child(cell(k, game.bets.as_str(), 70.0, k.c.text_base))
                .child(cell(k, game.form.as_str(), 90.0, form_color))
                .child(cell(k, game.wagered.as_str(), 110.0, k.c.text_base))
                .child(cell(
                    k,
                    game.pnl.as_str(),
                    110.0,
                    tone_color(k, &game.pnl_tone),
                ))
                .child(cell(k, game.rtp.as_str(), 80.0, k.c.text_base))
                .child(cell(
                    k,
                    game.last_played.get(..10).unwrap_or(&game.last_played),
                    100.0,
                    muted,
                )),
        );
    }
    panel.child(ui::pager(
        k,
        "games-pager",
        (start / GAMES_PER_PAGE + 1) as u64,
        pages as u64,
        go_games,
    ))
}

fn history(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let page = &s.reports;
    let statuses: Vec<&str> = STATUSES.iter().map(|(_, label)| *label).collect();
    let sorts: Vec<&str> = SORTS.iter().map(|(_, label)| *label).collect();
    let mut panel = ui::panel(k)
        .key("report-history")
        .child(ui::section(k, "Bet history"))
        .child(ui::caption(
            k,
            "Source bets in their own currency, including pending and rolled-back ones.",
        ))
        .child(
            SegmentedControl::new(&statuses, Some(page.status))
                .on_pick(|s: &mut Shell, index, _| {
                    let s = s.stream_mut();
                    s.reports.status = index;
                    s.reports.history_page = 1;
                    load_history(s);
                })
                .fit()
                .build(k),
        )
        .child(
            row()
                .gap(12.0)
                .items_end()
                .child(
                    ui::labelled(
                        k,
                        "Sort by",
                        picker(s, k, layer, Picker::Sort, &sorts, SORTS[page.sort].1),
                    )
                    .w(170.0),
                )
                .child(button(
                    k,
                    if page.ascending {
                        "Oldest / lowest first"
                    } else {
                        "Newest / highest first"
                    },
                    ButtonVariant::Ghost,
                    false,
                    |s| {
                        let s = s.stream_mut();
                        s.reports.ascending = !s.reports.ascending;
                        s.reports.history_page = 1;
                        load_history(s);
                    },
                ))
                .child(
                    button(
                        k,
                        if page.show_bet_ids {
                            "Hide bet IDs"
                        } else {
                            "Show bet IDs"
                        },
                        ButtonVariant::Ghost,
                        false,
                        |s| {
                            let s = s.stream_mut();
                            s.reports.show_bet_ids = !s.reports.show_bet_ids
                        },
                    )
                    .key("history-ids"),
                ),
        );
    let Some(history) = &page.history else {
        return panel;
    };
    if history.rows.is_empty() {
        return panel.child(ui::paragraph(k, "No bets match these filters."));
    }
    let muted = k.c.text_muted;
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .child(text("Bet").font(k.ty.small).color(muted).grow(1.0))
            .child(text("Stake").font(k.ty.small).color(muted).w(100.0))
            .child(text("Multiplier").font(k.ty.small).color(muted).w(70.0))
            .child(text("Payout").font(k.ty.small).color(muted).w(100.0))
            .child(text("Profit / loss").font(k.ty.small).color(muted).w(100.0)),
    );
    for bet in &history.rows {
        let chosen = (bet.game.clone(), bet.provider.clone());
        let mut details = format!("{} · {} · {}", bet.at, bet.status_label, bet.currency);
        if page.show_bet_ids {
            details.push_str(&format!(" · ID {}", bet.id));
        }
        panel = panel.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .items_start()
                        .child(
                            Button::new(bet.game.as_str())
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut Shell| {
                                    let s = s.stream_mut();
                                    choose_game(s, chosen.clone())
                                })
                                .build(k),
                        )
                        .child(
                            text(format!("{} · {details}", bet.provider))
                                .key(format!("bet-{}", bet.id))
                                .selectable(page.show_bet_ids)
                                .font(k.ty.small)
                                .color(k.c.text_muted)
                                .px(12.0),
                        ),
                )
                .child(cell(k, bet.stake.as_str(), 100.0, k.c.text_base))
                .child(cell(k, bet.multiplier.as_str(), 70.0, k.c.text_muted))
                .child(cell(k, bet.payout.as_str(), 100.0, k.c.text_base))
                .child(cell(
                    k,
                    bet.pnl.as_str(),
                    100.0,
                    tone_color(k, &bet.pnl_tone),
                )),
        );
    }
    let pages = (history.total.max(0) as u64).div_ceil(history.page_size.get());
    panel.child(ui::pager(
        k,
        "history-pager",
        history.page.get(),
        pages,
        go_history,
    ))
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut actions = row().gap(12.0).center_y();
    if let Some(report) = &s.reports.report {
        actions = actions.child(ui::caption(k, report.currency.clone()));
    }
    actions = actions
        .child(
            button(
                k,
                if s.reports.loading {
                    "Loading…"
                } else {
                    "Update rates"
                },
                ButtonVariant::Ghost,
                s.reports.loading,
                |s: &mut Shell| refresh_rates(s.stream_mut()),
            )
            .key("update-rates"),
        )
        .child(
            button(
                k,
                "Refresh",
                ButtonVariant::Ghost,
                s.reports.loading,
                |s: &mut Shell| load(s.stream_mut()),
            )
            .key("refresh-report"),
        );
    let header = row()
        .w_full()
        .justify_between()
        .center_y()
        .child(rune::spacer())
        .child(actions);
    let mut page = col().w_full().gap(16.0).child(header);
    if s.reports
        .workspace
        .as_ref()
        .is_some_and(|workspace| workspace.rows == 0)
    {
        return page.child(empty(k));
    }
    page = page.child(filter_panel(s, k, layer));
    if let Some(error) = &s.reports.error {
        page = page.child(ui::error_text(k, "report-error", error));
    }
    if s.reports.needs_rates {
        page = page.child(
            button(
                k,
                "Fetch reference rates",
                ButtonVariant::Contrast,
                s.reports.loading,
                |s: &mut Shell| refresh_rates(s.stream_mut()),
            )
            .key("fetch-rates"),
        );
    }
    match &s.reports.report {
        Some(report) => {
            page = page.child(summary(report, k)).child(chart(s, report, k));
            if let Some((game, provider)) = &s.reports.game {
                page = page.child(timeline(s, k, game, provider));
            }
            page = page
                .child(temperature(report, k))
                .child(currency_totals(s, k))
                .child(games(s, report, k, layer));
        }
        None if s.reports.loading => page = page.child(ui::paragraph(k, "Loading the report…")),
        None => {}
    }
    page.child(history(s, k, layer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn calls(s: &State) -> Vec<Call> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    fn report_fixture() -> Option<LedgerReportView> {
        serde_json::from_str(include_str!(
            "../../../../../crates/stream-contract/tests/fixtures/report-view.json"
        ))
        .ok()
    }

    #[test]
    fn game_headers_order_rows_by_the_services_ranks_and_flip_direction() {
        let Some(report) = report_fixture() else {
            panic!("report fixture parses");
        };
        let mut s = State::default();
        let names = |s: &State| -> Vec<String> {
            shown_games(&s.reports, &report)
                .iter()
                .map(|game| game.game.clone())
                .collect()
        };
        let original = names(&s);
        sort_games(&mut s, GameColumn::Pnl);
        assert_eq!(s.reports.game_sort, Some((GameColumn::Pnl, false)));
        assert_eq!(
            names(&s),
            ["Gates of Olympus", "Wanted Dead or a Wild"],
            "largest profit first"
        );
        sort_games(&mut s, GameColumn::Pnl);
        assert_eq!(names(&s), ["Wanted Dead or a Wild", "Gates of Olympus"]);
        sort_games(&mut s, GameColumn::Game);
        assert_eq!(
            s.reports.game_sort,
            Some((GameColumn::Game, true)),
            "names start A–Z"
        );
        s.reports.game_form = 1;
        assert!(names(&s).is_empty(), "no game in the fixture is hot");
        s.reports.game_form = 4;
        assert_eq!(names(&s).len(), original.len());
    }

    #[test]
    fn exports_ask_for_the_shown_form_and_order() {
        let mut s = State::default();
        assert!(
            export_path(&s.reports).ends_with("&form=all&sort=pnl&direction=desc"),
            "the report's default order"
        );
        s.reports.game_form = 2;
        sort_games(&mut s, GameColumn::Game);
        assert_eq!(
            export_path(&s.reports),
            "/api/report/games/export?profile=owner&currency=USD&sourceCurrency=all&form=cold&sort=game&direction=asc"
        );
        let path =
            std::env::temp_dir().join(format!("ghost-stream-export-{}.csv", std::process::id()));
        s.reports.exporting = true;
        receive(
            &mut s,
            Purpose::Export(path.clone()),
            Ok(json!({ "fileName": "games.csv", "csv": "Game\r\nGates\r\n" })),
        );
        assert!(!s.reports.exporting);
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            Some("Game\r\nGates\r\n")
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn filters_go_to_both_the_report_and_history() {
        let mut s = State::default();
        s.reports.search = TextEdit::new(" gates & co ");
        s.reports.source = Some("ARS".into());
        s.reports.game = Some(("Gates".into(), "Pragmatic".into()));
        reload(&mut s);
        let sent = calls(&s);
        assert_eq!(
            sent[0].path,
            "/api/report/view?profile=owner&currency=USD&sourceCurrency=ARS&query=gates%20%26%20co&game=Gates&provider=Pragmatic"
        );
        assert!(
            sent[1]
                .path
                .starts_with("/api/history/view?profile=owner&currency=USD&sourceCurrency=ARS")
        );
        assert!(
            sent[1]
                .path
                .ends_with("&status=all&sort=date&direction=desc&page=1")
        );
    }

    #[test]
    fn currency_totals_load_with_the_report_and_the_timeline_only_for_a_game() {
        let mut s = State::default();
        reload(&mut s);
        let paths: Vec<String> = calls(&s).into_iter().map(|call| call.path).collect();
        assert!(paths.contains(
            &"/api/currencies/view?profile=owner&currency=USD&sourceCurrency=all".to_string()
        ));
        assert!(!paths.iter().any(|path| path.contains("game-timeline")));
        choose_game(&mut s, ("Gates".into(), "Pragmatic".into()));
        assert_eq!(
            calls(&s).last().map(|call| call.path.as_str()),
            Some(
                "/api/game-timeline/view?profile=owner&currency=USD&sourceCurrency=all&game=Gates&provider=Pragmatic"
            )
        );
    }

    fn timeline_view(total: i64) -> Value {
        json!({
            "game": "Gates", "provider": "Pragmatic", "currency": "$ USD", "valuation": "Native USD amounts",
            "totalBets": total, "fromBet": 1, "toBet": total, "range": "Bets", "points": [],
            "first": null, "last": null
        })
    }

    #[test]
    fn zooming_asks_for_the_last_bets_and_ignores_older_answers() {
        let mut s = State::default();
        choose_game(&mut s, ("Gates".into(), "Pragmatic".into()));
        let first = s.reports.timeline_request;
        receive(&mut s, Purpose::Timeline(first), Ok(timeline_view(1200)));
        let last_500 = BetRange::recent(timeline_bets(&s.reports), 500);
        zoom(&mut s, last_500);
        assert!(
            calls(&s)
                .last()
                .is_some_and(|call| call.path.ends_with("&fromBet=701&toBet=1200"))
        );
        // The first answer arriving again (late) does not replace the zoomed one.
        receive(&mut s, Purpose::Timeline(first + 1), Ok(timeline_view(500)));
        receive(&mut s, Purpose::Timeline(first), Ok(timeline_view(1200)));
        assert_eq!(timeline_bets(&s.reports), 500);
        // New filters return to every bet.
        reload(&mut s);
        assert_eq!(s.reports.range, BetRange::All);
    }

    #[test]
    fn recent_ranges_stay_within_the_bets() {
        assert_eq!(BetRange::recent(0, 100), BetRange::All);
        assert_eq!(
            BetRange::recent(40, 100),
            BetRange::Bets { from: 1, to: 40 }
        );
        assert_eq!(
            BetRange::recent(250, 100),
            BetRange::Bets { from: 151, to: 250 }
        );
    }

    #[test]
    fn showing_all_games_drops_the_timeline() {
        let mut s = State::default();
        choose_game(&mut s, ("Gates".into(), "Pragmatic".into()));
        let request = s.reports.timeline_request;
        receive(&mut s, Purpose::Timeline(request), Ok(timeline_view(3)));
        s.reports.game = None;
        reload(&mut s);
        assert!(s.reports.timeline.is_none());
    }

    #[test]
    fn a_provider_filters_without_a_game_until_a_game_takes_its_place() {
        let mut s = State::default();
        s.reports.provider = Some("Hacksaw Gaming".into());
        reload(&mut s);
        assert_eq!(
            calls(&s)[0].path,
            "/api/report/view?profile=owner&currency=USD&sourceCurrency=all&provider=Hacksaw%20Gaming"
        );
        choose_game(&mut s, ("Gates".into(), "Pragmatic".into()));
        assert!(
            calls(&s)
                .iter()
                .rev()
                .any(|call| call.path.ends_with("&game=Gates&provider=Pragmatic"))
        );
        s.reports.game = None;
        reload(&mut s);
        assert!(
            calls(&s)
                .last()
                .is_some_and(|call| call.path.ends_with("&provider=Hacksaw%20Gaming"))
        );
        clear_filters(&mut s);
        assert_eq!(s.reports.provider, None);
    }

    #[test]
    fn the_pointer_picks_the_nearest_day_for_lines_and_the_slot_for_bars() {
        assert_eq!(hovered_day(ChartMode::Cumulative, 0.0, 0, 600.0), None);
        assert_eq!(hovered_day(ChartMode::Cumulative, 149.0, 3, 600.0), Some(0));
        assert_eq!(hovered_day(ChartMode::Cumulative, 151.0, 3, 600.0), Some(1));
        assert_eq!(hovered_day(ChartMode::Rtp, 900.0, 3, 600.0), Some(2));
        assert_eq!(hovered_day(ChartMode::Daily, 199.0, 3, 600.0), Some(0));
        assert_eq!(hovered_day(ChartMode::Daily, 600.0, 3, 600.0), Some(2));
        assert_eq!(hovered_day(ChartMode::Cumulative, 300.0, 1, 600.0), Some(0));
    }

    #[test]
    fn the_axis_spans_its_values_with_the_baseline_between() {
        let Some(report) = report_fixture() else {
            panic!("report fixture parses");
        };
        let axis = &report.axes.cumulative;
        assert!(axis.low <= axis.baseline && axis.baseline <= axis.high);
        assert!((axis_y(axis, axis.high) - CHART_INSET).abs() < 0.01);
        assert!((axis_y(axis, axis.low) - (CHART_HEIGHT - CHART_INSET)).abs() < 0.01);
        assert_eq!(axis.high_label, "$21.00");
    }

    #[test]
    fn last_days_end_at_the_latest_import() {
        let mut s = State::default();
        let workspace = json!({
            "rows": 1, "complete": 1, "pending": 0, "rollback": 0, "games": 1, "providers": [],
            "currencies": ["USD"], "from": "2026-09-01", "to": "2026-09-30", "imports": []
        });
        receive(&mut s, Purpose::Workspace, Ok(workspace));
        last_days(&mut s, 7);
        assert_eq!(
            (s.reports.from.text.as_str(), s.reports.to.text.as_str()),
            ("2026-09-24", "2026-09-30")
        );
    }

    #[test]
    fn answers_for_old_filters_are_ignored_and_missing_rates_offer_a_fetch() {
        let mut s = State::default();
        reload(&mut s);
        reload(&mut s);
        let stale = Err(ServiceError::Protocol("stale".into()));
        receive(&mut s, Purpose::Report(1), stale);
        assert!(s.reports.error.is_none());
        let missing = ServiceError::Refused(
            serde_json::from_value(
                json!({ "code": "missing_rates", "message": "Fetch rates first." }),
            )
            .expect("failure"),
        );
        receive(&mut s, Purpose::Report(2), Err(missing));
        assert!(s.reports.needs_rates);
        refresh_rates(&mut s);
        assert_eq!(
            calls(&s).last().map(|call| call.path.as_str()),
            Some("/api/fx/refresh?profile=owner")
        );
    }
}
