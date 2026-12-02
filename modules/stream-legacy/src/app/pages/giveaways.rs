//! Giveaways on the owner's channel: start a keyword (with bot accounts to ignore), draw a winner and reroll one
//! still awaiting a claim, resume collection, reset, and follow entries, the claim timer, history and announcements
//! live. Commands carry an operation ID; when the outcome is unknown nothing else can be sent until that same ID is
//! retried, so the service applies it at most once (`/api/giveaways/:channelId/commands`, specs/giveaway-rules.md).

use crate::StreamState;
use ghost_kernel::Shell;
use std::time::Duration;

use chrono::{DateTime, FixedOffset};
use rune::tok::TextStyle;
use rune::{Color, El, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};
use stream_contract::{
    GiveawayInput, GiveawayInputCommand, GiveawayInputCommandStartBotLoginsItem,
    GiveawayInputCommandStartKeyword, GiveawayInputExpected, GiveawayReceipt,
    GiveawayReceiptAnnouncement, GiveawayReceiptAnnouncementVariant0Kind, GiveawayReceiptEffect,
    GiveawaySnapshot, GiveawaySnapshotCollector, GiveawaySnapshotCollectorVariant0Kind,
    GiveawaySnapshotEntriesItemStatus, GiveawaySnapshotHistoryItemOutcome,
    GiveawaySnapshotLatestVariant0, GiveawaySnapshotLatestVariant0Outcome,
    GiveawaySnapshotPoolCollection, GiveawaySnapshotPoolCoverage, GiveawaySnapshotPoolModeration,
    GiveawaysValue, LedgerFailureCode,
};

use crate::app::state::{Call, Command, Page, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError};

/// Entries and history the service returns per page, and the most entrants a pool holds.
const ENTRIES_PER_PAGE: u64 = 50;
const HISTORY_PER_PAGE: u64 = 20;
const MAX_ENTRANTS: u32 = 5000;
/// The keyword the setup form starts with (specs/giveaway-rules.md).
const DEFAULT_KEYWORD: &str = "!join";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A command with this operation ID.
    Command(uuid::Uuid),
    /// Another entries/history page than the stream's first.
    Browse,
}

/// The claim timer's reference point: the shown snapshot's server time and the window clock (`Tx::clock`) when it
/// was first seen. While a winner awaits a claim the count-up advances from the service's time, as the web's does, so
/// a device clock that is off does not skew it; a saved claim, reroll, reset or disqualification stops it there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClaimTimer {
    observed: String,
    seen_at: f64,
    now: f64,
}

impl ClaimTimer {
    /// Milliseconds from the draw to its outcome, or to now while it waits; `None` for a time that does not parse.
    fn elapsed_ms(
        &self,
        observed_at: &str,
        winner: &GiveawaySnapshotLatestVariant0,
    ) -> Option<i64> {
        let end = match &winner.outcome {
            GiveawaySnapshotLatestVariant0Outcome::Pending => {
                let since = if self.observed == observed_at {
                    self.now - self.seen_at
                } else {
                    0.0
                };
                time(observed_at)? + chrono::Duration::milliseconds((since * 1000.0) as i64)
            }
            GiveawaySnapshotLatestVariant0Outcome::Claimed { at, .. } => time(at)?,
            GiveawaySnapshotLatestVariant0Outcome::Rerolled { at, .. } => time(at)?,
            GiveawaySnapshotLatestVariant0Outcome::Reset { at } => time(at)?,
            GiveawaySnapshotLatestVariant0Outcome::Disqualified { at } => time(at)?,
        };
        Some((end - time(&winner.drawn_at)?).num_milliseconds().max(0))
    }

    /// `m:ss` since the draw, as the web shows it.
    fn label(&self, observed_at: &str, winner: &GiveawaySnapshotLatestVariant0) -> String {
        match self.elapsed_ms(observed_at, winner) {
            Some(ms) => {
                let seconds = ms / 1000;
                format!("{}:{:02}", seconds / 60, seconds % 60)
            }
            None => "–:––".into(),
        }
    }
}

fn time(at: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(at).ok()
}

#[derive(Default)]
pub struct GiveawaysPage {
    pub keyword: TextEdit,
    pub bots: TextEdit,
    /// The stopped pool revision the setup form was last filled from, so later stream changes keep what was typed.
    pub prefilled: Option<i64>,
    pub entries_page: u64,
    pub history_page: u64,
    /// The page being browsed when it is not the first (the stream carries the first).
    pub browsed: Option<GiveawaySnapshot>,
    /// A command waiting for the service.
    pub sending: Option<GiveawayInput>,
    /// A command whose outcome is unknown; only retrying it (with its operation ID) is offered until it settles.
    pub uncertain: Option<GiveawayInput>,
    pub error: Option<String>,
    pub timer: ClaimTimer,
}

impl GiveawaysPage {
    fn browsing(&self) -> bool {
        self.entries_page > 1 || self.history_page > 1
    }

