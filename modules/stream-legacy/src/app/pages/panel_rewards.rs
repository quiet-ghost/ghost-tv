//! Home's Rewards queue panel: pending channel point redemptions of the rewards ghost-stream manages (from each stream
//! snapshot's `rewards`, which EventSub keeps current), each completed or refunded on its own or all at once after a
//! confirmation, and the Manage rewards dialog (`/api/stream/rewards`) to create, edit, pause or delete them. Twitch
//! only lets the app that created a reward manage it, so rewards made elsewhere are listed read-only. Writes go once
//! and are never retried; a failure says whether it may still have happened.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, ScrollSpec, TextEdit, col, el, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, ControlSize, Dialog, IconButton, IconButtonVariant, Kit,
    Switch, TextInput,
};
use serde_json::{Value, json};
use stream_contract::{
    TwitchRedemption, TwitchReward, TwitchRewardQueue, TwitchRewardReceipt, TwitchRewards,
    TwitchStreamSnapshot,
};

use super::{home, home_dashboard};
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// The permission every change here needs (`twitchRewardScopes.manage` on the service).
const MANAGE_SCOPE: &str = "channel:manage:redemptions";
/// Rows the panel shows; the rest wait below the fold of Twitch's own queue.
const SHOWN: usize = 50;
/// Twitch's longest reward title and prompt, and longest global cooldown (seven days).
const MAX_TITLE: usize = 45;
const MAX_PROMPT: usize = 200;
const MAX_COOLDOWN: u64 = 604_800;
const OUTSIDE: &str = "Created outside ghost-stream (on Twitch or by another app). Twitch only lets the app that created a reward change it or its queue; recreate it here to manage its queue.";

/// What a write came from: the queue, the reward form (which closes on success), or a reward row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Queue,
    Form,
    Reward,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Every reward, for the Manage rewards dialog.
    List,
    Act(Origin),
}

/// A bulk action waiting for its confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bulk {
    Complete,
    Refund,
}

/// The create or edit form; numbers are typed text, checked when saved. Empty limits are off.
#[derive(Default)]
pub struct RewardForm {
    /// The reward being edited; `None` creates one.
    pub editing: Option<String>,
    pub title: TextEdit,
    pub prompt: TextEdit,
    pub cost: TextEdit,
    pub color: TextEdit,
    pub enabled: bool,
    pub input_required: bool,
    pub max_per_stream: TextEdit,
    pub max_per_user: TextEdit,
    pub cooldown: TextEdit,
    pub skip_queue: bool,
    pub error: Option<String>,
}

fn number_text(value: Option<std::num::NonZeroU64>) -> TextEdit {
    TextEdit::new(
        value
            .map(|value| value.get().to_string())
            .unwrap_or_default(),
    )
}

impl RewardForm {
    fn new_reward() -> Self {
        Self {
            cost: TextEdit::new("1000"),
            color: TextEdit::new("#9147FF"),
            enabled: true,
            ..Self::default()
        }
    }

    /// A form editing `reward`.
    pub fn editing(reward: &TwitchReward) -> Self {
        Self::from_reward(reward, true)
    }

    /// A form filled from `reward`: to edit it, or (`editing` off) to recreate one another app made.
    fn from_reward(reward: &TwitchReward, editing: bool) -> Self {
        Self {
            editing: editing.then(|| reward.id.as_str().to_string()),
            title: TextEdit::new(reward.title.as_str()),
            prompt: TextEdit::new(reward.prompt.as_str()),
            cost: TextEdit::new(reward.cost.get().to_string()),
            color: TextEdit::new(reward.background_color.as_str()),
            enabled: reward.enabled,
            input_required: reward.user_input_required,
            max_per_stream: number_text(reward.max_per_stream),
            max_per_user: number_text(reward.max_per_user_per_stream),
            cooldown: number_text(reward.global_cooldown_seconds),
            skip_queue: reward.skip_queue,
            error: None,
        }
    }

