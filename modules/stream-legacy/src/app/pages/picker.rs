//! The random game picker (`/api/game-picker`, `/api/game-picker/spin`): choose providers, see how many games are in
//! the pool, and spin. The service draws the winner and a fresh sample of up to 24 games for the drum before anything
//! moves; the drum only reveals that saved result, landing where the service said, and never picks a game itself.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::tok::TextStyle;
use rune::{Align, El, ScrollSpec, Spring, SpringPair, TextEdit, Transition, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, TextInput};
use serde_json::{Value, json};
use stream_contract::{BonusGame, GameCallCatalogRefresh, GamePickerCatalog, GamePickerSpin};

use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// Segments the service samples for each spin (the dashboard's wide wheel).
const WHEEL_SIZE: u64 = 24;
/// How long the drum turns before the winner is revealed.
const SPIN_SECONDS: f64 = 4.8;
/// The drum's zero-bounce spring: a quick start and a long deceleration that settles by `SPIN_SECONDS`.
const SPIN_SPRING: f32 = 2.6;
/// A small sample repeats until the drum has at least this many faces.
const MIN_FACES: usize = 8;
/// At least this many faces pass the pointer during a spin.
const FACES_PASSED: usize = 48;
const FACE_HEIGHT: f32 = 52.0;
/// The window shows the face under the pointer and two either side.
const WINDOW_HEIGHT: f32 = FACE_HEIGHT * 5.0;
/// The aside column: your pick and the provider list.
const ASIDE_WIDTH: f32 = 300.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Every provider and the unrestricted pool.
    Catalog,
    /// The pool for the provider selection of this generation.
    Pool(u64),
    /// A spin for the selection of this generation.
    Spin(u64),
    /// Verified details of the winner of this spin.
    Details(uuid::Uuid),
    Refresh,
}

/// Which games a spin draws from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    /// Provider keys, in the order they were chosen; empty until one is.
    Providers(Vec<String>),
}

/// The winner's verified title and provider, when the catalogue could resolve them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Details {
    Loading,
    Ready { title: String, provider: String },
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// Turning; `until` is stamped from the frame clock on the first frame that shows the drum.
    Spinning {
        until: Option<f64>,
    },
    Revealed,
}

/// One saved spin on show.
#[derive(Clone, Debug)]
pub struct Round {
    pub spin: GamePickerSpin,
    pub details: Details,
    pub phase: Phase,
}

impl Round {
    fn winner_title(&self) -> String {
        match &self.details {
            Details::Ready { title, .. } => title.clone(),
            _ => self
                .winner()
                .map(|entry| entry.title.to_string())
                .unwrap_or_default(),
        }
    }

    fn winner_provider(&self) -> String {
        match &self.details {
            Details::Ready { provider, .. } => provider.clone(),
            _ => self
                .winner()
                .map(|entry| entry.provider_name.to_string())
                .unwrap_or_default(),
        }
    }

    fn winner(&self) -> Option<&stream_contract::GamePickerEntry> {
        usize::try_from(self.spin.winner_index)
            .ok()
            .and_then(|index| self.spin.entries.get(index))
    }
}

/// Nothing spun yet, a spin waiting for the service (the previous round stays on the drum), or a saved round.
#[derive(Clone, Debug, Default)]
pub enum Session {
    #[default]
    Idle,
    Preparing {
        previous: Option<Box<Round>>,
    },
    Shown(Box<Round>),
}

#[derive(Default)]
pub struct PickerPage {
    /// Every provider and the unrestricted pool, or why they could not load.
    pub catalog: Option<Result<GamePickerCatalog, String>>,
    /// The selected providers' pool, for the current generation.
    pub pool: Option<Result<GamePickerCatalog, String>>,
    pub filter: Filter,
    /// Narrows the provider list; it never changes the pool.
    pub search: TextEdit,
    pub session: Session,
    /// Bumped by every selection change; answers for an older selection are dropped.
    pub generation: u64,
    pub refreshing: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl PickerPage {
    fn busy(&self) -> bool {
        match &self.session {
            Session::Preparing { .. } => true,
            Session::Shown(round) => matches!(round.phase, Phase::Spinning { .. }),
            Session::Idle => false,
        }
    }

    fn round(&self) -> Option<&Round> {
        match &self.session {
            Session::Idle => None,
            Session::Preparing { previous } => previous.as_deref(),
            Session::Shown(round) => Some(round),
        }
    }

    /// The pool the selection draws from: the whole catalogue, the selected providers', or none chosen yet.
    fn current_pool(&self) -> Option<&Result<GamePickerCatalog, String>> {
        match &self.filter {
            Filter::All => self.catalog.as_ref(),
            Filter::Providers(keys) if keys.is_empty() => None,
            Filter::Providers(_) => self.pool.as_ref(),
        }
    }

    fn ready_pool(&self) -> Option<&GamePickerCatalog> {
        self.current_pool().and_then(|pool| pool.as_ref().ok())
    }

    fn no_providers(&self) -> bool {
        matches!(&self.filter, Filter::Providers(keys) if keys.is_empty())
    }

    fn ready_to_spin(&self) -> bool {
        !self.no_providers()
            && self
                .ready_pool()
                .is_some_and(|pool| pool.eligible_count > 0)
    }
}

fn send(s: &mut State, purpose: Purpose, method: Method, path: String, body: Option<Value>) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Picker(purpose),
        method,
        path,
        body,
    }));
}