    /// No new command while one is in flight or an earlier one's outcome is still unknown.
    fn blocked(&self) -> bool {
        self.sending.is_some() || self.uncertain.is_some()
    }
}

/// The snapshot to show: the browsed page, else the stream's first page.
pub fn snapshot(s: &State) -> Result<&GiveawaySnapshot, &str> {
    if s.giveaways.browsing()
        && let Some(browsed) = &s.giveaways.browsed
    {
        return Ok(browsed);
    }
    match s.live.as_ref().and_then(|live| live.giveaways.as_ref()) {
        Some(GiveawaysValue::Available { snapshot }) => Ok(snapshot),
        Some(GiveawaysValue::Unavailable { message }) => Err(message),
        None => Err("Waiting for the live workspace…"),
    }
}

/// The stream's first page: commands are always checked against the current pool.
fn current(s: &State) -> Option<&GiveawaySnapshot> {
    match s.live.as_ref()?.giveaways.as_ref()? {
        GiveawaysValue::Available { snapshot } => Some(snapshot),
        GiveawaysValue::Unavailable { .. } => None,
    }
}

fn path(s: &State, rest: &str) -> Option<String> {
    s.channel()
        .map(|channel| format!("/api/giveaways/{channel}{rest}"))
}

fn submit(s: &mut State, input: GiveawayInput) {
    let Some(path) = path(s, "/commands") else {
        return;
    };
    let body = match serde_json::to_value(&input) {
        Ok(body) => body,
        Err(error) => {
            s.giveaways.error = Some(format!("Could not prepare the command: {error}"));
            return;
        }
    };
    s.giveaways.error = None;
    s.giveaways.uncertain = None;
    s.giveaways.sending = Some(input.clone());
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Giveaways(Purpose::Command(input.operation_id)),
        method: Method::Post,
        path,
        body: Some(body),
    }));
}

fn command(s: &mut State, command: GiveawayInputCommand) {
    if s.giveaways.blocked() {
        return;
    }
    let Some(snapshot) = current(s) else { return };
    let pool = &snapshot.pool;
    let expected = GiveawayInputExpected {
        revision: pool.revision,
        pool_id: match &pool.collection {
            GiveawaySnapshotPoolCollection::Active { pool_id, .. } => Some(*pool_id),
            GiveawaySnapshotPoolCollection::Stopped => None,
        },
    };
    submit(
        s,
        GiveawayInput {
            operation_id: uuid::Uuid::new_v4(),
            expected,
            command,
        },
    );
}

/// Sends the uncertain command again with its own operation ID: the service returns its saved result if it ran.
fn retry(s: &mut State) {
    if s.giveaways.sending.is_some() {
        return;
    }
    if let Some(input) = s.giveaways.uncertain.clone() {
        submit(s, input);
    }
}

/// Starts collection with the typed keyword and bot accounts, validated before anything is sent.
pub fn start(s: &mut State) {
    let keyword = match s
        .giveaways
        .keyword
        .text
        .trim()
        .parse::<GiveawayInputCommandStartKeyword>()
    {
        Ok(keyword) => keyword,
        Err(_) => {
            s.giveaways.error =
                Some("Enter a keyword of 1 to 100 characters on one line, such as !join.".into());
            return;
        }
    };
    let mut bot_logins = Vec::new();
    for login in s
        .giveaways
        .bots
        .text
        .split([',', ' ', '\n'])
        .filter(|login| !login.is_empty())
    {
        match login
            .trim_start_matches('@')
            .to_lowercase()
            .parse::<GiveawayInputCommandStartBotLoginsItem>()
        {
            Ok(login) => bot_logins.push(login),
            Err(_) => {
                s.giveaways.error = Some(format!("\"{login}\" is not a Twitch username."));
                return;
            }
        }
    }
    command(
        s,
        GiveawayInputCommand::Start {
            keyword,
            bot_logins,
        },
    );
}

fn browse(s: &mut State) {
    if !s.giveaways.browsing() {
        s.giveaways.browsed = None;
        return;
    }
    let query = format!(
        "?page={}&historyPage={}",
        s.giveaways.entries_page.max(1),
        s.giveaways.history_page.max(1)
    );
    let Some(path) = path(s, &query) else { return };
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Giveaways(Purpose::Browse),
        method: Method::Get,
        path,
        body: None,
    }));
}

/// The stream changed giveaways: a browsed page is re-read so it stays live too, and a stopped pool fills the setup
/// form with the default keyword and the bots it kept from the last pool.
pub fn refresh_browsed(s: &mut State) {
    if s.giveaways.browsing() {
        browse(s);
    }
    prefill(s);
}