    /// The `create` or `update` command, or what to fix first.
    fn command(&self) -> Result<Value, String> {
        let title = self.title.text.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE {
            return Err(format!(
                "Give the reward a title of 1 to {MAX_TITLE} characters."
            ));
        }
        let prompt = self.prompt.text.trim();
        if prompt.chars().count() > MAX_PROMPT {
            return Err(format!("Keep the description to {MAX_PROMPT} characters."));
        }
        let cost = match self.cost.text.trim().replace(',', "").parse::<u64>() {
            Ok(cost) if (1..=1_000_000_000).contains(&cost) => cost,
            _ => return Err("Enter a cost of at least 1 channel point.".into()),
        };
        let typed = self.color.text.trim().trim_start_matches('#');
        if typed.len() != 6 || !typed.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("Enter the colour as six hex digits, such as #9147FF.".into());
        }
        let color = format!("#{}", typed.to_ascii_uppercase());
        let limit = |edit: &TextEdit, what: &str, most: u64| -> Result<Option<u64>, String> {
            let typed = edit.text.trim();
            if typed.is_empty() {
                return Ok(None);
            }
            match typed.parse::<u64>() {
                Ok(value) if (1..=most).contains(&value) => Ok(Some(value)),
                _ => Err(format!(
                    "Enter {what} as a whole number from 1 to {most}, or leave it empty for no limit."
                )),
            }
        };
        let max_per_stream = limit(&self.max_per_stream, "redemptions per stream", 1_000_000)?;
        let max_per_user = limit(&self.max_per_user, "redemptions per viewer", 1_000_000)?;
        let cooldown = limit(&self.cooldown, "the cooldown in seconds", MAX_COOLDOWN)?;
        let mut command = json!({
            "kind": "create",
            "title": title,
            "prompt": prompt,
            "cost": cost,
            "backgroundColor": color,
            "enabled": self.enabled,
            "userInputRequired": self.input_required,
            "maxPerStream": max_per_stream,
            "maxPerUserPerStream": max_per_user,
            "globalCooldownSeconds": cooldown,
            "skipQueue": self.skip_queue,
        });
        if let Some(id) = &self.editing {
            command["kind"] = "update".into();
            command["rewardId"] = id.as_str().into();
        }
        Ok(command)
    }
}

/// The Manage rewards dialog while open.
#[derive(Default)]
pub struct Manage {
    pub rewards: Option<Result<Vec<TwitchReward>, String>>,
    pub form: Option<RewardForm>,
    /// A delete waiting for its confirmation, by reward ID.
    pub confirm_delete: Option<String>,
    pub error: Option<String>,
    pub receipt: Option<String>,
}

#[derive(Default)]
pub struct RewardsPanel {
    /// A write is waiting for Twitch; every control is off until it answers.
    pub busy: bool,
    pub error: Option<String>,
    pub receipt: Option<String>,
    pub confirm: Option<Bulk>,
    pub manage: Option<Manage>,
}

fn call(purpose: Purpose, method: Method, path: &str, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Rewards(purpose),
        method,
        path: path.into(),
        body,
    }
}

fn snapshot(s: &State) -> Option<&TwitchStreamSnapshot> {
    match &s.home.snapshot {
        Some(Ok(snapshot)) => Some(snapshot),
        _ => None,
    }
}

/// The pending redemptions shown, newest first.
fn pending(s: &State) -> &[TwitchRedemption] {
    match snapshot(s).map(|snapshot| &snapshot.rewards) {
        Some(TwitchRewardQueue::Ready { redemptions, .. }) => redemptions,
        _ => &[],
    }
}

fn can_manage(s: &State) -> bool {
    snapshot(s).is_some_and(|snapshot| !home::missing(snapshot, MANAGE_SCOPE))
}

/// Sends one change to Twitch through the service; nothing else is sent until it answers.
fn act(s: &mut State, origin: Origin, command: Value) {
    if s.rewards.busy {
        return;
    }
    s.rewards.busy = true;
    s.rewards.error = None;
    s.rewards.receipt = None;
    if let Some(manage) = &mut s.rewards.manage {
        manage.error = None;
        manage.receipt = None;
    }
    s.commands.send(Command::Call(call(
        Purpose::Act(origin),
        Method::Post,
        "/api/stream/rewards/actions",
        Some(command),
    )));
}

fn reference(item: &TwitchRedemption) -> Value {
    json!({ "id": item.id.as_str(), "rewardId": item.reward_id.as_str() })
}

/// Completes (or refunds) one redemption.
pub fn resolve(s: &mut State, id: &str, refund: bool) {
    let Some(item) = pending(s).iter().find(|item| item.id.as_str() == id) else {
        return;
    };
    let command = json!({
        "kind": if refund { "refund" } else { "complete" },
        "redemptions": [reference(item)],
    });
    act(s, Origin::Queue, command);
}

/// Completes or refunds every redemption shown; sent only from the confirmation.
pub fn bulk(s: &mut State, action: Bulk) {
    s.rewards.confirm = None;
    let redemptions: Vec<Value> = pending(s).iter().map(reference).collect();
    if redemptions.is_empty() {
        return;
    }
    let kind = match action {
        Bulk::Complete => "complete",
        Bulk::Refund => "refund",
    };
    act(
        s,
        Origin::Queue,
        json!({ "kind": kind, "redemptions": redemptions }),
    );
}

/// Opens Manage rewards and reads every reward.
pub fn open_manage(s: &mut State) {
    s.rewards.manage = Some(Manage::default());
    load_rewards(s);
}