/// The provider query for a selection, keys sorted so the same selection asks the same way.
fn pool_path(keys: &[String]) -> String {
    let query = keys
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|key| format!("provider={}", ui::encode(key)))
        .collect::<Vec<_>>()
        .join("&");
    format!("/api/game-picker?{query}")
}

/// Opening the page: the catalogue, and the selected providers' pool.
pub fn load(s: &mut State) {
    send(
        s,
        Purpose::Catalog,
        Method::Get,
        "/api/game-picker".into(),
        None,
    );
    load_pool(s);
}

fn load_pool(s: &mut State) {
    let Filter::Providers(keys) = &s.picker.filter else {
        return;
    };
    if keys.is_empty() {
        return;
    }
    let path = pool_path(keys);
    let generation = s.picker.generation;
    send(s, Purpose::Pool(generation), Method::Get, path, None);
}

/// A new selection: the drum clears and the pool is read again.
fn set_filter(s: &mut State, filter: Filter) {
    if s.picker.busy() {
        return;
    }
    let page = &mut s.picker;
    page.filter = filter;
    page.generation += 1;
    page.pool = None;
    page.session = Session::Idle;
    page.error = None;
    page.notice = None;
    load_pool(s);
}

fn toggle(s: &mut State, key: &str) {
    let mut keys = match &s.picker.filter {
        Filter::Providers(keys) => keys.clone(),
        Filter::All => Vec::new(),
    };
    match keys.iter().position(|chosen| chosen == key) {
        Some(index) => {
            keys.remove(index);
        }
        None => keys.push(key.to_string()),
    }
    set_filter(s, Filter::Providers(keys));
}

fn clear_filters(s: &mut State) {
    if s.picker.busy() {
        return;
    }
    s.picker.search = TextEdit::default();
    set_filter(s, Filter::All);
}

fn selection(filter: &Filter) -> Value {
    match filter {
        Filter::All => json!({ "kind": "all" }),
        Filter::Providers(keys) => json!({ "kind": "providers", "keys": keys }),
    }
}

/// Asks the service for a spin; the drum moves only once its saved result returns.
pub fn spin(s: &mut State) {
    let page = &mut s.picker;
    if page.busy() || page.refreshing || !page.ready_to_spin() {
        return;
    }
    let previous = match std::mem::take(&mut page.session) {
        Session::Shown(round) => Some(round),
        Session::Preparing { previous } => previous,
        Session::Idle => None,
    };
    page.session = Session::Preparing { previous };
    page.error = None;
    page.notice = None;
    let body = json!({ "selection": selection(&page.filter), "wheelSize": WHEEL_SIZE });
    let generation = page.generation;
    send(
        s,
        Purpose::Spin(generation),
        Method::Post,
        "/api/game-picker/spin".into(),
        Some(body),
    );
}

fn refresh(s: &mut State) {
    if s.picker.busy() || s.picker.refreshing {
        return;
    }
    s.picker.refreshing = true;
    s.picker.error = None;
    s.picker.notice = None;
    send(
        s,
        Purpose::Refresh,
        Method::Post,
        "/api/game-picker/refresh".into(),
        None,
    );
}

/// Settles a turning drum once its spin has run, on the frame clock (the app's poll hook).
pub fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let Session::Shown(round) = &mut s.picker.session else {
        return false;
    };
    match round.phase {
        Phase::Spinning { until: None } => {
            let due = clock + SPIN_SECONDS;
            round.phase = Phase::Spinning { until: Some(due) };
            tx.wake_at(due);
            false
        }
        Phase::Spinning { until: Some(due) } if clock >= due => {
            round.phase = Phase::Revealed;
            true
        }
        Phase::Spinning { until: Some(due) } => {
            tx.wake_at(due);
            false
        }
        Phase::Revealed => false,
    }
}