fn prefill(s: &mut State) {
    let Some(pool) = current(s).map(|snapshot| &snapshot.pool) else {
        return;
    };
    if !matches!(pool.collection, GiveawaySnapshotPoolCollection::Stopped)
        || s.giveaways.prefilled == Some(pool.revision)
    {
        return;
    }
    let revision = pool.revision;
    let bots = pool
        .bots
        .iter()
        .map(|bot| bot.login.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let page = &mut s.giveaways;
    page.prefilled = Some(revision);
    page.bots = TextEdit::new(bots);
    if page.keyword.text.trim().is_empty() {
        page.keyword = TextEdit::new(DEFAULT_KEYWORD);
    }
}

/// The app's poll hook: samples each shown snapshot's server time, and while the page shows a winner awaiting a
/// claim redraws the timer as each second turns over (and asks to be woken for the next).
pub fn tick(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let Ok(shown) = snapshot(s) else { return false };
    let timer = &s.giveaways.timer;
    let mut next = if timer.observed == shown.observed_at.as_str() {
        timer.clone()
    } else {
        ClaimTimer {
            observed: shown.observed_at.to_string(),
            seen_at: clock,
            now: clock,
        }
    };
    let waiting = shown.latest.as_ref().filter(|winner| {
        matches!(
            winner.outcome,
            GiveawaySnapshotLatestVariant0Outcome::Pending
        )
    });
    let changed = match waiting {
        Some(winner) if s.page == Page::Giveaways => {
            let before = timer.elapsed_ms(&shown.observed_at, winner);
            next.now = clock;
            let after = next.elapsed_ms(&shown.observed_at, winner);
            if let Some(ms) = after {
                tx.wake_after(Duration::from_millis((1000 - ms % 1000).unsigned_abs()));
            }
            before.map(|ms| ms / 1000) != after.map(|ms| ms / 1000)
        }
        _ => false,
    };
    s.giveaways.timer = next;
    changed
}

fn go_entries(s: &mut State, page: u64) {
    s.giveaways.entries_page = page;
    browse(s);
}

fn go_history(s: &mut State, page: u64) {
    s.giveaways.history_page = page;
    browse(s);
}

/// Whether a failed command is known not to have run; anything else may have been saved, so it stays retryable.
fn settled(error: &ServiceError) -> bool {
    match error {
        ServiceError::Refused(failure) => matches!(
            failure.code,
            LedgerFailureCode::InvalidInput | LedgerFailureCode::GiveawayConflict
        ),
        ServiceError::Local(_) => true,
        ServiceError::Unreachable(_) | ServiceError::Protocol(_) => false,
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<serde_json::Value, ServiceError>) {
    let page = &mut s.giveaways;
    match purpose {
        Purpose::Browse => match result.and_then(|value| {
            serde_json::from_value(value).map_err(|error| ServiceError::Protocol(error.to_string()))
        }) {
            Ok(snapshot) => page.browsed = Some(snapshot),
            Err(error) => page.error = Some(error.message()),
        },
        Purpose::Command(operation) => {
            let Some(input) = page
                .sending
                .take()
                .filter(|input| input.operation_id == operation)
            else {
                return;
            };
            match result {
                // The stream carries the saved result, announcements included.
                Ok(value) => {
                    if let Err(error) = serde_json::from_value::<GiveawayReceipt>(value) {
                        page.error = Some(ServiceError::Protocol(error.to_string()).message());
                    }
                }
                Err(error) => {
                    page.error = Some(error.message());
                    if !settled(&error) {
                        page.uncertain = Some(input);
                    }
                }
            }
        }
    }
}

fn status_label(status: &GiveawaySnapshotEntriesItemStatus) -> &'static str {
    match status {
        GiveawaySnapshotEntriesItemStatus::Eligible => "Eligible",
        GiveawaySnapshotEntriesItemStatus::Winner => "Previous winner",
        GiveawaySnapshotEntriesItemStatus::Banned => "Excluded: banned",
        GiveawaySnapshotEntriesItemStatus::ReentryRequired => "New keyword entry needed",
        GiveawaySnapshotEntriesItemStatus::Bot => "Excluded: bot",
        GiveawaySnapshotEntriesItemStatus::Unverified => "Eligibility unavailable",
    }
}

fn history_outcome(outcome: &GiveawaySnapshotHistoryItemOutcome) -> (&'static str, Color) {
    let r = theme::rose();
    match outcome {
        GiveawaySnapshotHistoryItemOutcome::Pending => ("Awaiting chat", r.gold),
        GiveawaySnapshotHistoryItemOutcome::Claimed { .. } => ("Claimed", r.foam),
        GiveawaySnapshotHistoryItemOutcome::Rerolled { .. } => ("Rerolled", r.subtle),
        GiveawaySnapshotHistoryItemOutcome::Reset { .. } => ("Keyword reset", r.subtle),
        GiveawaySnapshotHistoryItemOutcome::Disqualified { .. } => ("Disqualified", r.love),
    }
}

fn live(collector: &GiveawaySnapshotCollector) -> bool {
    matches!(
        collector,
        GiveawaySnapshotCollector::Variant0 {
            kind: GiveawaySnapshotCollectorVariant0Kind::Live
        }
    )
}

fn collector_badge(k: &Kit, collector: &GiveawaySnapshotCollector) -> El {
    let r = theme::rose();
    match collector {
        GiveawaySnapshotCollector::Variant0 {
            kind: GiveawaySnapshotCollectorVariant0Kind::Live,
        } => ui::badge(k, "Collecting entries", r.foam),
        GiveawaySnapshotCollector::Variant0 {
            kind: GiveawaySnapshotCollectorVariant0Kind::Connecting,
        } => ui::badge(k, "Connecting", r.gold),
        _ => ui::badge(k, "Collection interrupted", r.love),
    }
}

/// Wrapped copy in the warning tone: something needs attention but nothing failed.
fn warning(k: &Kit, key: &'static str, copy: impl Into<String>) -> El {
    text(copy.into())
        .key(key)
        .wrap()
        .w_full()
        .font(k.ty.ui)
        .color(theme::rose().gold)
}

fn large(k: &Kit, size: f32) -> TextStyle {
    TextStyle {
        size,
        ..k.ty.body_medium
    }
}

fn action<F: Fn(&mut Shell) + 'static>(
    k: &Kit,
    key: &'static str,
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
        .key(key)
}

