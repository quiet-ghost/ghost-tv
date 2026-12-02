//! Home: the owner's Stream Manager for their own channel (`/api/stream` on this device's service, Twitch's public
//! Helix API with their own sign-in): live status, editable stream info, quick actions in modal dialogs, the latest
//! poll and prediction with live results, and the ad schedule. Hosting and a summary of the live workspace stay below.
//! Inside a joined workspace Home shows the host's stream status instead; nobody manages another person's channel.
//! Twitch writes are sent once and never retried: a failure says whether the action may still have happened.

use crate::StreamState;
use chrono::DateTime;
use ghost_kernel::Shell;
use rune::{Color, El, Icon, TextEdit, col, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, ControlSize, Dialog, Kit, SegmentedControl, Select,
    SelectAppearance, TextInput,
};
use serde_json::{Value, json};
use stream_contract::{
    CallsValue, GiveawaysValue, TwitchOverviewBroadcast, TwitchStreamAdSchedule,
    TwitchStreamBroadcast, TwitchStreamCategory, TwitchStreamInfo, TwitchStreamLabel,
    TwitchStreamPoll, TwitchStreamPollStatus, TwitchStreamPrediction,
    TwitchStreamPredictionOutcomesItemColor as OutcomeColor, TwitchStreamPredictionStatus,
    TwitchStreamReceipt, TwitchStreamSnapshot, TwitchStreamSnapshotAds as Ads,
    TwitchStreamSnapshotBroadcast as Broadcast, TwitchStreamSnapshotPoll as PollPart,
    TwitchStreamSnapshotPrediction as PredictionPart,
};

use crate::app::pages::{home_live, workspaces};
use crate::app::state::{Call, Command, Purpose as AppPurpose, State, StreamStatus, Target};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

const MAX_TITLE: usize = 140;
const MAX_TAGS: usize = 10;
const POLL_CHOICES: usize = 5;
const PREDICTION_OUTCOMES: usize = 10;
const POLL_LENGTHS: [(&str, u32); 5] = [
    ("30s", 30),
    ("1m", 60),
    ("2m", 120),
    ("5m", 300),
    ("10m", 600),
];
const PREDICTION_WINDOWS: [(&str, u32); 5] = [
    ("30s", 30),
    ("1m", 60),
    ("2m", 120),
    ("5m", 300),
    ("10m", 600),
];
const AD_LENGTHS: [(&str, u32); 6] = [
    ("30s", 30),
    ("60s", 60),
    ("90s", 90),
    ("2m", 120),
    ("2m 30s", 150),
    ("3m", 180),
];
/// Twitch's broadcast languages offered in the picker (ISO 639-1, or "other").
const LANGUAGES: [(&str, &str); 18] = [
    ("en", "English"),
    ("es", "Spanish"),
    ("pt", "Portuguese"),
    ("de", "German"),
    ("fr", "French"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("sv", "Swedish"),
    ("tr", "Turkish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
    ("other", "Other"),
];
/// Every label a broadcaster sets, in short forms of Twitch's names.
const LABELS: [(TwitchStreamLabel, &str); 6] = [
    (TwitchStreamLabel::Gambling, "Gambling"),
    (
        TwitchStreamLabel::ProfanityVulgarity,
        "Profanity or vulgarity",
    ),
    (
        TwitchStreamLabel::DrugsIntoxication,
        "Drugs or intoxication",
    ),
    (TwitchStreamLabel::ViolentGraphic, "Violent or graphic"),
    (TwitchStreamLabel::SexualThemes, "Sexual themes"),
    (
        TwitchStreamLabel::DebatedSocialIssuesAndPolitics,
        "Politics and social issues",
    ),
];

/// A quick action's dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modal {
    Poll,
    Prediction,
    Ad,
    Raid,
    Shoutout,
    Marker,
    Clip,
}

impl Modal {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Modal::Poll => "Poll",
            Modal::Prediction => "Prediction",
            Modal::Ad => "Run ad",
            Modal::Raid => "Raid",
            Modal::Shoutout => "Shoutout",
            Modal::Marker => "Marker",
            Modal::Clip => "Clip",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Modal::Poll => "poll",
            Modal::Prediction => "prediction",
            Modal::Ad => "ad",
            Modal::Raid => "raid",
            Modal::Shoutout => "shoutout",
            Modal::Marker => "marker",
            Modal::Clip => "clip",
        }
    }

    pub(crate) fn icon(self) -> &'static Icon {
        match self {
            Modal::Poll => &icons::POLL,
            Modal::Prediction => &icons::TROPHY,
            Modal::Ad => &icons::TV,
            Modal::Raid => &icons::ROCKET,
            Modal::Shoutout => &icons::MEGAPHONE,
            Modal::Marker => &icons::BOOKMARK,
            Modal::Clip => &icons::SCISSORS,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Modal::Poll => "Start a poll",
            Modal::Prediction => "Start a prediction",
            Modal::Ad => "Run an ad break",
            Modal::Raid => "Raid a channel",
            Modal::Shoutout => "Shout out a channel",
            Modal::Marker => "Add a stream marker",
            Modal::Clip => "Create a clip",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Modal::Poll => "Viewers vote from chat; results update on Home.",
            Modal::Prediction => "Viewers bet channel points; lock it, then pick the winner.",
            Modal::Ad => "Twitch runs the break now and reschedules the next one.",
            Modal::Raid => "Twitch sends your viewers in about 90 seconds.",
            Modal::Shoutout => "Twitch shows the channel to your viewers in chat.",
            Modal::Marker => "Marks this moment of the broadcast for highlights.",
            Modal::Clip => "Clips the last moments of your broadcast.",
        }
    }

    fn submit(self) -> &'static str {
        match self {
            Modal::Poll => "Start poll",
            Modal::Prediction => "Start prediction",
            Modal::Ad => "Run ad",
            Modal::Raid => "Start raid",
            Modal::Shoutout => "Send shoutout",
            Modal::Marker => "Add marker",
            Modal::Clip => "Create clip",
        }
    }

    /// The permission its command needs (`TwitchStream.scope` on the service).
    fn scope(self) -> &'static str {
        match self {
            Modal::Poll => "channel:manage:polls",
            Modal::Prediction => "channel:manage:predictions",
            Modal::Ad => "channel:edit:commercial",
            Modal::Raid => "channel:manage:raids",
            Modal::Shoutout => "moderator:manage:shoutouts",
            Modal::Marker => "channel:manage:broadcast",
            Modal::Clip => "clips:edit",
        }
    }

    fn feature(self) -> &'static str {
        match self {
            Modal::Poll => "polls",
            Modal::Prediction => "predictions",
            Modal::Ad => "running ads",
            Modal::Raid => "raids",
            Modal::Shoutout => "shoutouts",
            Modal::Marker => "stream info editing and markers",
            Modal::Clip => "clips",
        }
    }

    /// Whether Twitch accepts it only while the channel is live.
    fn needs_live(self) -> bool {
        matches!(
            self,
            Modal::Ad | Modal::Shoutout | Modal::Marker | Modal::Clip
        )
    }
}

/// What a write was for: the result closes its dialog, or refreshes the card it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Save,
    Modal(Modal),
    Card,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A one-off read of the stream manager (Refresh, or after an action); live updates arrive through
    /// `home_live`.
    Snapshot,
    /// Category search results for `query`.
    Categories(String),
    Act(Action),
}

/// The stream info form's values, compared with what the form was last loaded from to know whether it was edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InfoValues {
    title: String,
    category: Option<(String, String)>,
    tags: String,
    language: String,
    labels: Vec<TwitchStreamLabel>,
    branded: bool,
}

impl InfoValues {
    fn from_info(info: &TwitchStreamInfo) -> Self {
        Self {
            title: info.title.to_string(),
            category: info
                .category
                .as_ref()
                .map(|category| (category.id.to_string(), category.name.to_string())),
            tags: info
                .tags
                .iter()
                .map(|tag| tag.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            language: info.language.to_string(),
            labels: info.labels.clone(),
            branded: info.branded_content,
        }
    }
}

/// The editable stream info: what is typed, and what Twitch had when it was loaded.
#[derive(Default)]
pub struct InfoForm {
    pub title: TextEdit,
    pub category: Option<(String, String)>,
    pub tags: TextEdit,
    pub language: String,
    pub labels: Vec<TwitchStreamLabel>,
    pub branded: bool,
    pub language_open: bool,
    loaded: Option<InfoValues>,
}

impl InfoForm {
    fn values(&self) -> InfoValues {
        InfoValues {
            title: self.title.text.clone(),
            category: self.category.clone(),
            tags: self.tags.text.clone(),
            language: self.language.clone(),
            labels: self.labels.clone(),
            branded: self.branded,
        }
    }

    fn load(&mut self, values: InfoValues) {
        self.title = TextEdit::new(values.title.clone());
        self.category = values.category.clone();
        self.tags = TextEdit::new(values.tags.clone());
        self.language = values.language.clone();
        self.labels = values.labels.clone();
        self.branded = values.branded;
        self.loaded = Some(values);
    }

    /// Edited since it was loaded from Twitch.
    pub fn edited(&self) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|loaded| *loaded != self.values())
    }
}