fn load_rewards(s: &mut State) {
    s.commands.send(Command::Call(call(
        Purpose::List,
        Method::Get,
        "/api/stream/rewards",
        None,
    )));
}

fn manage_mut(s: &mut State) -> &mut Manage {
    s.rewards.manage.get_or_insert_with(Manage::default)
}

fn form_mut(s: &mut State) -> &mut RewardForm {
    manage_mut(s)
        .form
        .get_or_insert_with(RewardForm::new_reward)
}

fn find(s: &State, id: &str) -> Option<TwitchReward> {
    match s
        .rewards
        .manage
        .as_ref()
        .and_then(|manage| manage.rewards.as_ref())
    {
        Some(Ok(rewards)) => rewards
            .iter()
            .find(|reward| reward.id.as_str() == id)
            .cloned(),
        _ => None,
    }
}

fn edit(s: &mut State, id: &str, editing: bool) {
    if let Some(reward) = find(s, id) {
        let mut form = RewardForm::from_reward(&reward, editing);
        if !editing {
            // Twitch refuses two rewards with one title; the copy needs its own until the old one is gone.
            form.title = TextEdit::new(format!("{} (ghost-stream)", reward.title.as_str()));
            if form.title.text.chars().count() > MAX_TITLE {
                form.title = TextEdit::new(reward.title.as_str());
            }
        }
        manage_mut(s).form = Some(form);
    }
}

fn save(s: &mut State) {
    let command = match &s.rewards.manage {
        Some(Manage {
            form: Some(form), ..
        }) => form.command(),
        _ => return,
    };
    match command {
        Ok(command) => {
            form_mut(s).error = None;
            act(s, Origin::Form, command);
        }
        Err(message) => form_mut(s).error = Some(message),
    }
}

fn set_paused(s: &mut State, id: &str, paused: bool) {
    act(
        s,
        Origin::Reward,
        json!({ "kind": "pause", "rewardId": id, "paused": paused }),
    );
}

fn set_enabled(s: &mut State, id: &str, enabled: bool) {
    act(
        s,
        Origin::Reward,
        json!({ "kind": "enable", "rewardId": id, "enabled": enabled }),
    );
}

fn delete(s: &mut State, id: &str) {
    manage_mut(s).confirm_delete = None;
    act(
        s,
        Origin::Reward,
        json!({ "kind": "delete", "rewardId": id }),
    );
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::List => {
            let read = parse::<TwitchRewards>(result)
                .map(|found| found.rewards)
                .map_err(|error| error.message());
            if let Some(manage) = &mut s.rewards.manage {
                manage.rewards = Some(read);
            }
        }
        Purpose::Act(origin) => {
            s.rewards.busy = false;
            let outcome = parse::<TwitchRewardReceipt>(result).map(|receipt| receipt.message);
            match (origin, &mut s.rewards.manage) {
                (Origin::Queue, _) | (_, None) => match outcome {
                    Ok(message) => s.rewards.receipt = Some(message),
                    // Twitch may have applied part of it; nothing is resent, and the queue shows what happened.
                    Err(error) => s.rewards.error = Some(error.message()),
                },
                (_, Some(manage)) => match outcome {
                    Ok(message) => {
                        if origin == Origin::Form {
                            manage.form = None;
                        }
                        manage.receipt = Some(message);
                    }
                    Err(error) => match &mut manage.form {
                        Some(form) if origin == Origin::Form => form.error = Some(error.message()),
                        _ => manage.error = Some(error.message()),
                    },
                },
            }
            if origin != Origin::Queue && s.rewards.manage.is_some() {
                load_rewards(s);
            }
            // The live updates carry the queue too; one read covers a moment without them.
            home::load(s);
        }
    }
}

/// The count beside the title, and the Manage rewards button.
pub fn controls(s: &State, k: &Kit) -> El {
    let r = theme::rose();
    let mut bar = row().gap(6.0).center_y();
    if let Some(TwitchRewardQueue::Ready { redemptions, more }) =
        snapshot(s).map(|snapshot| &snapshot.rewards)
        && !redemptions.is_empty()
    {
        let count = format!(
            "{}{} pending",
            redemptions.len(),
            if *more { "+" } else { "" }
        );
        bar = bar.child(ui::badge(k, count, r.rose).key("rewards-count"));
    }
    bar.child(
        IconButton::new(&icons::SETTINGS)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .label("Manage rewards")
            .help("Manage rewards")
            .disabled(snapshot(s).is_none())
            .on_press(|s: &mut Shell| open_manage(s.stream_mut()))
            .build(k)
            .key("rewards-manage"),
    )
}

