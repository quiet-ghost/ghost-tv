//! Game calls on the owner's channel (`/api/calls/:channelId`): open and close calls, spin for a game, review calls
//! that did not match the catalogue, remove or restore entries, manage aliases and refresh the catalogue. Every change
//! names the round and revision it was made against; a spin carries an operation ID and is retried with the same ID
//! when uncertain. The drum only animates the receipt the service saved: it never picks or redraws the winner.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::tok::TextStyle;
use rune::{El, Spring, SpringPair, TextEdit, Transition, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Switch, TextInput};
use serde_json::{Value, json};
use stream_contract::{
    CallsValue, GameCallCatalogRefresh, GameCallGame, GameCallReceipt, GameCallReceiptCoverage,
    GameCallSearch, GameCallSnapshot, GameCallSnapshotCollection, GameCallSnapshotCollector,
    GameCallSnapshotDrawsItem, GameCallSnapshotDrawsItemCoverage,
    GameCallSnapshotDrawsItemWinnerCallersItemOrigin, GameCallSnapshotHealth,
    GameCallSnapshotPendingItem,
};

use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{theme, ui};
use crate::service::client::{Method, ServiceError, parse as parsed};

/// Games, calls and pending reviews the service returns per page.
const PER_PAGE: u64 = 50;
/// How long the drum turns before the winner is revealed.
const SPIN_SECONDS: f64 = 4.8;
/// The drum's zero-bounce spring: a quick start and a long deceleration that settles within half a point by
/// `SPIN_SECONDS`, whatever the travel.
const SPIN_SPRING: f32 = 2.6;
/// At most this many distinct faces are drawn; a larger pool is sampled (every game still took part in the draw).
const MAX_FACES: usize = 24;
/// A small pool repeats until the drum has at least this many faces.
const MIN_FACES: usize = 8;
/// At least this many faces pass the window during a spin.
const FACES_PASSED: usize = 48;
const FACE_HEIGHT: f32 = 56.0;
/// The window shows the winner's face and one face either side.
const WINDOW_HEIGHT: f32 = FACE_HEIGHT * 3.0;
/// Callers named beside the winner before the rest are counted.
const CALLERS_SHOWN: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Change,
    Spin(uuid::Uuid),
    Browse,
    /// The alias form's catalogue search.
    Search,
    /// A catalogue search for the call under review; results for an older query or proposal are dropped.
    ReviewSearch {
        proposal: String,
        query: String,
    },
    /// Approving the reviewed proposal; success closes its editor.
    Approve(String),
    Refresh,
}

/// A saved draw on show: the drum turns, then reveals the receipt's winner.
#[derive(Clone, Debug)]
pub struct Draw {
    pub receipt: GameCallReceipt,
    pub phase: DrawPhase,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DrawPhase {
    /// Turning; `until` is stamped from the frame clock on the first frame that shows the drum.
    Spinning {
        until: Option<f64>,
    },
    Revealed,
}

/// What a reviewed call is approved as.
#[derive(Clone, Debug)]
pub enum Choice {
    Game(GameCallGame),
    /// The editor's custom title, as currently typed.
    Custom,
}

/// The editor for one call awaiting review: search the catalogue, or approve a custom title. Its two fields live on
/// the page (`review_query`, `review_custom`).
#[derive(Clone, Debug)]
pub struct Review {
    pub viewer: String,
    pub proposal: String,
    pub name: String,
    pub submitted: String,
    /// The query whose results are awaited or shown.
    pub searched: String,
    /// `None` while searching.
    pub results: Option<Result<Vec<GameCallGame>, String>>,
    pub choice: Option<Choice>,
    pub save_alias: bool,
}

#[derive(Default)]
pub struct CallsPage {
    pub game_page: u64,
    pub call_page: u64,
    pub pending_page: u64,
    pub browsed: Option<GameCallSnapshot>,
    pub busy: bool,
    pub error: Option<String>,
    /// A success worth confirming (a catalogue refresh).
    pub notice: Option<String>,
    pub draw: Option<Draw>,
    /// The spin waiting for the service, kept so an uncertain outcome can be retried unchanged.
    pub sending_spin: Option<Value>,
    /// A spin whose outcome is unknown; retrying resends the same body and operation ID.
    pub uncertain_spin: Option<Value>,
    pub review: Option<Review>,
    pub review_query: TextEdit,
    pub review_custom: TextEdit,
    pub refreshing: bool,
    pub show_callers: bool,
    pub show_rolls: bool,
    pub alias_name: TextEdit,
    pub alias_query: TextEdit,
    pub alias_results: Vec<GameCallGame>,
}

impl CallsPage {
    fn browsing(&self) -> bool {
        self.game_page > 1 || self.call_page > 1 || self.pending_page > 1
    }
}

fn current(s: &State) -> Result<&GameCallSnapshot, &str> {
    match s.live.as_ref().and_then(|live| live.calls.as_ref()) {
        Some(CallsValue::Available { snapshot }) => Ok(snapshot),
        Some(CallsValue::Unavailable { message }) => Err(message),
        None => Err("Waiting for the live workspace…"),
    }
}

/// The browsed page when not the first, else the stream's.
pub fn snapshot(s: &State) -> Result<&GameCallSnapshot, &str> {
    if s.calls.browsing()
        && let Some(browsed) = &s.calls.browsed
    {
        return Ok(browsed);
    }
    current(s)
}

fn path(s: &State, rest: &str) -> Option<String> {
    s.channel()
        .map(|channel| format!("/api/calls/{channel}{rest}"))
}

fn send(s: &mut State, purpose: Purpose, method: Method, rest: &str, body: Option<Value>) {
    let Some(path) = path(s, rest) else { return };
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Calls(purpose),
        method,
        path,
        body,
    }));
}

fn expected(s: &State) -> Option<Value> {
    current(s)
        .ok()
        .map(|pool| json!({ "roundId": pool.round_id, "revision": pool.revision }))
}

fn command(s: &mut State, purpose: Purpose, command: Value) {
    let Some(expected) = expected(s) else { return };
    s.calls.busy = true;
    s.calls.error = None;
    s.calls.notice = None;
    send(
        s,
        purpose,
        Method::Post,
        "",
        Some(json!({ "expected": expected, "command": command })),
    );
}

/// Sends one pool change against the current round and revision.
pub fn change(s: &mut State, change: Value) {
    command(s, Purpose::Change, change);
}

fn submit_spin(s: &mut State, body: Value) {
    let Some(operation) = body["operationId"].as_str().and_then(|id| id.parse().ok()) else {
        return;
    };
    s.calls.busy = true;
    s.calls.error = None;
    s.calls.notice = None;
    s.calls.uncertain_spin = None;
    s.calls.sending_spin = Some(body.clone());
    send(
        s,
        Purpose::Spin(operation),
        Method::Post,
        "/draw",
        Some(body),
    );
}