/// The quick actions' fields, kept between openings until an action succeeds.
pub struct Forms {
    pub poll_title: TextEdit,
    pub poll_choices: [TextEdit; POLL_CHOICES],
    pub poll_length: usize,
    pub prediction_title: TextEdit,
    pub prediction_outcomes: [TextEdit; PREDICTION_OUTCOMES],
    /// How many outcome fields show (2 to 10).
    pub prediction_count: usize,
    pub prediction_window: usize,
    pub ad_length: usize,
    pub raid: TextEdit,
    pub shoutout: TextEdit,
    pub marker: TextEdit,
}

impl Default for Forms {
    fn default() -> Self {
        Self {
            poll_title: TextEdit::default(),
            poll_choices: Default::default(),
            poll_length: 1,
            prediction_title: TextEdit::default(),
            prediction_outcomes: Default::default(),
            prediction_count: 2,
            prediction_window: 2,
            ad_length: 2,
            raid: TextEdit::default(),
            shoutout: TextEdit::default(),
            marker: TextEdit::default(),
        }
    }
}

#[derive(Default)]
pub struct HomePage {
    pub snapshot: Option<Result<TwitchStreamSnapshot, String>>,
    /// The live updates dropped while a snapshot shows; it may be out of date until they reconnect by themselves.
    pub interrupted: Option<String>,
    /// A write is waiting for Twitch; every action is off until it answers.
    pub busy: bool,
    /// The last action's failure.
    pub error: Option<String>,
    /// The last action's confirmation.
    pub receipt: Option<TwitchStreamReceipt>,
    pub info: InfoForm,
    pub category_query: TextEdit,
    pub categories: Option<Result<Vec<TwitchStreamCategory>, String>>,
    pub modal: Option<Modal>,
    pub forms: Forms,
    /// The Edit stream dialog is open.
    pub editing: bool,
    /// Customize mode: panels show their move/hide controls and hidden ones can be added back.
    pub customizing: bool,
    /// The saved layouts, the shown one as arranged on screen.
    pub layouts: super::home_layout::Layouts,
    /// A panel being dragged by its title bar.
    pub drag: Option<super::home_dashboard::PanelDrag>,
    /// Where the dashboard's panels and columns were laid out, for drop places.
    pub rects: super::home_dashboard::Rects,
    /// The menu open on the toolbar or a panel's title bar.
    pub menu: Option<super::home_dashboard::HomeMenu>,
    /// The layouts' or quick actions' open dialog.
    pub dialog: Option<super::home_dashboard::HomeDialog>,
    /// The layout name typed in its dialog, and why it was refused.
    pub layout_name: TextEdit,
    pub name_error: Option<String>,
    /// The column divider under the pointer, or being dragged.
    pub divider: super::home_dashboard::Divider,
    /// The columns stack on a narrow window, so there is no divider.
    pub stacked: bool,
    /// The quick-action strip's buttons in order.
    pub quick: super::home_quick::QuickActions,
    /// A quick action being dragged in Customize mode.
    pub action_drag: Option<super::home_quick::ActionDrag>,
    /// Where each quick action was laid out, for drop places.
    pub chips: Vec<(super::home_quick::QuickAction, [f32; 4])>,
    /// The wait slow mode turns on with.
    pub slow_wait: super::home_quick::SlowWait,
    /// The Stream preview panel's requested frames, newest last; see `panel_preview::refresh`.
    pub previews: Vec<String>,
    /// The Chat panel's height, dragged at its bottom edge.
    pub chat_height: super::home_dashboard::ChatHeight,
    /// The page's laid-out height, which the Chat panel stays within; `None` until measured.
    pub viewport: Option<f32>,
}

fn call(purpose: Purpose, method: Method, path: String, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Home(purpose),
        method,
        path,
        body,
    }
}

/// Reads the stream manager on this device's own channel once. It stays current through the live updates
/// (`home_live`), so nothing polls it.
pub fn load(s: &mut State) {
    if s.target != Target::Local {
        return;
    }
    s.commands.send(Command::Call(call(
        Purpose::Snapshot,
        Method::Get,
        "/api/stream".into(),
        None,
    )));
}

/// Home opened: read the stream manager unless the live updates already show it.
pub fn opened(s: &mut State) {
    if !matches!(s.home.snapshot, Some(Ok(_))) {
        load(s);
    }
}

/// Re-reads the stream manager and the overview the workspace summary shows.
pub(crate) fn refresh(s: &mut State) {
    load(s);
    s.load_overview();
}

/// Sends one command to Twitch through the service; nothing else is sent until it answers.
fn act(s: &mut State, action: Action, command: Value) {
    if s.home.busy {
        return;
    }
    s.home.busy = true;
    s.home.error = None;
    s.home.receipt = None;
    s.commands.send(Command::Call(call(
        Purpose::Act(action),
        Method::Post,
        "/api/stream/actions".into(),
        Some(command),
    )));
}

fn search(s: &mut State) {
    let query = s.home.category_query.text.trim().to_string();
    if query.is_empty() {
        s.home.categories = None;
        return;
    }
    let path = format!("/api/stream/categories?query={}", ui::encode(&query));
    s.commands.send(Command::Call(call(
        Purpose::Categories(query),
        Method::Get,
        path,
        None,
    )));
}

pub(crate) fn open_modal(s: &mut State, modal: Modal) {
    s.home.modal = Some(modal);
    s.home.error = None;
}

/// Shows a snapshot. Typed edits are kept; an untouched form follows what Twitch has now.
pub fn show(s: &mut State, snapshot: TwitchStreamSnapshot) {
    let values = InfoValues::from_info(&snapshot.info);
    if !s.home.info.edited() && s.home.info.loaded.as_ref() != Some(&values) {
        s.home.info.load(values);
    }
    s.home.snapshot = Some(Ok(snapshot));
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Snapshot => match parse::<TwitchStreamSnapshot>(result) {
            Ok(snapshot) => home_live::present_read(s, snapshot),
            // A live snapshot already shown stays; the failed read is reported like a dropped update.
            Err(error) if matches!(s.home.snapshot, Some(Ok(_))) => {
                s.home.interrupted = Some(error.message())
            }
            Err(error) => s.home.snapshot = Some(Err(error.message())),
        },
        Purpose::Categories(query) => {
            // Results for a query since changed are dropped.
            if s.home.category_query.text.trim() == query {
                s.home.categories = Some(
                    parse::<stream_contract::TwitchStreamCategories>(result)
                        .map(|found| found.categories)
                        .map_err(|error| error.message()),
                );
            }
        }
        Purpose::Act(action) => {
            s.home.busy = false;
            match parse::<TwitchStreamReceipt>(result) {
                Ok(receipt) => {
                    match action {
                        Action::Save => {
                            s.home.editing = false;
                            // What was saved is what Twitch has now; the next read keeps the form in step.
                            let saved = s.home.info.values();
                            s.home.info.loaded = Some(saved);
                            s.home.categories = None;
                            s.home.category_query = TextEdit::default();
                        }
                        Action::Modal(modal) => {
                            s.home.modal = None;
                            reset(&mut s.home.forms, modal);
                        }
                        Action::Card => {}
                    }
                    s.home.receipt = Some(receipt);
                }
                // Twitch may have applied it; nothing is resent, and the next read shows what happened.
                Err(error) => s.home.error = Some(error.message()),
            }
            load(s);
        }
    }
}

/// Clears a dialog's fields after its action succeeded.
fn reset(forms: &mut Forms, modal: Modal) {
    match modal {
        Modal::Poll => {
            forms.poll_title = TextEdit::default();
            forms.poll_choices = Default::default();
        }
        Modal::Prediction => {
            forms.prediction_title = TextEdit::default();
            forms.prediction_outcomes = Default::default();
            forms.prediction_count = 2;
        }
        Modal::Raid => forms.raid = TextEdit::default(),
        Modal::Shoutout => forms.shoutout = TextEdit::default(),
        Modal::Marker => forms.marker = TextEdit::default(),
        Modal::Ad | Modal::Clip => {}
    }
}

/// The typed tags: separated by commas or spaces, each letters and digits only, at most ten.
fn tags(typed: &str) -> Result<Vec<String>, String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in typed
        .split([',', ' '])
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
    {
        if tag.chars().count() > 25 || !tag.chars().all(char::is_alphanumeric) {
            return Err(format!(
                "The tag \"{tag}\" is not allowed: Twitch tags are up to 25 letters or digits, without spaces or symbols. Nothing was saved."
            ));
        }
        if !tags.iter().any(|known| known.eq_ignore_ascii_case(tag)) {
            tags.push(tag.to_string());
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(format!(
            "Twitch allows up to {MAX_TAGS} tags; remove {}. Nothing was saved.",
            tags.len() - MAX_TAGS
        ));
    }
    Ok(tags)
}