fn redemption_row(s: &State, k: &Kit, item: &TwitchRedemption, now: &str, allowed: bool) -> El {
    let r = theme::rose();
    let id = item.id.as_str().to_string();
    let refund_id = id.clone();
    let when = home::between(item.redeemed_at.as_str(), now)
        .map(home_dashboard::ago)
        .unwrap_or_default();
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .child(
            text(item.user_name.as_str())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        )
        .child(
            ui::caption(
                k,
                format!(
                    "{} · {} pts",
                    item.reward_title.as_str(),
                    home::grouped(item.reward_cost)
                ),
            )
            .truncate(),
        );
    if let Some(input) = &item.input {
        words = words.child(
            text(format!("“{}”", input.as_str()))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .selectable(true)
                .wrap()
                .w_full(),
        );
    }
    let disabled = s.rewards.busy || !allowed;
    row()
        .key(format!("redemption-{id}"))
        .w_full()
        .gap(10.0)
        .py(6.0)
        .items_start()
        .child(
            row()
                .w(28.0)
                .h(28.0)
                .radius(14.0)
                .fill(k.alpha(r.rose, 0.14))
                .center_y()
                .justify_center()
                .child(icon(&icons::SPARKLES, 14.0).color(r.rose)),
        )
        .child(words)
        .child(ui::caption(k, when))
        .child(
            IconButton::new(&rune_kit::glyphs::CHECK)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label("Complete")
                .help("Complete")
                .disabled(disabled)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    resolve(s, &id, false)
                })
                .build(k)
                .key(format!("reward-complete-{}", item.id.as_str())),
        )
        .child(
            IconButton::new(&rune_kit::glyphs::CLOSE)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label("Refund")
                .help("Refund the points")
                .disabled(disabled)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    resolve(s, &refund_id, true)
                })
                .build(k)
                .key(format!("reward-refund-{}", item.id.as_str())),
        )
}

/// The queue, or what stands in the way of reading it; also places the confirmation and Manage rewards dialogs.
pub fn body(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    confirm_dialog(s, k, layer);
    manage_dialog(s, k, layer);
    let Some(snapshot) = snapshot(s) else {
        return match &s.home.snapshot {
            Some(Err(message)) => ui::error_text(k, "rewards-unavailable", message),
            _ => ui::note(k, "Reading your channel from Twitch…"),
        };
    };
    let allowed = can_manage(s);
    let mut body = col().w_full().gap(10.0).key("rewards-queue");
    match &snapshot.rewards {
        TwitchRewardQueue::Loading => {
            body = body.child(ui::caption(k, "Reading your reward queue…"));
        }
        TwitchRewardQueue::Unavailable { message } => {
            body = body.child(ui::error_text(k, "rewards-queue-error", message));
        }
        TwitchRewardQueue::Ready { redemptions, more } if redemptions.is_empty() => {
            body = body.child(ui::note(
                k,
                if *more {
                    "Reading the next redemptions…"
                } else {
                    "No redemptions waiting. Rewards you create in Manage rewards queue here."
                },
            ));
        }
        TwitchRewardQueue::Ready { redemptions, more } => {
            let disabled = s.rewards.busy || !allowed;
            body = body.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        Button::new("Complete all")
                            .variant(ButtonVariant::Outline)
                            .control_size(ControlSize::Small)
                            .disabled(disabled)
                            .on_press(|s: &mut Shell| {
                                let s = s.stream_mut();
                                s.rewards.confirm = Some(Bulk::Complete)
                            })
                            .build(k)
                            .key("rewards-complete-all"),
                    )
                    .child(
                        Button::new("Refund all")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .disabled(disabled)
                            .on_press(|s: &mut Shell| {
                                let s = s.stream_mut();
                                s.rewards.confirm = Some(Bulk::Refund)
                            })
                            .build(k)
                            .key("rewards-refund-all"),
                    )
                    .child(spacer()),
            );
            let now = snapshot.fetched_at.as_str();
            let mut list = col().w_full().gap(2.0);
            for item in redemptions.iter().take(SHOWN) {
                list = list.child(redemption_row(s, k, item, now, allowed));
            }
            body = body.child(list);
            let hidden = redemptions.len().saturating_sub(SHOWN);
            if hidden > 0 || *more {
                body = body.child(ui::note(
                    k,
                    "More are waiting; they show here as these are completed or refunded.",
                ));
            }
        }
    }
    if !allowed {
        body = body.child(ui::error_text(
            k,
            "rewards-scope",
            "Your Twitch sign-in does not allow managing channel point rewards. Sign in again (Settings → Twitch account) to complete and refund redemptions.",
        ));
    }
    if let Some(error) = &s.rewards.error {
        body = body.child(ui::error_text(k, "rewards-error", error));
    } else if let Some(receipt) = &s.rewards.receipt {
        body = body.child(ui::note(k, receipt.as_str()).key("rewards-receipt"));
    }
    body
}

