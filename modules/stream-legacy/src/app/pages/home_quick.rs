//! Home's quick-action strip (`quickActions` in the install's preferences): the stream actions, each opening its
//! dialog, and shortcuts to the owner channel's moderation (Shield Mode, Clear chat, an announcement and the chat
//! modes). Customize mode turns the strip into its editor: chips dragged to reorder, removed, or added from the unused
//! ones; every change saves at once. Moderation shortcuts show their mode's state from the owner's moderation snapshot,
//! read only while one is in the strip and Home shows, and are off with the reason when the sign-in lacks the
//! permission. Their writes go through `moderation::act`: one at a time, never retried, failures shown.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, Icon, col, el, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, IconButton, IconButtonVariant, Kit, Menu, MenuItem,
    Placement, TextInput,
};
use serde_json::{Value, json};
use stream_contract::HostPreferences;
use stream_contract::TwitchModerationSnapshot;
use stream_contract::TwitchModerationSnapshotModeratorActionsItem as Action;
use stream_contract::TwitchModerationSnapshotModeratorSettings as Settings;
use stream_contract::TwitchModerationSnapshotModeratorShield as Shield;

use super::home::{self, Modal};
use super::home_dashboard::{self, HomeDialog, HomeMenu};
use super::moderation;
use crate::app::state::State;
use crate::app::{icons, settings, theme, ui};

/// A button the strip can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAction {
    Poll,
    Prediction,
    Ad,
    Raid,
    Shoutout,
    Marker,
    Clip,
    Shield,
    ClearChat,
    Announcement,
    Slow,
    FollowersOnly,
    SubscribersOnly,
    EmoteOnly,
    UniqueChat,
}

/// What pressing a quick action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Dialog(Modal),
    Shield,
    Clear,
    Announce,
    Slow,
    Mode(Mode),
}

/// A chat mode turned on or off in one press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Followers,
    Subscribers,
    Emotes,
    Unique,
}

impl Mode {
    /// The moderation command turning it `on` or off.
    fn command(self, on: bool) -> Value {
        match self {
            Mode::Followers if on => {
                json!({ "kind": "followers", "setting": { "kind": "on", "minutes": moderation::FOLLOWERS_DEFAULT } })
            }
            Mode::Followers => json!({ "kind": "followers", "setting": { "kind": "off" } }),
            Mode::Subscribers => json!({ "kind": "subscribers", "enabled": on }),
            Mode::Emotes => json!({ "kind": "emotes_only", "enabled": on }),
            Mode::Unique => json!({ "kind": "unique", "enabled": on }),
        }
    }
}

impl QuickAction {
    const ALL: [QuickAction; 15] = [
        QuickAction::Poll,
        QuickAction::Prediction,
        QuickAction::Ad,
        QuickAction::Raid,
        QuickAction::Shoutout,
        QuickAction::Marker,
        QuickAction::Clip,
        QuickAction::Shield,
        QuickAction::ClearChat,
        QuickAction::Announcement,
        QuickAction::Slow,
        QuickAction::FollowersOnly,
        QuickAction::SubscribersOnly,
        QuickAction::EmoteOnly,
        QuickAction::UniqueChat,
    ];
    /// The service's `defaultQuickActions`.
    const DEFAULT: [QuickAction; 7] = [
        QuickAction::Poll,
        QuickAction::Prediction,
        QuickAction::Ad,
        QuickAction::Raid,
        QuickAction::Shoutout,
        QuickAction::Marker,
        QuickAction::Clip,
    ];

    fn press(self) -> Press {
        match self {
            QuickAction::Poll => Press::Dialog(Modal::Poll),
            QuickAction::Prediction => Press::Dialog(Modal::Prediction),
            QuickAction::Ad => Press::Dialog(Modal::Ad),
            QuickAction::Raid => Press::Dialog(Modal::Raid),
            QuickAction::Shoutout => Press::Dialog(Modal::Shoutout),
            QuickAction::Marker => Press::Dialog(Modal::Marker),
            QuickAction::Clip => Press::Dialog(Modal::Clip),
            QuickAction::Shield => Press::Shield,
            QuickAction::ClearChat => Press::Clear,
            QuickAction::Announcement => Press::Announce,
            QuickAction::Slow => Press::Slow,
            QuickAction::FollowersOnly => Press::Mode(Mode::Followers),
            QuickAction::SubscribersOnly => Press::Mode(Mode::Subscribers),
            QuickAction::EmoteOnly => Press::Mode(Mode::Emotes),
            QuickAction::UniqueChat => Press::Mode(Mode::Unique),
        }
    }