pub fn spin(s: &mut State) {
    let Some(expected) = expected(s) else { return };
    submit_spin(
        s,
        json!({ "expected": expected, "operationId": uuid::Uuid::new_v4() }),
    );
}

/// Settles a turning drum once its spin has run, on the frame clock (the app's poll hook).
pub fn poll(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let Some(draw) = s.calls.draw.as_mut() else {
        return false;
    };
    match draw.phase {
        DrawPhase::Spinning { until: None } => {
            let due = clock + SPIN_SECONDS;
            draw.phase = DrawPhase::Spinning { until: Some(due) };
            tx.wake_at(due);
            false
        }
        DrawPhase::Spinning { until: Some(due) } if clock >= due => {
            draw.phase = DrawPhase::Revealed;
            true
        }
        DrawPhase::Spinning { until: Some(due) } => {
            tx.wake_at(due);
            false
        }
        DrawPhase::Revealed => false,
    }
}

fn reveal(s: &mut State) {
    if let Some(draw) = s.calls.draw.as_mut() {
        draw.phase = DrawPhase::Revealed;
    }
}

fn browse(s: &mut State) {
    if !s.calls.browsing() {
        s.calls.browsed = None;
        return;
    }
    let query = format!(
        "?gamePage={}&pendingPage={}&callPage={}",
        s.calls.game_page.max(1),
        s.calls.pending_page.max(1),
        s.calls.call_page.max(1)
    );
    send(s, Purpose::Browse, Method::Get, &query, None);
}

pub fn refresh_browsed(s: &mut State) {
    if s.calls.browsing() {
        browse(s);
    }
}

fn go_games(s: &mut State, page: u64) {
    s.calls.game_page = page;
    browse(s);
}

fn go_calls(s: &mut State, page: u64) {
    s.calls.call_page = page;
    browse(s);
}

fn go_pending(s: &mut State, page: u64) {
    s.calls.pending_page = page;
    browse(s);
}

fn catalog_query(query: &str) -> String {
    format!("/catalog?q={}", ui::encode(query))
}

fn search(s: &mut State) {
    let query = s.calls.alias_query.text.trim().to_string();
    send(
        s,
        Purpose::Search,
        Method::Get,
        &catalog_query(&query),
        None,
    );
}

fn refresh_catalog(s: &mut State) {
    s.calls.refreshing = true;
    s.calls.error = None;
    s.calls.notice = None;
    send(s, Purpose::Refresh, Method::Post, "/catalog/refresh", None);
}

/// Opens the editor for a call awaiting review and searches the catalogue for what the viewer typed.
pub fn open_review(s: &mut State, item: &GameCallSnapshotPendingItem) {
    let submitted = item.proposal.submitted.to_string();
    s.calls.error = None;
    s.calls.review_query = TextEdit::new(submitted.clone());
    s.calls.review_custom = TextEdit::new(submitted.clone());
    s.calls.review = Some(Review {
        viewer: item.viewer_id.to_string(),
        proposal: item.proposal.id.to_string(),
        name: item.name.clone(),
        submitted: submitted.clone(),
        searched: String::new(),
        results: None,
        choice: None,
        save_alias: true,
    });
    search_review(s);
}

fn search_review(s: &mut State) {
    let query = s.calls.review_query.text.trim().to_string();
    let Some(review) = s.calls.review.as_mut() else {
        return;
    };
    review.searched = query.clone();
    review.results = None;
    let purpose = Purpose::ReviewSearch {
        proposal: review.proposal.clone(),
        query: query.clone(),
    };
    send(s, purpose, Method::Get, &catalog_query(&query), None);
}

/// The review target the editor's choice stands for, or `None` when there is nothing valid to approve.
fn review_target(review: &Review, custom: &TextEdit) -> Option<Value> {
    match review.choice.as_ref()? {
        Choice::Game(game) => Some(target(game)),
        Choice::Custom => {
            let title = custom.text.trim();
            (!title.is_empty()).then(|| json!({ "kind": "custom", "title": title }))
        }
    }
}

fn approve(s: &mut State) {
    let Some(review) = &s.calls.review else {
        return;
    };
    let Some(chosen) = review_target(review, &s.calls.review_custom) else {
        return;
    };
    let body = json!({
        "kind": "review", "viewerId": review.viewer, "proposalId": review.proposal,
        "target": chosen, "saveAlias": review.save_alias,
    });
    let purpose = Purpose::Approve(review.proposal.clone());
    command(s, purpose, body);
}

/// The target a game stands for in a review or alias.
fn target(game: &GameCallGame) -> Value {
    match game {
        GameCallGame::Catalog { slug, .. } => json!({ "kind": "catalog", "slug": slug.as_str() }),
        GameCallGame::Custom { title, .. } => json!({ "kind": "custom", "title": title.as_str() }),
    }
}

fn add_alias(s: &mut State, target: Value) {
    let name = s.calls.alias_name.text.trim().to_string();
    if name.is_empty() {
        s.calls.error = Some("Enter the name viewers type for this game.".into());
        return;
    }
    change(
        s,
        json!({ "kind": "alias", "name": name, "target": target }),
    );
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    let page = &mut s.calls;
    match purpose {
        Purpose::Browse => match parsed(result) {
            Ok(snapshot) => page.browsed = Some(snapshot),
            Err(error) => page.error = Some(error.message()),
        },
        Purpose::Search => match parsed::<GameCallSearch>(result) {
            Ok(found) => page.alias_results = found.games,
            Err(error) => page.error = Some(error.message()),
        },
        Purpose::ReviewSearch { proposal, query } => {
            let Some(review) = page
                .review
                .as_mut()
                .filter(|review| review.proposal == proposal && review.searched == query)
            else {
                return;
            };
            review.results = Some(
                parsed::<GameCallSearch>(result)
                    .map(|found| found.games)
                    .map_err(|error| error.message()),
            );
        }
        Purpose::Approve(proposal) => {
            page.busy = false;
            match result {
                Ok(_) => {
                    if page
                        .review
                        .as_ref()
                        .is_some_and(|review| review.proposal == proposal)
                    {
                        page.review = None;
                    }
                }
                Err(error) => page.error = Some(error.message()),
            }
        }
        Purpose::Refresh => {
            page.refreshing = false;
            match parsed::<GameCallCatalogRefresh>(result) {
                Ok(refreshed) => {
                    page.notice = Some(format!(
                        "Catalogue refreshed: {} indexed games.",
                        refreshed.count
                    ))
                }
                Err(error) => page.error = Some(error.message()),
            }
        }
        Purpose::Change => {
            page.busy = false;
            if let Err(error) = result {
                page.error = Some(error.message());
            } else if page.alias_results.is_empty() {
                page.alias_name.clear();
            }
        }
        Purpose::Spin(operation) => {
            let Some(body) = page.sending_spin.take().filter(|body| {
                body["operationId"].as_str() == Some(operation.to_string().as_str())
            }) else {
                return;
            };
            page.busy = false;
            match parsed::<GameCallReceipt>(result) {
                Ok(receipt) => {
                    page.draw = Some(Draw {
                        receipt,
                        phase: DrawPhase::Spinning { until: None },
                    })
                }
                // The service may have drawn before the connection dropped: offer the same operation again.
                Err(error @ ServiceError::Unreachable(_)) => {
                    page.error = Some(error.message());
                    page.uncertain_spin = Some(body);
                }
                Err(error) => page.error = Some(error.message()),
            }
        }
    }
}

