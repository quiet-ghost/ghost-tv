//! The Add game / Edit bonus dialog (`bonus-hunt-forms.tsx`, `bonus-game-picker.tsx`): find the game in the Rainbet
//! slot index (paged, searched as you type) or among imported games, or type it in by hand; then the native stake
//! (with the service's converted preview), the badge and a note. Add another saves and keeps the dialog open for the
//! next bonus. Editing opens the same dialog filled from the saved bonus.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, ScrollSpec, TextEdit, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, Kit, SegmentedControl, TextInput,
};
use serde_json::{Value, json};
use stream_contract::{
    BonusBadge, BonusGame, BonusHuntView, BonusHuntViewEntriesItem, GameCatalogSearch, PlayedGames,
};

use super::{
    HuntsPage, Picker, Purpose, command_as, currency_select, current, lineup, request_art, send,
    shown,
};
use crate::app::state::State;
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse as parsed};

const BADGES: [&str; 4] = ["Regular", "Super", "5 scatter", "Custom"];
const SOURCES: [&str; 3] = ["All Rainbet slots", "From imports", "Enter manually"];
/// Catalogue games whose details are fetched unasked after a search, for their art; the rest load when chosen. The
/// service reads each from Rainbet, so a failure stops further ones until the dialog opens again.
const AUTO_DETAILS: usize = 3;

/// What the bonus dialog is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Editor {
    Add,
    /// Correcting a collected bonus, by ID.
    Edit(String),
}

/// Where the game comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Rainbet,
    Imported,
    Manual,
}

impl Source {
    const ALL: [Source; 3] = [Source::Rainbet, Source::Imported, Source::Manual];

    fn index(self) -> usize {
        match self {
            Source::Rainbet => 0,
            Source::Imported => 1,
            Source::Manual => 2,
        }
    }
}

/// A catalogue game's verified details, asked for by slug.
#[derive(Clone, Debug)]
pub enum Detail {
    Loading,
    Ready(BonusGame),
    Failed,
}

/// A line in the picker: a game ready to use, or a catalogue slug whose details are still to load.
enum Choice<'a> {
    Game { game: &'a BonusGame, played: bool },
    Slug(&'a str, Option<&'a Detail>),
}

/// A labelled field as wide as the dialog.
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
            .width(None)
            .on_edit(move |s: &mut Shell| f(s.stream_mut()))
            .build(k),
    )
}

fn reset_search(s: &mut State) {
    let page = &mut s.hunts;
    page.search = TextEdit::default();
    page.searched = String::new();
    page.catalog_page = 1;
    page.catalog = None;
    page.played = None;
    page.details.clear();
}

/// Opens the dialog for a new bonus, starting from the first page of the catalogue.
pub fn open_add(s: &mut State) {
    s.hunts.close_editor();
    s.hunts.editor = Some(Editor::Add);
    s.hunts.source = Source::Rainbet;
    s.hunts.error = None;
    reset_search(s);
    search(s);
}

/// Opens the dialog filled from a collected bonus, to correct it.
pub fn open_edit(s: &mut State, entry: &BonusHuntViewEntriesItem) {
    let (badge, label) = badge_choice(&entry.variant);
    reset_search(s);
    let page = &mut s.hunts;
    page.close_editor();
    page.editor = Some(Editor::Edit(entry.id.to_string()));
    page.source = Source::Rainbet;
    page.chosen = Some(entry.game.clone());
    page.stake = TextEdit::new(entry.stake_text.clone());
    page.bonus_currency = Some(entry.currency.to_string());
    page.badge = badge;
    page.badge_label = TextEdit::new(label);
    page.note = TextEdit::new(entry.note.clone());
    page.error = None;
    preview_stake(s);
    request_art(s);
}

fn close(s: &mut State) {
    if !s.hunts.busy {
        s.hunts.close_editor();
        s.hunts.error = None;
    }
}

/// Searches the chosen source for the query as typed, from its first page.
fn search(s: &mut State) {
    s.hunts.catalog_page = 1;
    load(s);
}

/// Asks for the current page of the chosen source.
fn load(s: &mut State) {
    let query = s.hunts.search.text.trim().to_string();
    s.hunts.searched = query.clone();
    let encoded = ui::encode(&query);
    match s.hunts.source {
        Source::Rainbet => {
            let page = s.hunts.catalog_page.max(1);
            send(
                s,
                Purpose::Search { query, page },
                Method::Get,
                format!("/api/hunts/catalog?query={encoded}&page={page}"),
                None,
            );
        }
        Source::Imported => send(
            s,
            Purpose::Played { query },
            Method::Get,
            format!("/api/hunts/played-games?query={encoded}"),
            None,
        ),
        Source::Manual => {}
    }
}