    /// Its id in the preferences.
    pub fn key(self) -> &'static str {
        match self {
            QuickAction::Shield => "shield",
            QuickAction::ClearChat => "clear_chat",
            QuickAction::Announcement => "announcement",
            QuickAction::Slow => "slow",
            QuickAction::FollowersOnly => "followers_only",
            QuickAction::SubscribersOnly => "subscribers_only",
            QuickAction::EmoteOnly => "emote_only",
            QuickAction::UniqueChat => "unique_chat",
            stream => match stream.press() {
                Press::Dialog(modal) => modal.key(),
                _ => "",
            },
        }
    }

    fn from_key(key: &str) -> Option<QuickAction> {
        QuickAction::ALL
            .into_iter()
            .find(|action| action.key() == key)
    }

    fn label(self) -> &'static str {
        match self.press() {
            Press::Dialog(modal) => modal.label(),
            Press::Shield => "Shield Mode",
            Press::Clear => "Clear chat",
            Press::Announce => "Announce",
            Press::Slow => "Slow mode",
            Press::Mode(Mode::Followers) => "Followers-only",
            Press::Mode(Mode::Subscribers) => "Sub-only",
            Press::Mode(Mode::Emotes) => "Emote-only",
            Press::Mode(Mode::Unique) => "Unique chat",
        }
    }

    fn icon(self) -> &'static Icon {
        match self.press() {
            Press::Dialog(modal) => modal.icon(),
            Press::Shield => &icons::SHIELD,
            Press::Clear => &icons::ERASER,
            Press::Announce => &icons::BELL,
            Press::Slow => &icons::CLOCK,
            Press::Mode(Mode::Followers) => &icons::HEART,
            Press::Mode(Mode::Subscribers) => &icons::STAR,
            Press::Mode(Mode::Emotes) => &icons::SMILE,
            Press::Mode(Mode::Unique) => &icons::COPY_X,
        }
    }

    /// The moderation action it takes, for the moderation shortcuts.
    fn moderation(self) -> Option<Action> {
        match self.press() {
            Press::Dialog(_) => None,
            Press::Shield => Some(Action::Shield),
            Press::Clear => Some(Action::Clear),
            Press::Announce => Some(Action::Announcement),
            Press::Slow => Some(Action::Slow),
            Press::Mode(Mode::Followers) => Some(Action::Followers),
            Press::Mode(Mode::Subscribers) => Some(Action::Subscribers),
            Press::Mode(Mode::Emotes) => Some(Action::EmotesOnly),
            Press::Mode(Mode::Unique) => Some(Action::Unique),
        }
    }

    /// What Twitch calls the permission it needs, in a sentence.
    fn feature(self) -> &'static str {
        match self.press() {
            Press::Dialog(_) => "this action",
            Press::Shield => "Shield Mode",
            Press::Clear => "clearing chat",
            Press::Announce => "announcements",
            Press::Slow | Press::Mode(_) => "changing chat settings",
        }
    }
}

/// The strip's actions in order, each at most once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickActions(Vec<QuickAction>);

impl Default for QuickActions {
    fn default() -> Self {
        QuickActions(QuickAction::DEFAULT.to_vec())
    }
}

impl QuickActions {
    pub fn list(&self) -> &[QuickAction] {
        &self.0
    }

    /// The actions not in the strip, in their usual order.
    fn unused(&self) -> Vec<QuickAction> {
        QuickAction::ALL
            .into_iter()
            .filter(|action| !self.0.contains(action))
            .collect()
    }

    pub fn add(&mut self, action: QuickAction) {
        if !self.0.contains(&action) {
            self.0.push(action);
        }
    }

    pub fn remove(&mut self, action: QuickAction) {
        self.0.retain(|held| *held != action);
    }

    /// Moves `action` before the `index`-th of the other actions (after them all when past the end).
    pub fn place(&mut self, action: QuickAction, index: usize) {
        if !self.0.contains(&action) {
            return;
        }
        self.remove(action);
        let at = index.min(self.0.len());
        self.0.insert(at, action);
    }

    /// Whether a moderation shortcut is in the strip.
    fn moderates(&self) -> bool {
        self.0.iter().any(|action| action.moderation().is_some())
    }

    fn json(&self) -> Value {
        json!(self.0.iter().map(|action| action.key()).collect::<Vec<_>>())
    }

    /// The saved actions in the install's preferences, read through their JSON names.
    pub fn from_preferences(preferences: &HostPreferences) -> QuickActions {
        let mut actions = QuickActions(Vec::new());
        let saved = serde_json::to_value(&preferences.quick_actions).unwrap_or(Value::Null);
        for action in saved
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().and_then(QuickAction::from_key))
        {
            actions.add(action);
        }
        actions
    }
}

/// The wait slow mode turns on with, from `WAITS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlowWait(u32);

impl Default for SlowWait {
    fn default() -> Self {
        SlowWait(moderation::SLOW_DEFAULT)
    }
}

/// The waits slow mode's menu offers, in seconds.
const WAITS: [(&str, u32); 6] = [
    ("3 seconds", 3),
    ("5 seconds", 5),
    ("10 seconds", 10),
    ("30 seconds", 30),
    ("1 minute", 60),
    ("2 minutes", 120),
];

