//! The shown channel's chat modes as pills under the tabs: slow mode with its wait, followers-only with its age,
//! sub-only, emote-only, unique chat, the moderators' chat delay and Shield Mode. Where this person moderates they come
//! from the moderation snapshot (which alone has the delay and Shield Mode); elsewhere from the channel's public chat
//! settings. A pill opens its choices only when Twitch permits the change (`moderation::act`, one at a time, never
//! retried); otherwise it explains itself. Moderators also get a menu of every mode, and Shield Mode asks first.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, Icon, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Kit, Menu, MenuItem, Placement};
use serde_json::{Value, json};
use stream_contract::{
    TwitchModerationSnapshot, TwitchModerationSnapshotModeratorActionsItem as Action,
    TwitchModerationSnapshotModeratorSettings as Settings,
    TwitchModerationSnapshotModeratorShield as Shield,
};

use super::ChatView;
use super::header::{self, HeaderMenu};
use crate::app::pages::moderation;
use crate::app::state::State;
use crate::app::{icons, theme, ui};

/// A chat mode the header shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    Slow,
    Followers,
    Subscribers,
    Emotes,
    Unique,
    Delay,
    Shield,
}

impl Pill {
    pub const ALL: [Pill; 7] = [
        Pill::Slow,
        Pill::Followers,
        Pill::Subscribers,
        Pill::Emotes,
        Pill::Unique,
        Pill::Delay,
        Pill::Shield,
    ];

    fn key(self) -> &'static str {
        match self {
            Pill::Slow => "slow",
            Pill::Followers => "followers",
            Pill::Subscribers => "subscribers",
            Pill::Emotes => "emotes",
            Pill::Unique => "unique",
            Pill::Delay => "delay",
            Pill::Shield => "shield",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Pill::Slow => "Slow mode",
            Pill::Followers => "Followers-only",
            Pill::Subscribers => "Sub-only",
            Pill::Emotes => "Emote-only",
            Pill::Unique => "Unique chat",
            Pill::Delay => "Chat delay",
            Pill::Shield => "Shield Mode",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Pill::Slow => &icons::CLOCK,
            Pill::Followers => &icons::HEART,
            Pill::Subscribers => &icons::STAR,
            Pill::Emotes => &icons::SMILE,
            Pill::Unique => &icons::COPY_X,
            Pill::Delay => &icons::EYE_OFF,
            Pill::Shield => &icons::SHIELD,
        }
    }

    /// The moderation action that changes it.
    pub fn action(self) -> Action {
        match self {
            Pill::Slow => Action::Slow,
            Pill::Followers => Action::Followers,
            Pill::Subscribers => Action::Subscribers,
            Pill::Emotes => Action::EmotesOnly,
            Pill::Unique => Action::Unique,
            Pill::Delay => Action::Delay,
            Pill::Shield => Action::Shield,
        }
    }
}

/// A channel's chat modes as the header knows them. `None` for slow, followers and delay means off; `shield` is
/// `None` where it is not known (Twitch shows it only to moderators).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub slow: Option<u32>,
    pub followers: Option<u32>,
    pub subscribers: bool,
    pub emotes: bool,
    pub unique: bool,
    pub delay: Option<u32>,
    pub shield: Option<bool>,
}

fn whole(value: Option<f64>) -> u32 {
    value.map_or(0, |value| {
        value.round().clamp(0.0, f64::from(u32::MAX)) as u32
    })
}

impl Modes {
    pub fn on(&self, pill: Pill) -> bool {
        match pill {
            Pill::Slow => self.slow.is_some(),
            Pill::Followers => self.followers.is_some(),
            Pill::Subscribers => self.subscribers,
            Pill::Emotes => self.emotes,
            Pill::Unique => self.unique,
            Pill::Delay => self.delay.is_some(),
            Pill::Shield => self.shield == Some(true),
        }
    }