/// The stream info form as a Modify Channel Information command.
fn info_command(form: &InfoForm) -> Result<Value, String> {
    let title = form.title.text.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return Err(format!(
            "Enter a title of 1 to {MAX_TITLE} characters. Nothing was saved."
        ));
    }
    let labels: Vec<String> = LABELS
        .iter()
        .filter(|(label, _)| form.labels.contains(label))
        .map(|(label, _)| label.to_string())
        .collect();
    Ok(json!({
        "kind": "update",
        "title": title,
        "categoryId": form.category.as_ref().map(|(id, _)| id),
        "tags": tags(&form.tags.text)?,
        "language": form.language,
        "labels": labels,
        "brandedContent": form.branded,
    }))
}

/// The filled-in fields of a list, trimmed.
fn filled(fields: &[TextEdit]) -> Vec<String> {
    fields
        .iter()
        .map(|field| field.text.trim().to_string())
        .filter(|text| !text.is_empty())
        .collect()
}

fn poll_command(forms: &Forms) -> Result<Value, String> {
    let title = forms.poll_title.text.trim();
    if title.is_empty() || title.chars().count() > 60 {
        return Err("Enter a question of 1 to 60 characters. The poll was not started.".into());
    }
    let choices = filled(&forms.poll_choices);
    if choices.len() < 2 || choices.iter().any(|choice| choice.chars().count() > 25) {
        return Err(
            "Enter 2 to 5 choices of up to 25 characters each. The poll was not started.".into(),
        );
    }
    let seconds = POLL_LENGTHS.get(forms.poll_length).map_or(60, |(_, s)| *s);
    Ok(json!({ "kind": "poll", "title": title, "choices": choices, "durationSeconds": seconds }))
}

fn prediction_command(forms: &Forms) -> Result<Value, String> {
    let title = forms.prediction_title.text.trim();
    if title.is_empty() || title.chars().count() > 45 {
        return Err(
            "Enter a question of 1 to 45 characters. The prediction was not started.".into(),
        );
    }
    let shown = forms
        .prediction_outcomes
        .get(..forms.prediction_count)
        .unwrap_or(&forms.prediction_outcomes);
    let outcomes = filled(shown);
    if outcomes.len() < 2 || outcomes.iter().any(|outcome| outcome.chars().count() > 25) {
        return Err(
            "Enter 2 to 10 outcomes of up to 25 characters each. The prediction was not started."
                .into(),
        );
    }
    let seconds = PREDICTION_WINDOWS
        .get(forms.prediction_window)
        .map_or(120, |(_, s)| *s);
    Ok(
        json!({ "kind": "prediction", "title": title, "outcomes": outcomes, "windowSeconds": seconds }),
    )
}

/// A Twitch login from what was typed: `@name`, `name` or a channel link.
fn login(typed: &str) -> Result<String, String> {
    let trimmed = typed.trim().trim_end_matches('/');
    let name = trimmed
        .rsplit_once("twitch.tv/")
        .map_or(trimmed, |(_, name)| name)
        .trim_start_matches('@');
    if name.is_empty()
        || name.len() > 25
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(
            "Enter a Twitch channel name: letters, digits and underscores. Nothing was sent."
                .into(),
        );
    }
    Ok(name.to_lowercase())
}

/// The command a dialog sends, or why its form cannot be sent.
fn modal_command(forms: &Forms, modal: Modal) -> Result<Value, String> {
    match modal {
        Modal::Poll => poll_command(forms),
        Modal::Prediction => prediction_command(forms),
        Modal::Ad => {
            let seconds = AD_LENGTHS.get(forms.ad_length).map_or(90, |(_, s)| *s);
            Ok(json!({ "kind": "commercial", "lengthSeconds": seconds }))
        }
        Modal::Raid => {
            login(&forms.raid.text).map(|login| json!({ "kind": "raid", "login": login }))
        }
        Modal::Shoutout => {
            login(&forms.shoutout.text).map(|login| json!({ "kind": "shoutout", "login": login }))
        }
        Modal::Marker => {
            let description = forms.marker.text.trim();
            if description.chars().count() > 140 {
                return Err("Keep the description to 140 characters. No marker was added.".into());
            }
            Ok(json!({ "kind": "marker", "description": description }))
        }
        Modal::Clip => Ok(json!({ "kind": "clip" })),
    }
}

fn submit(s: &mut State, modal: Modal) {
    match modal_command(&s.home.forms, modal) {
        Ok(command) => act(s, Action::Modal(modal), command),
        Err(message) => s.home.error = Some(message),
    }
}

/// `1h 05m`, `12m`, `45s`.
pub(crate) fn span(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match (seconds / 3600, (seconds % 3600) / 60, seconds % 60) {
        (0, 0, _) => format!("{seconds}s"),
        (0, minutes, 0) => format!("{minutes}m"),
        // Short spans keep their seconds: a 90-second ad break is not "1m".
        (0, minutes, rest) if minutes < 10 => format!("{minutes}m {rest}s"),
        (0, minutes, _) => format!("{minutes}m"),
        (hours, minutes, _) => format!("{hours}h {minutes:02}m"),
    }
}

/// `5,120`.
pub(crate) fn grouped(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0 { format!("-{out}") } else { out }
}

/// Seconds from `from` to `to` (RFC 3339), if both parse.
pub(crate) fn between(from: &str, to: &str) -> Option<i64> {
    let from = DateTime::parse_from_rfc3339(from).ok()?;
    let to = DateTime::parse_from_rfc3339(to).ok()?;
    Some((to - from).num_seconds())
}

pub(crate) fn missing(snapshot: &TwitchStreamSnapshot, scope: &str) -> bool {
    snapshot.missing_scopes.iter().any(|known| known == scope)
}