fn short_wait(seconds: u32) -> String {
    match seconds {
        60 => "1m".into(),
        120 => "2m".into(),
        seconds => format!("{seconds}s"),
    }
}

/// Whether the owner's moderation snapshot is wanted: a moderation shortcut is in the strip and Home shows.
pub fn watches(s: &State) -> bool {
    home_dashboard::on_home(s) && s.home.quick.moderates()
}

/// How a moderation shortcut shows: whether its mode is on (unknown for one-off actions and unread modes), and why it
/// cannot be pressed, if it cannot.
#[derive(Clone, Debug, PartialEq)]
struct Gate {
    on: Option<bool>,
    wait: Option<u32>,
    blocked: Option<String>,
}

fn gate(s: &State, action: QuickAction) -> Gate {
    let mut gate = Gate {
        on: None,
        wait: None,
        blocked: None,
    };
    let Some(needed) = action.moderation() else {
        if s.home.busy {
            gate.blocked = Some("Waiting for Twitch to answer the last action.".into());
        }
        return gate;
    };
    let snapshot = s
        .channel()
        .and_then(|channel| s.moderation.snapshots.get(&channel));
    let (settings, shield, permitted) = match snapshot {
        None => {
            gate.blocked = Some("Reading your chat settings from Twitch…".into());
            return gate;
        }
        Some(TwitchModerationSnapshot::Viewer { .. }) => {
            gate.blocked = Some(
                "Twitch does not show you as this channel's broadcaster or a moderator.".into(),
            );
            return gate;
        }
        Some(TwitchModerationSnapshot::Moderator {
            settings,
            shield,
            actions,
            ..
        }) => (settings, shield, actions.contains(&needed)),
    };
    let ready = match settings {
        Settings::Ready { value } => Some(value),
        Settings::Unavailable { .. } => None,
    };
    let unread = |message: &str| Some(message.to_string());
    let (on, unknown) = match action.press() {
        Press::Shield => match shield {
            Shield::Ready { value } => (Some(*value), None),
            Shield::Unavailable { message } => (None, unread(message)),
        },
        Press::Slow => (ready.map(|value| value.slow_mode), None),
        Press::Mode(Mode::Followers) => (ready.map(|value| value.follower_mode), None),
        Press::Mode(Mode::Subscribers) => (ready.map(|value| value.subscriber_mode), None),
        Press::Mode(Mode::Emotes) => (ready.map(|value| value.emote_mode), None),
        Press::Mode(Mode::Unique) => (ready.map(|value| value.unique_chat_mode), None),
        Press::Clear | Press::Announce | Press::Dialog(_) => (None, None),
    };
    let toggle = matches!(action.press(), Press::Shield | Press::Slow | Press::Mode(_));
    gate.on = on;
    if action.press() == Press::Slow {
        gate.wait = ready
            .filter(|value| value.slow_mode)
            .and_then(|value| value.slow_mode_wait_time)
            .map(|seconds| seconds.round().clamp(0.0, 120.0) as u32);
    }
    gate.blocked = if !permitted {
        Some(format!(
            "Your Twitch sign-in does not allow {}. Sign in again (Settings → Twitch account) to grant it.",
            action.feature()
        ))
    } else if let Some(message) = unknown {
        Some(message)
    } else if toggle && on.is_none() {
        Some("Twitch did not share your chat settings; refresh to try again.".into())
    } else if s.moderation.busy {
        Some("Waiting for Twitch to answer the last moderation action.".into())
    } else {
        None
    };
    gate
}

/// Sends a moderation command in the owner's channel.
fn moderate(s: &mut State, command: Value) {
    if let Some(channel) = s.channel() {
        moderation::act(s, &channel, command);
    }
}

fn slow_on(s: &mut State, seconds: u32) {
    moderate(
        s,
        json!({ "kind": "slow", "setting": { "kind": "on", "seconds": seconds } }),
    );
}

/// Pressing a quick action: a stream action opens its dialog; Clear chat, turning Shield Mode on and an announcement
/// ask first; a chat mode switches at once.
pub fn press(s: &mut State, action: QuickAction) {
    let gate = gate(s, action);
    if gate.blocked.is_some() {
        return;
    }
    match (action.press(), gate.on) {
        (Press::Dialog(modal), _) => home::open_modal(s, modal),
        (Press::Shield, Some(true)) => moderate(s, json!({ "kind": "shield", "enabled": false })),
        (Press::Shield, _) => s.home.dialog = Some(HomeDialog::ConfirmShield),
        (Press::Clear, _) => s.home.dialog = Some(HomeDialog::ConfirmClear),
        (Press::Announce, _) => s.home.dialog = Some(HomeDialog::Announcement),
        (Press::Slow, Some(true)) => {
            moderate(s, json!({ "kind": "slow", "setting": { "kind": "off" } }))
        }
        (Press::Slow, _) => {
            let SlowWait(seconds) = s.home.slow_wait;
            slow_on(s, seconds);
        }
        (Press::Mode(mode), on) => moderate(s, mode.command(on != Some(true))),
    }
}