fn game_key(game: &GameCallGame) -> String {
    match game {
        GameCallGame::Catalog { key, .. } | GameCallGame::Custom { key, .. } => key.to_string(),
    }
}

fn game_title(game: &GameCallGame) -> String {
    match game {
        GameCallGame::Catalog {
            title, provider, ..
        } => format!("{} ({})", title.as_str(), provider.as_str()),
        GameCallGame::Custom { title, .. } => title.to_string(),
    }
}

/// The title alone, as the drum and the winner show it.
fn plain_title(game: &GameCallGame) -> String {
    match game {
        GameCallGame::Catalog { title, .. } => title.to_string(),
        GameCallGame::Custom { title, .. } => title.to_string(),
    }
}

/// What each collection gap means, as the dashboard words it.
fn gap_label(reason: &str) -> &'static str {
    match reason {
        "restart" => "Server restarted",
        "connection" => "Twitch connection interrupted",
        "overload" => "Collector queue overflowed",
        "capacity" => "Round reached 500 viewer records",
        "storage" => "A database write failed",
        "catalog" => "Catalogue lookup failed",
        _ => "Collection was interrupted",
    }
}

/// Names joined, the first `CALLERS_SHOWN` of them, then how many more.
fn names<'a>(all: impl ExactSizeIterator<Item = &'a str>) -> String {
    let total = all.len();
    let shown: Vec<&str> = all.take(CALLERS_SHOWN).collect();
    match total - shown.len() {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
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

fn warning(k: &Kit, key: &'static str, copy: impl Into<String>) -> El {
    text(copy.into())
        .key(key)
        .wrap()
        .w_full()
        .font(k.ty.ui)
        .color(theme::rose().gold)
}

/// One face of the drum: a game and who called it.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub key: String,
    pub title: String,
    pub callers: String,
}

/// The faces a receipt's drum shows and which one is the winner's. A bounded illustration of the saved draw, never a
/// second source of randomness: at most `MAX_FACES` distinct faces (a small pool repeats up to `MIN_FACES`), and the
/// winner always has a face.
pub fn drum(receipt: &GameCallReceipt) -> (Vec<Face>, usize) {
    let winner = Face {
        key: game_key(&receipt.winner.game),
        title: plain_title(&receipt.winner.game),
        callers: names(
            receipt
                .winner
                .callers
                .iter()
                .map(|caller| caller.name.as_str()),
        ),
    };
    let total = receipt.candidates.len();
    if total == 0 {
        return (vec![winner], 0);
    }
    let count = if total < MIN_FACES {
        MIN_FACES.div_ceil(total) * total
    } else {
        total.min(MAX_FACES)
    };
    let mut faces: Vec<Face> = (0..count)
        .filter_map(|index| {
            let pick = if total < MIN_FACES {
                index % total
            } else {
                index * total / count
            };
            receipt.candidates.get(pick)
        })
        .map(|entry| Face {
            key: game_key(&entry.game),
            title: plain_title(&entry.game),
            callers: names(entry.callers.iter().map(|caller| caller.name.as_str())),
        })
        .collect();
    if let Some(selected) = faces.iter().position(|face| face.key == winner.key) {
        return (faces, selected);
    }
    // A sampled pool may skip the winner: it takes the middle face.
    let selected = faces.len() / 2;
    match faces.get_mut(selected) {
        Some(face) => *face = winner,
        None => faces.push(winner),
    }
    (faces, selected)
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
        .fill(k.alpha(tint, 0.10))
        .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_weak)
        .child(
            text(entry.title.as_str())
                .truncate()
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(entry.callers.as_str())
                .truncate()
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

/// The drum: a strip of faces behind a window, mounted resting on the winner and entering from several turns back,
/// so it decelerates onto the saved result. Reduce Motion lands it at once.
fn drum_view(k: &Kit, receipt: &GameCallReceipt) -> El {
    let (faces, selected) = drum(receipt);
    let count = faces.len().max(1);
    let turns = FACES_PASSED.div_ceil(count);
    // One copy above where the spin starts and one below where it ends, so the window is never empty.
    let start = count + selected;
    let end = start + turns * count;
    let copies = turns + 2;
    let rest = (WINDOW_HEIGHT - FACE_HEIGHT) / 2.0 - end as f32 * FACE_HEIGHT;
    let travel = (turns * count) as f32 * FACE_HEIGHT;
    let spin = Spring::new(SPIN_SPRING, 0.0);
    let strip = (0..copies * count).fold(
        col()
            .key(format!("calls-drum-{}", receipt.operation_id))
            .w_full()
            .offset(0.0, rest)
            .transition(
                Transition::offset(0.0, travel)
                    .springs(SpringPair::new(spin, Spring::new(0.2, 0.0))),
            ),
        |strip, index| match faces.get(index % count) {
            Some(entry) => strip.child(face(k, entry, index)),
            None => strip,
        },
    );
    let accent = theme::rose().iris;
    col()
        .key("calls-drum")
        .w_full()
        .h(WINDOW_HEIGHT)
        .radius(k.radius.lg)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak)
        .clip_fade(0.0, FACE_HEIGHT * 0.75, 0.0, FACE_HEIGHT * 0.75)
        .child(strip)
        .child(
            row()
                .absolute(0.0, FACE_HEIGHT)
                .w_full()
                .h(FACE_HEIGHT)
                .radius(k.radius.md)
                .border(1.5, k.alpha(accent, 0.7)),
        )
}

/// The saved draw on show: the drum, then the winner and who called it.
fn draw_panel(draw: &Draw, k: &Kit, reduced: bool) -> El {
    let receipt = &draw.receipt;
    let revealed = reduced || draw.phase == DrawPhase::Revealed;
    let mut panel = ui::panel(k)
        .key("calls-draw")
        .child(ui::section(k, "Game-call draw"))
        .child(ui::caption(
            k,
            format!(
                "{} distinct games · equal odds · result saved before the spin",
                receipt.candidates.len()
            ),
        ))
        .child(drum_view(k, receipt));
    if revealed {
        panel = panel.child(
            col()
                .key("calls-draw-result")
                .w_full()
                .gap(4.0)
                .items_center()
                .transition(Transition::opacity())
                .child(
                    text("THE NEXT GAME")
                        .font(k.ty.small_medium)
                        .color(theme::rose().iris),
                )
                .child(
                    text(plain_title(&receipt.winner.game))
                        .key("calls-draw-winner")
                        .wrap()
                        .font(TextStyle {
                            size: 22.0,
                            ..k.ty.body_medium
                        })
                        .color(k.c.text_base),
                )
                .child(ui::caption(
                    k,
                    format!(
                        "Called by {}",
                        names(
                            receipt
                                .winner
                                .callers
                                .iter()
                                .map(|caller| caller.name.as_str())
                        )
                    ),
                )),
        );
    } else {
        panel = panel.child(
            row()
                .key("calls-draw-spinning")
                .w_full()
                .gap(12.0)
                .center_y()
                .justify_center()
                .child(ui::caption(k, "Spinning…"))
                .child(
                    button(
                        k,
                        "Reveal result",
                        ButtonVariant::Ghost,
                        false,
                        |s: &mut Shell| reveal(s.stream_mut()),
                    )
                    .key("calls-reveal"),
                ),
        );
    }
    if let GameCallReceiptCoverage::Incomplete { reason, .. } = &receipt.coverage {
        panel = panel.child(warning(
            k,
            "calls-draw-gaps",
            format!(
                "Collection had gaps ({}). This saved draw used the calls received.",
                gap_label(&reason.to_string()).to_lowercase()
            ),
        ));
    }
    panel = panel.child(ui::caption(
        k,
        if receipt.candidates.len() > MAX_FACES {
            "The drum samples the pool; every eligible game took part in the draw."
        } else {
            "The drum shows the service's saved result."
        },
    ));
    if revealed {
        panel = panel.child(
            button(k, "Back to calls", ButtonVariant::Outline, false, |s| {
                let s = s.stream_mut();
                s.calls.draw = None
            })
            .key("calls-draw-close"),
        );
    }
    panel
}

fn status(snapshot: &GameCallSnapshot, s: &State, k: &Kit) -> El {
    let busy = s.calls.busy;
    let open = matches!(
        snapshot.collection,
        GameCallSnapshotCollection::Listening(_)
    );
    let state = match &snapshot.collection {
        GameCallSnapshotCollection::Listening(at) => {
            format!("Calls are open (since {})", ui::clock(at))
        }
        GameCallSnapshotCollection::Paused => "Calls are closed".to_string(),
    };
    let collector = match &snapshot.collector {
        GameCallSnapshotCollector::Idle => "Chat collection idle",
        GameCallSnapshotCollector::Connecting => "Connecting to chat…",
        GameCallSnapshotCollector::Live => "Reading chat",
        GameCallSnapshotCollector::Unavailable(_) => "Chat collection stopped",
    };
    let mut panel = ui::panel(k)
        .key("calls-status")
        .child(
            row()
                .w_full()
                .justify_between()
                .child(ui::section(k, &state))
                .child(ui::caption(k, collector)),
        )
        .child(ui::line(
            k,
            "calls-counts",
            format!(
                "{} games from {} viewers · {} eligible for the spin",
                snapshot.game_total, snapshot.viewer_count, snapshot.eligible_count
            ),
        ));
    if let GameCallSnapshotCollector::Unavailable(message) = &snapshot.collector {
        panel = panel.child(warning(k, "calls-collector", message.as_str()));
    }
    if let GameCallSnapshotHealth::Incomplete { reason, gaps, .. } = &snapshot.health {
        panel = panel.child(warning(
            k,
            "calls-gap",
            format!(
                "Collection incomplete: {}. {gaps} gap(s); missed calls cannot be recovered. Saved entries remain. \
                 Clear starts a fresh round.",
                gap_label(&reason.to_string())
            ),
        ));
    }
    let toggle = if open {
        button(k, "Close calls", ButtonVariant::Contrast, busy, |s| {
            let s = s.stream_mut();
            change(s, json!({ "kind": "stop" }))
        })
        .key("close-calls")
    } else {
        button(k, "Open calls", ButtonVariant::Contrast, busy, |s| {
            let s = s.stream_mut();
            change(s, json!({ "kind": "start" }))
        })
        .key("open-calls")
    };
    let mut actions = row().gap(8.0).child(toggle);
    // Calls stay open while the owner's chat connection is down; starting again reconnects the collector.
    if open
        && matches!(
            snapshot.collector,
            GameCallSnapshotCollector::Unavailable(_)
        )
    {
        actions = actions.child(
            button(k, "Resume collector", ButtonVariant::Outline, busy, |s| {
                let s = s.stream_mut();
                change(s, json!({ "kind": "start" }))
            })
            .key("resume-collector"),
        );
    }
    // Spinning needs closed calls, so the pool cannot change under the draw.
    let spin_button = button(
        k,
        if busy && s.calls.sending_spin.is_some() {
            "Spinning…"
        } else {
            "Spin"
        },
        ButtonVariant::Outline,
        busy || open || snapshot.eligible_count == 0,
        |s: &mut Shell| spin(s.stream_mut()),
    )
    .key("spin");
    let clear = button(k, "Clear round", ButtonVariant::Ghost, busy, |s| {
        let s = s.stream_mut();
        change(s, json!({ "kind": "clear" }))
    })
    .key("clear-calls");
    panel
        .child(actions.child(spin_button).child(clear))
        .child(ui::caption(
            k,
            if open {
                "Viewers type !game name in chat; a viewer's latest call replaces their last. Close calls to spin."
            } else {
                "Open calls to collect, then close them and spin."
            },
        ))
}

fn coverage_note(coverage: &GameCallSnapshotDrawsItemCoverage) -> Option<String> {
    match coverage {
        GameCallSnapshotDrawsItemCoverage::Complete => None,
        GameCallSnapshotDrawsItemCoverage::Incomplete { reason, .. } => Some(format!(
            "This draw used incomplete collection: {}.",
            gap_label(&reason.to_string()).to_lowercase()
        )),
    }
}

/// The latest saved winner, its callers, and the recent rolls before it.
fn winner(s: &State, snapshot: &GameCallSnapshot, k: &Kit) -> Option<El> {
    let latest = snapshot.draws.first()?;
    let round = if latest.round_id == snapshot.round_id {
        "current round"
    } else {
        "earlier round"
    };
    let callers = latest.winner.callers.len();
    let mut panel = ui::panel(k)
        .key("calls-winner")
        .child(ui::caption(
            k,
            format!(
                "Latest saved winner · {} eligible games · {}",
                latest.candidate_count,
                ui::moment(&latest.drawn_at)
            ),
        ))
        .child(ui::section(k, &game_title(&latest.winner.game)))
        .child(ui::caption(
            k,
            format!("{} caller(s) · {round}", latest.winner.supporters),
        ));
    if let Some(note) = coverage_note(&latest.coverage) {
        panel = panel.child(warning(k, "calls-winner-gaps", note));
    }
    let shown = s.calls.show_callers;
    panel = panel.child(
        button(
            k,
            &if shown {
                "Hide winning callers".to_string()
            } else {
                format!("Winning callers ({callers})")
            },
            ButtonVariant::Ghost,
            false,
            |s| {
                let s = s.stream_mut();
                s.calls.show_callers = !s.calls.show_callers
            },
        )
        .key("calls-winner-callers"),
    );
    if shown {
        let list = col().key("calls-winner-callers-list").gap(2.0);
        panel = panel.child(latest.winner.callers.iter().fold(list, |list, caller| {
            let origin = match caller.origin {
                GameCallSnapshotDrawsItemWinnerCallersItemOrigin::Operator(_) => {
                    " · operator-added"
                }
                GameCallSnapshotDrawsItemWinnerCallersItemOrigin::Chat => "",
            };
            list.child(ui::caption(k, format!("{}{origin}", caller.name.as_str())))
        }));
    }
    if snapshot.draws.len() > 1 {
        panel = panel.child(rolls(s, &snapshot.draws, k));
    }
    Some(panel)
}

fn rolls(s: &State, draws: &[GameCallSnapshotDrawsItem], k: &Kit) -> El {
    let shown = s.calls.show_rolls;
    let toggle = button(
        k,
        &if shown {
            "Hide recent rolls".to_string()
        } else {
            format!("Recent saved rolls ({})", draws.len())
        },
        ButtonVariant::Ghost,
        false,
        |s| {
            let s = s.stream_mut();
            s.calls.show_rolls = !s.calls.show_rolls
        },
    )
    .key("calls-rolls");
    let list = col().key("calls-rolls-list").w_full().gap(4.0);
    let list = if shown {
        draws.iter().fold(list, |list, receipt| {
            let gaps = match receipt.coverage {
                GameCallSnapshotDrawsItemCoverage::Incomplete { .. } => " · incomplete collection",
                GameCallSnapshotDrawsItemCoverage::Complete => "",
            };
            list.child(ui::caption(
                k,
                format!(
                    "{} · {} games · {}{gaps}",
                    plain_title(&receipt.winner.game),
                    receipt.candidate_count,
                    ui::moment(&receipt.drawn_at)
                ),
            ))
        })
    } else {
        list
    };
    col()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(toggle)
        .child(list)
}

fn games(snapshot: &GameCallSnapshot, k: &Kit, busy: bool) -> El {
    let mut panel = ui::panel(k)
        .key("calls-games")
        .child(ui::section(k, &format!("Games ({})", snapshot.game_total)));
    if snapshot.games.is_empty() {
        panel = panel.child(ui::paragraph(k, "No games called yet."));
    }
    for entry in &snapshot.games {
        let names: Vec<&str> = entry
            .callers
            .iter()
            .map(|caller| caller.name.as_str())
            .collect();
        let mut line = row().w_full().justify_between().center_y().child(
            col()
                .gap(2.0)
                .child(ui::line(k, "game", game_title(&entry.game)))
                .child(ui::caption(
                    k,
                    format!("{} · {}", entry.supporters, names.join(", ")),
                )),
        );
        if entry.excluded {
            let key = game_key(&entry.game);
            line = line.child(button(k, "Restore", ButtonVariant::Ghost, busy, move |s| {
                let s = s.stream_mut();
                change(s, json!({ "kind": "restore", "gameKey": key }))
            }));
        }
        panel = panel.child(line);
    }
    panel.child(ui::pager(
        k,
        "games-pager",
        snapshot.game_page.get(),
        (snapshot.game_total.max(0) as u64).div_ceil(PER_PAGE),
        go_games,
    ))
}

fn calls(snapshot: &GameCallSnapshot, k: &Kit, busy: bool) -> El {
    let mut panel = ui::panel(k)
        .key("calls-list")
        .child(ui::section(k, &format!("Calls ({})", snapshot.call_total)));
    for call in &snapshot.calls {
        let viewer = call.viewer_id.to_string();
        panel = panel.child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(ui::line(
                    k,
                    "call",
                    format!("{} → {}", call.name.as_str(), game_title(&call.game)),
                ))
                .child(button(k, "Remove", ButtonVariant::Ghost, busy, move |s| {
                    let s = s.stream_mut();
                    change(s, json!({ "kind": "remove", "viewerId": viewer }))
                })),
        );
    }
    panel.child(ui::pager(
        k,
        "calls-pager",
        snapshot.call_page.get(),
        (snapshot.call_total.max(0) as u64).div_ceil(PER_PAGE),
        go_calls,
    ))
}