pub(crate) fn live(snapshot: &TwitchStreamSnapshot) -> Option<bool> {
    match &snapshot.broadcast {
        Broadcast::Ready {
            value: TwitchStreamBroadcast::Live { .. },
        } => Some(true),
        Broadcast::Ready {
            value: TwitchStreamBroadcast::Offline,
        } => Some(false),
        Broadcast::Unavailable { .. } => None,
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
        .control_size(ControlSize::Regular)
        .disabled(disabled)
        .on_press(f)
        .build(k)
}

/// A dot in `tone` before `label`.
pub(crate) fn status(k: &Kit, label: String, tone: Color) -> El {
    row()
        .gap(6.0)
        .center_y()
        .px(10.0)
        .py(4.0)
        .radius(999.0)
        .fill(k.alpha(tone, 0.14))
        .child(row().w(8.0).h(8.0).radius(4.0).fill(tone))
        .child(
            text(label)
                .key("stream-live")
                .font(k.ty.small_medium)
                .color(tone),
        )
}

pub(crate) fn language_name(code: &str) -> String {
    LANGUAGES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or_else(|| code.to_string(), |(_, name)| (*name).to_string())
}

/// Title, category with search, tags, language, labels and branded content; Save sends them all at once.
pub(crate) fn info_card(
    s: &State,
    k: &Kit,
    snapshot: &TwitchStreamSnapshot,
    layer: &mut Vec<El>,
) -> El {
    let page = &s.home;
    let form = &page.info;
    let can_edit = !missing(snapshot, "channel:manage:broadcast");
    let mut card =
        col()
            .w_full()
            .gap(12.0)
            .key("stream-info")
            .child(row().w_full().child(spacer()).child(ui::caption(
                k,
                format!("{}/{MAX_TITLE}", form.title.text.trim().chars().count()),
            )));
    card = card.child(ui::labelled(
        k,
        "Title",
        TextInput::new(&form.title)
            .width(None)
            .placeholder("What are you streaming?")
            .label("Stream title")
            .on_edit(|s: &mut Shell| {
                let s = s.stream_mut();
                &mut s.home.info.title
            })
            .build(k)
            .key("stream-info-title"),
    ));
    // Category: the current one, and Twitch's search to change it.
    let current = match &form.category {
        Some((_, name)) => row()
            .gap(8.0)
            .center_y()
            .child(ui::badge(k, name.clone(), theme::rose().iris).key("stream-info-category"))
            .child(
                Button::new("Clear")
                    .variant(ButtonVariant::GhostMuted)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.home.info.category = None
                    })
                    .build(k)
                    .key("category-clear"),
            ),
        None => row().child(ui::caption(k, "No category").key("stream-info-category")),
    };
    let mut category = col().w_full().gap(8.0).child(current).child(
        row()
            .w_full()
            .gap(8.0)
            .child(
                TextInput::new(&page.category_query)
                    .width(None)
                    .placeholder("Search Twitch categories")
                    .label("Search categories")
                    .leading_icon(&icons::SEARCH)
                    .on_edit(|s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut s.home.category_query
                    })
                    .on_submit(|s: &mut Shell, _| {
                        let s = s.stream_mut();
                        search(s)
                    })
                    .build(k)
                    .key("category-search")
                    .grow(1.0),
            )
            .child(
                button(
                    k,
                    "Search",
                    ButtonVariant::Outline,
                    false,
                    |s: &mut Shell| search(s.stream_mut()),
                )
                .key("category-find"),
            ),
    );
    match &page.categories {
        Some(Err(message)) => {
            category = category.child(ui::error_text(k, "category-error", message))
        }
        Some(Ok(found)) if found.is_empty() => {
            category = category.child(ui::caption(k, "No categories match."))
        }
        Some(Ok(found)) => {
            let mut results = row().w_full().gap(6.0).flex_wrap();
            for result in found.iter().take(12) {
                let (id, name) = (result.id.to_string(), result.name.to_string());
                let key = format!("category-{id}");
                results = results.child(
                    Button::new(name.clone())
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            s.home.info.category = Some((id.clone(), name.clone()));
                            s.home.categories = None;
                            s.home.category_query = TextEdit::default();
                        })
                        .build(k)
                        .key(key),
                );
            }
            category = category.child(results);
        }
        None => {}
    }
    card = card.child(ui::labelled(k, "Category", category));
    // Tags, then the broadcast language.
    let mut labels: Vec<String> = LANGUAGES
        .iter()
        .map(|(_, name)| (*name).to_string())
        .collect();
    let shown_language = language_name(&form.language);
    if !labels.contains(&shown_language) {
        labels.push(shown_language.clone());
    }
    let language = Select::new("stream-language", &labels)
        .label("Language")
        .appearance(SelectAppearance::Field)
        .width(180.0)
        .current(Some(shown_language.as_str()))
        .open(form.language_open)
        .on_toggle(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.info.language_open = !s.home.info.language_open
        })
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.info.language_open = false
        })
        .on_choose(|s: &mut Shell, value: &str, _| {
            let s = s.stream_mut();
            s.home.info.language_open = false;
            if let Some((code, _)) = LANGUAGES.iter().find(|(_, name)| *name == value) {
                s.home.info.language = (*code).to_string();
            }
        })
        .build(k, layer)
        .w(180.0);
    card = card
        .child(ui::labelled(
            k,
            "Tags (up to 10, comma-separated)",
            TextInput::new(&form.tags)
                .width(None)
                .placeholder("English, Slots")
                .label("Tags")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.home.info.tags
                })
                .build(k)
                .key("stream-info-tags"),
        ))
        .child(ui::labelled(k, "Language", language));
    // Content classification labels, as many per line as fit, and branded content.
    let mut grid = row().w_full().gap(8.0).flex_wrap();
    for (label, name) in LABELS {
        let on = form.labels.contains(&label);
        grid = grid.child(
            Checkbox::new(on)
                .label(name)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    let labels = &mut s.home.info.labels;
                    if on {
                        labels.retain(|known| *known != label);
                    } else {
                        labels.push(label);
                    }
                })
                .build(k)
                .key(format!("label-{label}"))
                .w(220.0),
        );
    }
    card = card
        .child(ui::labelled(k, "Content classification", grid))
        .child(
            Checkbox::new(form.branded)
                .label("Branded content")
                .description(
                    "The stream includes paid product placement, endorsement or sponsorship.",
                )
                .on_toggle(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.home.info.branded = !s.home.info.branded
                })
                .build(k)
                .key("stream-branded"),
        );
    let edited = form.edited();
    let mut footer = row().w_full().gap(8.0).center_y();
    if !can_edit {
        footer = footer.child(
            ui::caption(
                k,
                "Sign in again to grant stream info editing; Twitch did not allow it.",
            )
            .wrap()
            .grow(1.0),
        );
    } else if edited {
        footer = footer.child(ui::caption(k, "Unsaved changes").grow(1.0));
    } else {
        footer = footer.child(spacer());
    }
    footer = footer
        .child(
            button(k, "Revert", ButtonVariant::Ghost, !edited, |s| {
                let s = s.stream_mut();
                if let Some(Ok(snapshot)) = &s.home.snapshot {
                    let values = InfoValues::from_info(&snapshot.info);
                    s.home.info.load(values);
                }
            })
            .key("stream-revert"),
        )
        .child(
            button(
                k,
                "Save",
                ButtonVariant::Contrast,
                page.busy || !edited || !can_edit,
                |s| {
                    let s = s.stream_mut();
                    match info_command(&s.home.info) {
                        Ok(command) => act(s, Action::Save, command),
                        Err(message) => s.home.error = Some(message),
                    }
                },
            )
            .key("stream-save"),
        );
    card.child(ui::divider(k)).child(footer)
}

/// A result line: its label, count and share, over a bar in `tone`.
fn result_bar(k: &Kit, label: &str, detail: String, share: f32, tone: Color, winner: bool) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    text(if winner {
                        format!("✓ {label}")
                    } else {
                        label.to_string()
                    })
                    .font(if winner { k.ty.ui_medium } else { k.ty.ui })
                    .color(k.c.text_base)
                    .truncate()
                    .grow(1.0),
                )
                .child(ui::caption(k, detail)),
        )
        .child(
            row().w_full().h(6.0).radius(3.0).fill(k.c.layer_02).child(
                row()
                    .w_frac(share.clamp(0.0, 1.0))
                    .h_full()
                    .radius(3.0)
                    .fill(tone),
            ),
        )
}

fn share(part: i64, total: i64) -> f32 {
    if total <= 0 {
        0.0
    } else {
        part as f32 / total as f32
    }
}

fn poll_status(status: TwitchStreamPollStatus) -> (&'static str, Color) {
    let r = theme::rose();
    match status {
        TwitchStreamPollStatus::Active => ("Live", r.foam),
        TwitchStreamPollStatus::Completed => ("Ended", r.subtle),
        TwitchStreamPollStatus::Terminated => ("Ended early", r.subtle),
        TwitchStreamPollStatus::Archived => ("Hidden", r.muted),
        TwitchStreamPollStatus::Moderated | TwitchStreamPollStatus::Invalid => ("Removed", r.gold),
    }
}

fn card_head(k: &Kit, title: &str, badge: Option<(&str, Color)>) -> El {
    let mut head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(ui::section(k, title));
    if let Some((label, tone)) = badge {
        head = head.child(spacer()).child(ui::badge(k, label, tone));
    }
    head
}

pub(crate) fn poll_card(s: &State, k: &Kit, part: &PollPart, scopes: bool) -> El {
    let busy = s.home.busy;
    let card = col().w_full().gap(10.0).key("stream-poll");
    let poll: &TwitchStreamPoll = match part {
        PollPart::Unavailable { message } => {
            return card
                .child(card_head(k, "Poll", None))
                .child(ui::caption(k, message.as_str()).wrap().w_full());
        }
        PollPart::Ready { value: None } => {
            return card
                .child(card_head(k, "Poll", None))
                .child(ui::caption(k, "No poll yet."))
                .child(
                    button(
                        k,
                        "Start a poll",
                        ButtonVariant::Outline,
                        busy || !scopes,
                        |s| {
                            let s = s.stream_mut();
                            open_modal(s, Modal::Poll)
                        },
                    )
                    .key("poll-new"),
                );
        }
        PollPart::Ready { value: Some(poll) } => poll,
    };
    let total: i64 = poll.choices.iter().map(|choice| choice.votes).sum();
    let top = poll
        .choices
        .iter()
        .map(|choice| choice.votes)
        .max()
        .unwrap_or(0);
    let active = poll.status == TwitchStreamPollStatus::Active;
    if !active {
        // A finished poll shrinks to one line: what it asked and what won, with a new one a click away.
        let winner = poll
            .choices
            .iter()
            .max_by_key(|choice| choice.votes)
            .filter(|choice| choice.votes > 0)
            .map_or_else(
                || "no votes".to_string(),
                |choice| format!("{} won", choice.title.as_str()),
            );
        return card
            .child(card_head(k, "Poll", Some(poll_status(poll.status))))
            .child(ui::caption(k, format!("Last: {} · {winner}", poll.title.as_str())).truncate())
            .child(
                button(
                    k,
                    "New poll",
                    ButtonVariant::Outline,
                    busy || !scopes,
                    |s| {
                        let s = s.stream_mut();
                        open_modal(s, Modal::Poll)
                    },
                )
                .key("poll-new"),
            );
    }
    let mut card = card
        .child(card_head(k, "Poll", Some(poll_status(poll.status))))
        .child(ui::line(k, "poll-title", poll.title.to_string()));
    for choice in &poll.choices {
        card = card.child(result_bar(
            k,
            choice.title.as_str(),
            format!(
                "{} · {:.0}%",
                grouped(choice.votes),
                share(choice.votes, total) * 100.0
            ),
            share(choice.votes, total),
            theme::rose().iris,
            !active && total > 0 && choice.votes == top,
        ));
    }
    card = card.child(ui::caption(
        k,
        format!(
            "{} votes · {}",
            grouped(total),
            if active {
                format!("runs {}", span(poll.duration_seconds))
            } else {
                format!("ran {}", span(poll.duration_seconds))
            }
        ),
    ));
    let id = poll.id.to_string();
    let hide_id = id.clone();
    let controls = if active {
        row()
            .gap(8.0)
            .child(
                button(
                    k,
                    "End and show results",
                    ButtonVariant::Outline,
                    busy || !scopes,
                    move |s| {
                        let s = s.stream_mut();
                        act(
                            s,
                            Action::Card,
                            json!({ "kind": "end_poll", "pollId": id, "show": true }),
                        )
                    },
                )
                .key("poll-end"),
            )
            .child(
                button(
                    k,
                    "End and hide",
                    ButtonVariant::Ghost,
                    busy || !scopes,
                    move |s| {
                        let s = s.stream_mut();
                        act(
                            s,
                            Action::Card,
                            json!({ "kind": "end_poll", "pollId": hide_id, "show": false }),
                        )
                    },
                )
                .key("poll-hide"),
            )
    } else {
        row().child(
            button(
                k,
                "New poll",
                ButtonVariant::Outline,
                busy || !scopes,
                |s| {
                    let s = s.stream_mut();
                    open_modal(s, Modal::Poll)
                },
            )
            .key("poll-new"),
        )
    };
    card.child(controls)
}