fn setup(s: &State, k: &Kit, blocked: bool) -> El {
    ui::panel(k)
        .key("giveaway-setup")
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&icons::GIFT, 16.0).color(theme::rose().rose))
                .child(ui::section(k, "Open giveaway entries")),
        )
        .child(ui::labelled(
            k,
            "Entry keyword",
            TextInput::new(&s.giveaways.keyword)
                .label("Entry keyword")
                .placeholder(DEFAULT_KEYWORD)
                .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut s.giveaways.keyword })
                .on_submit(|s: &mut Shell, _| { let s = s.stream_mut(); start(s) })
                .build(k)
                .key("keyword"),
        ))
        .child(ui::labelled(
            k,
            "Bot usernames to exclude",
            TextInput::new(&s.giveaways.bots)
                .label("Bot usernames to exclude")
                .placeholder("nightbot, streamelements")
                .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut s.giveaways.bots })
                .build(k)
                .key("bots"),
        ))
        .child(ui::caption(
            k,
            "Separate up to 50 bot usernames with commas; the last pool's bots are filled in. The broadcaster and permanently banned viewers are excluded. Moderators can enter; timeouts alone do not disqualify.",
        ).wrap().w_full())
        .child(action(
            k,
            "start-giveaway",
            "Set keyword",
            ButtonVariant::Contrast,
            blocked,
            |s: &mut Shell| start(s.stream_mut()),
        ))
}