/// The open review: catalogue search, results to pick from, a custom title, and whether to save an alias.
fn editor(s: &State, review: &Review, k: &Kit, busy: bool) -> El {
    let custom = &s.calls.review_custom;
    let mut results = col().key("review-results").w_full().gap(4.0).items_start();
    results = match &review.results {
        None => results.child(ui::caption(k, "Searching…")),
        Some(Err(message)) => results.child(ui::error_text(k, "review-search-error", message)),
        Some(Ok(games)) if games.is_empty() => results.child(ui::caption(
            k,
            "No catalogue matches. Refresh the catalogue or approve a custom title below.",
        )),
        Some(Ok(games)) => games.iter().fold(results, |results, game| {
            let chosen = matches!(&review.choice, Some(Choice::Game(picked)) if game_key(picked) == game_key(game));
            let picked = game.clone();
            results.child(
                Button::new(game_title(game))
                    .variant(if chosen {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Ghost
                    })
                    .disabled(busy)
                    .on_press(move |s: &mut Shell| { let s = s.stream_mut();
                        if let Some(review) = s.calls.review.as_mut() {
                            review.choice = Some(Choice::Game(picked.clone()));
                        }
                    })
                    .build(k)
                    .key("review-result"),
            )
        }),
    };
    let selected = match &review.choice {
        Some(Choice::Game(game)) => format!("Selected: {}", game_title(game)),
        Some(Choice::Custom) => format!("Selected: custom title \"{}\"", custom.text.trim()),
        None => "Pick a catalogue game or use a custom title.".to_string(),
    };
    let ready = review_target(review, custom).is_some();
    col()
        .key("review-editor")
        .w_full()
        .items_start()
        .gap(12.0)
        .padding(16.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_weak)
        .transition(Transition::opacity())
        .child(ui::section(k, "Review game call"))
        .child(ui::caption(
            k,
            format!(
                "{}: !{}. Their previous accepted call stays until approval.",
                review.name, review.submitted
            ),
        ))
        .child(ui::labelled(
            k,
            "Search game catalogue",
            row()
                .gap(8.0)
                .center_y()
                .child(
                    TextInput::new(&s.calls.review_query)
                        .placeholder("Game name")
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.calls.review_query
                        })
                        .on_submit(|s: &mut Shell, _| {
                            let s = s.stream_mut();
                            search_review(s)
                        })
                        .build(k)
                        .key("review-search"),
                )
                .child(
                    button(
                        k,
                        "Search",
                        ButtonVariant::Outline,
                        busy,
                        |s: &mut Shell| search_review(s.stream_mut()),
                    )
                    .key("review-search-button"),
                ),
        ))
        .child(results)
        .child(ui::labelled(
            k,
            "Custom game title",
            row()
                .gap(8.0)
                .center_y()
                .child(
                    TextInput::new(custom)
                        .on_edit(|s: &mut Shell| {
                            let s = s.stream_mut();
                            &mut s.calls.review_custom
                        })
                        .build(k)
                        .key("review-custom"),
                )
                .child(
                    button(
                        k,
                        "Use custom title",
                        ButtonVariant::Outline,
                        busy || custom.text.trim().is_empty(),
                        |s| {
                            let s = s.stream_mut();
                            if let Some(review) = s.calls.review.as_mut() {
                                review.choice = Some(Choice::Custom);
                            }
                        },
                    )
                    .key("review-use-custom"),
                ),
        ))
        .child(ui::line(k, "review-selected", selected))
        .child(
            Switch::new(review.save_alias)
                .label("Save the submitted spelling as an alias")
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    if let Some(review) = s.calls.review.as_mut() {
                        review.save_alias = !review.save_alias;
                    }
                })
                .build(k),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    button(
                        k,
                        if busy { "Saving…" } else { "Approve call" },
                        ButtonVariant::Contrast,
                        busy || !ready,
                        |s: &mut Shell| approve(s.stream_mut()),
                    )
                    .key("review-approve"),
                )
                .child(
                    button(k, "Cancel", ButtonVariant::Ghost, busy, |s| {
                        let s = s.stream_mut();
                        s.calls.review = None
                    })
                    .key("review-cancel"),
                ),
        )
}