fn go_page(s: &mut State, page: u64) {
    s.hunts.catalog_page = page.max(1);
    load(s);
}

fn set_source(s: &mut State, source: Source) {
    s.hunts.source = source;
    s.hunts.error = None;
    search(s);
}

fn refresh(s: &mut State) {
    s.hunts.busy = true;
    s.hunts.error = None;
    send(
        s,
        Purpose::Refresh,
        Method::Post,
        "/api/hunts/catalog/refresh".into(),
        None,
    );
}

fn choose(s: &mut State, game: BonusGame) {
    s.hunts.chosen = Some(game);
    s.hunts.error = None;
    request_art(s);
}

fn resolve(s: &mut State, slug: &str) {
    s.hunts.details.insert(slug.to_string(), Detail::Loading);
    s.hunts.error = None;
    send(
        s,
        Purpose::Resolve(slug.to_string()),
        Method::Get,
        format!("/api/hunts/catalog/game?slug={}", ui::encode(slug)),
        None,
    );
}

/// Asks for the details of the first few unresolved games of a searched page, for their art.
fn fetch_details(s: &mut State) {
    if s.hunts.searched.is_empty()
        || s.hunts
            .details
            .values()
            .any(|detail| matches!(detail, Detail::Failed))
    {
        return;
    }
    let slugs: Vec<String> = s
        .hunts
        .catalog
        .iter()
        .flat_map(|page| page.items.iter())
        .filter(|item| item.game.is_none() && !s.hunts.details.contains_key(item.slug.as_str()))
        .take(AUTO_DETAILS)
        .map(|item| item.slug.to_string())
        .collect();
    for slug in slugs {
        s.hunts.details.insert(slug.clone(), Detail::Loading);
        send(
            s,
            Purpose::Detail(slug.clone()),
            Method::Get,
            format!("/api/hunts/catalog/game?slug={}", ui::encode(&slug)),
            None,
        );
    }
}

pub(super) fn searched(s: &mut State, query: &str, page: u64, result: Result<Value, ServiceError>) {
    if query != s.hunts.searched || page != s.hunts.catalog_page {
        return;
    }
    match parsed::<GameCatalogSearch>(result) {
        Ok(found) => {
            s.hunts.catalog = Some(found);
            fetch_details(s);
            request_art(s);
        }
        Err(error) => s.hunts.error = Some(error.message()),
    }
}

pub(super) fn played(s: &mut State, query: &str, result: Result<Value, ServiceError>) {
    if query != s.hunts.searched {
        return;
    }
    match parsed::<PlayedGames>(result) {
        Ok(played) => {
            s.hunts.played = Some(played);
            request_art(s);
        }
        Err(error) => s.hunts.error = Some(error.message()),
    }
}

pub(super) fn detailed(s: &mut State, slug: String, result: Result<Value, ServiceError>) {
    let detail = match parsed::<BonusGame>(result) {
        Ok(game) => Detail::Ready(game),
        Err(_) => Detail::Failed,
    };
    s.hunts.details.insert(slug, detail);
    request_art(s);
}

pub(super) fn resolved(s: &mut State, slug: String, result: Result<Value, ServiceError>) {
    match parsed::<BonusGame>(result) {
        Ok(game) => {
            s.hunts.details.insert(slug, Detail::Ready(game.clone()));
            choose(s, game);
        }
        Err(error) => {
            s.hunts.details.insert(slug, Detail::Failed);
            s.hunts.error = Some(error.message());
        }
    }
}

pub(super) fn refreshed(s: &mut State, result: Result<Value, ServiceError>) {
    s.hunts.busy = false;
    match result {
        Ok(_) => search(s),
        Err(error) => s.hunts.error = Some(error.message()),
    }
}

/// The art the open dialog can show.
pub(super) fn art(page: &HuntsPage) -> Vec<String> {
    let catalog = page
        .catalog
        .iter()
        .flat_map(|found| found.items.iter())
        .filter_map(|item| item.game.as_ref());
    let details = page.details.values().filter_map(|detail| match detail {
        Detail::Ready(game) => Some(game),
        Detail::Loading | Detail::Failed => None,
    });
    let played = page.played.iter().flat_map(|played| played.games.iter());
    page.chosen
        .iter()
        .chain(catalog)
        .chain(details)
        .chain(played)
        .filter_map(|game| game.image_url.as_deref().cloned())
        .collect()
}