fn active(snapshot: &GiveawaySnapshot, keyword: &str, k: &Kit, blocked: bool) -> El {
    let pending = snapshot.latest.as_ref().is_some_and(|winner| {
        matches!(
            winner.outcome,
            GiveawaySnapshotLatestVariant0Outcome::Pending
        )
    });
    let capacity = matches!(
        snapshot.pool.moderation,
        GiveawaySnapshotPoolModeration::CapacityExceeded
    );
    let collecting = live(&snapshot.collector);
    let roll_disabled = blocked || !collecting || capacity || snapshot.eligible_count == 0;
    // One pending winner at a time: while they have not claimed, Reroll replaces them; otherwise Draw awards the next.
    let roll = if pending {
        action(
            k,
            "reroll",
            "Reroll winner",
            ButtonVariant::Contrast,
            roll_disabled,
            |s| {
                let s = s.stream_mut();
                command(s, GiveawayInputCommand::Reroll)
            },
        )
    } else {
        action(
            k,
            "draw",
            "Draw winner",
            ButtonVariant::Contrast,
            roll_disabled,
            |s| {
                let s = s.stream_mut();
                command(s, GiveawayInputCommand::Draw)
            },
        )
    };
    let mut panel = ui::panel(k)
        .key("giveaway-active")
        .child(
            ui::item(
                col()
                    .gap(4.0)
                    .child(ui::caption(k, "Entry keyword"))
                    .child(
                        text(keyword)
                            .key("giveaway-keyword")
                            .wrap()
                            .w_full()
                            .font(large(k, 20.0))
                            .color(k.c.text_base),
                    ),
                collector_badge(k, &snapshot.collector),
            ),
        )
        .child(ui::paragraph(
            k,
            "One entry per viewer, equal odds. Entries stay open through every roll until you reset the keyword.",
        ))
        .child(
            row().gap(8.0).child(roll).child(action(
                k,
                "reset",
                "Reset keyword",
                ButtonVariant::Outline,
                blocked,
                |s| { let s = s.stream_mut(); command(s, GiveawayInputCommand::Reset) },
            )),
        )
        .child(
            ui::caption(
                k,
                "Reset stops collection and clears entries and winner exclusions. Draw history is kept.",
            )
            .wrap()
            .w_full(),
        );
    if !snapshot.pool.bots.is_empty() {
        let bots = snapshot
            .pool
            .bots
            .iter()
            .map(|bot| bot.login.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        panel = panel.child(
            ui::caption(k, format!("Excluded bots: {bots}"))
                .key("giveaway-bots")
                .wrap()
                .w_full(),
        );
    }
    if !collecting {
        let reason = match &snapshot.collector {
            GiveawaySnapshotCollector::Unavailable { message, .. } => message.clone(),
            GiveawaySnapshotCollector::Variant0 { .. } => {
                "Waiting for Twitch to confirm the owner connection.".into()
            }
        };
        panel = panel
            .child(warning(k, "giveaway-collector", reason))
            .child(action(
                k,
                "reconnect",
                "Resume collection",
                ButtonVariant::Outline,
                blocked,
                |s| {
                    let s = s.stream_mut();
                    command(s, GiveawayInputCommand::Reconnect)
                },
            ));
    }
    panel
}

/// The selected winner, the claim timer and their chat since the draw.
fn winner(s: &State, snapshot: &GiveawaySnapshot, k: &Kit) -> El {
    let r = theme::rose();
    let Some(draw) = &snapshot.latest else {
        return ui::panel(k)
            .key("giveaway-winner")
            .child(ui::section(k, "Winner chat"))
            .child(ui::paragraph(
                k,
                "Draw a winner to follow their messages and start the claim timer.",
            ));
    };
    let (status, tone, explanation) = match &draw.outcome {
        GiveawaySnapshotLatestVariant0Outcome::Pending => (
            "Awaiting chat",
            r.gold,
            "Their next new message in this channel claims the prize. The timer has no deadline.",
        ),
        GiveawaySnapshotLatestVariant0Outcome::Claimed { .. } => (
            "Claimed",
            r.foam,
            "Claim confirmed from the winner's chat. You can draw the next prize.",
        ),
        GiveawaySnapshotLatestVariant0Outcome::Disqualified { .. } => (
            "Disqualified",
            r.love,
            "Banned after winning. This draw has ended; its result stays in history.",
        ),
        GiveawaySnapshotLatestVariant0Outcome::Rerolled { .. }
        | GiveawaySnapshotLatestVariant0Outcome::Reset { .. } => (
            "Ended",
            r.subtle,
            "This draw has ended. Its result stays in history.",
        ),
    };
    let mut messages = col().w_full().gap(8.0);
    if draw.messages.is_empty() {
        messages = messages.child(ui::caption(
            k,
            format!("Waiting for {} to chat…", draw.winner.name.as_str()),
        ));
    }
    for message in &draw.messages {
        messages = messages.child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(ui::caption(k, ui::clock(&message.at)))
                .child(
                    text(message.text.as_str())
                        .selectable(true)
                        .wrap()
                        .w_full()
                        .shrink()
                        .font(k.ty.ui)
                        .color(k.c.text_base),
                ),
        );
    }
    ui::panel(k)
        .key("giveaway-winner")
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&icons::GIFT, 16.0).color(r.rose))
                .child(ui::section(k, "Selected winner")),
        )
        .child(ui::item(
            col()
                .gap(4.0)
                .child(
                    text(draw.winner.name.as_str())
                        .key("giveaway-winner-name")
                        .wrap()
                        .w_full()
                        .font(large(k, 20.0))
                        .color(k.c.text_base),
                )
                .child(ui::caption(
                    k,
                    format!(
                        "{} eligible · equal odds · drawn {}",
                        draw.candidate_count,
                        ui::clock(&draw.drawn_at)
                    ),
                )),
            ui::badge(k, status, tone),
        ))
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon(&icons::CLOCK, 18.0).color(k.c.text_muted))
                .child(
                    text(s.giveaways.timer.label(&snapshot.observed_at, draw))
                        .key("giveaway-timer")
                        .font(large(k, 30.0).features("'tnum' 1"))
                        .color(tone),
                ),
        )
        .child(ui::caption(k, explanation).wrap().w_full())
        .child(ui::divider(k))
        .child(messages)
}

fn entries(snapshot: &GiveawaySnapshot, k: &Kit) -> El {
    let mut panel = ui::panel(k).key("giveaway-entries").child(ui::item(
        ui::section(k, &format!("Entries · {}", snapshot.entry_total)),
        ui::caption(
            k,
            format!(
                "{} eligible · {MAX_ENTRANTS} maximum",
                snapshot.eligible_count
            ),
        ),
    ));
    if snapshot.entries.is_empty() {
        let empty = match &snapshot.pool.collection {
            GiveawaySnapshotPoolCollection::Active { keyword, .. } => {
                format!("Waiting for viewers to send {}.", keyword.as_str())
            }
            GiveawaySnapshotPoolCollection::Stopped => {
                "Set a keyword to start collecting entries.".into()
            }
        };
        panel = panel.child(ui::paragraph(k, &empty));
    }
    for entry in &snapshot.entries {
        panel = panel.child(ui::field(
            k,
            entry.name.as_str(),
            format!(
                "{} · {}",
                status_label(&entry.status),
                ui::clock(&entry.entered_at)
            ),
        ));
    }
    panel.child(ui::pager(
        k,
        "entries-pager",
        snapshot.page.get(),
        snapshot
            .entry_total
            .unsigned_abs()
            .div_ceil(ENTRIES_PER_PAGE),
        go_entries,
    ))
}