fn pending(s: &State, snapshot: &GameCallSnapshot, k: &Kit, busy: bool) -> El {
    let mut panel = ui::panel(k).key("calls-pending").child(ui::section(
        k,
        &format!("Needs review ({})", snapshot.pending_total),
    ));
    if snapshot.pending.is_empty() {
        panel = panel.child(ui::paragraph(k, "Nothing to review."));
    }
    for item in &snapshot.pending {
        let viewer = item.viewer_id.to_string();
        let proposal = item.proposal.id.to_string();
        let submitted = item.proposal.submitted.to_string();
        panel = panel.child(ui::line(
            k,
            "pending",
            format!("{}: !{submitted}", item.name),
        ));
        if let Some(review) = s
            .calls
            .review
            .as_ref()
            .filter(|review| review.proposal == proposal)
        {
            panel = panel.child(editor(s, review, k, busy));
            continue;
        }
        let (viewer_accept, proposal_accept) = (viewer.clone(), proposal.clone());
        let opened = item.clone();
        panel = panel.child(
            row()
                .gap(8.0)
                .child(
                    button(k, "Accept as typed", ButtonVariant::Outline, busy, move |s| { let s = s.stream_mut();
                        change(
                            s,
                            json!({
                                "kind": "review", "viewerId": viewer_accept, "proposalId": proposal_accept,
                                "target": { "kind": "custom", "title": submitted }, "saveAlias": false,
                            }),
                        )
                    })
                    .key("accept-typed"),
                )
                .child(
                    button(k, "Review call", ButtonVariant::Outline, busy, move |s| { let s = s.stream_mut();
                        open_review(s, &opened)
                    })
                    .key("review-call"),
                )
                .child(
                    button(k, "Reject", ButtonVariant::Ghost, busy, move |s| { let s = s.stream_mut();
                        change(
                            s,
                            json!({ "kind": "reject", "viewerId": viewer, "proposalId": proposal }),
                        )
                    })
                    .key("reject-call"),
                ),
        );
    }
    panel.child(ui::pager(
        k,
        "pending-pager",
        snapshot.pending_page.get(),
        (snapshot.pending_total.max(0) as u64).div_ceil(PER_PAGE),
        go_pending,
    ))
}

