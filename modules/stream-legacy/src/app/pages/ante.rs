//! Ante prices (`/api/ante-prices/view`): search every indexed Rainbet slot, filter by provider, and read each sourced
//! boost's charged cost for a base stake in a native currency. The service calculates and formats every price; the
//! client only sends the stake text it was given. Reviewed games come first, as the service orders them.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, TextEdit, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Combobox, ComboboxOption, ComboboxState, Kit, Select, TextInput,
};
use serde_json::Value;
use stream_contract::{
    AntePriceCell, AntePriceCellPricedPrice, AntePriceView, AntePriceViewRowsItem,
    AntePriceViewRowsItemEvidence, AntePriceViewStake, GameCallCatalogRefresh,
};

use super::hunts::CURRENCIES;
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

const GAME_WIDTH: f32 = 240.0;
const MULTIPLIER_WIDTH: f32 = 130.0;
const BOOST_WIDTH: f32 = 150.0;
/// The provider combobox's option for every provider.
const ALL_PROVIDERS: &str = "all";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The table for the request of this generation.
    View(u64),
    Refresh,
}

pub struct AntePage {
    pub search: TextEdit,
    /// `None` is every provider.
    pub provider: Option<String>,
    pub providers: ComboboxState,
    /// The base stake as typed; the service validates and prices it.
    pub stake: TextEdit,
    pub currency: String,
    pub currency_open: bool,
    pub page: u64,
    /// Bumped by every request; only the latest one's answer applies.
    pub generation: u64,
    pub view: Option<Result<AntePriceView, String>>,
    pub loading: bool,
    pub refreshing: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl Default for AntePage {
    fn default() -> Self {
        Self {
            search: TextEdit::default(),
            provider: None,
            providers: ComboboxState::default(),
            stake: TextEdit::new("1"),
            currency: "USD".into(),
            currency_open: false,
            page: 1,
            generation: 0,
            view: None,
            loading: false,
            refreshing: false,
            error: None,
            notice: None,
        }
    }
}

fn send(s: &mut State, purpose: Purpose, method: Method, path: String) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Ante(purpose),
        method,
        path,
        body: None,
    }));
}