    /// The pill's text: its name, with the wait or age when it has one.
    pub fn label(&self, pill: Pill) -> String {
        match (pill, self.slow, self.followers, self.delay) {
            (Pill::Slow, Some(seconds), _, _) => format!("Slow {}", seconds_short(seconds)),
            (Pill::Followers, _, Some(0), _) => "Followers-only".into(),
            (Pill::Followers, _, Some(minutes), _) => {
                format!("Followers {}", minutes_short(minutes))
            }
            (Pill::Delay, _, _, Some(seconds)) => format!("Delay {seconds}s"),
            (Pill::Shield, ..) => "Shield".into(),
            (pill, ..) => pill.name().into(),
        }
    }

    /// What the mode does, in a sentence.
    pub fn describe(&self, pill: Pill) -> String {
        match pill {
            Pill::Slow => format!(
                "Slow mode: viewers wait {} between messages.",
                seconds_long(self.slow.unwrap_or(0))
            ),
            Pill::Followers => match self.followers {
                Some(0) | None => "Followers-only: only followers can chat.".into(),
                Some(minutes) => format!(
                    "Followers-only: viewers must have followed for {}.",
                    minutes_long(minutes)
                ),
            },
            Pill::Subscribers => "Sub-only: only subscribers can chat.".into(),
            Pill::Emotes => "Emote-only: messages may contain only emotes.".into(),
            Pill::Unique => "Unique chat: viewers cannot repeat the same message.".into(),
            Pill::Delay => format!(
                "Chat delay: viewers see messages {} seconds late, so moderators can remove them first.",
                self.delay.unwrap_or(0)
            ),
            Pill::Shield => {
                "Shield Mode is on: Twitch applies the channel's stricter safety settings.".into()
            }
        }
    }
}