/// Picking a wait in slow mode's menu: it becomes the wait, and slow mode turns on with it (or changes to it).
pub fn pick_wait(s: &mut State, seconds: u32) {
    s.home.menu = None;
    s.home.slow_wait = SlowWait(seconds);
    if gate(s, QuickAction::Slow).blocked.is_none() {
        slow_on(s, seconds);
    }
}

fn save(s: &mut State) {
    let actions = s.home.quick.json();
    settings::save_home(
        s,
        settings::Patch {
            quick_actions: Some(actions),
            ..settings::Patch::default()
        },
    );
}

pub fn add(s: &mut State, action: QuickAction) {
    s.home.menu = None;
    s.home.quick.add(action);
    save(s);
}

pub fn remove(s: &mut State, action: QuickAction) {
    s.home.quick.remove(action);
    save(s);
}

/// A quick action being dragged in the editor: how far the pointer has moved and where it would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActionDrag {
    pub action: QuickAction,
    pub dx: f32,
    pub dy: f32,
    pub target: Option<usize>,
}

/// Where a dragged chip would land with the pointer at `(x, y)`: before the first of the other chips that comes after
/// the pointer in reading order (lines above it come before; on its line, by their middles).
pub fn drop_index(
    rects: &[(QuickAction, [f32; 4])],
    order: &[QuickAction],
    dragged: QuickAction,
    x: f32,
    y: f32,
) -> usize {
    order
        .iter()
        .filter(|action| **action != dragged)
        .filter_map(|action| rects.iter().find(|(known, _)| known == action))
        .filter(|(_, rect)| y > rect[1] + rect[3] || (y >= rect[1] && x > rect[0] + rect[2] / 2.0))
        .count()
}

/// A chip's drag: it follows the pointer, the drop place updates as it moves, and releasing moves it there and saves.
/// A press that barely moves, or a drag Escape cancels, changes nothing.
pub fn drag_step(
    s: &mut State,
    action: QuickAction,
    phase: rune::Phase,
    cancelled: bool,
    point: [f32; 2],
    travel: [f32; 2],
) {
    match phase {
        rune::Phase::Down => {
            s.home.action_drag = Some(ActionDrag {
                action,
                dx: 0.0,
                dy: 0.0,
                target: None,
            });
        }
        rune::Phase::Move => {
            let target = drop_index(
                &s.home.chips,
                s.home.quick.list(),
                action,
                point[0],
                point[1],
            );
            if let Some(current) = s.home.action_drag.as_mut() {
                current.dx = travel[0];
                current.dy = travel[1];
                if travel[0].abs() + travel[1].abs() > 4.0 {
                    current.target = Some(target);
                }
            }
        }
        rune::Phase::Up => {
            let target = s.home.action_drag.take().and_then(|current| current.target);
            if let Some(index) = target.filter(|_| !cancelled) {
                let before = s.home.quick.clone();
                s.home.quick.place(action, index);
                if s.home.quick != before {
                    save(s);
                }
            }
        }
    }
}

/// One quick action in the strip. A mode that is on shows tinted, slow mode with its wait.
fn button(s: &State, k: &Kit, layer: &mut Vec<El>, action: QuickAction) -> El {
    let gate = gate(s, action);
    let r = theme::rose();
    let label = match (action.press(), gate.on, gate.wait) {
        (Press::Slow, Some(true), Some(wait)) => format!("Slow · {}", short_wait(wait)),
        _ => action.label().to_string(),
    };
    let mut press = Button::new(label)
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .icon(action.icon())
        .disabled(gate.blocked.is_some())
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            press(s, action)
        });
    let help = gate.blocked.clone();
    if let Some(help) = &help {
        press = press.help(help.clone());
    } else if gate.on == Some(true) {
        press = press.help(format!("{} is on · press to turn it off", action.label()));
    }
    let mut chip = row()
        .key(format!("quick-{}", action.key()))
        .gap(0.0)
        .center_y()
        .radius(k.radius.md)
        .child(press.build(k));
    if let Some(help) = help {
        chip = chip.help(help);
    }
    if gate.on == Some(true) {
        let tone = if action == QuickAction::Shield {
            r.love
        } else {
            r.iris
        };
        chip = chip.fill(k.alpha(tone, 0.14));
    }
    if action == QuickAction::Slow {
        chip = chip.child(wait_menu(s, k, layer, &gate));
    }
    chip
}