fn aliases(s: &State, snapshot: &GameCallSnapshot, k: &Kit, busy: bool) -> El {
    let mut panel = ui::panel(k)
        .key("calls-aliases")
        .child(ui::section(
            k,
            &format!("Aliases ({})", snapshot.aliases.len()),
        ))
        .child(ui::paragraph(
            k,
            "An alias maps what viewers type to a game, so their calls match without review.",
        ));
    for alias in &snapshot.aliases {
        let name = alias.name.to_string();
        panel = panel.child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(ui::line(
                    k,
                    "alias",
                    format!("\"{}\" → {}", alias.name.as_str(), game_title(&alias.game)),
                ))
                .child(button(k, "Remove", ButtonVariant::Ghost, busy, move |s| {
                    let s = s.stream_mut();
                    change(s, json!({ "kind": "unalias", "name": name }))
                })),
        );
    }
    panel = panel
        .child(ui::labelled(
            k,
            "Viewers type",
            TextInput::new(&s.calls.alias_name)
                .placeholder("sweet bonanza")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.calls.alias_name
                })
                .build(k)
                .key("alias-name"),
        ))
        .child(ui::labelled(
            k,
            "Game",
            TextInput::new(&s.calls.alias_query)
                .placeholder("Search the catalogue")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.calls.alias_query
                })
                .on_submit(|s: &mut Shell, _| {
                    let s = s.stream_mut();
                    search(s)
                })
                .build(k)
                .key("alias-search"),
        ))
        .child(
            row()
                .gap(8.0)
                .child(
                    button(
                        k,
                        "Search",
                        ButtonVariant::Outline,
                        busy,
                        |s: &mut Shell| search(s.stream_mut()),
                    )
                    .key("alias-search-button"),
                )
                .child(button(
                    k,
                    "Use as custom title",
                    ButtonVariant::Ghost,
                    busy,
                    |s| {
                        let s = s.stream_mut();
                        let title = s.calls.alias_query.text.trim().to_string();
                        add_alias(s, json!({ "kind": "custom", "title": title }))
                    },
                )),
        );
    for game in &s.calls.alias_results {
        let chosen = target(game);
        panel = panel.child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(ui::line(k, "alias-result", game_title(game)))
                .child(button(
                    k,
                    "Alias to this",
                    ButtonVariant::Outline,
                    busy,
                    move |s| {
                        let s = s.stream_mut();
                        add_alias(s, chosen.clone())
                    },
                )),
        );
    }
    panel
}