fn confirm_dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(action) = s.rewards.confirm else {
        return;
    };
    let count = pending(s).len();
    let noun = if count == 1 {
        "redemption"
    } else {
        "redemptions"
    };
    let (title, copy, label, variant) = match action {
        Bulk::Complete => (
            "Complete every redemption?",
            format!(
                "Marks {count} {noun} as done. Viewers keep nothing back; their points stay spent."
            ),
            "Complete all",
            ButtonVariant::Contrast,
        ),
        Bulk::Refund => (
            "Refund every redemption?",
            format!("Cancels {count} {noun} and gives the viewers their points back."),
            "Refund all",
            ButtonVariant::Danger,
        ),
    };
    Dialog::new("rewards-bulk", title)
        .open(true)
        .fit()
        .width(420.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.rewards.confirm = None
        })
        .child(col().w_full().px(16.0).child(ui::paragraph(k, &copy)))
        .child(
            row()
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .justify_end()
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.rewards.confirm = None
                        })
                        .build(k)
                        .key("rewards-bulk-cancel"),
                )
                .child(
                    Button::new(label)
                        .variant(variant)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            bulk(s, action)
                        })
                        .build(k)
                        .key("rewards-bulk-confirm"),
                ),
        )
        .build(k, layer);
}

fn swatch(k: &Kit, color: &str) -> El {
    let tone = rune::color::hex(color).unwrap_or(theme::rose().iris);
    el().w(12.0)
        .h(12.0)
        .radius(3.0)
        .fill(tone)
        .border(1.0, k.c.border_weak)
}

fn reward_row(s: &State, k: &Kit, reward: &TwitchReward, allowed: bool) -> El {
    let r = theme::rose();
    let id = reward.id.as_str().to_string();
    let mut badges = row().gap(4.0).center_y();
    if reward.paused {
        badges = badges.child(ui::badge(k, "Paused", r.gold));
    }
    if !reward.enabled {
        badges = badges.child(ui::badge(k, "Off", k.c.text_muted));
    }
    if reward.skip_queue {
        badges = badges.child(ui::badge(k, "Skips queue", r.foam));
    }
    let mut detail = vec![format!("{} pts", home::grouped(reward.cost.get() as i64))];
    if reward.user_input_required {
        detail.push("asks for text".into());
    }
    if let Some(seconds) = reward.global_cooldown_seconds {
        detail.push(format!("{} cooldown", home::span(seconds.get() as i64)));
    }
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(swatch(k, reward.background_color.as_str()))
                .child(
                    text(reward.title.as_str())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(badges),
        )
        .child(ui::caption(k, detail.join(" · ")));
    let mut line = row()
        .key(format!("reward-{id}"))
        .w_full()
        .gap(8.0)
        .py(6.0)
        .center_y()
        .child(words);
    if !reward.manageable {
        let copy_id = id.clone();
        return col()
            .w_full()
            .gap(4.0)
            .child(
                line.child(
                    Button::new("Recreate here")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(s.rewards.busy || !allowed)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            edit(s, &copy_id, false)
                        })
                        .build(k)
                        .key(format!("reward-recreate-{id}")),
                ),
            )
            .child(
                text(OUTSIDE)
                    .key(format!("reward-outside-{id}"))
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .wrap()
                    .w_full(),
            );
    }
    let busy = s.rewards.busy || !allowed;
    let paused = reward.paused;
    let enabled = reward.enabled;
    let (edit_id, pause_id, enable_id, delete_id) =
        (id.clone(), id.clone(), id.clone(), id.clone());
    line = line
        .child(
            Switch::new(enabled)
                .label(if enabled { "On" } else { "Off" })
                .control_size(ControlSize::Small)
                .disabled(busy)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    set_enabled(s, &enable_id, !enabled)
                })
                .build(k)
                .key(format!("reward-enable-{id}")),
        )
        .child(
            Button::new(if paused { "Resume" } else { "Pause" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    set_paused(s, &pause_id, !paused)
                })
                .build(k)
                .key(format!("reward-pause-{id}")),
        )
        .child(
            IconButton::new(&icons::PENCIL)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label("Edit")
                .help("Edit")
                .disabled(busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    edit(s, &edit_id, true)
                })
                .build(k)
                .key(format!("reward-edit-{id}")),
        )
        .child(
            IconButton::new(&icons::TRASH)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label("Delete")
                .help("Delete")
                .disabled(busy)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    manage_mut(s).confirm_delete = Some(delete_id.clone())
                })
                .build(k)
                .key(format!("reward-delete-{id}")),
        );
    let confirming = s
        .rewards
        .manage
        .as_ref()
        .and_then(|manage| manage.confirm_delete.as_deref())
        == Some(id.as_str());
    if !confirming {
        return line;
    }
    let confirm_id = id.clone();
    col().w_full().gap(6.0).child(line).child(
        row()
            .key("reward-delete-prompt")
            .w_full()
            .gap(8.0)
            .center_y()
            .px(12.0)
            .py(8.0)
            .radius(k.radius.md)
            .fill(k.alpha(r.love, 0.1))
            .child(ui::line(
                k,
                "reward-delete-copy",
                format!(
                    "Delete “{}”? Viewers can no longer redeem it, and its pending redemptions leave the queue.",
                    reward.title.as_str()
                ),
            ))
            .child(
                Button::new("Keep")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut Shell| { let s = s.stream_mut(); manage_mut(s).confirm_delete = None })
                    .build(k)
                    .key("reward-delete-cancel"),
            )
            .child(
                Button::new("Delete")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .disabled(s.rewards.busy)
                    .on_press(move |s: &mut Shell| { let s = s.stream_mut(); delete(s, &confirm_id) })
                    .build(k)
                    .key("reward-delete-confirm"),
            ),
    )
}