fn prediction_status(status: TwitchStreamPredictionStatus) -> (&'static str, Color) {
    let r = theme::rose();
    match status {
        TwitchStreamPredictionStatus::Active => ("Taking predictions", r.foam),
        TwitchStreamPredictionStatus::Locked => ("Locked", r.gold),
        TwitchStreamPredictionStatus::Resolved => ("Resolved", r.subtle),
        TwitchStreamPredictionStatus::Canceled => ("Cancelled", r.muted),
    }
}

pub(crate) fn prediction_card(s: &State, k: &Kit, part: &PredictionPart, scopes: bool) -> El {
    let busy = s.home.busy || !scopes;
    let card = col().w_full().gap(10.0).key("stream-prediction");
    let prediction: &TwitchStreamPrediction = match part {
        PredictionPart::Unavailable { message } => {
            return card
                .child(card_head(k, "Prediction", None))
                .child(ui::caption(k, message.as_str()).wrap().w_full());
        }
        PredictionPart::Ready { value: None } => {
            return card
                .child(card_head(k, "Prediction", None))
                .child(ui::caption(k, "No prediction yet."))
                .child(
                    button(k, "Start a prediction", ButtonVariant::Outline, busy, |s| {
                        let s = s.stream_mut();
                        open_modal(s, Modal::Prediction)
                    })
                    .key("prediction-new"),
                );
        }
        PredictionPart::Ready {
            value: Some(prediction),
        } => prediction,
    };
    if matches!(
        prediction.status,
        TwitchStreamPredictionStatus::Resolved | TwitchStreamPredictionStatus::Canceled
    ) {
        // A settled prediction shrinks to one line, like a finished poll.
        let result = match prediction.status {
            TwitchStreamPredictionStatus::Canceled => "refunded".to_string(),
            _ => prediction
                .outcomes
                .iter()
                .find(|outcome| {
                    prediction.winning_outcome_id.as_ref().map(|id| id.as_str())
                        == Some(outcome.id.as_str())
                })
                .map_or_else(
                    || "resolved".to_string(),
                    |outcome| format!("{} won", outcome.title.as_str()),
                ),
        };
        return card
            .child(card_head(
                k,
                "Prediction",
                Some(prediction_status(prediction.status)),
            ))
            .child(
                ui::caption(k, format!("Last: {} · {result}", prediction.title.as_str()))
                    .truncate(),
            )
            .child(
                button(k, "New prediction", ButtonVariant::Outline, busy, |s| {
                    let s = s.stream_mut();
                    open_modal(s, Modal::Prediction)
                })
                .key("prediction-new"),
            );
    }
    let r = theme::rose();
    let points: i64 = prediction
        .outcomes
        .iter()
        .map(|outcome| outcome.points)
        .sum();
    let mut card = card
        .child(card_head(
            k,
            "Prediction",
            Some(prediction_status(prediction.status)),
        ))
        .child(ui::line(
            k,
            "prediction-title",
            prediction.title.to_string(),
        ));
    let locked = prediction.status == TwitchStreamPredictionStatus::Locked;
    // Once locked, the owner picks the outcome that happened.
    let mut winners = row().w_full().gap(6.0).flex_wrap();
    for (index, outcome) in prediction.outcomes.iter().enumerate() {
        let tone = match outcome.color {
            OutcomeColor::Blue => r.foam,
            OutcomeColor::Pink => r.love,
        };
        let winner = prediction
            .winning_outcome_id
            .as_ref()
            .is_some_and(|id| id.as_str() == outcome.id.as_str());
        card = card.child(result_bar(
            k,
            outcome.title.as_str(),
            format!(
                "{} · {} pts · {:.0}%",
                grouped(outcome.users),
                grouped(outcome.points),
                share(outcome.points, points) * 100.0
            ),
            share(outcome.points, points),
            tone,
            winner,
        ));
        if locked {
            let (id, outcome_id) = (prediction.id.to_string(), outcome.id.to_string());
            winners = winners.child(
                button(
                    k,
                    outcome.title.as_str(),
                    ButtonVariant::Outline,
                    busy,
                    move |s| { let s = s.stream_mut();
                        act(
                            s,
                            Action::Card,
                            json!({ "kind": "resolve_prediction", "predictionId": id, "outcomeId": outcome_id }),
                        )
                    },
                )
                .key(format!("prediction-resolve-{index}")),
            );
        }
    }
    let id = prediction.id.to_string();
    let cancel_id = id.clone();
    let controls = match prediction.status {
        TwitchStreamPredictionStatus::Active | TwitchStreamPredictionStatus::Locked => {
            let mut controls = row().gap(8.0);
            if prediction.status == TwitchStreamPredictionStatus::Active {
                controls = controls.child(
                    button(k, "Lock", ButtonVariant::Outline, busy, move |s| {
                        let s = s.stream_mut();
                        act(
                            s,
                            Action::Card,
                            json!({ "kind": "lock_prediction", "predictionId": id }),
                        )
                    })
                    .key("prediction-lock"),
                );
            }
            controls.child(
                button(
                    k,
                    "Cancel and refund",
                    ButtonVariant::Ghost,
                    busy,
                    move |s| {
                        let s = s.stream_mut();
                        act(
                            s,
                            Action::Card,
                            json!({ "kind": "cancel_prediction", "predictionId": cancel_id }),
                        )
                    },
                )
                .key("prediction-cancel"),
            )
        }
        TwitchStreamPredictionStatus::Resolved | TwitchStreamPredictionStatus::Canceled => row()
            .child(
                button(k, "New prediction", ButtonVariant::Outline, busy, |s| {
                    let s = s.stream_mut();
                    open_modal(s, Modal::Prediction)
                })
                .key("prediction-new"),
            ),
    };
    card = card.child(ui::caption(
        k,
        format!("{} channel points in play", grouped(points)),
    ));
    if locked {
        card = card
            .child(ui::caption(k, "Pick the outcome that happened"))
            .child(winners);
    }
    card.child(controls)
}

/// The next ad break with snooze and run-now; the buttons move under it when the panel is narrow.
pub(crate) fn ads_card(s: &State, k: &Kit, snapshot: &TwitchStreamSnapshot) -> El {
    let line = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .key("stream-ads");
    let schedule: &TwitchStreamAdSchedule = match &snapshot.ads {
        Ads::Unavailable { message } => {
            return line.child(ui::note(k, message.as_str()));
        }
        Ads::Ready { value } => value,
    };
    let now = snapshot.fetched_at.as_str();
    let scheduled = schedule.next_ad_at.is_some();
    let next = match &schedule.next_ad_at {
        Some(at) => match between(now, at.as_str()) {
            Some(seconds) if seconds > 0 => format!("Next ad in {}", span(seconds)),
            _ => "Next ad due now".to_string(),
        },
        None => "No ad scheduled".into(),
    };
    // Only what applies: a break's length and snoozes mean nothing without a scheduled break.
    let mut detail = Vec::new();
    if scheduled && schedule.duration_seconds > 0 {
        detail.push(format!("{} break", span(schedule.duration_seconds)));
    }
    if schedule.preroll_free_seconds > 0 {
        detail.push(format!(
            "pre-roll free {}",
            span(schedule.preroll_free_seconds)
        ));
    }
    if scheduled {
        detail.push(format!(
            "{} snooze{} left",
            schedule.snooze_count,
            if schedule.snooze_count == 1 { "" } else { "s" }
        ));
    }
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(ui::line(k, "ads-next", next));
    if !detail.is_empty() {
        words = words.child(ui::note(k, detail.join(" · ")));
    }
    let mut buttons = row().gap(8.0).center_y();
    if scheduled {
        let cannot_snooze =
            s.home.busy || missing(snapshot, "channel:manage:ads") || schedule.snooze_count == 0;
        buttons = buttons.child(
            button(k, "Snooze", ButtonVariant::Ghost, cannot_snooze, |s| {
                let s = s.stream_mut();
                act(s, Action::Card, json!({ "kind": "snooze_ad" }))
            })
            .key("ad-snooze"),
        );
    }
    buttons = buttons.child(
        button(k, "Run now", ButtonVariant::Outline, s.home.busy, |s| {
            let s = s.stream_mut();
            open_modal(s, Modal::Ad)
        })
        .key("ad-run"),
    );
    line.child(
        row()
            .grow(1.0)
            .min_w(180.0)
            .gap(8.0)
            .center_y()
            .child(icon(&icons::TV, 16.0).color(k.c.icon_faint))
            .child(words),
    )
    .child(row().grow(1.0).justify_end().child(buttons))
}