fn view_path(page: &AntePage) -> String {
    let pairs = [
        ("query", page.search.text.trim().to_string()),
        ("provider", page.provider.clone().unwrap_or_default()),
        ("page", page.page.max(1).to_string()),
        ("stake", page.stake.text.clone()),
        ("currency", page.currency.clone()),
    ];
    let query = pairs
        .iter()
        .filter(|(key, value)| !value.is_empty() || *key == "stake")
        .map(|(key, value)| format!("{key}={}", ui::encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("/api/ante-prices/view?{query}")
}

/// Reads the table for the current search, provider, page, stake and currency.
pub fn load(s: &mut State) {
    let page = &mut s.ante;
    page.generation += 1;
    page.loading = true;
    let path = view_path(page);
    let generation = page.generation;
    send(s, Purpose::View(generation), Method::Get, path);
}

/// The search or provider changed: back to the first page.
fn refilter(s: &mut State) {
    s.ante.page = 1;
    load(s);
}

fn go(s: &mut State, page: u64) {
    s.ante.page = page;
    load(s);
}

fn refresh(s: &mut State) {
    if s.ante.refreshing {
        return;
    }
    s.ante.refreshing = true;
    s.ante.error = None;
    s.ante.notice = None;
    send(
        s,
        Purpose::Refresh,
        Method::Post,
        "/api/ante-prices/refresh".into(),
    );
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let page = &mut s.ante;
    match purpose {
        Purpose::View(generation) if generation == page.generation => {
            page.loading = false;
            match parse::<AntePriceView>(result) {
                Ok(view) => {
                    // The service clamps a page past the end; follow it so paging continues from there.
                    page.page = view.page.get();
                    page.view = Some(Ok(view));
                    page.error = None;
                }
                // A failed refresh of the filters keeps the last table readable beside the reason.
                Err(error) => match &page.view {
                    Some(Ok(_)) => page.error = Some(error.message()),
                    _ => page.view = Some(Err(error.message())),
                },
            }
        }
        // An answer for filters that have since changed.
        Purpose::View(_) => {}
        Purpose::Refresh => {
            page.refreshing = false;
            match parse::<GameCallCatalogRefresh>(result) {
                Ok(refreshed) => {
                    page.notice = Some(format!(
                        "Catalogue refreshed: {} indexed games.",
                        refreshed.count
                    ));
                    load(s);
                }
                Err(error) => page.error = Some(error.message()),
            }
        }
    }
}

fn provider_picker(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let page = &s.ante;
    let names: &[String] = match &page.view {
        Some(Ok(view)) => &view.providers,
        _ => &[],
    };
    let options: Vec<ComboboxOption> =
        std::iter::once(ComboboxOption::new(ALL_PROVIDERS, "All providers"))
            .chain(
                names
                    .iter()
                    .map(|name| ComboboxOption::new(format!("provider:{name}"), name.as_str())),
            )
            .collect();
    let current = page.provider.as_ref().map_or_else(
        || ALL_PROVIDERS.to_string(),
        |name| format!("provider:{name}"),
    );
    Combobox::new(
        "ante-provider",
        &page.providers,
        &options,
        |s: &mut Shell| {
            let s = s.stream_mut();
            &mut s.ante.providers
        },
    )
    .label("Provider")
    .placeholder("All providers")
    .search_placeholder("Search providers…")
    .empty_message("No providers found.")
    .current(Some(current.as_str()))
    .width(220.0)
    .max_height(256.0)
    .disabled(names.is_empty())
    .on_choose(|s: &mut Shell, id: &str, _| {
        let s = s.stream_mut();
        s.ante.provider = id.strip_prefix("provider:").map(str::to_string);
        refilter(s);
    })
    .build(k, layer)
}

fn currency_picker(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    Select::new("ante-currency", &CURRENCIES)
        .label("Stake currency")
        .appearance(rune_kit::SelectAppearance::Field)
        .width(130.0)
        .current(Some(s.ante.currency.as_str()))
        .open(s.ante.currency_open)
        .on_toggle(|s: &mut Shell| {
            let s = s.stream_mut();
            s.ante.currency_open = !s.ante.currency_open
        })
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.ante.currency_open = false
        })
        .on_choose(|s: &mut Shell, value: &str, _| {
            let s = s.stream_mut();
            s.ante.currency_open = false;
            s.ante.currency = value.to_string();
            load(s);
        })
        .build(k, layer)
        .w(130.0)
}

fn controls(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let page = &s.ante;
    let invalid = match &page.view {
        Some(Ok(view)) => match &view.stake {
            AntePriceViewStake::Invalid { message } => Some(message.clone()),
            AntePriceViewStake::Valid { .. } => None,
        },
        _ => None,
    };
    let mut panel = ui::panel(k)
        .key("ante-controls")
        .items_stretch()
        .child(ui::caption(
            k,
            "Charged bet = base stake × mode multiplier. Each mode applies to the original stake; modes do not \
             stack. Currency sets the stake's unit and never converts it.",
        ))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_end()
                .child(ui::labelled(k, "Provider", provider_picker(s, k, layer)).w(220.0))
                .child(
                    ui::labelled(
                        k,
                        "Search games",
                        TextInput::new(&page.search)
                            .placeholder("Find a game…")
                            .leading_icon(k.glyph.search)
                            .width(None)
                            .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut s.ante.search })
                            .on_change(|s: &mut Shell, _| { let s = s.stream_mut(); refilter(s) })
                            .build(k)
                            .key("ante-search"),
                    )
                    .grow(1.0),
                )
                .child(
                    ui::labelled(
                        k,
                        "Base stake",
                        TextInput::new(&page.stake)
                            .placeholder("1.00")
                            .width(None)
                            .invalid(invalid.is_some())
                            .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut s.ante.stake })
                            .on_change(|s: &mut Shell, _| { let s = s.stream_mut(); load(s) })
                            .build(k)
                            .key("ante-stake"),
                    )
                    .w(130.0),
                )
                .child(ui::labelled(k, "Stake currency", currency_picker(s, k, layer)).w(130.0)),
        );
    if let Some(message) = invalid {
        panel = panel.child(ui::error_text(k, "ante-stake-error", &message));
    }
    panel
}