fn catalogue(s: &State, snapshot: &GameCallSnapshot, k: &Kit) -> El {
    let refreshing = s.calls.refreshing;
    ui::panel(k)
        .key("calls-catalogue")
        .child(ui::section(k, "Catalogue"))
        .child(ui::paragraph(
            k,
            &format!(
                "{} indexed games. Catalogue matches enrich calls automatically; missing matches never block new \
                 calls. Refresh does not alter saved draw results.",
                snapshot.catalog_size
            ),
        ))
        .child(
            button(
                k,
                if refreshing {
                    "Refreshing…"
                } else {
                    "Refresh catalogue"
                },
                ButtonVariant::Outline,
                refreshing || s.calls.busy,
                |s: &mut Shell| refresh_catalog(s.stream_mut()),
            )
            .key("refresh-catalogue"),
        )
}

pub fn view(s: &State, k: &Kit, reduced: bool) -> El {
    let busy = s.calls.busy;
    let mut page = col().w_full().gap(16.0);
    let snapshot = match snapshot(s) {
        Ok(snapshot) => snapshot,
        Err(message) => return page.child(ui::paragraph(k, message)),
    };
    page = page.child(status(snapshot, s, k));
    if let Some(error) = &s.calls.error {
        page = page.child(ui::error_text(k, "calls-error", error));
    }
    if let Some(notice) = &s.calls.notice {
        page = page.child(ui::line(k, "calls-notice", notice.as_str()));
    }
    if s.calls.uncertain_spin.is_some() {
        page = page
            .child(warning(
                k,
                "calls-uncertain",
                "An unresolved spin keeps its operation ID. Retrying checks the original result rather than drawing \
                 again.",
            ))
            .child(
                Button::new("Retry the same spin")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut Shell| { let s = s.stream_mut();
                        if let Some(body) = s.calls.uncertain_spin.clone() {
                            submit_spin(s, body);
                        }
                    })
                    .build(k)
                    .key("retry-spin"),
            );
    }
    match &s.calls.draw {
        Some(draw) => page = page.child(draw_panel(draw, k, reduced)),
        None => {
            if let Some(winner) = winner(s, snapshot, k) {
                page = page.child(winner);
            }
        }
    }
    page.child(games(snapshot, k, busy))
        .child(calls(snapshot, k, busy))
        .child(pending(s, snapshot, k, busy))
        .child(aliases(s, snapshot, k, busy))
        .child(catalogue(s, snapshot, k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scenes;

    fn home() -> State {
        let mut s = State::default();
        scenes::home(&mut s);
        s
    }

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("expected a call, got {other:?}"),
        }
    }

    fn purpose(call: &Call) -> Purpose {
        match &call.purpose {
            AppPurpose::Calls(purpose) => purpose.clone(),
            other => panic!("expected a calls purpose, got {other:?}"),
        }
    }

    #[test]
    fn changes_name_the_round_and_revision_they_were_made_against() {
        let mut s = home();
        change(&mut s, json!({ "kind": "start" }));
        let call = last_call(&s);
        assert_eq!(call.path, "/api/calls/1001");
        let body = call.body.expect("body");
        assert_eq!(body["command"]["kind"], "start");
        assert_eq!(body["expected"]["revision"], 0);
        assert!(body["expected"]["roundId"].is_string());
        assert!(s.calls.busy);
        receive(&mut s, Purpose::Change, Ok(json!({ "revision": 1 })));
        assert!(!s.calls.busy);
    }

    #[test]
    fn retries_an_uncertain_spin_with_the_identical_body() {
        let mut s = home();
        spin(&mut s);
        let sent = last_call(&s);
        assert_eq!(sent.path, "/api/calls/1001/draw");
        receive(
            &mut s,
            purpose(&sent),
            Err(ServiceError::Unreachable("reset".into())),
        );
        assert_eq!(s.calls.uncertain_spin, sent.body);
        let body = s.calls.uncertain_spin.clone().expect("uncertain");
        submit_spin(&mut s, body);
        assert_eq!(last_call(&s).body, sent.body);
    }

    #[test]
    fn a_saved_receipt_spins_then_reveals_on_the_frame_clock() {
        let mut s = home();
        spin(&mut s);
        let sent = last_call(&s);
        receive(&mut s, purpose(&sent), Ok(scenes::call_receipt()));
        assert!(matches!(
            s.calls.draw.as_ref().map(|draw| draw.phase),
            Some(DrawPhase::Spinning { until: None })
        ));
        let mut tx = Tx::default();
        // The first frame stamps the reveal; nothing is redrawn until it is due.
        assert!(!poll(&mut s, 10.0, &mut tx));
        assert!(!poll(&mut s, 10.0 + SPIN_SECONDS / 2.0, &mut tx));
        assert!(poll(&mut s, 10.0 + SPIN_SECONDS, &mut tx));
        assert!(matches!(
            s.calls.draw.as_ref().map(|draw| draw.phase),
            Some(DrawPhase::Revealed)
        ));
        // Showing the draw never sends anything: the winner is the receipt's.
        assert_eq!(s.commands.sent.len(), 1);
    }

    fn receipt(candidates: usize, winner: usize) -> GameCallReceipt {
        let game = |index: usize| json!({ "kind": "custom", "key": format!("custom:g{index}"), "title": format!("Game {index}") });
        let entry = |index: usize| json!({ "game": game(index), "supporters": 1, "callers": [{ "id": "3003", "name": format!("viewer{index}"), "origin": { "kind": "chat" } }] });
        serde_json::from_value(json!({
            "operationId": "00000000-0000-4000-8000-000000000001", "channelId": "1001",
            "roundId": "00000000-0000-4000-8000-000000000002", "actorId": "1001",
            "expectedRevision": 3, "revision": 4, "drawnAt": "2026-11-10T12:00:00.000Z",
            "coverage": { "kind": "complete" },
            "candidates": (0..candidates).map(entry).collect::<Vec<_>>(),
            "winner": entry(winner),
        }))
        .expect("receipt")
    }

    #[test]
    fn the_drum_is_bounded_and_always_shows_the_saved_winner() {
        // A small pool repeats to at least eight faces.
        let (faces, selected) = drum(&receipt(3, 2));
        assert_eq!(faces.len(), 9);
        assert_eq!(faces[selected].key, "custom:g2");
        // A large pool is sampled to 24 faces; a skipped winner takes the middle face.
        for winner in 0..100 {
            let (faces, selected) = drum(&receipt(100, winner));
            assert_eq!(faces.len(), MAX_FACES);
            assert_eq!(faces[selected].key, format!("custom:g{winner}"));
        }
    }

    #[test]
    fn reviewing_searches_the_catalogue_and_approves_the_chosen_game() {
        let mut s = home();
        let item: GameCallSnapshotPendingItem = serde_json::from_value(json!({
            "viewerId": "2002", "name": "Viewer", "proposal": { "id": "p1", "submitted": "gates", "candidates": [] }
        }))
        .expect("pending");
        open_review(&mut s, &item);
        let searched = last_call(&s);
        assert_eq!(searched.path, "/api/calls/1001/catalog?q=gates");
        let results = json!({ "games": [{ "kind": "catalog", "key": "catalog:gates", "slug": "pragmatic-gates-of-olympus", "title": "Gates of Olympus", "provider": "Pragmatic Play" }] });
        // An answer for an older query is dropped.
        receive(
            &mut s,
            Purpose::ReviewSearch {
                proposal: "p1".into(),
                query: "old".into(),
            },
            Ok(results.clone()),
        );
        assert!(
            s.calls
                .review
                .as_ref()
                .is_some_and(|review| review.results.is_none())
        );
        receive(&mut s, purpose(&searched), Ok(results));
        let Some(Ok(games)) = s
            .calls
            .review
            .as_ref()
            .and_then(|review| review.results.clone())
        else {
            panic!("results")
        };
        if let Some(review) = s.calls.review.as_mut() {
            review.choice = games.first().cloned().map(Choice::Game);
        }
        approve(&mut s);
        let approved = last_call(&s);
        let body = approved.body.clone().expect("body");
        assert_eq!(
            body["command"],
            json!({ "kind": "review", "viewerId": "2002", "proposalId": "p1", "saveAlias": true,
                "target": { "kind": "catalog", "slug": "pragmatic-gates-of-olympus" } })
        );
        receive(&mut s, purpose(&approved), Ok(json!({ "revision": 1 })));
        assert!(s.calls.review.is_none());
    }

    #[test]
    fn a_custom_title_follows_the_typed_text_and_cannot_be_empty() {
        let mut s = home();
        let item: GameCallSnapshotPendingItem = serde_json::from_value(json!({
            "viewerId": "2002", "name": "Viewer", "proposal": { "id": "p1", "submitted": "gates", "candidates": [] }
        }))
        .expect("pending");
        open_review(&mut s, &item);
        let Some(review) = s.calls.review.as_mut() else {
            panic!("review")
        };
        review.choice = Some(Choice::Custom);
        let review = review.clone();
        assert_eq!(
            review_target(&review, &TextEdit::new("Gates 1000")),
            Some(json!({ "kind": "custom", "title": "Gates 1000" }))
        );
        assert_eq!(review_target(&review, &TextEdit::new("  ")), None);
    }

    #[test]
    fn refreshing_the_catalogue_reports_its_size() {
        let mut s = home();
        refresh_catalog(&mut s);
        let call = last_call(&s);
        assert_eq!(call.path, "/api/calls/1001/catalog/refresh");
        assert_eq!(call.method, Method::Post);
        assert!(s.calls.refreshing);
        receive(&mut s, purpose(&call), Ok(json!({ "count": 2400 })));
        assert!(!s.calls.refreshing);
        assert_eq!(
            s.calls.notice.as_deref(),
            Some("Catalogue refreshed: 2400 indexed games.")
        );
    }

    fn runtime(reduced: bool) -> rune::Runtime<Shell> {
        let mut state = State::default();
        scenes::home(&mut state);
        state.page = crate::app::state::Page::Calls;
        let mut rt = rune::Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(crate::app::view::view),
            (1100.0, 900.0),
            rune::Env::new(true, 2.0),
        );
        rt.poll = Some(|s, clock, tx| poll(s.stream_mut(), clock, tx));
        rt.set_system_reduced_motion(reduced);
        rt.frame(0.0);
        // The receipt arrives from the worker after the page is showing.
        rt.update(|s, _| {
            let s = s.stream_mut();
            s.calls.draw = serde_json::from_value(scenes::call_receipt())
                .ok()
                .map(|receipt| Draw {
                    receipt,
                    phase: DrawPhase::Spinning { until: None },
                })
        });
        rt.frame(1.0 / 60.0);
        rt
    }

    fn strip_top(rt: &rune::Runtime<Shell>) -> f32 {
        rt.elements()
            .into_iter()
            .find(|element| {
                element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("calls-drum-"))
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
    fn the_drum_turns_onto_the_saved_winner_then_reveals_it() {
        let mut rt = runtime(false);
        let start = strip_top(&rt);
        run(&mut rt, 1.0);
        let turning = strip_top(&rt);
        assert!(turning < start, "the strip moves up: {start} → {turning}");
        assert!(rt.find("calls-reveal").is_some());
        assert!(rt.find("calls-draw-winner").is_none());
        run(&mut rt, SPIN_SECONDS - 1.0);
        let rest = strip_top(&rt);
        assert!(rest < turning);
        run(&mut rt, 1.0);
        assert!(
            (strip_top(&rt) - rest).abs() < 1.0,
            "the strip has settled by the reveal"
        );
        assert!(rt.find("calls-reveal").is_none());
        assert!(rt.find("calls-draw-winner").is_some());
        // The face resting in the middle of the window is the receipt's winner.
        let (_, middle) = rt.find("calls-drum").expect("drum");
        let centred: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|element| {
                (element.rect[1] + element.rect[3] / 2.0 - middle).abs() < FACE_HEIGHT / 2.0
            })
            .filter_map(|element| element.text)
            .collect();
        assert!(
            centred.iter().any(|copy| copy == "Gates of Olympus"),
            "{centred:?}"
        );
        assert!(!centred.iter().any(|copy| copy == "Sweet Bonanza"));
    }

    #[test]
    fn reduced_motion_reveals_the_winner_at_once() {
        let rt = runtime(true);
        assert!(rt.find("calls-draw-winner").is_some());
        assert!(rt.find("calls-reveal").is_none());
    }

    #[test]
    fn browses_later_pages() {
        let mut s = home();
        go_pending(&mut s, 3);
        assert_eq!(
            last_call(&s).path,
            "/api/calls/1001?gamePage=1&pendingPage=3&callPage=1"
        );
        go_pending(&mut s, 1);
        assert!(s.calls.browsed.is_none());
    }
}