fn labels<T>(choices: &[(&'static str, T)]) -> Vec<&'static str> {
    choices.iter().map(|(label, _)| *label).collect()
}

/// A text field with its visible label.
fn field(
    k: &Kit,
    label: &str,
    key: String,
    edit: &TextEdit,
    placeholder: &str,
    bind: impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static,
) -> El {
    ui::labelled(
        k,
        label,
        TextInput::new(edit)
            .width(None)
            .placeholder(placeholder)
            .label(label)
            .on_edit(move |s: &mut Shell| bind(s.stream_mut()))
            .build(k)
            .key(key),
    )
}

fn modal_body(s: &State, k: &Kit, modal: Modal) -> El {
    let forms = &s.home.forms;
    let mut body = col().w_full().gap(12.0);
    match modal {
        Modal::Poll => {
            body = body.child(field(
                k,
                "Question",
                "poll-question".into(),
                &forms.poll_title,
                "Which slot next?",
                |s| &mut s.home.forms.poll_title,
            ));
            let mut choices = col()
                .w_full()
                .gap(6.0)
                .child(ui::caption(k, "Choices (2 to 5)"));
            for (index, choice) in forms.poll_choices.iter().enumerate() {
                choices = choices.child(
                    TextInput::new(choice)
                        .width(None)
                        .placeholder(format!("Choice {}", index + 1))
                        .label(format!("Choice {}", index + 1))
                        .on_edit(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            let choices = &mut s.home.forms.poll_choices;
                            let last = choices.len() - 1;
                            &mut choices[index.min(last)]
                        })
                        .build(k)
                        .key(format!("poll-choice-{index}")),
                );
            }
            body = body.child(choices).child(ui::labelled(
                k,
                "Duration",
                SegmentedControl::new(&labels(&POLL_LENGTHS), Some(forms.poll_length))
                    .label("Poll duration")
                    .fit()
                    .on_pick(|s: &mut Shell, index, _| {
                        let s = s.stream_mut();
                        s.home.forms.poll_length = index
                    })
                    .build(k)
                    .key("poll-length"),
            ));
        }
        Modal::Prediction => {
            body = body.child(field(
                k,
                "Question",
                "prediction-question".into(),
                &forms.prediction_title,
                "Does the hunt profit?",
                |s| &mut s.home.forms.prediction_title,
            ));
            let mut outcomes = col()
                .w_full()
                .gap(6.0)
                .child(ui::caption(k, "Outcomes (2 to 10)"));
            let shown = forms
                .prediction_outcomes
                .iter()
                .take(forms.prediction_count)
                .enumerate();
            for (index, outcome) in shown {
                outcomes = outcomes.child(
                    TextInput::new(outcome)
                        .width(None)
                        .placeholder(format!("Outcome {}", index + 1))
                        .label(format!("Outcome {}", index + 1))
                        .on_edit(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            let outcomes = &mut s.home.forms.prediction_outcomes;
                            let last = outcomes.len() - 1;
                            &mut outcomes[index.min(last)]
                        })
                        .build(k)
                        .key(format!("prediction-outcome-{index}")),
                );
            }
            let count = forms.prediction_count;
            outcomes = outcomes.child(
                row()
                    .gap(8.0)
                    .child(
                        button(
                            k,
                            "Add outcome",
                            ButtonVariant::Ghost,
                            count >= PREDICTION_OUTCOMES,
                            |s| {
                                let s = s.stream_mut();
                                s.home.forms.prediction_count =
                                    (s.home.forms.prediction_count + 1).min(PREDICTION_OUTCOMES)
                            },
                        )
                        .key("prediction-add"),
                    )
                    .child(
                        button(
                            k,
                            "Remove last",
                            ButtonVariant::GhostMuted,
                            count <= 2,
                            |s| {
                                let s = s.stream_mut();
                                let forms = &mut s.home.forms;
                                forms.prediction_count =
                                    forms.prediction_count.saturating_sub(1).max(2);
                                if let Some(removed) =
                                    forms.prediction_outcomes.get_mut(forms.prediction_count)
                                {
                                    *removed = TextEdit::default();
                                }
                            },
                        )
                        .key("prediction-remove"),
                    ),
            );
            body = body.child(outcomes).child(ui::labelled(
                k,
                "Prediction window",
                SegmentedControl::new(&labels(&PREDICTION_WINDOWS), Some(forms.prediction_window))
                    .label("Prediction window")
                    .fit()
                    .on_pick(|s: &mut Shell, index, _| {
                        let s = s.stream_mut();
                        s.home.forms.prediction_window = index
                    })
                    .build(k)
                    .key("prediction-window"),
            ));
        }
        Modal::Ad => {
            body = body.child(ui::labelled(
                k,
                "Break length",
                SegmentedControl::new(&labels(&AD_LENGTHS), Some(forms.ad_length))
                    .label("Ad break length")
                    .fit()
                    .on_pick(|s: &mut Shell, index, _| {
                        let s = s.stream_mut();
                        s.home.forms.ad_length = index
                    })
                    .build(k)
                    .key("ad-length"),
            ));
            if let Some(Ok(snapshot)) = &s.home.snapshot
                && let Ads::Ready { value } = &snapshot.ads
                && value.preroll_free_seconds == 0
            {
                body = body.child(ui::note(
                    k,
                    "Running a break now also earns pre-roll free time for new viewers.",
                ));
            }
        }
        Modal::Raid => {
            body = body.child(field(
                k,
                "Channel",
                "raid-channel".into(),
                &forms.raid,
                "channel name",
                |s| &mut s.home.forms.raid,
            ));
            body = body.child(
                row().child(
                    button(
                        k,
                        "Cancel a pending raid",
                        ButtonVariant::GhostMuted,
                        s.home.busy,
                        |s| {
                            let s = s.stream_mut();
                            act(
                                s,
                                Action::Modal(Modal::Raid),
                                json!({ "kind": "cancel_raid" }),
                            )
                        },
                    )
                    .key("raid-cancel"),
                ),
            );
        }
        Modal::Shoutout => {
            body = body.child(field(
                k,
                "Channel",
                "shoutout-channel".into(),
                &forms.shoutout,
                "channel name",
                |s| &mut s.home.forms.shoutout,
            ));
        }
        Modal::Marker => {
            body = body.child(field(
                k,
                "Description (optional)",
                "marker-description".into(),
                &forms.marker,
                "Max win on Gates",
                |s| &mut s.home.forms.marker,
            ));
        }
        Modal::Clip => {
            body = body.child(ui::paragraph(
                k,
                "The clip is made from your live broadcast; Twitch gives you a link to edit it.",
            ));
        }
    }
    body
}

/// The open quick action's dialog, into the window's overlay layer.
pub(crate) fn dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(modal) = s.home.modal else {
        return;
    };
    let snapshot = match &s.home.snapshot {
        Some(Ok(snapshot)) => Some(snapshot),
        _ => None,
    };
    let lacks = snapshot.is_some_and(|snapshot| missing(snapshot, modal.scope()));
    let offline = snapshot.and_then(live) == Some(false);
    let mut body = col()
        .w_full()
        .gap(12.0)
        .px(16.0)
        .pb(16.0)
        .child(modal_body(s, k, modal));
    if lacks {
        body = body.child(ui::error_text(
            k,
            "modal-scope",
            &format!(
                "Your Twitch sign-in does not allow {}. Sign in again to grant {}.",
                modal.feature(),
                modal.feature()
            ),
        ));
    } else if offline && modal.needs_live() {
        body = body.child(ui::note(
            k,
            "You are offline; Twitch accepts this only while you are live.",
        ));
    }
    if let Some(error) = &s.home.error {
        body = body.child(ui::error_text(k, "modal-error", error));
    }
    body = body.child(
        row()
            .w_full()
            .gap(8.0)
            .child(spacer())
            .child(
                button(k, "Cancel", ButtonVariant::Ghost, false, |s| {
                    let s = s.stream_mut();
                    s.home.modal = None
                })
                .key("modal-dismiss"),
            )
            .child(
                Button::new(modal.submit())
                    .variant(ButtonVariant::Contrast)
                    .icon(modal.icon())
                    .disabled(s.home.busy || lacks)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        submit(s, modal)
                    })
                    .build(k)
                    .key("modal-submit"),
            ),
    );
    Dialog::new(format!("stream-{}", modal.key()), modal.title())
        .description(modal.description())
        .open(true)
        .width(460.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.modal = None
        })
        .child(body)
        .build(k, layer);
}

/// The last action's outcome, until the next one.
pub(crate) fn outcome(s: &State, k: &Kit) -> Option<El> {
    if s.home.modal.is_some() {
        return None;
    }
    if let Some(error) = &s.home.error {
        return Some(ui::error_text(k, "stream-error", error));
    }
    let receipt = s.home.receipt.as_ref()?;
    let mut line = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .px(12.0)
        .py(8.0)
        .radius(k.radius.md)
        .fill(k.alpha(theme::rose().foam, 0.12))
        .child(icon(&rune_kit::glyphs::CHECK, 16.0).color(theme::rose().foam))
        .child(ui::line(k, "stream-receipt", receipt.message.clone()));
    if let Some(url) = receipt.url.clone() {
        line = line.child(
            Button::new("Open on Twitch")
                .variant(ButtonVariant::Ghost)
                .icon(&icons::EXTERNAL)
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    if tx.open_url(&url).is_err() {
                        s.notice = Some(format!("Could not open the browser. Visit {url}."));
                    }
                })
                .build(k)
                .key("receipt-open"),
        );
    }
    Some(line)
}