fn badge(s: &State) -> Value {
    match s.hunts.badge {
        1 => json!({ "kind": "super" }),
        2 => json!({ "kind": "five-scatter" }),
        3 => json!({ "kind": "custom", "label": s.hunts.badge_label.text.trim() }),
        _ => json!({ "kind": "none" }),
    }
}

/// The badge picker's position and custom label for a saved badge.
fn badge_choice(variant: &BonusBadge) -> (usize, String) {
    match variant {
        BonusBadge::None => (0, String::new()),
        BonusBadge::Super => (1, String::new()),
        BonusBadge::FiveScatter => (2, String::new()),
        BonusBadge::Custom(label) => (3, label.as_str().to_string()),
    }
}

/// The game to send: one chosen from the picker, or a manual one named like the dashboard's
/// (`BonusHunt.gameKey`: the JSON array `[provider, title]`).
pub(super) fn bonus_game(s: &State) -> Result<Value, String> {
    if s.hunts.source == Source::Manual {
        let (title, provider) = (
            s.hunts.manual_title.text.trim(),
            s.hunts.manual_provider.text.trim(),
        );
        if title.is_empty() || provider.is_empty() {
            return Err("Enter the game's name and its provider.".into());
        }
        let key = serde_json::to_string(&[provider, title]).map_err(|error| error.to_string())?;
        return Ok(json!({
            "key": key, "source": "manual", "title": title, "provider": provider, "imageUrl": null
        }));
    }
    match &s.hunts.chosen {
        Some(game) => serde_json::to_value(game).map_err(|error| error.to_string()),
        None => Err("Choose the game from the list, or enter it manually.".into()),
    }
}

pub(super) fn bonus_currency(s: &State, hunt: &BonusHuntView) -> String {
    s.hunts
        .bonus_currency
        .clone()
        .unwrap_or_else(|| hunt.currency_code.to_string())
}

/// Adds the bonus in the dialog, or saves the one being edited; `another` keeps the dialog open afterwards.
pub(super) fn save(s: &mut State, another: bool) {
    let Some(hunt) = shown(s) else { return };
    let game = match bonus_game(s) {
        Ok(game) => game,
        Err(message) => {
            s.hunts.error = Some(message);
            return;
        }
    };
    let entry = json!({
        "game": game,
        "currency": bonus_currency(s, hunt),
        "stake": s.hunts.stake.text.trim(),
        "badge": badge(s),
        "note": s.hunts.note.text.trim(),
    });
    let body = match &s.hunts.editor {
        Some(Editor::Edit(id)) => json!({ "kind": "edit", "entryId": id, "entry": entry }),
        Some(Editor::Add) | None => json!({ "kind": "add", "entry": entry }),
    };
    command_as(s, Purpose::Bonus { another }, body);
}

/// The stake preview for the dialog as typed; none when the bonus is in the hunt's own currency.
pub fn stake_preview_path(s: &State) -> Option<String> {
    let hunt = shown(s)?;
    let currency = bonus_currency(s, hunt);
    if currency == hunt.currency_code.to_string() {
        return None;
    }
    Some(format!(
        "/api/hunts/{}/preview?kind=stake&currency={currency}&amount={}",
        hunt.id,
        ui::encode(s.hunts.stake.text.trim())
    ))
}

pub(super) fn preview_stake(s: &mut State) {
    let Some(path) = stake_preview_path(s) else {
        return;
    };
    if matches!(&s.hunts.stake_preview, Some((done, _)) if *done == path) {
        return;
    }
    send(
        s,
        Purpose::StakePreview(path.clone()),
        Method::Get,
        path,
        None,
    );
}

/// A slug as words, until its verified title loads: `gates-of-olympus` reads `Gates Of Olympus`.
fn slug_title(slug: &str) -> String {
    slug.split('-')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn choices(page: &HuntsPage) -> Vec<Choice<'_>> {
    match page.source {
        Source::Rainbet => page
            .catalog
            .iter()
            .flat_map(|found| found.items.iter())
            .map(
                |item| match (&item.game, page.details.get(item.slug.as_str())) {
                    (Some(game), _) | (None, Some(Detail::Ready(game))) => Choice::Game {
                        game,
                        played: false,
                    },
                    (None, detail) => Choice::Slug(item.slug.as_str(), detail),
                },
            )
            .collect(),
        Source::Imported => page
            .played
            .iter()
            .flat_map(|played| played.games.iter())
            .map(|game| Choice::Game { game, played: true })
            .collect(),
        Source::Manual => Vec::new(),
    }
}