/// Slow mode's wait: the one it is on with, or the one it turns on with.
fn wait_menu(s: &State, k: &Kit, layer: &mut Vec<El>, gate: &Gate) -> El {
    let open = s.home.menu == Some(HomeMenu::SlowWait);
    let SlowWait(chosen) = s.home.slow_wait;
    let current = gate.wait.unwrap_or(chosen);
    let trigger = IconButton::new(&rune_kit::glyphs::CHEVRON_DOWN)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .label("Slow mode wait")
        .help("Choose slow mode's wait")
        .disabled(gate.blocked.is_some())
        .expanded(open)
        .on_press(|s: &mut Shell| {
            let s = s.stream_mut();
            home_dashboard::toggle_menu(s, HomeMenu::SlowWait)
        })
        .build(k)
        .key("quick-slow-wait");
    let mut menu = Menu::new("slow-wait")
        .trigger(trigger)
        .open(open)
        .min_width(180.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.menu = None
        })
        .group_label("Wait between messages");
    for (name, seconds) in WAITS {
        menu = menu.item(MenuItem::new(name).checked(seconds == current).on_select(
            move |s: &mut Shell| {
                let s = s.stream_mut();
                pick_wait(s, seconds)
            },
        ));
    }
    menu.build(k, layer)
}

/// The strip outside Customize mode.
pub fn strip(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut bar = row().key("quick-actions").gap(2.0).center_y().flex_wrap();
    if s.home.quick.list().is_empty() {
        return bar.child(ui::caption(k, "No quick actions. Customize to add some."));
    }
    for action in s.home.quick.list() {
        bar = bar.child(button(s, k, layer, *action));
    }
    bar
}

/// A chip in the editor: dragged by itself to reorder, with a remove button.
fn chip(s: &State, k: &Kit, action: QuickAction) -> El {
    let dragging = s.home.action_drag.filter(|drag| drag.action == action);
    let mut chip = row()
        .key(format!("quick-chip-{}", action.key()))
        .h(32.0)
        .pl(8.0)
        .pr(2.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .cursor(if dragging.is_some() {
            rune::Cursor::Grabbing
        } else {
            rune::Cursor::Grab
        })
        .on_layout_tx(move |s: &mut Shell, rect, tx| {
            let s = s.stream_mut();
            tx.live_only();
            match s.home.chips.iter_mut().find(|(known, _)| *known == action) {
                Some(entry) => entry.1 = rect,
                None => s.home.chips.push((action, rect)),
            }
        })
        .on_drag(move |s: &mut Shell, drag: &mut rune::Drag, _| {
            let s = s.stream_mut();
            drag_step(
                s,
                action,
                drag.phase,
                drag.cancelled(),
                drag.window_point(),
                [drag.dx, drag.dy],
            )
        })
        .child(icon(&icons::GRIP, 12.0).color(k.c.icon_faint))
        .child(icon(action.icon(), 14.0).color(k.c.icon_base))
        .child(text(action.label()).font(k.ty.ui).color(k.c.text_base))
        .child(
            IconButton::new(&rune_kit::glyphs::CLOSE)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .label(format!("Remove {}", action.label()))
                .help("Remove from the strip")
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    remove(s, action)
                })
                .build(k)
                .key(format!("quick-remove-{}", action.key())),
        );
    if let Some(drag) = dragging {
        chip = k
            .elevate(chip.border(1.0, k.c.border_focus), &k.elevation.raised)
            .offset(drag.dx, drag.dy)
            .raise();
    }
    chip
}

/// Customize mode's editor: the chips in order with the drop place while dragging, then Add action.
pub fn editor(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let indicator = || {
        el().key("quick-drop")
            .w(3.0)
            .h(28.0)
            .radius(2.0)
            .fill(theme::rose().iris)
    };
    let target = s.home.action_drag.and_then(|drag| drag.target);
    let dragged = s.home.action_drag.map(|drag| drag.action);
    let mut bar = row().key("quick-editor").gap(6.0).center_y().flex_wrap();
    let mut place = 0;
    for action in s.home.quick.list() {
        if Some(*action) != dragged {
            if target == Some(place) {
                bar = bar.child(indicator());
            }
            place += 1;
        }
        bar = bar.child(chip(s, k, *action));
    }
    if target == Some(place) {
        bar = bar.child(indicator());
    }
    let unused = s.home.quick.unused();
    let open = s.home.menu == Some(HomeMenu::AddAction);
    let trigger = Button::new("Add action")
        .icon(&icons::PLUS)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(unused.is_empty())
        .help(if unused.is_empty() {
            "Every action is in the strip."
        } else {
            "Add an action to the strip"
        })
        .expanded(open)
        .on_press(|s: &mut Shell| {
            let s = s.stream_mut();
            home_dashboard::toggle_menu(s, HomeMenu::AddAction)
        })
        .build(k)
        .key("quick-add");
    let mut menu = Menu::new("quick-add-menu")
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomStart)
        .min_width(220.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.menu = None
        });
    let mut group = None;
    for action in unused {
        let moderates = action.moderation().is_some();
        if group != Some(moderates) {
            menu = menu.group_label(if moderates {
                "Chat moderation"
            } else {
                "Stream"
            });
            group = Some(moderates);
        }
        menu = menu.item(MenuItem::new(action.label()).icon(action.icon()).on_select(
            move |s: &mut Shell| {
                let s = s.stream_mut();
                add(s, action)
            },
        ));
    }
    bar.child(menu.build(k, layer))
}