/// A text field with its visible label.
fn field(
    k: &Kit,
    label: &str,
    key: &'static str,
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

fn form_view(s: &State, k: &Kit, form: &RewardForm) -> El {
    let pair = |left: El, right: El| {
        row()
            .w_full()
            .equal_columns(2)
            .gap(12.0)
            .child(left)
            .child(right)
    };
    let mut body = col()
        .w_full()
        .gap(12.0)
        .key("reward-form")
        .child(pair(
            field(
                k,
                "Title",
                "reward-title",
                &form.title,
                "Pick the next slot",
                |s| &mut form_mut(s).title,
            ),
            field(k, "Cost (points)", "reward-cost", &form.cost, "1000", |s| {
                &mut form_mut(s).cost
            }),
        ))
        .child(field(
            k,
            "Description (optional)",
            "reward-prompt",
            &form.prompt,
            "What viewers see when they redeem it",
            |s| &mut form_mut(s).prompt,
        ))
        .child(pair(
            field(k, "Colour", "reward-color", &form.color, "#9147FF", |s| {
                &mut form_mut(s).color
            }),
            field(
                k,
                "Cooldown (seconds)",
                "reward-cooldown",
                &form.cooldown,
                "No cooldown",
                |s| &mut form_mut(s).cooldown,
            ),
        ))
        .child(pair(
            field(
                k,
                "Most per stream",
                "reward-max-stream",
                &form.max_per_stream,
                "No limit",
                |s| &mut form_mut(s).max_per_stream,
            ),
            field(
                k,
                "Most per viewer per stream",
                "reward-max-user",
                &form.max_per_user,
                "No limit",
                |s| &mut form_mut(s).max_per_user,
            ),
        ))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .flex_wrap()
                .child(
                    Checkbox::new(form.enabled)
                        .label("On (viewers see it)")
                        .on_toggle(|s: &mut Shell| {
                            let s = s.stream_mut();
                            form_mut(s).enabled = !form_mut(s).enabled
                        })
                        .build(k)
                        .key("reward-enabled"),
                )
                .child(
                    Checkbox::new(form.input_required)
                        .label("Viewer types a message")
                        .on_toggle(|s: &mut Shell| {
                            let s = s.stream_mut();
                            form_mut(s).input_required = !form_mut(s).input_required
                        })
                        .build(k)
                        .key("reward-input"),
                )
                .child(
                    Checkbox::new(form.skip_queue)
                        .label("Skip the queue")
                        .on_toggle(|s: &mut Shell| {
                            let s = s.stream_mut();
                            form_mut(s).skip_queue = !form_mut(s).skip_queue
                        })
                        .build(k)
                        .key("reward-skip"),
                ),
        );
    if form.skip_queue {
        body = body.child(ui::note(
            k,
            "Redemptions are completed at once and never appear in the queue.",
        ));
    }
    if let Some(error) = &form.error {
        body = body.child(ui::error_text(k, "reward-form-error", error));
    }
    body.child(
        row()
            .w_full()
            .gap(8.0)
            .child(spacer())
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        manage_mut(s).form = None
                    })
                    .build(k)
                    .key("reward-cancel"),
            )
            .child(
                Button::new(match (s.rewards.busy, form.editing.is_some()) {
                    (true, _) => "Saving…",
                    (false, true) => "Save reward",
                    (false, false) => "Create reward",
                })
                .variant(ButtonVariant::Contrast)
                .disabled(s.rewards.busy || !can_manage(s))
                .on_press(|s: &mut Shell| save(s.stream_mut()))
                .build(k)
                .key("reward-save"),
            ),
    )
}