fn choice_row(s: &State, k: &Kit, index: usize, choice: Choice<'_>) -> El {
    let busy = s.hunts.busy;
    let (art, title, detail, trailing): (El, String, String, Option<El>) = match choice {
        Choice::Game { game, played } => (
            lineup::art(s, k, game, 28.0),
            game.title.to_string(),
            game.provider.to_string(),
            played.then(|| ui::badge(k, "Played", theme::rose().foam)),
        ),
        Choice::Slug(slug, detail) => (
            el().w(28.0).h(32.0),
            slug_title(slug),
            match detail {
                Some(Detail::Loading) => "Loading details…".into(),
                Some(Detail::Failed) => "Details unavailable · select to retry".into(),
                Some(Detail::Ready(_)) | None => "Rainbet slot · select to load its details".into(),
            },
            None,
        ),
    };
    let picked = match choice {
        Choice::Game { game, .. } => Ok(game.clone()),
        Choice::Slug(slug, _) => Err(slug.to_string()),
    };
    let mut line = row()
        .key(format!("choice-{index}"))
        .w_full()
        .gap(10.0)
        .px(8.0)
        .py(4.0)
        .center_y()
        .radius(k.radius.md)
        .hover(k.c.layer_02)
        .child(art)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(text(title).font(k.ty.ui).color(k.c.text_base).truncate())
                .child(
                    text(detail)
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate(),
                ),
        );
    if let Some(trailing) = trailing {
        line = line.child(trailing);
    }
    if busy {
        return line.opacity(0.6);
    }
    line.on_press(move |s: &mut Shell| {
        let s = s.stream_mut();
        match &picked {
            Ok(game) => choose(s, game.clone()),
            Err(slug) => resolve(s, slug),
        }
    })
}

/// "1–60 of 1,234 matches" and the page arrows, for the catalogue.
fn pages(s: &State, k: &Kit, found: &GameCatalogSearch) -> Option<El> {
    if found.total <= 0 {
        return None;
    }
    let size = found.page_size.max(1.0) as u64;
    let total = found.total.max(0) as u64;
    let page = found.page.get();
    let last = total.div_ceil(size).max(1);
    let first = (page - 1) * size + 1;
    let end = (page * size).min(total);
    let busy = s.hunts.busy;
    let arrow = |glyph: &'static rune::Icon, label: &str, target: u64, disabled: bool| {
        IconButton::new(glyph)
            .variant(IconButtonVariant::Ghost)
            .label(label)
            .disabled(busy || disabled)
            .on_press(move |s: &mut Shell| {
                let s = s.stream_mut();
                go_page(s, target)
            })
            .build(k)
    };
    Some(
        row()
            .key("catalog-pages")
            .w_full()
            .gap(6.0)
            .center_y()
            .child(ui::caption(k, format!("{first}–{end} of {total} matches")).grow(1.0))
            .child(
                arrow(
                    &icons::CHEVRON_LEFT,
                    "Previous catalogue page",
                    page.saturating_sub(1),
                    page <= 1,
                )
                .key("catalog-previous"),
            )
            .child(ui::caption(k, format!("{page} / {last}")))
            .child(
                arrow(
                    &icons::CHEVRON_RIGHT,
                    "Next catalogue page",
                    page + 1,
                    page >= last,
                )
                .key("catalog-next"),
            ),
    )
}