/// The confirmed action: Shield Mode on, or chat cleared.
pub fn confirmed(s: &mut State) {
    let command = match s.home.dialog {
        Some(HomeDialog::ConfirmShield) => json!({ "kind": "shield", "enabled": true }),
        Some(HomeDialog::ConfirmClear) => json!({ "kind": "clear" }),
        _ => return,
    };
    s.home.dialog = None;
    moderate(s, command);
}

/// A confirmation: what happens, and the button that does it.
fn confirmation(
    k: &Kit,
    layer: &mut Vec<El>,
    (key, title, description): (&str, &str, &str),
    label: &'static str,
) {
    let body = col().w_full().px(16.0).pb(16.0).gap(12.0).child(
        row()
            .w_full()
            .gap(8.0)
            .child(spacer())
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.home.dialog = None
                    })
                    .build(k)
                    .key("quick-cancel"),
            )
            .child(
                Button::new(label)
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut Shell| confirmed(s.stream_mut()))
                    .build(k)
                    .key("quick-confirm"),
            ),
    );
    Dialog::new(key, title)
        .description(description)
        .open(true)
        .width(440.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.dialog = None
        })
        .child(body)
        .build(k, layer);
}

/// The confirmations and the announcement, into the window's overlay layer.
pub fn dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    match s.home.dialog {
        Some(HomeDialog::ConfirmShield) => confirmation(
            k,
            layer,
            (
                "quick-shield-dialog",
                "Turn on Shield Mode?",
                "Twitch applies your Shield Mode settings to chat at once, such as who may chat and which terms are banned.",
            ),
            "Turn on Shield Mode",
        ),
        Some(HomeDialog::ConfirmClear) => confirmation(
            k,
            layer,
            (
                "quick-clear-dialog",
                "Clear chat?",
                "Removes every message from chat for everyone. Game-call pools keep their entries.",
            ),
            "Clear chat",
        ),
        Some(HomeDialog::Announcement) => announcement(s, k, layer),
        _ => {}
    }
}

fn announcement(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let empty = s.moderation.announcement.text.trim().is_empty();
    let send = |s: &mut State| {
        if s.moderation.announcement.text.trim().is_empty() {
            return;
        }
        s.home.dialog = None;
        if let Some(channel) = s.channel() {
            moderation::announce(s, &channel);
        }
    };
    let body = col()
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(12.0)
        .child(
            TextInput::new(&s.moderation.announcement)
                .width(None)
                .placeholder("Hunt starts in five minutes!")
                .label("Announcement")
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.moderation.announcement
                })
                .on_submit(move |s: &mut Shell, _| {
                    let s = s.stream_mut();
                    send(s)
                })
                .build(k)
                .key("quick-announcement"),
        )
        .child(moderation::colors(s, k))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    ui::caption(
                        k,
                        format!(
                            "{}/500",
                            s.moderation.announcement.text.trim().chars().count()
                        ),
                    )
                    .grow(1.0),
                )
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut Shell| {
                            let s = s.stream_mut();
                            s.home.dialog = None
                        })
                        .build(k)
                        .key("quick-cancel"),
                )
                .child(
                    Button::new("Announce")
                        .icon(&icons::BELL)
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .disabled(empty)
                        .on_press(move |s: &mut Shell| send(s.stream_mut()))
                        .build(k)
                        .key("quick-announce"),
                ),
        );
    Dialog::new("quick-announcement-dialog", "Send an announcement")
        .description("Highlighted in your chat for everyone.")
        .open(true)
        .width(480.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.dialog = None
        })
        .child(body)
        .build(k, layer);
}