fn muted(k: &Kit, copy: impl Into<String>) -> El {
    text(copy.into()).font(k.ty.ui).color(k.c.text_muted)
}

fn price_cell(k: &Kit, cell: &AntePriceCell) -> El {
    let column = col().w(BOOST_WIDTH).gap(2.0);
    match cell {
        AntePriceCell::NotAvailable => column.child(muted(k, "N/A")),
        AntePriceCell::Undocumented { label, .. } => {
            let column = column.child(muted(k, "Undocumented"));
            match label {
                Some(label) => column.child(ui::caption(k, label.as_str())),
                None => column,
            }
        }
        AntePriceCell::Priced { label, price } => {
            let shown = match price {
                AntePriceCellPricedPrice::Shown { text: shown } => shown.as_str(),
                AntePriceCellPricedPrice::NoStake | AntePriceCellPricedPrice::OutOfRange { .. } => {
                    "—"
                }
            };
            let mut column = column
                .child(text(shown).font(k.ty.ui_medium).color(k.c.text_base))
                .child(
                    text(label.as_str())
                        .wrap()
                        .w_full()
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                );
            if let AntePriceCellPricedPrice::OutOfRange { message } = price {
                column = column.child(
                    text(message.as_str())
                        .wrap()
                        .w_full()
                        .font(k.ty.small)
                        .color(theme::rose().gold),
                );
            }
            column
        }
    }
}

/// The game's title opens its Rainbet page; the provider sits beneath.
fn game_cell(k: &Kit, item: &AntePriceViewRowsItem) -> El {
    let url = item.url.clone();
    col()
        .key(format!("ante-game-{}", item.slug))
        .w(GAME_WIDTH)
        .gap(2.0)
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(move |s: &mut Shell, tx| {
            let s = s.stream_mut();
            if tx.open_url(&url).is_err() {
                s.ante.error = Some(format!("Could not open the browser. Visit {url}."));
            }
        })
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text(item.title.as_str())
                        .wrap()
                        .shrink()
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base),
                )
                .child(rune::icon(&icons::EXTERNAL, 12.0).color(k.c.text_muted)),
        )
        .child(ui::caption(k, item.provider.as_str()))
}