/// Every reward, with the create/edit form in place of the list while it is open.
fn manage_dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(manage) = &s.rewards.manage else {
        return;
    };
    let allowed = can_manage(s);
    let (title, description) = match &manage.form {
        Some(RewardForm {
            editing: Some(_), ..
        }) => ("Edit reward", "Changes show to viewers at once."),
        Some(_) => (
            "New reward",
            "ghost-stream creates it, so its redemptions queue on Home.",
        ),
        None => (
            "Manage rewards",
            "Channel point rewards on your channel. ghost-stream can manage the ones it created.",
        ),
    };
    let mut body = col().w_full().gap(10.0).px(16.0).pb(16.0);
    if let Some(form) = &manage.form {
        body = body.child(form_view(s, k, form));
    } else {
        body = body.child(
            row().w_full().child(spacer()).child(
                Button::new("New reward")
                    .icon(&icons::SPARKLES)
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .disabled(s.rewards.busy || !allowed)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        manage_mut(s).form = Some(RewardForm::new_reward())
                    })
                    .build(k)
                    .key("reward-new"),
            ),
        );
        let mut list = col().w_full().gap(2.0).key("reward-list");
        match &manage.rewards {
            None => list = list.child(ui::note(k, "Reading your rewards from Twitch…")),
            Some(Err(message)) => {
                list = list.child(ui::error_text(k, "reward-list-error", message))
            }
            Some(Ok(rewards)) if rewards.is_empty() => {
                list = list.child(ui::note(
                    k,
                    "No custom rewards yet. Create one; its redemptions queue on Home.",
                ));
            }
            Some(Ok(rewards)) => {
                for (index, reward) in rewards.iter().enumerate() {
                    if index > 0 {
                        list = list.child(ui::divider(k));
                    }
                    list = list.child(reward_row(s, k, reward, allowed));
                }
            }
        }
        body = body.child(list);
        if let Some(error) = &manage.error {
            body = body.child(ui::error_text(k, "reward-error", error));
        } else if let Some(receipt) = &manage.receipt {
            body = body.child(ui::note(k, receipt.as_str()).key("reward-receipt"));
        }
    }
    if !allowed {
        body = body.child(ui::error_text(
            k,
            "reward-scope",
            "Your Twitch sign-in does not allow managing channel point rewards. Sign in again (Settings → Twitch account) to change them.",
        ));
    }
    Dialog::new("rewards-manage", title)
        .description(description)
        .open(true)
        .width(640.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.rewards.manage = None
        })
        .child(
            col()
                .w_full()
                .max_h(600.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scenes;
    use rune::{Env, Runtime};

    fn last_call(s: &State) -> Call {
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call.clone(),
            other => panic!("no call: {other:?}"),
        }
    }

    fn calls(s: &State, path: &str) -> Vec<Call> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) if call.path == path => Some(call.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn complete_and_refund_send_one_command_and_nothing_twice() {
        let mut s = State::default();
        scenes::home(&mut s);
        let first = pending(&s)
            .first()
            .map(|item| {
                (
                    item.id.as_str().to_string(),
                    item.reward_id.as_str().to_string(),
                )
            })
            .expect("a pending redemption");
        resolve(&mut s, &first.0, false);
        let call = last_call(&s);
        assert_eq!(call.path, "/api/stream/rewards/actions");
        assert!(call.purpose.local(), "rewards are this device owner's own");
        assert_eq!(
            call.body,
            Some(
                json!({ "kind": "complete", "redemptions": [{ "id": first.0, "rewardId": first.1 }] })
            )
        );
        // Waiting for Twitch: a second press sends nothing.
        resolve(&mut s, &first.0, true);
        assert_eq!(calls(&s, "/api/stream/rewards/actions").len(), 1);
        let failure = ServiceError::Local(
            "Twitch did not confirm completing the redemptions. It may still have happened.".into(),
        );
        receive(&mut s, Purpose::Act(Origin::Queue), Err(failure));
        assert!(!s.rewards.busy);
        assert!(s.rewards.error.is_some());
        assert_eq!(
            calls(&s, "/api/stream/rewards/actions").len(),
            1,
            "nothing is retried"
        );
        assert_eq!(last_call(&s).path, "/api/stream", "the queue is read again");
    }

    #[test]
    fn bulk_actions_cover_the_whole_queue() {
        let mut s = State::default();
        scenes::home(&mut s);
        let shown = pending(&s).len();
        assert!(shown > 1);
        bulk(&mut s, Bulk::Refund);
        let body = last_call(&s).body.unwrap_or_default();
        assert_eq!(body["kind"], "refund");
        assert_eq!(body["redemptions"].as_array().map(Vec::len), Some(shown));
    }

    #[test]
    fn the_form_checks_its_fields_and_builds_create_and_update() {
        let mut form = RewardForm::new_reward();
        assert!(form.command().is_err(), "a title is needed");
        form.title = TextEdit::new("  Hydrate ");
        form.color = TextEdit::new("31748f");
        form.cooldown = TextEdit::new("300");
        form.cost = TextEdit::new("1,500");
        let command = form.command().expect("valid");
        assert_eq!(
            command,
            json!({
                "kind": "create", "title": "Hydrate", "prompt": "", "cost": 1500,
                "backgroundColor": "#31748F", "enabled": true, "userInputRequired": false,
                "maxPerStream": null, "maxPerUserPerStream": null, "globalCooldownSeconds": 300,
                "skipQueue": false,
            })
        );
        form.max_per_user = TextEdit::new("0");
        assert!(form.command().is_err(), "a limit of 0 is not a limit");
        form.max_per_user = TextEdit::new("");
        form.color = TextEdit::new("purple");
        assert!(form.command().is_err());
        form.color = TextEdit::new("#9147FF");
        form.editing = Some("reward-1".into());
        let update = form.command().expect("valid");
        assert_eq!(update["kind"], "update");
        assert_eq!(update["rewardId"], "reward-1");
    }

    fn runtime(scene: fn(&mut State)) -> Runtime<Shell> {
        let mut state = State::default();
        scene(&mut state);
        let mut rt = Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(scenes::view),
            (1600.0, 1100.0),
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

    #[test]
    fn the_panel_lists_the_queue_and_confirms_before_completing_all() {
        let mut rt = runtime(scenes::home_rewards);
        assert!(rt.find("rewards-queue").is_some());
        assert!(rt.find("rewards-count").is_some());
        press(&mut rt, "rewards-complete-all");
        assert_eq!(rt.state.stream().rewards.confirm, Some(Bulk::Complete));
        assert!(
            calls(rt.state.stream(), "/api/stream/rewards/actions").is_empty(),
            "completing all waits for the confirmation"
        );
        press(&mut rt, "rewards-bulk-confirm");
        let sent = calls(rt.state.stream(), "/api/stream/rewards/actions");
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].body.as_ref().map(|body| &body["kind"]),
            Some(&json!("complete"))
        );
        assert_eq!(rt.state.stream().rewards.confirm, None);
    }

    #[test]
    fn manage_rewards_edits_manageable_ones_and_explains_the_others() {
        let mut rt = runtime(scenes::home_rewards_manage);
        let rewards = match rt
            .state
            .stream()
            .rewards
            .manage
            .as_ref()
            .and_then(|m| m.rewards.clone())
        {
            Some(Ok(rewards)) => rewards,
            other => panic!("rewards not listed: {other:?}"),
        };
        let outside = rewards
            .iter()
            .find(|reward| !reward.manageable)
            .expect("one reward came from Twitch");
        let mine = rewards
            .iter()
            .find(|reward| reward.manageable)
            .expect("one reward is ghost-stream's");
        assert!(
            rt.find(&format!("reward-outside-{}", outside.id.as_str()))
                .is_some()
        );
        assert!(
            rt.find(&format!("reward-edit-{}", outside.id.as_str()))
                .is_none()
        );
        let mine_id = mine.id.as_str().to_string();
        press(&mut rt, &format!("reward-edit-{mine_id}"));
        assert!(rt.find("reward-form").is_some());
        assert_eq!(
            rt.state
                .stream()
                .rewards
                .manage
                .as_ref()
                .and_then(|manage| manage.form.as_ref())
                .and_then(|form| form.editing.clone()),
            Some(mine_id.clone())
        );
        press(&mut rt, "reward-cancel");
        press(&mut rt, &format!("reward-delete-{mine_id}"));
        assert!(rt.find("reward-delete-prompt").is_some());
        assert!(calls(rt.state.stream(), "/api/stream/rewards/actions").is_empty());
        press(&mut rt, "reward-delete-confirm");
        let sent = calls(rt.state.stream(), "/api/stream/rewards/actions");
        assert_eq!(
            sent.last().and_then(|call| call.body.clone()),
            Some(json!({ "kind": "delete", "rewardId": mine_id }))
        );
        let listed = calls(rt.state.stream(), "/api/stream/rewards").len();
        receive(
            rt.state.stream_mut(),
            Purpose::Act(Origin::Reward),
            Ok(json!({ "message": "Reward deleted." })),
        );
        assert_eq!(last_call(rt.state.stream()).path, "/api/stream");
        assert_eq!(
            calls(rt.state.stream(), "/api/stream/rewards").len(),
            listed + 1,
            "the list is read again"
        );
    }
}