fn seconds_short(seconds: u32) -> String {
    if seconds >= 60 && seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

fn seconds_long(seconds: u32) -> String {
    match seconds {
        1 => "1 second".into(),
        60 => "1 minute".into(),
        seconds if seconds > 60 && seconds.is_multiple_of(60) => {
            format!("{} minutes", seconds / 60)
        }
        seconds => format!("{seconds} seconds"),
    }
}

fn minutes_short(minutes: u32) -> String {
    match minutes {
        minutes if minutes >= 43_200 && minutes.is_multiple_of(43_200) => {
            format!("{}mo", minutes / 43_200)
        }
        minutes if minutes >= 10_080 && minutes.is_multiple_of(10_080) => {
            format!("{}w", minutes / 10_080)
        }
        minutes if minutes >= 1440 && minutes.is_multiple_of(1440) => {
            format!("{}d", minutes / 1440)
        }
        minutes if minutes >= 60 && minutes.is_multiple_of(60) => format!("{}h", minutes / 60),
        minutes => format!("{minutes}m"),
    }
}

fn minutes_long(minutes: u32) -> String {
    let (count, unit) = match minutes {
        minutes if minutes >= 43_200 && minutes.is_multiple_of(43_200) => {
            (minutes / 43_200, "month")
        }
        minutes if minutes >= 10_080 && minutes.is_multiple_of(10_080) => {
            (minutes / 10_080, "week")
        }
        minutes if minutes >= 1440 && minutes.is_multiple_of(1440) => (minutes / 1440, "day"),
        minutes if minutes >= 60 && minutes.is_multiple_of(60) => (minutes / 60, "hour"),
        minutes => (minutes, "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// `channel`'s modes: from the moderation snapshot where this person moderates and Twitch shared the settings, else
/// from its public chat settings.
pub fn read(s: &State, channel: &str) -> Option<Modes> {
    if let Some(TwitchModerationSnapshot::Moderator {
        settings: Settings::Ready { value },
        shield,
        ..
    }) = s.moderation.snapshots.get(channel)
    {
        return Some(Modes {
            slow: value.slow_mode.then(|| whole(value.slow_mode_wait_time)),
            followers: value
                .follower_mode
                .then(|| whole(value.follower_mode_duration)),
            subscribers: value.subscriber_mode,
            emotes: value.emote_mode,
            unique: value.unique_chat_mode,
            delay: (value.non_moderator_chat_delay == Some(true))
                .then(|| whole(value.non_moderator_chat_delay_duration)),
            shield: match shield {
                Shield::Ready { value } => Some(*value),
                Shield::Unavailable { .. } => None,
            },
        });
    }
    s.chat.header.modes.get(channel).map(|modes| Modes {
        slow: modes
            .slow_seconds
            .map(|seconds| u32::try_from(seconds).unwrap_or(0)),
        followers: modes
            .follower_minutes
            .map(|minutes| u32::try_from(minutes).unwrap_or(0)),
        subscribers: modes.subscribers,
        emotes: modes.emotes,
        unique: modes.unique,
        delay: None,
        shield: None,
    })
}

/// Whether this person may change `pill` in `channel` now; otherwise why not.
pub fn gate(s: &State, channel: &str, pill: Pill) -> Result<(), String> {
    if !moderation::moderates(s, channel) {
        return Err("Only the channel's broadcaster and moderators can change chat modes.".into());
    }
    if !moderation::permits(s, channel, pill.action()) {
        return Err(
            "Your Twitch sign-in cannot change this here: use Update Twitch permissions in the mod tools."
                .into(),
        );
    }
    if s.moderation.busy {
        return Err("Waiting for Twitch to answer the last moderation action.".into());
    }
    Ok(())
}

/// A change to one mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Off,
    /// On, with a wait or age where the mode has one (seconds for slow mode and the delay, minutes for followers).
    On(u32),
}

/// The moderation command for `change`.
pub fn command(pill: Pill, change: Change) -> Value {
    let on = change != Change::Off;
    let amount = match change {
        Change::On(amount) => amount,
        Change::Off => 0,
    };
    let setting = |unit: &str| {
        if on {
            let mut setting = json!({ "kind": "on" });
            setting[unit] = json!(amount);
            setting
        } else {
            json!({ "kind": "off" })
        }
    };
    match pill {
        Pill::Slow => json!({ "kind": "slow", "setting": setting("seconds") }),
        Pill::Followers => json!({ "kind": "followers", "setting": setting("minutes") }),
        Pill::Delay => json!({ "kind": "delay", "setting": setting("seconds") }),
        Pill::Subscribers => json!({ "kind": "subscribers", "enabled": on }),
        Pill::Emotes => json!({ "kind": "emotes_only", "enabled": on }),
        Pill::Unique => json!({ "kind": "unique", "enabled": on }),
        Pill::Shield => json!({ "kind": "shield", "enabled": on }),
    }
}

/// What turning `pill` on uses when no wait or age was chosen.
fn default_on(pill: Pill) -> Change {
    match pill {
        Pill::Slow => Change::On(moderation::SLOW_DEFAULT),
        Pill::Followers => Change::On(moderation::FOLLOWERS_DEFAULT),
        Pill::Delay => Change::On(2),
        _ => Change::On(0),
    }
}

/// Changes `pill` in `channel` (shown in `view`, whose menu closes), when permitted. Turning Shield Mode on asks first.
pub fn change(s: &mut State, view: ChatView, channel: &str, pill: Pill, change: Change) {
    s.chat.view_mut(view).menu = None;
    if let Err(reason) = gate(s, channel, pill) {
        s.chat.header.error = Some(reason);
        return;
    }
    if pill == Pill::Shield && change != Change::Off {
        s.chat.header.confirm_shield = Some(channel.to_string());
        return;
    }
    moderation::act(s, channel, command(pill, change));
}

fn confirm_shield(s: &mut State) {
    let Some(channel) = s.chat.header.confirm_shield.take() else {
        return;
    };
    if gate(s, &channel, Pill::Shield).is_ok() {
        moderation::act(s, &channel, command(Pill::Shield, Change::On(0)));
    }
}

/// The waits or ages a pill's menu offers, with their labels.
fn choices(pill: Pill) -> &'static [(&'static str, u32)] {
    match pill {
        Pill::Slow => &[
            ("3 seconds", 3),
            ("5 seconds", 5),
            ("10 seconds", 10),
            ("20 seconds", 20),
            ("30 seconds", 30),
            ("1 minute", 60),
            ("2 minutes", 120),
        ],
        Pill::Followers => &[
            ("Any follower", 0),
            ("10 minutes", 10),
            ("30 minutes", 30),
            ("1 hour", 60),
            ("1 day", 1440),
            ("1 week", 10_080),
            ("1 month", 43_200),
            ("3 months", 129_600),
        ],
        Pill::Delay => &[("2 seconds", 2), ("4 seconds", 4), ("6 seconds", 6)],
        _ => &[],
    }
}

fn current(modes: &Modes, pill: Pill) -> Option<u32> {
    match pill {
        Pill::Slow => modes.slow,
        Pill::Followers => modes.followers,
        Pill::Delay => modes.delay,
        _ => None,
    }
}

/// One pill: tinted while on. A permitted one opens its choices; otherwise it only explains.
fn pill(
    s: &State,
    k: &Kit,
    layer: &mut Vec<El>,
    view: ChatView,
    modes: &Modes,
    channel: &str,
    pill: Pill,
) -> El {
    let r = theme::rose();
    let tone = if pill == Pill::Shield { r.love } else { r.iris };
    let allowed = gate(s, channel, pill);
    let mut help = modes.describe(pill);
    if let Err(reason) = &allowed {
        help = format!("{help}\n{reason}");
    }
    let face = row()
        .key(view.key(&format!("chat-mode-{}", pill.key())))
        .h(22.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(11.0)
        .fill(k.alpha(tone, 0.14))
        .border(1.0, k.alpha(tone, 0.32))
        .help(help)
        .child(icon(pill.icon(), 12.0).color(tone))
        .child(text(modes.label(pill)).font(k.ty.small_medium).color(tone));
    if allowed.is_err() {
        return face;
    }
    let open = s.chat.view(view).menu == Some(HeaderMenu::Pill(pill));
    let trigger = face
        .cursor(rune::Cursor::Pointer)
        .hover(k.alpha(tone, 0.24))
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            header::toggle_menu(s, view, HeaderMenu::Pill(pill))
        });
    let mut menu = Menu::new(view.key(&format!("chat-mode-menu-{}", pill.key())))
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomStart)
        .min_width(200.0)
        .on_close(move |s: &mut Shell| {
            let s = s.stream_mut();
            s.chat.view_mut(view).menu = None
        });
    let options = choices(pill);
    if !options.is_empty() {
        menu = menu.group_label(match pill {
            Pill::Followers => "Followed for at least",
            Pill::Delay => "Delay for viewers",
            _ => "Wait between messages",
        });
        let chosen = current(modes, pill);
        for (label, amount) in options {
            let amount = *amount;
            let channel = channel.to_string();
            menu = menu.item(
                MenuItem::new(*label)
                    .checked(chosen == Some(amount))
                    .on_select(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        change(s, view, &channel, pill, Change::On(amount))
                    }),
            );
        }
        menu = menu.separator();
    }
    let channel = channel.to_string();
    menu.item(
        MenuItem::new(format!("Turn off {}", pill.name().to_lowercase())).on_select(
            move |s: &mut Shell| {
                let s = s.stream_mut();
                change(s, view, &channel, pill, Change::Off)
            },
        ),
    )
    .build(k, layer)
}