fn history(snapshot: &GiveawaySnapshot, k: &Kit) -> El {
    let mut panel = ui::panel(k).key("giveaway-history").child(ui::section(
        k,
        &format!("Winner history · {}", snapshot.draw_total),
    ));
    if snapshot.history.is_empty() {
        panel = panel.child(ui::paragraph(k, "Saved winners will appear here."));
    }
    for draw in &snapshot.history {
        let (outcome, tone) = history_outcome(&draw.outcome);
        let entrants = match draw.candidate_count.get() {
            1 => "1 entrant".to_string(),
            count => format!("{count} entrants"),
        };
        panel = panel.child(ui::item(
            ui::titled(
                k,
                draw.winner.name.as_str(),
                format!(
                    "{} · {entrants} · drawn {}",
                    draw.keyword.as_str(),
                    ui::moment(&draw.drawn_at)
                ),
            ),
            ui::badge(k, outcome, tone),
        ));
    }
    panel.child(ui::pager(
        k,
        "history-pager",
        snapshot.history_page.get(),
        snapshot
            .draw_total
            .unsigned_abs()
            .div_ceil(HISTORY_PER_PAGE),
        go_history,
    ))
}

fn effect_label(effect: &GiveawayReceiptEffect) -> &'static str {
    match effect {
        GiveawayReceiptEffect::Started { .. } => "Keyword opened",
        GiveawayReceiptEffect::Reset => "Keyword reset",
        GiveawayReceiptEffect::Drawn { .. } => "Winner drawn",
        GiveawayReceiptEffect::Reconnected { .. } => "Collection resumed",
    }
}

/// How an announcement went, or `None` when the command announces nothing.
fn delivery(announcement: &GiveawayReceiptAnnouncement) -> Option<(String, bool)> {
    match announcement {
        GiveawayReceiptAnnouncement::Variant0 {
            kind: GiveawayReceiptAnnouncementVariant0Kind::None,
        } => None,
        GiveawayReceiptAnnouncement::Variant0 { .. } => {
            Some(("Delivery not confirmed yet.".into(), false))
        }
        GiveawayReceiptAnnouncement::Sent { .. } => Some(("Sent".into(), true)),
        GiveawayReceiptAnnouncement::Variant2 { message, .. } => {
            Some((message.as_str().to_string(), false))
        }
    }
}

/// The owner account's chat announcements for recent commands; failed or uncertain ones are never resent.
fn announcements(snapshot: &GiveawaySnapshot, k: &Kit) -> Option<El> {
    let rows = snapshot
        .announcements
        .iter()
        .filter_map(|receipt| delivery(&receipt.announcement).map(|status| (receipt, status)))
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return None;
    }
    let unconfirmed = rows.iter().filter(|(_, (_, sent))| !sent).count();
    let r = theme::rose();
    let mut panel = ui::panel(k).key("giveaway-announcements").child(ui::item(
        ui::section(k, "Owner-account announcements"),
        ui::caption(k, format!("{unconfirmed} unconfirmed")),
    ));
    for (receipt, (status, sent)) in rows {
        panel = panel.child(ui::item(
            ui::titled(k, effect_label(&receipt.effect), ui::clock(&receipt.at)),
            text(status)
                .wrap()
                .font(k.ty.small)
                .color(if sent { k.c.text_muted } else { r.gold }),
        ));
    }
    Some(panel)
}