/// The shown channel on Twitch inside a joined workspace: live status, viewers and title, read with this person's own
/// sign-in, plus Twitch's own chat in the browser.
fn stream(s: &State, k: &Kit) -> El {
    let mut panel = ui::panel(k).key("stream-overview").child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(ui::section(k, "Stream"))
            .child(
                Button::new("Refresh")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.load_overview()
                    })
                    .build(k)
                    .key("refresh-overview"),
            ),
    );
    panel = match &s.overview {
        None => panel.child(ui::paragraph(k, "Reading the channel from Twitch…")),
        Some(Err(message)) => panel.child(ui::error_text(k, "overview-error", message)),
        Some(Ok(overview)) => {
            let (status, viewers, started) = match &overview.broadcast {
                TwitchOverviewBroadcast::Live {
                    viewers,
                    started_at,
                } => (
                    "Live".to_string(),
                    viewers.to_string(),
                    ui::moment(started_at),
                ),
                TwitchOverviewBroadcast::Offline => ("Offline".to_string(), "—".into(), "—".into()),
            };
            panel
                .child(ui::caption(
                    k,
                    format!("{} · @{}", overview.name.as_str(), overview.login.as_str()),
                ))
                .child(ui::line(k, "stream-title", overview.title.to_string()))
                .child(ui::field(k, "Status", status))
                .child(ui::field(k, "Viewers", viewers))
                .child(ui::field(k, "Started", started))
                .child(ui::field(k, "Category", overview.category.to_string()))
        }
    };
    if let Some(login) = s.channel_login() {
        let url = format!("https://www.twitch.tv/popout/{login}/chat?popout=");
        panel = panel.child(
            Button::new("Open chat in browser")
                .variant(ButtonVariant::Outline)
                .on_press_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    if tx.open_url(&url).is_err() {
                        s.notice = Some(format!("Could not open the browser. Visit {url}."));
                    }
                })
                .build(k)
                .key("open-chat"),
        );
    }
    panel
}