/// Every mode, for a moderator to turn on or off.
fn all_modes(
    s: &State,
    k: &Kit,
    layer: &mut Vec<El>,
    view: ChatView,
    modes: &Modes,
    channel: &str,
) -> El {
    let open = s.chat.view(view).menu == Some(HeaderMenu::Modes);
    let trigger = Button::new("Modes")
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .help("Turn chat modes on or off")
        .expanded(open)
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            header::toggle_menu(s, view, HeaderMenu::Modes)
        })
        .build(k)
        .key(view.key("chat-modes"));
    let mut menu = Menu::new(view.key("chat-modes-menu"))
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomEnd)
        .min_width(240.0)
        .on_close(move |s: &mut Shell| {
            let s = s.stream_mut();
            s.chat.view_mut(view).menu = None
        })
        .group_label("Chat modes");
    for each in Pill::ALL {
        if each == Pill::Shield && modes.shield.is_none() {
            continue;
        }
        let on = modes.on(each);
        let blocked = gate(s, channel, each).err();
        let mut item = MenuItem::new(each.name())
            .icon(each.icon())
            .checked(on)
            .disabled(blocked.is_some());
        if let Some(reason) = blocked {
            item = item.description(reason);
        } else if on {
            item = item.description(modes.label(each));
        }
        let next = if on { Change::Off } else { default_on(each) };
        let channel = channel.to_string();
        menu = menu.item(item.on_select(move |s: &mut Shell| {
            let s = s.stream_mut();
            change(s, view, &channel, each, next)
        }));
    }
    menu.build(k, layer)
}