fn reveal(s: &mut State) {
    if let Session::Shown(round) = &mut s.picker.session {
        round.phase = Phase::Revealed;
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let page = &mut s.picker;
    match purpose {
        Purpose::Catalog => page.catalog = Some(parse(result).map_err(|error| error.message())),
        Purpose::Pool(generation) if generation == page.generation => {
            page.pool = Some(parse(result).map_err(|error| error.message()));
        }
        Purpose::Pool(_) => {}
        Purpose::Spin(generation) => {
            let Session::Preparing { previous } = std::mem::take(&mut page.session) else {
                return;
            };
            let restore = |previous: Option<Box<Round>>| match previous {
                Some(round) => Session::Shown(round),
                None => Session::Idle,
            };
            match parse::<GamePickerSpin>(result) {
                Ok(spin) if generation == page.generation => {
                    let round = Round {
                        spin,
                        details: Details::Loading,
                        phase: Phase::Spinning { until: None },
                    };
                    let Some(winner) = round.winner().map(|entry| entry.slug.to_string()) else {
                        page.error = Some(
                            "The spin did not include its selected game. Nothing was chosen; spin again.".into(),
                        );
                        page.session = restore(previous);
                        return;
                    };
                    let id = round.spin.id;
                    page.session = Session::Shown(Box::new(round));
                    send(
                        s,
                        Purpose::Details(id),
                        Method::Post,
                        "/api/hunts/catalog/resolve".into(),
                        Some(json!({ "slug": winner })),
                    );
                }
                // The selection changed while the spin was on its way; it is no longer this pool's result.
                Ok(_) => page.session = Session::Idle,
                Err(error) => {
                    page.error = Some(error.message());
                    page.session = restore(previous);
                }
            }
        }
        Purpose::Details(id) => {
            let Session::Shown(round) = &mut page.session else {
                return;
            };
            if round.spin.id != id {
                return;
            }
            round.details = match parse::<BonusGame>(result) {
                Ok(game) => Details::Ready {
                    title: game.title.to_string(),
                    provider: game.provider.to_string(),
                },
                Err(_) => Details::Unavailable,
            };
        }
        Purpose::Refresh => {
            page.refreshing = false;
            match parse::<GameCallCatalogRefresh>(result) {
                Ok(refreshed) => {
                    page.notice = Some(format!(
                        "Catalogue refreshed: {} indexed games.",
                        count(refreshed.count)
                    ));
                    load(s);
                }
                Err(error) => page.error = Some(error.message()),
            }
        }
    }
}

/// A whole count with thousands separators ("1,234").
fn count(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if value < 0 {
        format!("-{grouped}")
    } else {
        grouped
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

/// One face of the drum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub title: String,
    pub provider: String,
}

/// The faces the drum shows and which one is the winner's: the spin's own sample (at most 24 games), repeated when it
/// is small. Never a second draw: the winner is the receipt's.
pub fn faces(spin: &GamePickerSpin) -> (Vec<Face>, usize) {
    let sample: Vec<Face> = spin
        .entries
        .iter()
        .map(|entry| Face {
            title: entry.title.to_string(),
            provider: entry.provider_name.to_string(),
        })
        .collect();
    let total = sample.len().max(1);
    let copies = MIN_FACES.div_ceil(total);
    let winner = usize::try_from(spin.winner_index)
        .unwrap_or(0)
        .min(total - 1);
    let faces = (0..copies).flat_map(|_| sample.iter().cloned()).collect();
    (faces, winner)
}

fn face(k: &Kit, entry: &Face, index: usize) -> El {
    let rose = theme::rose();
    let tint = if index.is_multiple_of(2) {
        rose.foam
    } else {
        rose.iris
    };
    col()
        .w_full()
        .h(FACE_HEIGHT)
        .px(16.0)
        .justify_center()
        .items_center()
        .gap(2.0)
        .fill(k.alpha(tint, 0.08))
        .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_weak)
        .child(
            text(entry.title.as_str())
                .truncate()
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(entry.provider.as_str())
                .truncate()
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

/// The window the strip turns behind, with pointer notches at both edges of its middle (a line across would strike
/// through the titles).
fn window(k: &Kit, strip: El) -> El {
    let accent = theme::rose().rose;
    let top = WINDOW_HEIGHT / 2.0 - 2.0;
    let notch = |left: Option<f32>, right: Option<f32>| {
        row()
            .pin(left, Some(top), right, None)
            .w(18.0)
            .h(4.0)
            .radius(2.0)
            .fill(accent)
    };
    col()
        .key("picker-drum")
        .w_full()
        .h(WINDOW_HEIGHT)
        .radius(k.radius.lg)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak)
        .clip_fade(0.0, FACE_HEIGHT * 1.5, 0.0, FACE_HEIGHT * 1.5)
        .child(strip)
        .child(notch(Some(0.0), None))
        .child(notch(None, Some(0.0)))
}

/// The drum for a saved spin: mounted resting where the service's landing puts the pointer (inside the winner's face),
/// entering from several turns back so it decelerates onto the result. Reduce Motion lands it at once.
fn spin_drum(k: &Kit, spin: &GamePickerSpin) -> El {
    let (faces, winner) = faces(spin);
    let count = faces.len().max(1);
    let turns = FACES_PASSED.div_ceil(count);
    // One copy above where the spin starts and one below where it ends, so the window is never empty.
    let start = count + winner;
    let end = start + turns * count;
    let copies = turns + 2;
    // The pointer lands `landingFraction` of the way down the winner's face, as the service chose.
    let landing = spin.landing_fraction.clamp(0.0, 1.0) as f32;
    let rest = WINDOW_HEIGHT / 2.0 - (end as f32 + landing) * FACE_HEIGHT;
    let travel = (turns * count) as f32 * FACE_HEIGHT;
    let strip = (0..copies * count).fold(
        col()
            .key(format!("picker-strip-{}", spin.id))
            .w_full()
            .offset(0.0, rest)
            .transition(Transition::offset(0.0, travel).springs(SpringPair::new(
                Spring::new(SPIN_SPRING, 0.0),
                Spring::new(0.2, 0.0),
            ))),
        |strip, index| match faces.get(index % count) {
            Some(entry) => strip.child(face(k, entry, index)),
            None => strip,
        },
    );
    window(k, strip)
}

/// The drum before any spin: the pool's preview at rest, or an empty window.
fn resting_drum(k: &Kit, preview: &[Face]) -> El {
    if preview.is_empty() {
        return window(k, col().w_full());
    }
    // The first preview game sits under the pointer, with the previous ones above it.
    let count = preview.len();
    let copies = MIN_FACES.div_ceil(count).max(2) + 1;
    let rest = WINDOW_HEIGHT / 2.0 - (count as f32 + 0.5) * FACE_HEIGHT;
    let strip = (0..copies * count).fold(
        col().key("picker-strip-rest").w_full().offset(0.0, rest),
        |strip, index| match preview.get(index % count) {
            Some(entry) => strip.child(face(k, entry, index)),
            None => strip,
        },
    );
    window(k, strip)
}

fn board(s: &State, k: &Kit, reduced: bool) -> El {
    let page = &s.picker;
    let ready = page.ready_to_spin();
    let status = match &page.session {
        Session::Shown(round) if matches!(round.phase, Phase::Spinning { .. }) && !reduced => {
            "Spinning"
        }
        Session::Preparing { .. } => "Preparing",
        _ if page.no_providers() => "Choose providers",
        _ if ready => "Ready to spin",
        _ => "Loading pool",
    };
    let drum = match page.round() {
        Some(round) => spin_drum(k, &round.spin),
        None => {
            let preview: Vec<Face> = page
                .ready_pool()
                .filter(|_| !page.no_providers())
                .map(|pool| {
                    pool.preview
                        .iter()
                        .map(|entry| Face {
                            title: entry.title.to_string(),
                            provider: entry.provider_name.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            resting_drum(k, &preview)
        }
    };
    let spinning = matches!(
        &page.session,
        Session::Shown(round) if matches!(round.phase, Phase::Spinning { .. }) && !reduced
    );
    let caption = match &page.session {
        Session::Shown(round) if !spinning => round.winner_title(),
        _ if spinning => "Spinning…".to_string(),
        Session::Preparing { .. } => "Choosing from the pool…".to_string(),
        _ if page.no_providers() => "Choose providers to build the drum".to_string(),
        _ if ready => "Press Spin to choose a game".to_string(),
        _ => "Loading the game pool…".to_string(),
    };
    let mut controls = row().w_full().gap(12.0).center_y().justify_center().child(
        Button::new(match &page.session {
            Session::Preparing { .. } => "Preparing…",
            _ if spinning => "Spinning…",
            _ => "Spin",
        })
        .icon(&icons::SHUFFLE)
        .variant(ButtonVariant::Contrast)
        .control_size(rune_kit::ControlSize::Large)
        .disabled(!ready || page.busy() || page.refreshing)
        .on_press(|s: &mut Shell| spin(s.stream_mut()))
        .build(k)
        .key("picker-spin"),
    );
    if spinning {
        controls = controls.child(
            button(
                k,
                "Reveal result",
                ButtonVariant::Ghost,
                false,
                |s: &mut Shell| reveal(s.stream_mut()),
            )
            .key("picker-reveal"),
        );
    }
    let eligible = page
        .round()
        .filter(|_| page.busy())
        .map(|round| i64::try_from(round.spin.eligible_count.get()).unwrap_or(i64::MAX))
        .or_else(|| {
            page.ready_pool()
                .filter(|_| !page.no_providers())
                .map(|pool| pool.eligible_count)
        })
        .unwrap_or(0);
    ui::panel(k)
        .key("picker-board")
        .grow(1.0)
        .items_stretch()
        .child(
            row()
                .w_full()
                .child(ui::caption(k, "Random game picker").grow(1.0))
                .child(ui::caption(k, status).key("picker-status")),
        )
        .child(drum)
        .child(
            col()
                .w_full()
                .gap(2.0)
                .items_center()
                .child(
                    text(if page.round().is_some() && !spinning {
                        "UNDER THE POINTER"
                    } else {
                        "THE POINTER SELECTS THE GAME"
                    })
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
                )
                .child(
                    text(caption)
                        .key("picker-caption")
                        .truncate()
                        .font(k.ty.body_medium)
                        .color(k.c.text_base),
                ),
        )
        .child(controls)
        .child(
            text(format!(
                "A readable sample of the pool. Every spin draws fresh games for the drum; the draw includes all {} \
                 eligible titles.",
                count(eligible)
            ))
            .wrap()
            .w_full()
            .align(Align::Center)
            .font(k.ty.small)
            .color(k.c.text_muted),
        )
}

fn pick(s: &State, k: &Kit, reduced: bool) -> El {
    let page = &s.picker;
    let mut panel = ui::panel(k).key("picker-pick").child(
        row()
            .gap(8.0)
            .center_y()
            .child(rune::icon(&icons::GAMEPAD, 16.0).color(theme::rose().rose))
            .child(ui::section(k, "Your pick")),
    );
    let revealed = match &page.session {
        Session::Shown(round) if reduced || round.phase == Phase::Revealed => Some(round),
        _ => None,
    };
    let Some(round) = revealed else {
        return panel.child(ui::paragraph(
            k,
            if page.busy() {
                "Let the pointer decide."
            } else {
                "Spin the drum to pick your next game."
            },
        ));
    };
    panel = panel
        .child(
            col()
                .key("picker-result")
                .w_full()
                .gap(4.0)
                .transition(Transition::opacity())
                .child(
                    text(round.winner_title())
                        .key("picker-winner")
                        .wrap()
                        .w_full()
                        .font(TextStyle {
                            size: 18.0,
                            ..k.ty.body_medium
                        })
                        .color(k.c.text_base),
                )
                .child(ui::caption(k, round.winner_provider())),
        )
        .child(
            text(format!(
                "Chosen from {} eligible games",
                count(i64::try_from(round.spin.eligible_count.get()).unwrap_or(i64::MAX))
            ))
            .font(k.ty.small)
            .color(k.c.success.fg),
        );
    match round.details {
        Details::Loading => panel = panel.child(ui::caption(k, "Loading verified game details…")),
        Details::Unavailable => {
            panel = panel.child(
                text(
                    "Game details unavailable; showing its indexed title. The chosen game is preserved.",
                )
                .wrap()
                .w_full()
                .font(k.ty.small)
                .color(theme::rose().gold),
            )
        }
        Details::Ready { .. } => {}
    }
    let url = round
        .winner()
        .map(|entry| format!("https://rainbet.com/casino/slots/{}", entry.slug.as_str()));
    if let Some(url) = url {
        panel = panel.child(
            Button::new("Open on Rainbet")
                .icon(&icons::EXTERNAL)
                .variant(ButtonVariant::Outline)
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    if tx.open_url(&url).is_err() {
                        s.picker.error = Some(format!("Could not open the browser. Visit {url}."));
                    }
                })
                .build(k)
                .key("picker-open"),
        );
    }
    panel
}

fn providers(s: &State, k: &Kit) -> El {
    let page = &s.picker;
    let busy = page.busy();
    let all = match &page.catalog {
        Some(Ok(catalog)) => catalog.providers.as_slice(),
        _ => &[],
    };
    let query = page.search.text.trim().to_lowercase();
    let mut list = col().w_full().gap(2.0);
    let mut shown = 0;
    for provider in all
        .iter()
        .filter(|provider| provider.name.to_lowercase().contains(&query))
    {
        shown += 1;
        let key = provider.key.clone();
        let checked = matches!(&page.filter, Filter::Providers(keys) if keys.contains(&key));
        list = list.child(
            ui::item(
                Checkbox::new(checked)
                    .label(provider.name.as_str())
                    .disabled(busy)
                    .on_toggle(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        toggle(s, &key)
                    })
                    .build(k),
                ui::caption(
                    k,
                    count(i64::try_from(provider.count.get()).unwrap_or(i64::MAX)),
                ),
            )
            .py(2.0),
        );
    }
    let mut panel = ui::panel(k)
        .key("picker-providers")
        .items_stretch()
        .child(
            row()
                .w_full()
                .child(ui::section(k, "Providers").grow(1.0))
                .child(ui::caption(k, format!("{} available", all.len()))),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    button(
                        k,
                        "All providers",
                        if page.filter == Filter::All {
                            ButtonVariant::Contrast
                        } else {
                            ButtonVariant::Neutral
                        },
                        busy,
                        |s| {
                            let s = s.stream_mut();
                            set_filter(s, Filter::All)
                        },
                    )
                    .key("picker-all"),
                )
                .child(
                    button(k, "Clear", ButtonVariant::Ghost, busy, |s| {
                        let s = s.stream_mut();
                        set_filter(s, Filter::Providers(Vec::new()))
                    })
                    .key("picker-none"),
                ),
        )
        .child(
            TextInput::new(&page.search)
                .placeholder("Find a provider…")
                .leading_icon(k.glyph.search)
                .width(None)
                .disabled(busy)
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.picker.search
                })
                .build(k)
                .key("picker-search"),
        );
    panel = match &page.catalog {
        None => panel.child(ui::caption(k, "Loading provider catalogue…")),
        Some(Err(_)) => panel,
        Some(Ok(_)) if shown == 0 => panel.child(ui::caption(k, "No providers match this search.")),
        Some(Ok(_)) => panel.child(
            col()
                .key("picker-provider-list")
                .w_full()
                .max_h(320.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        ),
    };
    panel
        .child(
            button(
                k,
                "Clear filters",
                ButtonVariant::Ghost,
                busy,
                |s: &mut Shell| clear_filters(s.stream_mut()),
            )
            .key("picker-clear-filters"),
        )
        .child(
            text(match &page.filter {
                Filter::All => {
                    "All providers are included. Select individual providers to limit the drum."
                }
                Filter::Providers(keys) if keys.is_empty() => {
                    "Select one or more providers, or choose All providers."
                }
                Filter::Providers(_) => {
                    "Selected providers share one pool. Each game gets an equal chance."
                }
            })
            .wrap()
            .w_full()
            .font(k.ty.small)
            .color(k.c.text_muted),
        )
}

/// The selection's removable chips, by provider name.
fn chips(s: &State, k: &Kit) -> Option<El> {
    let Filter::Providers(keys) = &s.picker.filter else {
        return None;
    };
    if keys.is_empty() {
        return None;
    }
    let names = match &s.picker.catalog {
        Some(Ok(catalog)) => catalog.providers.as_slice(),
        _ => &[],
    };
    let busy = s.picker.busy();
    let chips = keys.iter().fold(
        row().key("picker-chips").w_full().gap(6.0).flex_wrap(),
        |chips, key| {
            let name = names
                .iter()
                .find(|provider| &provider.key == key)
                .map(|provider| provider.name.clone())
                .unwrap_or_else(|| key.clone());
            let key = key.clone();
            chips.child(
                Button::new(format!("{name}  ×"))
                    .variant(ButtonVariant::Outline)
                    .control_size(rune_kit::ControlSize::Regular)
                    .disabled(busy)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        toggle(s, &key)
                    })
                    .build(k),
            )
        },
    );
    Some(chips)
}