/// The game picker (`bonus-game-picker.tsx`): source, search, results and paging.
fn picker(s: &State, k: &Kit) -> El {
    let page = &s.hunts;
    let mut column = col().w_full().gap(10.0).child(
        SegmentedControl::new(&SOURCES, Some(page.source.index()))
            .on_pick(|s: &mut Shell, index, _| {
                let s = s.stream_mut();
                if let Some(source) = Source::ALL.get(index) {
                    set_source(s, *source);
                }
            })
            .width(None)
            .build(k)
            .key("game-source"),
    );
    if page.source == Source::Manual {
        return column
            .child(input(
                k,
                "Game name",
                &page.manual_title,
                "Gates of Olympus",
                |s| &mut s.hunts.manual_title,
            ))
            .child(input(
                k,
                "Provider name",
                &page.manual_provider,
                "Pragmatic Play",
                |s| &mut s.hunts.manual_provider,
            ));
    }
    column = column.child(
        TextInput::new(&page.search)
            .placeholder("Find a game or provider…")
            .leading_icon(k.glyph.search)
            .width(None)
            .on_edit(|s: &mut Shell| {
                let s = s.stream_mut();
                &mut s.hunts.search
            })
            .on_change(|s: &mut Shell, _| {
                let s = s.stream_mut();
                search(s)
            })
            .on_submit(|s: &mut Shell, _| {
                let s = s.stream_mut();
                search(s)
            })
            .build(k)
            .key("game-search")
            .autofocus(),
    );
    let found = choices(page);
    let loaded = match page.source {
        Source::Rainbet => page.catalog.is_some(),
        Source::Imported => page.played.is_some(),
        Source::Manual => true,
    };
    let list: El = if !loaded {
        ui::caption(
            k,
            match page.source {
                Source::Imported => "Loading imported games…",
                Source::Rainbet | Source::Manual => "Loading the Rainbet catalogue…",
            },
        )
    } else if found.is_empty() {
        ui::paragraph(
            k,
            match page.source {
                Source::Imported => {
                    "No matching imported games. Search All Rainbet slots for the full catalogue."
                }
                Source::Rainbet | Source::Manual
                    if page
                        .catalog
                        .as_ref()
                        .is_some_and(|found| found.catalog_size == 0) =>
                {
                    "The Rainbet index is not available yet. Refresh the catalogue to load it."
                }
                Source::Rainbet | Source::Manual => {
                    "No matching titles. Try another spelling, enter the game manually, or refresh the catalogue."
                }
            },
        )
    } else {
        found
            .into_iter()
            .enumerate()
            .fold(col().w_full().gap(1.0), |list, (index, choice)| {
                list.child(choice_row(s, k, index, choice))
            })
    };
    column = column.child(
        col()
            .key("game-results")
            .w_full()
            .h(240.0)
            .padding(4.0)
            .radius(k.radius.md)
            .border(1.0, k.c.border_weak)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list),
    );
    if page.source == Source::Rainbet
        && let Some(found) = &page.catalog
    {
        if let Some(pages) = pages(s, k, found) {
            column = column.child(pages);
        }
        column = column.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    ui::caption(k, format!("{} Rainbet slots indexed", found.catalog_size))
                        .grow(1.0),
                )
                .child(
                    Button::new("Refresh catalogue")
                        .icon(&icons::REFRESH)
                        .variant(ButtonVariant::Ghost)
                        .disabled(s.hunts.busy)
                        .on_press(|s: &mut Shell| refresh(s.stream_mut()))
                        .build(k)
                        .key("catalog-refresh"),
                ),
        );
    }
    if page.source == Source::Imported
        && let Some(played) = &page.played
    {
        column = column.child(ui::caption(
            k,
            format!("{} recent imported matches", played.games.len()),
        ));
    }
    column
}

/// The chosen game, with Change to pick another.
fn chosen(s: &State, k: &Kit, game: &BonusGame) -> El {
    let accent = theme::rose().iris;
    row()
        .key("chosen-game")
        .w_full()
        .gap(12.0)
        .padding(12.0)
        .center_y()
        .radius(k.radius.lg)
        .fill(k.alpha(accent, 0.06))
        .border(1.0, k.alpha(accent, 0.25))
        .child(lineup::art(s, k, game, 40.0))
        .child(ui::titled(k, game.title.as_str(), game.provider.as_str()).grow(1.0))
        .child(
            super::button(k, "Change", ButtonVariant::Ghost, s.hunts.busy, |s| {
                let s = s.stream_mut();
                s.hunts.chosen = None;
                if s.hunts.catalog.is_none() && s.hunts.played.is_none() {
                    search(s);
                }
            })
            .key("change-game"),
        )
}