/// The modes strip: the modes that are on, then (for moderators) the menu of every mode. Nothing when no mode is on
/// and nothing can be changed.
pub fn strip(s: &State, k: &Kit, layer: &mut Vec<El>, view: ChatView) -> Option<El> {
    let channel = view.channel(s)?.user_id.to_string();
    let modes = read(s, &channel)?;
    let moderates = moderation::moderates(s, &channel);
    let on: Vec<Pill> = Pill::ALL
        .into_iter()
        .filter(|each| modes.on(*each))
        .collect();
    if on.is_empty() && !moderates {
        return None;
    }
    let mut pills = row().key(view.key("chat-modes-row")).gap(4.0).center_y();
    if on.is_empty() {
        pills = pills.child(ui::caption(k, "No chat modes on"));
    }
    for each in on {
        pills = pills.child(pill(s, k, layer, view, &modes, &channel, each));
    }
    let mut strip = row()
        .key(view.key("chat-modes-strip"))
        .w_full()
        .h(30.0)
        .px(12.0)
        .gap(4.0)
        .center_y()
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(pills)
                .scroll_x()
                .scroll_edge_fade(16.0),
        );
    strip = if moderates {
        strip.child(all_modes(s, k, layer, view, &modes, &channel))
    } else {
        strip.child(
            row()
                .key(view.key("chat-modes-info"))
                .w(20.0)
                .h(20.0)
                .center()
                .help("Shield Mode, the chat delay and the pinned message show only to the channel's moderators.")
                .child(icon(&icons::INFO, 13.0).color(k.c.icon_faint)),
        )
    };
    Some(strip)
}