fn table(k: &Kit, view: &AntePriceView) -> El {
    let heading = |label: &str, width: f32| {
        text(label)
            .font(k.ty.small_medium)
            .color(k.c.text_muted)
            .w(width)
    };
    let header = view.columns.iter().fold(
        row()
            .gap(12.0)
            .px(16.0)
            .py(10.0)
            .child(heading("Game", GAME_WIDTH))
            .child(heading("Multiplier", MULTIPLIER_WIDTH)),
        |header, column| header.child(heading(column, BOOST_WIDTH)),
    );
    let mut body = col().key("ante-rows").gap(0.0).child(header);
    if view.rows.is_empty() {
        body = body.child(
            row()
                .px(16.0)
                .py(28.0)
                .child(muted(k, view.empty.as_str()).key("ante-empty")),
        );
    }
    for item in &view.rows {
        let multipliers = match item.evidence {
            AntePriceViewRowsItemEvidence::Priced => text(item.multipliers.as_str())
                .wrap()
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
            AntePriceViewRowsItemEvidence::None | AntePriceViewRowsItemEvidence::Undocumented => {
                muted(k, item.multipliers.as_str())
            }
        };
        let line = item.cells.iter().fold(
            row()
                .gap(12.0)
                .px(16.0)
                .py(10.0)
                .items_start()
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(game_cell(k, item))
                .child(col().w(MULTIPLIER_WIDTH).child(multipliers)),
            |line, cell| line.child(price_cell(k, cell)),
        );
        body = body.child(line);
    }
    col()
        .key("ante-table")
        .w_full()
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(10.0)
                .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_weak)
                .child(ui::caption(k, view.matches.as_str()).key("ante-matches")),
        )
        .child(col().w_full().scroll_x().child(body))
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(10.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(ui::pager(
                    k,
                    "ante-pager",
                    view.page.get(),
                    view.pages.get(),
                    go,
                )),
        )
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let page = &s.ante;
    let summary = match &page.view {
        Some(Ok(view)) => view.summary.clone(),
        Some(Err(_)) => "Slot index unavailable.".to_string(),
        None => "Loading Rainbet slot index…".to_string(),
    };
    let mut content = col()
        .w_full()
        .gap(16.0)
        .child(controls(s, k, layer))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(ui::caption(k, summary).key("ante-summary").grow(1.0))
                .child(if page.loading {
                    ui::caption(k, "Updating…")
                } else {
                    row()
                })
                .child(
                    Button::new(if page.refreshing {
                        "Refreshing…"
                    } else {
                        "Refresh catalogue"
                    })
                    .icon(&icons::REFRESH)
                    .variant(ButtonVariant::Ghost)
                    .disabled(page.refreshing)
                    .on_press(|s: &mut Shell| refresh(s.stream_mut()))
                    .build(k)
                    .key("ante-refresh"),
                ),
        )
        .child(ui::caption(
            k,
            "N/A: no mode in the checked configuration. Undocumented: unverified or incomplete coverage. Direct \
             bonus buys are excluded.",
        ));
    if let Some(error) = &page.error {
        content = content.child(ui::error_text(k, "ante-error", error));
    }
    if let Some(notice) = &page.notice {
        content = content.child(ui::line(k, "ante-notice", notice.as_str()));
    }
    match &page.view {
        None => content.child(ui::paragraph(k, "Loading ante prices…")),
        Some(Err(message)) => content.child(ui::error_text(k, "ante-unavailable", message)),
        Some(Ok(view)) => content.child(table(k, view)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scenes;
    use crate::app::state::Page;

    const VIEW: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/ante-price-view.json");

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("expected a call, got {other:?}"),
        }
    }

    fn opened() -> State {
        let mut s = State::default();
        scenes::home(&mut s);
        s.open(Page::Ante);
        s
    }

    #[test]
    fn opening_asks_for_the_first_page_at_the_default_stake() {
        let s = opened();
        let call = last_call(&s);
        assert_eq!(
            call.path,
            "/api/ante-prices/view?page=1&stake=1&currency=USD"
        );
        assert_eq!(call.purpose, AppPurpose::Ante(Purpose::View(1)));
    }

    #[test]
    fn filters_reset_the_page_and_only_the_latest_answer_applies() {
        let mut s = opened();
        s.ante.page = 3;
        s.ante.search = TextEdit::new("le cowboy");
        s.ante.provider = Some("Hacksaw".into());
        refilter(&mut s);
        assert_eq!(
            last_call(&s).path,
            "/api/ante-prices/view?query=le%20cowboy&provider=Hacksaw&page=1&stake=1&currency=USD"
        );
        let view: Value = serde_json::from_str(VIEW).expect("view");
        receive(&mut s, Purpose::View(1), Ok(view.clone()));
        assert!(s.ante.view.is_none(), "an older answer is dropped");
        receive(&mut s, Purpose::View(2), Ok(view));
        assert!(matches!(s.ante.view, Some(Ok(_))));
        assert!(!s.ante.loading);
        // An empty stake is still sent, so the service explains it rather than pricing a default.
        s.ante.stake = TextEdit::default();
        load(&mut s);
        assert!(last_call(&s).path.contains("&stake=&"));
    }

    #[test]
    fn a_failed_reload_keeps_the_last_table() {
        let mut s = opened();
        receive(
            &mut s,
            Purpose::View(1),
            Ok(serde_json::from_str(VIEW).expect("view")),
        );
        load(&mut s);
        receive(
            &mut s,
            Purpose::View(2),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(matches!(s.ante.view, Some(Ok(_))));
        assert!(s.ante.error.is_some());
    }

    #[test]
    fn refreshing_the_catalogue_reloads_the_table() {
        let mut s = opened();
        refresh(&mut s);
        assert_eq!(last_call(&s).path, "/api/ante-prices/refresh");
        receive(
            &mut s,
            Purpose::Refresh,
            Ok(serde_json::json!({ "count": 12 })),
        );
        assert_eq!(
            s.ante.notice.as_deref(),
            Some("Catalogue refreshed: 12 indexed games.")
        );
        assert!(last_call(&s).path.starts_with("/api/ante-prices/view?"));
    }
}