/// The last moderation shortcut's failure, while one is in the strip.
pub fn failure(s: &State, k: &Kit) -> Option<El> {
    if !s.home.quick.moderates() {
        return None;
    }
    let error = s.moderation.error.as_ref()?;
    Some(ui::error_text(k, "quick-error", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::pages::moderation::Purpose;
    use crate::app::state::Command;
    use rune::TextEdit;

    const EVERY: [&str; 8] = [
        "clear",
        "announcement",
        "slow",
        "followers",
        "subscribers",
        "emotes_only",
        "unique",
        "shield",
    ];

    /// The owner on Home with the moderation shortcuts in the strip and their snapshot read.
    fn owner(actions: &[&str], shield: bool) -> State {
        let mut s = State::default();
        crate::app::scenes::home(&mut s);
        for action in QuickAction::ALL {
            s.home.quick.add(action);
        }
        moderation::receive(
            &mut s,
            Purpose::Snapshot {
                channel: "1001".into(),
                poll: false,
            },
            Ok(json!({
                "kind": "moderator", "actorId": "1001", "channelId": "1001", "role": "broadcaster",
                "actions": actions, "readable": ["shield"], "missingScopes": [],
                "settings": { "kind": "ready", "value": {
                    "slow_mode": false, "slow_mode_wait_time": null, "follower_mode": false,
                    "follower_mode_duration": null, "subscriber_mode": true, "emote_mode": false,
                    "unique_chat_mode": false
                }},
                "pinned": { "kind": "ready", "value": null },
                "shield": { "kind": "ready", "value": shield },
                "feed": { "streams": [], "held": [], "suspicious": [], "activity": [] }
            })),
        );
        s.commands.sent.clear();
        s
    }

    /// The moderation commands sent, in order.
    fn sent(s: &State) -> Vec<Value> {
        s.commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) if call.path == "/api/moderation/1001/actions" => {
                    call.body.clone()
                }
                _ => None,
            })
            .collect()
    }

    /// Twitch answers the action in flight.
    fn answer(s: &mut State) {
        moderation::receive(s, Purpose::Act("1001".into()), Ok(json!({})));
    }

    #[test]
    fn actions_reorder_add_and_remove_each_once() {
        let mut actions = QuickActions::default();
        actions.place(QuickAction::Clip, 0);
        assert_eq!(actions.list()[0], QuickAction::Clip);
        actions.place(QuickAction::Clip, 99);
        assert_eq!(actions.list().last(), Some(&QuickAction::Clip));
        actions.add(QuickAction::Shield);
        actions.add(QuickAction::Shield);
        assert_eq!(actions.list().len(), 8);
        actions.remove(QuickAction::Poll);
        assert!(!actions.list().contains(&QuickAction::Poll));
        assert!(actions.unused().contains(&QuickAction::Poll));
        actions.place(QuickAction::Poll, 0);
        assert!(
            !actions.list().contains(&QuickAction::Poll),
            "only placed if held"
        );
        assert_eq!(
            actions.json()[0],
            "prediction",
            "saved by their preference ids"
        );
    }

    #[test]
    fn a_dragged_chip_lands_by_reading_order_and_saves() {
        let order = [QuickAction::Poll, QuickAction::Clip, QuickAction::Raid];
        // Poll and Clip on the first line, Raid wrapped onto the second.
        let rects = vec![
            (QuickAction::Poll, [0.0, 0.0, 100.0, 32.0]),
            (QuickAction::Clip, [110.0, 0.0, 100.0, 32.0]),
            (QuickAction::Raid, [0.0, 40.0, 100.0, 32.0]),
        ];
        assert_eq!(drop_index(&rects, &order, QuickAction::Raid, 10.0, 16.0), 0);
        assert_eq!(
            drop_index(&rects, &order, QuickAction::Raid, 170.0, 16.0),
            2
        );
        assert_eq!(
            drop_index(&rects, &order, QuickAction::Poll, 120.0, 16.0),
            0
        );
        assert_eq!(
            drop_index(&rects, &order, QuickAction::Poll, 300.0, 20.0),
            1
        );
        assert_eq!(drop_index(&rects, &order, QuickAction::Poll, 60.0, 60.0), 2);

        let mut s = owner(&EVERY, false);
        s.settings.preferences = serde_json::from_value(json!({
            "revision": 2, "enabledTools": [], "quickActions": [],
            "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] },
        }))
        .ok();
        s.home.quick = QuickActions(order.to_vec());
        s.home.chips = rects;
        let point = |x, y| [x, y];
        drag_step(
            &mut s,
            QuickAction::Raid,
            rune::Phase::Down,
            false,
            point(10.0, 50.0),
            [0.0, 0.0],
        );
        drag_step(
            &mut s,
            QuickAction::Raid,
            rune::Phase::Move,
            false,
            point(10.0, 16.0),
            [0.0, -34.0],
        );
        assert_eq!(s.home.action_drag.and_then(|drag| drag.target), Some(0));
        drag_step(
            &mut s,
            QuickAction::Raid,
            rune::Phase::Up,
            false,
            point(10.0, 16.0),
            [0.0, -34.0],
        );
        assert_eq!(s.home.quick.list()[0], QuickAction::Raid);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("the order was saved")
        };
        assert_eq!(
            call.body,
            Some(json!({ "expectedRevision": 2, "quickActions": ["raid", "poll", "clip"] }))
        );
    }

    #[test]
    fn chat_modes_switch_at_once_and_slow_mode_turns_on_with_its_wait() {
        let mut s = owner(&EVERY, false);
        press(&mut s, QuickAction::Slow);
        answer(&mut s);
        pick_wait(&mut s, 60);
        answer(&mut s);
        press(&mut s, QuickAction::EmoteOnly);
        answer(&mut s);
        press(&mut s, QuickAction::FollowersOnly);
        answer(&mut s);
        // Sub-only is on: pressing turns it off.
        press(&mut s, QuickAction::SubscribersOnly);
        answer(&mut s);
        press(&mut s, QuickAction::UniqueChat);
        assert_eq!(
            sent(&s),
            vec![
                json!({ "kind": "slow", "setting": { "kind": "on", "seconds": 30 } }),
                json!({ "kind": "slow", "setting": { "kind": "on", "seconds": 60 } }),
                json!({ "kind": "emotes_only", "enabled": true }),
                json!({ "kind": "followers", "setting": { "kind": "on", "minutes": 10 } }),
                json!({ "kind": "subscribers", "enabled": false }),
                json!({ "kind": "unique", "enabled": true }),
            ]
        );
        // One at a time: nothing more until Twitch answers.
        press(&mut s, QuickAction::EmoteOnly);
        assert_eq!(sent(&s).len(), 6);
        assert!(gate(&s, QuickAction::EmoteOnly).blocked.is_some());
    }

    #[test]
    fn clearing_chat_and_turning_shield_on_ask_first_and_shield_off_does_not() {
        let mut s = owner(&EVERY, false);
        press(&mut s, QuickAction::ClearChat);
        assert_eq!(s.home.dialog, Some(HomeDialog::ConfirmClear));
        assert!(sent(&s).is_empty(), "nothing before confirming");
        confirmed(&mut s);
        assert_eq!(s.home.dialog, None);
        answer(&mut s);
        press(&mut s, QuickAction::Shield);
        assert_eq!(s.home.dialog, Some(HomeDialog::ConfirmShield));
        confirmed(&mut s);
        assert_eq!(
            sent(&s),
            vec![
                json!({ "kind": "clear" }),
                json!({ "kind": "shield", "enabled": true })
            ]
        );

        let mut on = owner(&EVERY, true);
        press(&mut on, QuickAction::Shield);
        assert_eq!(on.home.dialog, None);
        assert_eq!(
            sent(&on),
            vec![json!({ "kind": "shield", "enabled": false })]
        );
    }

    #[test]
    fn an_announcement_is_typed_in_its_dialog_and_sent_in_its_colour() {
        let mut s = owner(&EVERY, false);
        press(&mut s, QuickAction::Announcement);
        assert_eq!(s.home.dialog, Some(HomeDialog::Announcement));
        s.moderation.announcement = TextEdit::new("Hunt starts now");
        s.moderation.color = 2;
        if let Some(channel) = s.channel() {
            moderation::announce(&mut s, &channel);
        }
        assert_eq!(
            sent(&s),
            vec![json!({ "kind": "announcement", "message": "Hunt starts now", "color": "green" })]
        );
    }

    #[test]
    fn a_shortcut_the_sign_in_does_not_allow_is_off_with_the_reason() {
        let mut s = owner(&["clear", "slow"], false);
        let shield = gate(&s, QuickAction::Shield);
        assert!(
            shield
                .blocked
                .as_deref()
                .is_some_and(|reason| reason.contains("does not allow Shield Mode")),
            "{shield:?}"
        );
        press(&mut s, QuickAction::Shield);
        assert_eq!(s.home.dialog, None);
        press(&mut s, QuickAction::Announcement);
        assert_eq!(s.home.dialog, None);
        assert!(sent(&s).is_empty());
        assert_eq!(gate(&s, QuickAction::Slow).blocked, None);
        assert_eq!(gate(&s, QuickAction::SubscribersOnly).on, Some(true));

        // Before the snapshot is read, every shortcut waits for it.
        let mut unread = State::default();
        crate::app::scenes::home(&mut unread);
        assert!(
            gate(&unread, QuickAction::Slow)
                .blocked
                .is_some_and(|reason| reason.starts_with("Reading"))
        );
        assert_eq!(gate(&unread, QuickAction::Poll).blocked, None);
    }

    #[test]
    fn the_snapshot_is_read_only_while_a_shortcut_is_in_the_strip_on_home() {
        let mut s = State::default();
        crate::app::scenes::home(&mut s);
        assert!(!watches(&s), "the default strip has no moderation shortcut");
        assert!(!moderation::watch_home(&mut s));
        s.home.quick.add(QuickAction::Slow);
        assert!(watches(&s));
        assert!(moderation::watch_home(&mut s));
        assert!(matches!(
            s.commands.sent.last(),
            Some(Command::Call(call)) if call.path == "/api/moderation/1001"
        ));
        s.page = crate::app::state::Page::Calls;
        assert!(!watches(&s), "not while Home is hidden");
    }
}