/// One overview card: what it is, its headline (keyed for tests), and a detail line.
fn card(k: &Kit, label: &str, key: &'static str, value: String, tone: Color, detail: String) -> El {
    col()
        .w_full()
        .gap(4.0)
        .padding(12.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(ui::caption(k, label))
        .child(
            text(value)
                .key(key)
                .font(k.ty.body_medium)
                .color(tone)
                .truncate(),
        )
        .child(ui::caption(k, detail).truncate())
}

/// The live workspace at a glance: stream, hunt, giveaway and calls.
fn overview(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let (live_value, live_tone, live_detail) = match &s.overview {
        Some(Ok(overview)) => match &overview.broadcast {
            TwitchOverviewBroadcast::Live { viewers, .. } => {
                ("Live".to_string(), r.foam, format!("{viewers} viewers"))
            }
            TwitchOverviewBroadcast::Offline => (
                "Offline".to_string(),
                r.subtle,
                format!("@{}", overview.login.as_str()),
            ),
        },
        Some(Err(_)) => (
            "Unknown".to_string(),
            r.gold,
            "Twitch did not answer".to_string(),
        ),
        None => ("…".to_string(), r.subtle, "Reading Twitch".to_string()),
    };
    let live = s.live.as_ref();
    let (hunt, hunt_detail) = match live.and_then(|live| live.hunt.as_ref()?.active.as_ref()) {
        Some(active) => (
            active.title.clone(),
            format!(
                "{} bonuses · {} to open",
                active.summary.collected, active.summary.remaining
            ),
        ),
        None => (
            "No active hunt".to_string(),
            "Start one in Bonus hunts".to_string(),
        ),
    };
    let (giveaway, giveaway_detail) = match live.and_then(|live| live.giveaways.as_ref()) {
        Some(GiveawaysValue::Available { snapshot }) => (
            format!("{} entries", snapshot.entry_total),
            format!("{} eligible", snapshot.eligible_count),
        ),
        Some(GiveawaysValue::Unavailable { message }) => {
            ("Unavailable".to_string(), message.clone())
        }
        None => ("—".to_string(), "Not available to you".to_string()),
    };
    let (calls, calls_detail) = match live.and_then(|live| live.calls.as_ref()) {
        Some(CallsValue::Available { snapshot }) => (
            format!("{} games", snapshot.game_total),
            format!("from {} viewers", snapshot.viewer_count),
        ),
        Some(CallsValue::Unavailable { message }) => ("Unavailable".to_string(), message.clone()),
        None => ("—".to_string(), "Not available to you".to_string()),
    };
    let updates = match &s.stream {
        None => "Connecting to live updates…".to_string(),
        Some(StreamStatus::Live) => "Live updates on".to_string(),
        Some(StreamStatus::Interrupted(reason)) => format!("Reconnecting: {reason}"),
        Some(StreamStatus::Closed(message)) => message.clone(),
    };
    col()
        .key("workspace")
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(ui::section(k, "Workspace"))
                .child(spacer())
                .child(ui::caption(k, updates).key("stream")),
        )
        .child(ui::stats(
            4,
            [
                card(
                    k,
                    "Stream",
                    "stream-status",
                    live_value,
                    live_tone,
                    live_detail,
                ),
                card(k, "Bonus hunt", "hunt", hunt, k.c.text_base, hunt_detail),
                card(
                    k,
                    "Giveaway",
                    "giveaways",
                    giveaway,
                    k.c.text_base,
                    giveaway_detail,
                ),
                card(k, "Game calls", "calls", calls, k.c.text_base, calls_detail),
            ],
        ))
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    match workspaces::current(s) {
        // A joined workspace: its host controls hosting and their channel; this device sees what its grants allow.
        Some(joined) => col().w_full().gap(20.0).child(overview(s, k)).child(
            row()
                .w_full()
                .gap(16.0)
                .items_start()
                .child(stream(s, k).grow(1.0))
                .child(
                    col().w(340.0).child(
                        ui::panel(k)
                            .key("joined-workspace")
                            .child(ui::section(
                                k,
                                &format!("@{}'s workspace", joined.host.login),
                            ))
                            .child(ui::paragraph(
                                k,
                                &format!(
                                    "You are @{} here. Reached at {}",
                                    joined.member.login, joined.origin
                                ),
                            )),
                    ),
                ),
        ),
        None => super::home_dashboard::view(s, k, layer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: &str =
        include_str!("../../../../../crates/stream-contract/tests/fixtures/stream-snapshot.json");

    fn loaded() -> State {
        let mut s = State::default();
        receive(
            &mut s,
            Purpose::Snapshot,
            serde_json::from_str(SNAPSHOT)
                .map_err(|error| ServiceError::Protocol(error.to_string())),
        );
        s.commands.sent.clear();
        s
    }

    fn sent(s: &State) -> Option<&Call> {
        match s.commands.sent.last() {
            Some(Command::Call(call)) | Some(Command::Later { call, .. }) => Some(call),
            _ => None,
        }
    }

    #[test]
    fn a_snapshot_fills_the_form_and_keeps_typed_edits() {
        let mut s = loaded();
        assert_eq!(s.home.info.title.text, "Saturday bonus hunt");
        assert_eq!(s.home.info.tags.text, "English, Slots, BonusHunt");
        assert_eq!(s.home.info.labels, vec![TwitchStreamLabel::Gambling]);
        assert!(!s.home.info.edited());
        s.home.info.title = TextEdit::new("Sunday slots");
        assert!(s.home.info.edited());
        receive(
            &mut s,
            Purpose::Snapshot,
            serde_json::from_str(SNAPSHOT)
                .map_err(|error| ServiceError::Protocol(error.to_string())),
        );
        assert_eq!(
            s.home.info.title.text, "Sunday slots",
            "typed edits survive a refresh"
        );
    }

    #[test]
    fn saving_sends_every_field_as_one_update() {
        let mut s = loaded();
        s.home.info.title = TextEdit::new("  Sunday slots ");
        s.home.info.tags = TextEdit::new("English, slots english");
        s.home.info.category = None;
        s.home
            .info
            .labels
            .push(TwitchStreamLabel::ProfanityVulgarity);
        let Ok(command) = info_command(&s.home.info) else {
            panic!("valid form")
        };
        assert_eq!(
            command,
            json!({
                "kind": "update",
                "title": "Sunday slots",
                "categoryId": null,
                "tags": ["English", "slots"],
                "language": "en",
                "labels": ["Gambling", "ProfanityVulgarity"],
                "brandedContent": false,
            })
        );
        act(&mut s, Action::Save, command);
        let call = sent(&s).cloned();
        assert_eq!(
            call.as_ref().map(|call| call.path.as_str()),
            Some("/api/stream/actions")
        );
        assert!(call.is_some_and(|call| call.purpose.local()));
        // A second press while Twitch has not answered sends nothing.
        let count = s.commands.sent.len();
        act(&mut s, Action::Save, json!({ "kind": "clip" }));
        assert_eq!(s.commands.sent.len(), count);
    }

    #[test]
    fn forms_are_checked_before_anything_is_sent() {
        assert!(tags("Slots, Bonus-Hunt").is_err());
        assert!(tags(&"a,".repeat(11)).is_ok(), "duplicates collapse");
        assert!(tags("a b c d e f g h i j k").is_err());
        let mut forms = Forms::default();
        assert!(poll_command(&forms).is_err());
        forms.poll_title = TextEdit::new("Next slot?");
        forms.poll_choices[0] = TextEdit::new("Gates");
        assert!(poll_command(&forms).is_err(), "one choice is not a poll");
        forms.poll_choices[2] = TextEdit::new("Sugar");
        assert_eq!(
            poll_command(&forms),
            Ok(
                json!({ "kind": "poll", "title": "Next slot?", "choices": ["Gates", "Sugar"], "durationSeconds": 60 })
            )
        );
        forms.prediction_title = TextEdit::new("Profit?");
        forms.prediction_outcomes[0] = TextEdit::new("Yes");
        forms.prediction_outcomes[1] = TextEdit::new("No");
        // Hidden outcome fields are not sent.
        forms.prediction_outcomes[5] = TextEdit::new("Hidden");
        assert_eq!(
            prediction_command(&forms),
            Ok(
                json!({ "kind": "prediction", "title": "Profit?", "outcomes": ["Yes", "No"], "windowSeconds": 120 })
            )
        );
        assert_eq!(login("@Friend_1"), Ok("friend_1".into()));
        assert_eq!(login("https://www.twitch.tv/friend/"), Ok("friend".into()));
        assert!(login("two words").is_err());
        forms.raid = TextEdit::new("@friend");
        assert_eq!(
            modal_command(&forms, Modal::Raid),
            Ok(json!({ "kind": "raid", "login": "friend" }))
        );
        assert_eq!(
            modal_command(&forms, Modal::Ad),
            Ok(json!({ "kind": "commercial", "lengthSeconds": 90 }))
        );
    }

    #[test]
    fn a_successful_action_closes_its_dialog_and_reads_twitch_again() {
        let mut s = loaded();
        open_modal(&mut s, Modal::Marker);
        s.home.forms.marker = TextEdit::new("Max win");
        submit(&mut s, Modal::Marker);
        assert!(s.home.busy);
        receive(
            &mut s,
            Purpose::Act(Action::Modal(Modal::Marker)),
            Ok(json!({ "message": "Marker added at 1:30:00.", "url": null })),
        );
        assert_eq!(s.home.modal, None);
        assert!(s.home.forms.marker.text.is_empty());
        assert_eq!(
            s.home
                .receipt
                .as_ref()
                .map(|receipt| receipt.message.as_str()),
            Some("Marker added at 1:30:00.")
        );
        assert_eq!(sent(&s).map(|call| call.path.as_str()), Some("/api/stream"));
    }

    #[test]
    fn a_failed_action_stays_open_with_why_and_is_not_resent() {
        let mut s = loaded();
        open_modal(&mut s, Modal::Clip);
        submit(&mut s, Modal::Clip);
        let before = s.commands.sent.len();
        receive(
            &mut s,
            Purpose::Act(Action::Modal(Modal::Clip)),
            Err(ServiceError::Local(
                "Twitch did not confirm the clip.".into(),
            )),
        );
        assert_eq!(s.home.modal, Some(Modal::Clip));
        assert_eq!(
            s.home.error.as_deref(),
            Some("Twitch did not confirm the clip.")
        );
        // Only the refresh follows; the clip is not sent again.
        assert_eq!(s.commands.sent.len(), before + 1);
        assert_eq!(sent(&s).map(|call| call.path.as_str()), Some("/api/stream"));
    }

    #[test]
    fn opening_home_reads_once_and_schedules_nothing() {
        let mut s = State::default();
        opened(&mut s);
        assert_eq!(sent(&s).map(|call| call.path.as_str()), Some("/api/stream"));
        receive(
            &mut s,
            Purpose::Snapshot,
            Err(ServiceError::Local("down".into())),
        );
        assert_eq!(
            s.commands.sent.len(),
            1,
            "a failed read is not polled again"
        );
        let mut s = loaded();
        opened(&mut s);
        assert!(
            s.commands.sent.is_empty(),
            "the live updates already show it"
        );
        s.target = Target::Remote("workspace".into());
        load(&mut s);
        assert!(s.commands.sent.is_empty(), "never another person's channel");
    }

    #[test]
    fn stale_category_results_are_dropped() {
        let mut s = State::default();
        s.home.category_query = TextEdit::new("slots");
        search(&mut s);
        assert_eq!(
            sent(&s).map(|call| call.path.as_str()),
            Some("/api/stream/categories?query=slots")
        );
        s.home.category_query = TextEdit::new("just chatting");
        receive(
            &mut s,
            Purpose::Categories("slots".into()),
            Ok(json!({ "categories": [{ "id": "498566", "name": "Slots" }] })),
        );
        assert!(s.home.categories.is_none());
    }

    mod screen {
        use super::*;
        use crate::app::scenes::SCENES;
        use crate::app::view::view;
        use rune::{Env, Runtime};

        fn scene(name: &str) -> Runtime<Shell> {
            let mut state = State::default();
            let (_, setup) = SCENES
                .iter()
                .find(|(scene, _)| *scene == name)
                .expect("scene");
            setup(&mut state);
            let mut rt = Runtime::new(
                crate::testing::shell(state),
                crate::testing::shelled!(view),
                (1280.0, 2000.0),
                Env::new(true, 1.0),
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

        fn bodies(rt: &Runtime<Shell>) -> Vec<Value> {
            rt.state
                .stream()
                .commands
                .sent
                .iter()
                .filter_map(|command| match command {
                    Command::Call(call) if call.path == "/api/stream/actions" => call.body.clone(),
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn home_shows_the_live_stream_manager() {
            let mut rt = scene("home");
            for key in [
                "stream-header",
                "quick-actions",
                "panel-now",
                "panel-workspace",
                "panel-health",
                "panel-activity",
                "stream-poll",
                "stream-prediction",
                "stream-ads",
                "hosting-status",
            ] {
                assert!(rt.find(key).is_some(), "{key} shows");
            }
            assert!(rt.find("stream-poll-dialog").is_none());
            // Stream info is edited in a dialog opened from the title.
            assert!(rt.find("stream-info").is_none());
            press(&mut rt, "edit-stream");
            assert!(rt.find("stream-info").is_some());
        }

        #[test]
        fn a_quick_action_opens_its_dialog_and_sends_its_form_once() {
            let mut rt = scene("home");
            press(&mut rt, "quick-raid");
            assert_eq!(rt.state.stream().home.modal, Some(Modal::Raid));
            assert!(rt.find("stream-raid-dialog").is_some());
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.home.forms.raid = TextEdit::new("@FriendlyGhost")
            });
            rt.frame(1.0 / 60.0);
            press(&mut rt, "modal-submit");
            assert_eq!(
                bodies(&rt),
                vec![json!({ "kind": "raid", "login": "friendlyghost" })]
            );
            // While Twitch has not answered, pressing again sends nothing.
            press(&mut rt, "modal-submit");
            assert_eq!(bodies(&rt).len(), 1);
        }

        #[test]
        fn an_invalid_form_says_why_inside_its_dialog() {
            let mut rt = scene("home-poll");
            rt.update(|s, _| {
                let s = s.stream_mut();
                s.home.forms.poll_choices = Default::default()
            });
            rt.frame(1.0 / 60.0);
            press(&mut rt, "modal-submit");
            assert!(bodies(&rt).is_empty());
            assert!(rt.find("modal-error").is_some());
            press(&mut rt, "modal-dismiss");
            assert_eq!(rt.state.stream().home.modal, None);
        }

        #[test]
        fn the_live_cards_end_polls_and_resolve_predictions() {
            let mut rt = scene("home");
            // Each answer re-enables the cards; here the test stands in for Twitch's.
            for key in ["poll-end", "prediction-resolve-1", "ad-snooze"] {
                press(&mut rt, key);
                rt.update(|s, _| {
                    let s = s.stream_mut();
                    s.home.busy = false
                });
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(
                bodies(&rt),
                vec![
                    json!({ "kind": "end_poll", "pollId": "poll-1", "show": true }),
                    json!({ "kind": "resolve_prediction", "predictionId": "prediction-1", "outcomeId": "no" }),
                    json!({ "kind": "snooze_ad" }),
                ]
            );
        }
    }

    #[test]
    fn formats_spans_and_counts() {
        assert_eq!(span(45), "45s");
        assert_eq!(span(720), "12m");
        assert_eq!(span(5400), "1h 30m");
        assert_eq!(grouped(5120), "5,120");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(
            between("2026-11-10T12:00:00.000Z", "2026-11-10T12:14:00.000Z"),
            Some(840)
        );
    }
}