/// Stake, currency, badge and note, once the game is known.
fn details(s: &State, hunt: &BonusHuntView, k: &Kit, layer: &mut Vec<El>) -> El {
    let currency = bonus_currency(s, hunt);
    let mut column = col().w_full().gap(12.0).child(
        row()
            .w_full()
            .gap(12.0)
            .items_end()
            .child(
                col().grow(1.0).child(ui::labelled(
                    k,
                    "Bet size",
                    TextInput::new(&s.hunts.stake)
                        .placeholder("0.40")
                        .width(None)
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.hunts.stake
                        })
                        .on_change(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            preview_stake(s)
                        })
                        .on_submit(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            save(s, false)
                        })
                        .build(k)
                        .key("bet-size"),
                )),
            )
            .child(col().w(120.0).child(ui::labelled(
                k,
                "Bonus currency",
                currency_select(s, k, layer, Picker::BonusCurrency, &currency),
            ))),
    );
    if let Some(preview) = current(&s.hunts.stake_preview, stake_preview_path(s))
        && let Some(conversion) = &preview.conversion
    {
        column = column.child(
            text(conversion.clone())
                .key("stake-conversion")
                .wrap()
                .w_full()
                .font(k.ty.small)
                .color(k.c.warning.fg),
        );
    }
    column = column.child(ui::labelled(
        k,
        "Bonus badge",
        SegmentedControl::new(&BADGES, Some(s.hunts.badge))
            .on_pick(|s: &mut Shell, index, _| {
                let s = s.stream_mut();
                s.hunts.badge = index
            })
            .width(None)
            .build(k)
            .key("bonus-badge"),
    ));
    if s.hunts.badge == 3 {
        column = column.child(input(
            k,
            "Custom badge",
            &s.hunts.badge_label,
            "Max win",
            |s| &mut s.hunts.badge_label,
        ));
    }
    column.child(input(
        k,
        "Bonus note (optional)",
        &s.hunts.note,
        "Anything worth remembering…",
        |s| &mut s.hunts.note,
    ))
}