pub fn view(s: &State, k: &Kit, reduced: bool) -> El {
    let page = &s.picker;
    let eligible = if page.no_providers() {
        0
    } else {
        page.ready_pool().map_or(0, |pool| pool.eligible_count)
    };
    let selected = match &page.filter {
        Filter::All => "All providers".to_string(),
        Filter::Providers(keys) => format!("{} providers selected", keys.len()),
    };
    let mut content = col().w_full().gap(16.0).child(
        row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(ui::badge(
                k,
                format!("{} games in the pool", count(eligible)),
                theme::rose().rose,
            ))
            .child(ui::caption(k, selected).grow(1.0))
            .child(
                Button::new(if page.refreshing {
                    "Refreshing…"
                } else {
                    "Refresh catalogue"
                })
                .icon(&icons::REFRESH)
                .variant(ButtonVariant::Ghost)
                .disabled(page.busy() || page.refreshing)
                .on_press(|s: &mut Shell| refresh(s.stream_mut()))
                .build(k)
                .key("picker-refresh"),
            ),
    );
    if let Some(chips) = chips(s, k) {
        content = content.child(chips);
    }
    let failure = page
        .error
        .clone()
        .or_else(|| match (&page.catalog, page.current_pool()) {
            (_, Some(Err(message))) | (Some(Err(message)), _) => Some(message.clone()),
            _ => None,
        });
    if let Some(message) = failure {
        content = content.child(
            ui::item(
                ui::error_text(k, "picker-error", &message),
                button(k, "Retry", ButtonVariant::Outline, page.busy(), |s| {
                    let s = s.stream_mut();
                    s.picker.error = None;
                    load(s)
                })
                .key("picker-retry"),
            )
            .padding(14.0)
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak),
        );
    }
    if let Some(notice) = &page.notice {
        content = content.child(ui::line(k, "picker-notice", notice.as_str()));
    }
    content.child(
        row()
            .w_full()
            .gap(16.0)
            .items_start()
            .child(board(s, k, reduced))
            .child(
                col()
                    .w(ASIDE_WIDTH)
                    .gap(16.0)
                    .child(pick(s, k, reduced))
                    .child(providers(s, k)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scenes;
    use crate::app::state::Page;

    const CATALOG: &str = include_str!(
        "../../../../../crates/stream-contract/tests/fixtures/game-picker-catalog.json"
    );
    const SPIN: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/game-picker-spin.json");

    fn opened() -> State {
        let mut s = State::default();
        scenes::home(&mut s);
        s.open(Page::Picker);
        receive(
            &mut s,
            Purpose::Catalog,
            Ok(serde_json::from_str(CATALOG).expect("catalog")),
        );
        s
    }

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("expected a call, got {other:?}"),
        }
    }

    fn spin_fixture() -> GamePickerSpin {
        serde_json::from_str(SPIN).expect("spin")
    }

    #[test]
    fn a_provider_selection_reads_its_pool_and_drops_older_answers() {
        let mut s = opened();
        toggle(&mut s, "provider:Relax");
        toggle(&mut s, "provider:Hacksaw");
        let call = last_call(&s);
        assert_eq!(
            call.path,
            "/api/game-picker?provider=provider%3AHacksaw&provider=provider%3ARelax"
        );
        assert_eq!(call.purpose, AppPurpose::Picker(Purpose::Pool(2)));
        let catalog: Value = serde_json::from_str(CATALOG).expect("catalog");
        receive(&mut s, Purpose::Pool(1), Ok(catalog.clone()));
        assert!(
            s.picker.pool.is_none(),
            "an older selection's pool is dropped"
        );
        receive(&mut s, Purpose::Pool(2), Ok(catalog));
        assert!(s.picker.ready_to_spin());
        // Clearing every provider leaves nothing to spin.
        set_filter(&mut s, Filter::Providers(Vec::new()));
        assert!(!s.picker.ready_to_spin());
    }

    #[test]
    fn a_spin_sends_the_selection_then_reveals_the_saved_winner_on_the_frame_clock() {
        let mut s = opened();
        spin(&mut s);
        let call = last_call(&s);
        assert_eq!(call.path, "/api/game-picker/spin");
        assert_eq!(
            call.body,
            Some(json!({ "selection": { "kind": "all" }, "wheelSize": 24 }))
        );
        assert!(s.picker.busy());
        // A second press while waiting sends nothing.
        let sent = s.commands.sent.len();
        spin(&mut s);
        assert_eq!(s.commands.sent.len(), sent);
        let fixture = spin_fixture();
        receive(
            &mut s,
            Purpose::Spin(0),
            Ok(serde_json::to_value(&fixture).expect("spin")),
        );
        let resolve = last_call(&s);
        assert_eq!(resolve.path, "/api/hunts/catalog/resolve");
        let winner = fixture.entries[usize::try_from(fixture.winner_index).unwrap_or(0)].clone();
        assert_eq!(resolve.body, Some(json!({ "slug": winner.slug.as_str() })));
        let mut tx = Tx::default();
        assert!(!poll(&mut s, 10.0, &mut tx));
        assert!(!poll(&mut s, 10.0 + SPIN_SECONDS / 2.0, &mut tx));
        assert!(poll(&mut s, 10.0 + SPIN_SECONDS, &mut tx));
        assert!(!s.picker.busy());
        let Some(round) = s.picker.round() else {
            panic!("round")
        };
        assert_eq!(round.winner_title(), winner.title.as_str());
        // Verified details replace the indexed title; an answer for another spin is ignored.
        receive(
            &mut s,
            Purpose::Details(uuid::Uuid::nil()),
            Ok(
                json!({ "key": "k", "source": "catalog", "title": "Wrong", "provider": "X", "imageUrl": null }),
            ),
        );
        receive(
            &mut s,
            Purpose::Details(fixture.id),
            Ok(
                json!({ "key": "rainbet:1", "source": "catalog", "title": "Verified Title", "provider": "Verified Studio", "imageUrl": null }),
            ),
        );
        let Some(round) = s.picker.round() else {
            panic!("round")
        };
        assert_eq!(round.winner_title(), "Verified Title");
        assert_eq!(round.winner_provider(), "Verified Studio");
    }

    #[test]
    fn a_failed_spin_keeps_the_previous_round() {
        let mut s = opened();
        s.picker.session = Session::Shown(Box::new(Round {
            spin: spin_fixture(),
            details: Details::Unavailable,
            phase: Phase::Revealed,
        }));
        spin(&mut s);
        receive(
            &mut s,
            Purpose::Spin(0),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert!(s.picker.error.is_some());
        assert!(
            matches!(&s.picker.session, Session::Shown(round) if round.spin.id == spin_fixture().id)
        );
    }

    #[test]
    fn the_drum_shows_the_spins_own_sample_and_its_winner() {
        let spin = spin_fixture();
        let (all, winner) = faces(&spin);
        assert_eq!(all.len(), spin.entries.len());
        assert_eq!(
            all[winner].title,
            spin.entries[usize::try_from(spin.winner_index).unwrap_or(0)]
                .title
                .as_str()
        );
        let mut small = spin.clone();
        small.entries.truncate(3);
        small.winner_index = 2;
        let (repeated, winner) = faces(&small);
        assert_eq!(repeated.len(), 9);
        assert_eq!(repeated[winner].title, small.entries[2].title.as_str());
    }

    #[test]
    fn counts_are_grouped() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_234), "1,234");
        assert_eq!(count(12_345_678), "12,345,678");
    }

    fn runtime(reduced: bool) -> rune::Runtime<Shell> {
        let mut state = opened();
        state.commands.sent.clear();
        let mut rt = rune::Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(crate::app::view::view),
            (1280.0, 1000.0),
            rune::Env::new(true, 2.0),
        );
        rt.poll = Some(|s, clock, tx| poll(s.stream_mut(), clock, tx));
        rt.set_system_reduced_motion(reduced);
        rt.frame(0.0);
        // The saved spin arrives from the worker after the page is showing.
        rt.update(|s, _| {
            let s = s.stream_mut();
            s.picker.session = Session::Shown(Box::new(Round {
                spin: spin_fixture(),
                details: Details::Loading,
                phase: Phase::Spinning { until: None },
            }))
        });
        rt.frame(1.0 / 60.0);
        rt
    }

    fn strip_top(rt: &rune::Runtime<Shell>) -> f32 {
        rt.elements()
            .into_iter()
            .find(|element| {
                element.key.as_deref().is_some_and(|key| {
                    key.starts_with("picker-strip-") && key != "picker-strip-rest"
                })
            })
            .map(|element| element.rect[1])
            .expect("drum strip")
    }

    fn run(rt: &mut rune::Runtime<Shell>, seconds: f64) {
        for _ in 0..(seconds * 60.0) as usize {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn the_drum_decelerates_onto_the_saved_winner_then_reveals_it() {
        let mut rt = runtime(false);
        let start = strip_top(&rt);
        run(&mut rt, 1.0);
        let turning = strip_top(&rt);
        assert!(turning < start, "the strip moves up: {start} → {turning}");
        assert!(rt.find("picker-reveal").is_some());
        assert!(rt.find("picker-winner").is_none());
        run(&mut rt, SPIN_SECONDS);
        let rest = strip_top(&rt);
        run(&mut rt, 0.5);
        assert!((strip_top(&rt) - rest).abs() < 1.0, "the strip has settled");
        assert!(rt.find("picker-reveal").is_none());
        assert!(rt.find("picker-winner").is_some());
        // The face under the pointer is the spin's winner.
        let spin = spin_fixture();
        let winner = spin.entries[usize::try_from(spin.winner_index).unwrap_or(0)]
            .title
            .to_string();
        let (_, middle) = rt.find("picker-drum").expect("drum");
        let under: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|element| {
                element.rect[3] <= FACE_HEIGHT
                    && element.rect[1] <= middle
                    && element.rect[1] + element.rect[3] >= middle
            })
            .filter_map(|element| element.text)
            .collect();
        assert!(under.contains(&winner), "{under:?} should include {winner}");
        // Revealing sent nothing but the details lookup: the winner is the service's.
        assert!(rt.state.stream().commands.sent.iter().all(
            |command| !matches!(command, Command::Call(call) if call.path.ends_with("/spin"))
        ));
    }

    #[test]
    fn reduced_motion_reveals_the_winner_at_once() {
        let rt = runtime(true);
        assert!(rt.find("picker-winner").is_some());
        assert!(rt.find("picker-reveal").is_none());
    }
}