/// Turning Shield Mode on, confirmed.
pub fn dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    if s.chat.header.confirm_shield.is_none() {
        return;
    }
    let buttons = row()
        .w_full()
        .gap(8.0)
        .child(rune::spacer())
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.chat.header.confirm_shield = None
                })
                .build(k),
        )
        .child(
            Button::new("Turn on Shield Mode")
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut Shell| confirm_shield(s.stream_mut()))
                .build(k)
                .key("chat-shield-confirm"),
        );
    Dialog::new("chat-shield-dialog", "Turn on Shield Mode?")
        .description(
            "Twitch applies this channel's stricter Shield Mode settings until it is turned off.",
        )
        .open(true)
        .width(420.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.chat.header.confirm_shield = None
        })
        .child(buttons)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::Command;

    fn moderator(actions: serde_json::Value) -> TwitchModerationSnapshot {
        serde_json::from_value(json!({
            "kind": "moderator", "actorId": "1001", "channelId": "1001", "role": "broadcaster",
            "actions": actions, "readable": ["pins", "shield"], "missingScopes": [],
            "settings": { "kind": "ready", "value": {
                "slow_mode": true, "slow_mode_wait_time": 30, "follower_mode": true, "follower_mode_duration": 1440,
                "subscriber_mode": false, "emote_mode": false, "unique_chat_mode": true,
                "non_moderator_chat_delay": true, "non_moderator_chat_delay_duration": 4
            }},
            "pinned": { "kind": "ready", "value": null },
            "shield": { "kind": "ready", "value": false },
            "feed": { "streams": [], "held": [], "suspicious": [], "activity": [] }
        }))
        .expect("snapshot")
    }

    fn owner_chat() -> State {
        let mut s = State::default();
        super::super::apply(
            &mut s,
            crate::service::chat::ChatEvent::Channels(vec![super::super::test_support::channel(
                "1001",
                "sampleviewer",
                "own",
            )]),
        );
        s
    }

    #[test]
    fn modes_come_from_the_moderation_snapshot_before_public_settings() {
        let mut s = owner_chat();
        s.chat.header.modes.insert(
            "1001".into(),
            serde_json::from_value(json!({ "channelId": "1001", "slowSeconds": null, "followerMinutes": 0,
                "subscribers": true, "emotes": false, "unique": false, "fetchedAt": "2026-11-13T12:00:00.000Z" }))
            .expect("modes"),
        );
        let public = read(&s, "1001").expect("public");
        assert_eq!(public.followers, Some(0));
        assert!(public.subscribers && public.shield.is_none() && public.delay.is_none());
        assert_eq!(public.label(Pill::Followers), "Followers-only");

        s.moderation
            .snapshots
            .insert("1001".into(), moderator(json!(["slow"])));
        let modes = read(&s, "1001").expect("moderated");
        assert_eq!(
            modes,
            Modes {
                slow: Some(30),
                followers: Some(1440),
                subscribers: false,
                emotes: false,
                unique: true,
                delay: Some(4),
                shield: Some(false),
            }
        );
        assert_eq!(modes.label(Pill::Slow), "Slow 30s");
        assert_eq!(modes.label(Pill::Followers), "Followers 1d");
        assert_eq!(modes.label(Pill::Delay), "Delay 4s");
        assert!(modes.describe(Pill::Followers).contains("1 day"));
    }

    #[test]
    fn pills_change_modes_only_where_permitted() {
        let mut s = owner_chat();
        // A viewer: informational, nothing sent.
        s.moderation.snapshots.insert(
            "1001".into(),
            serde_json::from_value(
                json!({ "kind": "viewer", "actorId": "1001", "channelId": "1001" }),
            )
            .expect("viewer"),
        );
        change(&mut s, ChatView::Main, "1001", Pill::Slow, Change::Off);
        assert!(s.commands.sent.is_empty());
        assert!(
            s.chat
                .header
                .error
                .as_deref()
                .is_some_and(|error| error.contains("moderators"))
        );
        // A moderator whose sign-in lacks the action.
        s.moderation
            .snapshots
            .insert("1001".into(), moderator(json!(["slow"])));
        assert!(gate(&s, "1001", Pill::Unique).is_err());
        assert!(gate(&s, "1001", Pill::Slow).is_ok());
        change(&mut s, ChatView::Main, "1001", Pill::Unique, Change::Off);
        assert!(s.commands.sent.is_empty());
        // Permitted: one action at a time.
        change(&mut s, ChatView::Main, "1001", Pill::Slow, Change::On(10));
        let sent: Vec<Option<Value>> = s
            .commands
            .sent
            .iter()
            .filter_map(|command| match command {
                Command::Call(call) => Some(call.body.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            vec![Some(
                json!({ "kind": "slow", "setting": { "kind": "on", "seconds": 10 } })
            )]
        );
        assert!(
            gate(&s, "1001", Pill::Slow).is_err(),
            "busy until Twitch answers"
        );
    }

    #[test]
    fn shield_mode_asks_first_and_commands_match_the_service() {
        let mut s = owner_chat();
        s.moderation
            .snapshots
            .insert("1001".into(), moderator(json!(["shield"])));
        change(&mut s, ChatView::Main, "1001", Pill::Shield, Change::On(0));
        assert!(s.commands.sent.is_empty());
        assert_eq!(s.chat.header.confirm_shield.as_deref(), Some("1001"));
        confirm_shield(&mut s);
        assert!(s.chat.header.confirm_shield.is_none());
        assert_eq!(s.commands.sent.len(), 1);

        assert_eq!(
            command(Pill::Followers, Change::On(10)),
            json!({ "kind": "followers", "setting": { "kind": "on", "minutes": 10 } })
        );
        assert_eq!(
            command(Pill::Delay, Change::Off),
            json!({ "kind": "delay", "setting": { "kind": "off" } })
        );
        assert_eq!(
            command(Pill::Emotes, Change::On(0)),
            json!({ "kind": "emotes_only", "enabled": true })
        );
        assert_eq!(
            command(Pill::Unique, Change::Off),
            json!({ "kind": "unique", "enabled": false })
        );
    }
}