/// The dialog, drawn into the overlay layer while it is open.
pub(super) fn dialog(s: &State, hunt: &BonusHuntView, k: &Kit, layer: &mut Vec<El>) {
    let Some(editor) = &s.hunts.editor else {
        return;
    };
    let editing = matches!(editor, Editor::Edit(_));
    let busy = s.hunts.busy;
    let manual = s.hunts.source == Source::Manual;
    let ready = manual || s.hunts.chosen.is_some();
    // Portals (the currency menu) are built before the modal, as Rune's dialog expects.
    let mut body = col().w_full().gap(14.0);
    body = match (&s.hunts.chosen, manual) {
        (Some(game), false) => body.child(chosen(s, k, game)),
        _ => body.child(picker(s, k)),
    };
    if ready {
        body = body.child(ui::divider(k)).child(details(s, hunt, k, layer));
    }
    if let Some(error) = &s.hunts.error {
        body = body.child(ui::error_text(k, "bonus-error", error));
    }
    let mut actions = row()
        .key("bonus-actions")
        .w_full()
        .gap(8.0)
        .padding(16.0)
        .center_y()
        .child(el().grow(1.0))
        .child(
            super::button(k, "Cancel", ButtonVariant::Ghost, busy, |s: &mut Shell| {
                close(s.stream_mut())
            })
            .key("bonus-cancel"),
        );
    if !editing {
        actions = actions.child(
            super::button(
                k,
                "Add another",
                ButtonVariant::Outline,
                busy || !ready,
                |s| {
                    let s = s.stream_mut();
                    save(s, true)
                },
            )
            .key("add-another"),
        );
    }
    actions = actions.child(
        super::button(
            k,
            if editing { "Save bonus" } else { "Add bonus" },
            ButtonVariant::Contrast,
            busy || !ready,
            |s| {
                let s = s.stream_mut();
                save(s, false)
            },
        )
        .key("save-bonus"),
    );
    Dialog::new("bonus", if editing { "Edit bonus" } else { "Add game" })
        .description(if ready {
            "Enter the native stake and the bonus variant."
        } else {
            "Search the full Rainbet slot catalogue or your imported games."
        })
        .open(true)
        .width(620.0)
        .fit()
        .click_outside(!busy)
        .on_close(|s: &mut Shell| close(s.stream_mut()))
        .child(
            col()
                .key("bonus-body")
                .w_full()
                .max_h(500.0)
                .px(16.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .child(actions)
        .build(k, layer);
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::app::scenes;
    use crate::app::state::{Call, Command, Purpose as AppPurpose};

    /// The hunts scene back in collection, as the dialog is used.
    pub(in super::super) fn collecting() -> State {
        let mut s = State::default();
        scenes::SCENES
            .iter()
            .find(|(name, _)| *name == "hunts-collecting")
            .map(|(_, setup)| setup(&mut s))
            .expect("scene");
        s
    }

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

    fn last(s: &State) -> Call {
        calls(s).pop().expect("a call")
    }

    fn hunts_purpose(call: &Call) -> Purpose {
        match &call.purpose {
            AppPurpose::Hunts(purpose) => purpose.clone(),
            other => panic!("a hunts call, got {other:?}"),
        }
    }

    /// A catalogue page: verified games for `games`, bare slugs for `slugs`.
    pub(in super::super) fn page(games: &[&str], slugs: &[&str]) -> Value {
        let items: Vec<Value> = games
            .iter()
            .map(|slug| {
                json!({ "slug": slug, "game": {
                    "key": format!("rainbet:{slug}"), "source": "catalog", "title": slug_title(slug),
                    "provider": "Pragmatic Play", "imageUrl": format!("https://assets.rbgcdn.com/{slug}.webp")
                }})
            })
            .chain(slugs.iter().map(|slug| json!({ "slug": slug, "game": null })))
            .collect();
        json!({ "items": items, "total": 130, "page": 1, "pageSize": 60, "catalogSize": 4812, "refreshedAt": null })
    }

    /// What the service answers to an applied command (an empty hunt is enough here).
    pub(in super::super) fn mutation() -> Value {
        json!({ "warning": null, "hunt": {
            "id": "4c2a1f7e-0d6b-4a53-9e57-7b8d5f0f2c11", "profileId": "owner", "title": "Hunt", "currency": "ARS",
            "startTargetUnits": 0, "fallbackExpectedX": null, "createdAt": "2026-11-10T12:00:00.000Z",
            "updatedAt": "2026-11-10T12:00:00.000Z", "revision": 2, "lastResultEntryId": null,
            "phase": { "kind": "collecting", "resumeEntryId": null }, "entries": [],
            "fx": { "asOf": "2026-11-10", "quotes": [] }
        }})
    }

    #[test]
    fn slugs_read_as_words_until_their_title_loads() {
        assert_eq!(slug_title("gates-of-olympus-1000"), "Gates Of Olympus 1000");
        assert_eq!(slug_title(""), "");
    }

    #[test]
    fn add_game_opens_on_the_first_catalogue_page_and_ignores_older_searches() {
        let mut s = collecting();
        open_add(&mut s);
        assert_eq!(s.hunts.editor, Some(Editor::Add));
        assert_eq!(last(&s).path, "/api/hunts/catalog?query=&page=1");
        s.hunts.search = TextEdit::new("sweet bon");
        search(&mut s);
        assert_eq!(last(&s).path, "/api/hunts/catalog?query=sweet%20bon&page=1");
        // The empty search answers after the newer one was sent: it is not shown.
        searched(&mut s, "", 1, Ok(page(&["gates-of-olympus"], &[])));
        assert!(s.hunts.catalog.is_none());
        searched(&mut s, "sweet bon", 1, Ok(page(&["sweet-bonanza"], &[])));
        assert_eq!(choices(&s.hunts).len(), 1);
        go_page(&mut s, 2);
        assert_eq!(last(&s).path, "/api/hunts/catalog?query=sweet%20bon&page=2");
        set_source(&mut s, Source::Imported);
        assert_eq!(last(&s).path, "/api/hunts/played-games?query=sweet%20bon");
    }

    #[test]
    fn a_search_loads_a_few_games_details_for_their_art_and_stops_after_a_failure() {
        let mut s = collecting();
        open_add(&mut s);
        s.hunts.search = TextEdit::new("bonanza");
        search(&mut s);
        let before = calls(&s).len();
        let slugs = ["a-one", "a-two", "a-three", "a-four", "a-five"];
        searched(&mut s, "bonanza", 1, Ok(page(&["sweet-bonanza"], &slugs)));
        let asked: Vec<String> = calls(&s)[before..]
            .iter()
            .filter_map(|call| match hunts_purpose(call) {
                Purpose::Detail(slug) => Some(slug),
                _ => None,
            })
            .collect();
        assert_eq!(asked, vec!["a-one", "a-two", "a-three"]);
        // The art of verified games is fetched from Rainbet's CDN.
        assert!(s.commands.sent.contains(&Command::FetchImage(
            "https://assets.rbgcdn.com/sweet-bonanza.webp".into()
        )));
        detailed(
            &mut s,
            "a-one".into(),
            Err(ServiceError::Protocol("offline".into())),
        );
        let before = calls(&s).len();
        go_page(&mut s, 2);
        let page_two = json!({ "items": [{ "slug": "b-one", "game": null }], "total": 61, "page": 2,
            "pageSize": 60, "catalogSize": 4812, "refreshedAt": null });
        searched(&mut s, "bonanza", 2, Ok(page_two));
        assert_eq!(
            calls(&s).len(),
            before + 1,
            "only the page itself was asked for"
        );
    }

    #[test]
    fn choosing_a_catalogue_slug_resolves_it_first() {
        let mut s = collecting();
        open_add(&mut s);
        resolve(&mut s, "big-bass-bonanza");
        let call = last(&s);
        assert_eq!(call.path, "/api/hunts/catalog/game?slug=big-bass-bonanza");
        let game = json!({ "key": "rainbet:9", "source": "catalog", "title": "Big Bass Bonanza",
            "provider": "Pragmatic Play", "imageUrl": "https://assets.rbgcdn.com/bbb.webp" });
        receive_hunts(&mut s, hunts_purpose(&call), Ok(game));
        assert_eq!(
            s.hunts.chosen.as_ref().map(|game| game.title.to_string()),
            Some("Big Bass Bonanza".into())
        );
    }

    fn receive_hunts(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
        super::super::receive(s, purpose, result);
    }

    fn choose_first(s: &mut State) {
        searched(
            s,
            "",
            1,
            Ok(page(&["sweet-bonanza", "gates-of-olympus"], &[])),
        );
        let game = s
            .hunts
            .catalog
            .as_ref()
            .and_then(|page| page.items.first()?.game.clone())
            .expect("a game");
        choose(s, game);
    }

    #[test]
    fn add_another_keeps_the_dialog_open_for_the_next_bonus() {
        let mut s = collecting();
        open_add(&mut s);
        choose_first(&mut s);
        s.hunts.stake = TextEdit::new("2");
        s.hunts.badge = 1;
        save(&mut s, true);
        let call = last(&s);
        let body = call.body.clone().expect("body");
        assert_eq!(body["command"]["kind"], "add");
        assert_eq!(body["command"]["entry"]["game"]["title"], "Sweet Bonanza");
        assert_eq!(hunts_purpose(&call), Purpose::Bonus { another: true });
        receive_hunts(&mut s, Purpose::Bonus { another: true }, Ok(mutation()));
        assert_eq!(s.hunts.editor, Some(Editor::Add), "still open");
        assert!(s.hunts.chosen.is_none() && s.hunts.stake.text.is_empty() && s.hunts.badge == 0);
        assert!(
            s.hunts.catalog.is_some(),
            "the search stays for the next game"
        );
        // A plain Add closes it.
        choose_first(&mut s);
        s.hunts.stake = TextEdit::new("1");
        save(&mut s, false);
        receive_hunts(&mut s, Purpose::Bonus { another: false }, Ok(mutation()));
        assert!(s.hunts.editor.is_none());
    }

    #[test]
    fn a_refused_bonus_keeps_the_dialog_and_what_was_typed() {
        let mut s = collecting();
        open_add(&mut s);
        choose_first(&mut s);
        s.hunts.stake = TextEdit::new("0");
        save(&mut s, false);
        receive_hunts(
            &mut s,
            Purpose::Bonus { another: false },
            Err(ServiceError::Protocol("Enter a stake above zero.".into())),
        );
        assert_eq!(s.hunts.editor, Some(Editor::Add));
        assert_eq!(s.hunts.stake.text, "0");
        assert!(s.hunts.chosen.is_some() && s.hunts.error.is_some());
    }

    #[test]
    fn editing_saves_the_bonus_and_closes() {
        let mut s = collecting();
        let entry = shown(&s)
            .and_then(|hunt| hunt.entries.get(3).cloned())
            .expect("a bonus");
        open_edit(&mut s, &entry);
        assert_eq!(s.hunts.editor, Some(Editor::Edit(entry.id.to_string())));
        assert_eq!(s.hunts.stake.text, entry.stake_text);
        s.hunts.note = TextEdit::new("last spin retrigger");
        save(&mut s, false);
        let body = last(&s).body.expect("body");
        assert_eq!(body["command"]["kind"], "edit");
        assert_eq!(body["command"]["entryId"], entry.id.to_string());
        assert_eq!(body["command"]["entry"]["note"], "last spin retrigger");
        receive_hunts(&mut s, Purpose::Bonus { another: false }, Ok(mutation()));
        assert!(s.hunts.editor.is_none() && s.hunts.chosen.is_none());
    }
}