pub fn view(s: &State, k: &Kit) -> El {
    let blocked = s.giveaways.blocked();
    let mut page = col().w_full().gap(16.0);
    let snapshot = match snapshot(s) {
        Ok(snapshot) => snapshot,
        Err(message) => return page.child(ui::paragraph(k, message)),
    };
    if s.giveaways.uncertain.is_some() {
        let sending = s.giveaways.sending.is_some();
        page = page.child(
            ui::panel(k).key("giveaway-uncertain").child(ui::item(
                ui::line(
                    k,
                    "giveaway-uncertain-copy",
                    "An action still needs its saved result checked. Checking sends it again with the same operation ID, so it runs at most once.",
                ),
                action(
                    k,
                    "retry-giveaway",
                    if sending { "Checking…" } else { "Check saved action" },
                    ButtonVariant::Outline,
                    sending,
                    |s: &mut Shell| retry(s.stream_mut()),
                ),
            )),
        );
    }
    if let Some(error) = &s.giveaways.error {
        page = page.child(ui::error_text(k, "giveaway-error", error));
    }
    let mut main = col().gap(16.0).child(match &snapshot.pool.collection {
        GiveawaySnapshotPoolCollection::Stopped => setup(s, k, blocked),
        GiveawaySnapshotPoolCollection::Active { keyword, .. } => {
            active(snapshot, keyword, k, blocked)
        }
    });
    if matches!(
        snapshot.pool.moderation,
        GiveawaySnapshotPoolModeration::CapacityExceeded
    ) {
        main = main.child(ui::error_text(
            k,
            "giveaway-capacity",
            "Ban tracking reached its capacity. Eligibility and claims are unavailable until an owner or moderator resets the keyword. Saved history is preserved.",
        ));
    }
    if let GiveawaySnapshotPoolCoverage::Gap { at, reason } = &snapshot.pool.coverage {
        main = main.child(warning(
            k,
            "giveaway-gap",
            format!(
                "Collection gap ({reason}) at {}. Missed entries, claims or bans cannot be replayed; draws record this gap.",
                ui::moment(at)
            ),
        ));
    }
    main = main.child(entries(snapshot, k));
    page = page
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_start()
                .child(main.grow(1.0))
                .child(col().w(360.0).child(winner(s, snapshot, k))),
        )
        .child(history(snapshot, k));
    if let Some(announcements) = announcements(snapshot, k) {
        page = page.child(announcements);
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scenes;
    use rune::{Env, Runtime};
    use stream_contract::LedgerFailure;

    fn home() -> State {
        let mut s = State::default();
        scenes::home(&mut s);
        s
    }

    fn scene(name: &str) -> State {
        let mut s = State::default();
        if let Some((_, build)) = scenes::SCENES.iter().find(|(scene, _)| *scene == name) {
            build(&mut s);
        }
        s
    }

    fn runtime(name: &str) -> Runtime<Shell> {
        let mut rt = Runtime::new(
            crate::testing::shell(scene(name)),
            crate::testing::shelled!(crate::app::view::view),
            (1280.0, 1600.0),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// Whether any text on screen contains `copy`.
    fn shows(rt: &Runtime<Shell>, copy: &str) -> bool {
        rt.elements()
            .into_iter()
            .any(|element| element.text.is_some_and(|text| text.contains(copy)))
    }

    fn last_call(s: &State) -> Option<&Call> {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => Some(call),
            _ => None,
        }
    }

    fn last_purpose(s: &State) -> Option<Purpose> {
        match last_call(s).map(|call| &call.purpose) {
            Some(AppPurpose::Giveaways(purpose)) => Some(purpose.clone()),
            _ => None,
        }
    }

    fn sent_kind(s: &State) -> Option<String> {
        last_call(s)
            .and_then(|call| call.body.as_ref())
            .and_then(|body| body["command"]["kind"].as_str())
            .map(str::to_string)
    }

    fn latest(s: &State) -> Option<GiveawaySnapshotLatestVariant0> {
        snapshot(s)
            .ok()
            .and_then(|snapshot| snapshot.latest.clone())
    }

    #[test]
    fn starts_with_a_validated_keyword_and_bot_list() {
        let mut s = home();
        s.giveaways.keyword = TextEdit::new("  ");
        start(&mut s);
        assert!(s.giveaways.error.is_some());
        assert!(s.commands.sent.is_empty());

        s.giveaways.keyword = TextEdit::new("!join");
        s.giveaways.bots = TextEdit::new("@Nightbot, streamelements");
        start(&mut s);
        let call = last_call(&s).expect("call");
        assert_eq!(call.method, Method::Post);
        assert_eq!(call.path, "/api/giveaways/1001/commands");
        let body = call.body.as_ref().expect("body");
        assert_eq!(body["command"]["kind"], "start");
        assert_eq!(body["command"]["keyword"], "!join");
        assert_eq!(
            body["command"]["botLogins"],
            serde_json::json!(["nightbot", "streamelements"])
        );
        assert_eq!(body["expected"]["poolId"], serde_json::Value::Null);
    }

    #[test]
    fn a_stopped_pool_fills_the_form_with_its_kept_bots_once() {
        let mut s = scene("giveaways-reset");
        assert_eq!(s.giveaways.keyword.text, "!join");
        assert_eq!(s.giveaways.bots.text, "nightbot, streamelements");
        // What was typed survives later changes to the same stopped pool.
        s.giveaways.bots.clear();
        refresh_browsed(&mut s);
        assert_eq!(s.giveaways.bots.text, "");
    }

    #[test]
    fn an_uncertain_command_blocks_others_until_retried_with_the_same_operation() {
        let mut s = home();
        command(&mut s, GiveawayInputCommand::Reset);
        let purpose = last_purpose(&s).expect("purpose");
        receive(
            &mut s,
            purpose.clone(),
            Err(ServiceError::Unreachable("connection reset".into())),
        );
        let uncertain = s.giveaways.uncertain.clone().expect("uncertain");
        assert_eq!(Purpose::Command(uncertain.operation_id), purpose);
        let before = s.commands.sent.len();
        command(&mut s, GiveawayInputCommand::Draw);
        assert_eq!(s.commands.sent.len(), before, "a new command waits");
        retry(&mut s);
        assert_eq!(last_purpose(&s), Some(purpose.clone()));
        // A refusal that proves nothing ran settles it; a server failure keeps it retryable.
        receive(
            &mut s,
            purpose.clone(),
            Err(ServiceError::Refused(LedgerFailure {
                code: LedgerFailureCode::GiveawayConflict,
                message: "Refresh the giveaway.".into(),
            })),
        );
        assert!(s.giveaways.uncertain.is_none());
        command(&mut s, GiveawayInputCommand::Draw);
        let purpose = last_purpose(&s).expect("purpose");
        receive(
            &mut s,
            purpose,
            Err(ServiceError::Refused(LedgerFailure {
                code: LedgerFailureCode::StorageUnavailable,
                message: "Storage failed.".into(),
            })),
        );
        assert!(s.giveaways.uncertain.is_some());
    }

    #[test]
    fn a_pending_winner_offers_reroll_and_a_claimed_one_offers_draw() {
        let mut rt = runtime("giveaways");
        assert!(rt.find("reroll").is_some());
        assert!(rt.find("draw").is_none());
        press(&mut rt, "reroll");
        assert_eq!(sent_kind(rt.state.stream()), Some("reroll".into()));

        let rt = runtime("giveaways-claimed");
        assert!(rt.find("draw").is_some());
        assert!(rt.find("reroll").is_none());
    }

    #[test]
    fn an_interrupted_collector_offers_resume_and_blocks_draws() {
        let mut rt = runtime("giveaways-interrupted");
        assert!(rt.find("giveaway-capacity").is_some());
        assert!(shows(&rt, "Excluded bots: nightbot, streamelements"));
        let before = rt.state.stream().commands.sent.len();
        press(&mut rt, "draw");
        assert_eq!(rt.state.stream().commands.sent.len(), before);
        press(&mut rt, "reconnect");
        assert_eq!(sent_kind(rt.state.stream()), Some("reconnect".into()));
    }

    #[test]
    fn the_claim_timer_counts_from_server_time_and_stops_at_the_claim() {
        let mut s = scene("giveaways");
        let observed = snapshot(&s)
            .map(|shown| shown.observed_at.to_string())
            .expect("shown");
        let draw = latest(&s).expect("winner");
        // Drawn 12:03:10.5, observed 12:04:15: 1:04 before any frame.
        assert_eq!(s.giveaways.timer.label(&observed, &draw), "1:04");
        let mut tx = Tx::default();
        assert!(
            !tick(&mut s, 10.0, &mut tx),
            "the first frame samples the server time"
        );
        assert!(!tick(&mut s, 10.2, &mut tx), "same second, no redraw");
        assert!(tick(&mut s, 10.6, &mut tx), "the second turned over");
        assert_eq!(s.giveaways.timer.label(&observed, &draw), "1:05");
        assert!(tick(&mut s, 70.0, &mut tx));
        assert_eq!(s.giveaways.timer.label(&observed, &draw), "2:04");
        // Elsewhere in the app nothing redraws.
        s.page = Page::Home;
        assert!(!tick(&mut s, 80.0, &mut tx));

        let s = scene("giveaways-claimed");
        let observed = snapshot(&s)
            .map(|shown| shown.observed_at.to_string())
            .expect("shown");
        let draw = latest(&s).expect("winner");
        let mut stopped = s.giveaways.timer.clone();
        stopped.now = 1000.0;
        assert_eq!(stopped.label(&observed, &draw), "0:42");
    }

    #[test]
    fn lists_every_announcement_and_entrants_in_history() {
        let rt = runtime("giveaways");
        assert!(rt.find("giveaway-announcements").is_some());
        assert!(shows(&rt, "3 entrants"));
        assert!(shows(&rt, "1 unconfirmed"));
        assert!(shows(&rt, "Twitch did not confirm the announcement."));
    }

    #[test]
    fn browses_later_pages_and_keeps_them_live() {
        let mut s = home();
        go_entries(&mut s, 2);
        assert_eq!(
            last_call(&s).map(|call| call.path.as_str()),
            Some("/api/giveaways/1001?page=2&historyPage=1")
        );
        let before = s.commands.sent.len();
        refresh_browsed(&mut s);
        assert_eq!(s.commands.sent.len(), before + 1);
        go_entries(&mut s, 1);
        assert!(s.giveaways.browsed.is_none());
    }
}
