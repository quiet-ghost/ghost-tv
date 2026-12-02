//! Twitch-style slash commands typed in the chat composer: the commands offered as you type `/`, and parsing a line
//! into a typed command. Commands that name a user carry the login; the chat resolves it to a Twitch user ID before
//! anything is sent. Parsing never sends anything: bad usage is an error shown under the composer.

use serde_json::{Value, json};
use stream_contract::TwitchModerationSnapshotModeratorActionsItem as Action;

/// Twitch's longest timeout: 14 days.
const MAX_TIMEOUT: u32 = 1_209_600;
/// A timeout without a duration lasts ten minutes, as on Twitch.
const DEFAULT_TIMEOUT: u32 = 600;
/// Slow mode without a duration waits 30 seconds, as on Twitch.
const DEFAULT_SLOW: u32 = 30;
/// Followers-only mode's longest wait: 90 days, in minutes.
const MAX_FOLLOWERS: u32 = 129_600;
const MAX_MESSAGE: usize = 500;
const MAX_MARKER: usize = 140;

/// One command the composer offers: its name without the slash, how to use it, what it does, and the Twitch action
/// it needs (`None`: available to everyone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub name: &'static str,
    pub usage: &'static str,
    pub hint: &'static str,
    pub action: Option<Action>,
}

const fn spec(
    name: &'static str,
    usage: &'static str,
    hint: &'static str,
    action: Option<Action>,
) -> Spec {
    Spec {
        name,
        usage,
        hint,
        action,
    }
}

/// Every command, in the order the composer lists them.
pub const COMMANDS: &[Spec] = &[
    spec(
        "ban",
        "/ban user [reason]",
        "Ban a user from chat",
        Some(Action::Ban),
    ),
    spec("unban", "/unban user", "Lift a ban", Some(Action::Unban)),
    spec(
        "timeout",
        "/timeout user [duration] [reason]",
        "Time a user out (10m if no duration; 30s, 5m, 1h, 2d, 1w)",
        Some(Action::Timeout),
    ),
    spec(
        "untimeout",
        "/untimeout user",
        "End a timeout",
        Some(Action::Unban),
    ),
    spec(
        "warn",
        "/warn user reason",
        "Warn a user",
        Some(Action::Warn),
    ),
    spec(
        "delete",
        "/delete",
        "Delete the message you picked or are replying to",
        Some(Action::Delete),
    ),
    spec(
        "clear",
        "/clear",
        "Clear chat for everyone",
        Some(Action::Clear),
    ),
    spec(
        "slow",
        "/slow [seconds]",
        "Slow mode (30 seconds if none; 3 to 120)",
        Some(Action::Slow),
    ),
    spec(
        "slowoff",
        "/slowoff",
        "Turn slow mode off",
        Some(Action::Slow),
    ),
    spec(
        "followers",
        "/followers [duration]",
        "Followers-only (any follower if none; 10m, 1h, 1d, 1w)",
        Some(Action::Followers),
    ),
    spec(
        "followersoff",
        "/followersoff",
        "Turn followers-only off",
        Some(Action::Followers),
    ),
    spec(
        "subscribers",
        "/subscribers",
        "Subscribers-only chat",
        Some(Action::Subscribers),
    ),
    spec(
        "subscribersoff",
        "/subscribersoff",
        "Turn subscribers-only off",
        Some(Action::Subscribers),
    ),
    spec(
        "emoteonly",
        "/emoteonly",
        "Emote-only chat",
        Some(Action::EmotesOnly),
    ),
    spec(
        "emoteonlyoff",
        "/emoteonlyoff",
        "Turn emote-only off",
        Some(Action::EmotesOnly),
    ),
    spec(
        "uniquechat",
        "/uniquechat",
        "Reject repeated messages",
        Some(Action::Unique),
    ),
    spec(
        "uniquechatoff",
        "/uniquechatoff",
        "Turn unique chat off",
        Some(Action::Unique),
    ),
    spec(
        "announce",
        "/announce message",
        "Announce in the channel's colour",
        Some(Action::Announcement),
    ),
    spec(
        "announceblue",
        "/announceblue message",
        "Announce in blue",
        Some(Action::Announcement),
    ),
    spec(
        "announcegreen",
        "/announcegreen message",
        "Announce in green",
        Some(Action::Announcement),
    ),
    spec(
        "announceorange",
        "/announceorange message",
        "Announce in orange",
        Some(Action::Announcement),
    ),
    spec(
        "announcepurple",
        "/announcepurple message",
        "Announce in purple",
        Some(Action::Announcement),
    ),
    spec(
        "shoutout",
        "/shoutout channel",
        "Send a Shoutout",
        Some(Action::Shoutout),
    ),
    spec(
        "raid",
        "/raid channel",
        "Raid another channel",
        Some(Action::Raid),
    ),
    spec(
        "unraid",
        "/unraid",
        "Cancel the raid",
        Some(Action::CancelRaid),
    ),
    spec(
        "marker",
        "/marker [description]",
        "Add a stream marker",
        Some(Action::Marker),
    ),
    spec(
        "mod",
        "/mod user",
        "Make a user a moderator",
        Some(Action::AddModerator),
    ),
    spec(
        "unmod",
        "/unmod user",
        "Remove a moderator",
        Some(Action::RemoveModerator),
    ),
    spec(
        "vip",
        "/vip user",
        "Make a user a VIP",
        Some(Action::AddVip),
    ),
    spec(
        "unvip",
        "/unvip user",
        "Remove a VIP",
        Some(Action::RemoveVip),
    ),
    spec("user", "/user user", "Open a user's card", None),
    spec(
        "me",
        "/me message",
        "Not available: Twitch's chat API sends no /me actions",
        None,
    ),
    spec("help", "/help", "List the commands", None),
];

/// The command `name` names (without the slash, any case).
pub fn find(name: &str) -> Option<&'static Spec> {
    COMMANDS
        .iter()
        .find(|spec| spec.name.eq_ignore_ascii_case(name))
}

/// What the composer suggests for `text`: while it is a slash and the start of a name (no space yet), the commands
/// starting with it that `allowed` lets this person use. `None` when the text is not a command being named.
pub fn suggestions(text: &str, allowed: impl Fn(Action) -> bool) -> Option<Vec<&'static Spec>> {
    let typed = text.strip_prefix('/')?;
    if typed.chars().any(char::is_whitespace) {
        return None;
    }
    let typed = typed.to_ascii_lowercase();
    Some(
        COMMANDS
            .iter()
            .filter(|spec| spec.name.starts_with(&typed))
            .filter(|spec| spec.action.is_none_or(&allowed))
            .collect(),
    )
}

/// The command the composer's text has fully named (`/ban viewer` names /ban), for its usage hint.
pub fn named(text: &str) -> Option<&'static Spec> {
    let (name, _) = text.strip_prefix('/')?.split_once(char::is_whitespace)?;
    find(name)
}

/// An announcement's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Primary,
    Blue,
    Green,
    Orange,
    Purple,
}

impl Color {
    fn wire(self) -> &'static str {
        match self {
            Color::Primary => "primary",
            Color::Blue => "blue",
            Color::Green => "green",
            Color::Orange => "orange",
            Color::Purple => "purple",
        }
    }
}

/// What a command does to the user it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserAction {
    Ban {
        reason: String,
    },
    /// Lifts a ban or a timeout (`/unban`, `/untimeout`).
    Unban,
    Timeout {
        seconds: u32,
        reason: String,
    },
    Warn {
        reason: String,
    },
    Mod,
    Unmod,
    Vip,
    Unvip,
    /// The user's channel is raided.
    Raid,
    /// The user's channel gets a Shoutout.
    Shoutout,
}

impl UserAction {
    /// The command that names it, for messages about it.
    pub fn name(&self) -> &'static str {
        match self {
            UserAction::Ban { .. } => "ban",
            UserAction::Unban => "unban",
            UserAction::Timeout { .. } => "timeout",
            UserAction::Warn { .. } => "warn",
            UserAction::Mod => "mod",
            UserAction::Unmod => "unmod",
            UserAction::Vip => "vip",
            UserAction::Unvip => "unvip",
            UserAction::Raid => "raid",
            UserAction::Shoutout => "shoutout",
        }
    }

    /// The Twitch action it needs.
    pub fn action(&self) -> Action {
        match self {
            UserAction::Ban { .. } => Action::Ban,
            UserAction::Unban => Action::Unban,
            UserAction::Timeout { .. } => Action::Timeout,
            UserAction::Warn { .. } => Action::Warn,
            UserAction::Mod => Action::AddModerator,
            UserAction::Unmod => Action::RemoveModerator,
            UserAction::Vip => Action::AddVip,
            UserAction::Unvip => Action::RemoveVip,
            UserAction::Raid => Action::Raid,
            UserAction::Shoutout => Action::Shoutout,
        }
    }

    /// The moderation command for the user with this Twitch ID.
    pub fn command(&self, user_id: &str) -> Value {
        let only = |kind: &str| json!({ "kind": kind, "userId": user_id });
        match self {
            UserAction::Ban { reason } => {
                json!({ "kind": "ban", "userId": user_id, "reason": reason })
            }
            UserAction::Unban => only("unban"),
            UserAction::Timeout { seconds, reason } => {
                json!({ "kind": "timeout", "userId": user_id, "seconds": seconds, "reason": reason })
            }
            UserAction::Warn { reason } => {
                json!({ "kind": "warn", "userId": user_id, "reason": reason })
            }
            UserAction::Mod => only("add_moderator"),
            UserAction::Unmod => only("remove_moderator"),
            UserAction::Vip => only("add_vip"),
            UserAction::Unvip => only("remove_vip"),
            UserAction::Raid => only("raid"),
            UserAction::Shoutout => only("shoutout"),
        }
    }
}

/// A channel-wide change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelAction {
    Clear,
    /// Slow mode with this wait in seconds, or off.
    Slow(Option<u32>),
    /// Followers-only with this follow age in minutes, or off.
    Followers(Option<u32>),
    Subscribers(bool),
    EmoteOnly(bool),
    UniqueChat(bool),
    Announce {
        color: Color,
        message: String,
    },
    Unraid,
    Marker(String),
}

impl ChannelAction {
    pub fn action(&self) -> Action {
        match self {
            ChannelAction::Clear => Action::Clear,
            ChannelAction::Slow(_) => Action::Slow,
            ChannelAction::Followers(_) => Action::Followers,
            ChannelAction::Subscribers(_) => Action::Subscribers,
            ChannelAction::EmoteOnly(_) => Action::EmotesOnly,
            ChannelAction::UniqueChat(_) => Action::Unique,
            ChannelAction::Announce { .. } => Action::Announcement,
            ChannelAction::Unraid => Action::CancelRaid,
            ChannelAction::Marker(_) => Action::Marker,
        }
    }

    pub fn command(&self) -> Value {
        let timed = |kind: &str, unit: &str, value: Option<u32>| match value {
            Some(value) => json!({ "kind": kind, "setting": { "kind": "on", unit: value } }),
            None => json!({ "kind": kind, "setting": { "kind": "off" } }),
        };
        match self {
            ChannelAction::Clear => json!({ "kind": "clear" }),
            ChannelAction::Slow(seconds) => timed("slow", "seconds", *seconds),
            ChannelAction::Followers(minutes) => timed("followers", "minutes", *minutes),
            ChannelAction::Subscribers(on) => json!({ "kind": "subscribers", "enabled": on }),
            ChannelAction::EmoteOnly(on) => json!({ "kind": "emotes_only", "enabled": on }),
            ChannelAction::UniqueChat(on) => json!({ "kind": "unique", "enabled": on }),
            ChannelAction::Announce { color, message } => {
                json!({ "kind": "announcement", "message": message, "color": color.wire() })
            }
            ChannelAction::Unraid => json!({ "kind": "cancel_raid" }),
            ChannelAction::Marker(description) => {
                json!({ "kind": "marker", "description": description })
            }
        }
    }
}

/// A parsed composer line that starts with a slash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCommand {
    /// Acts on the user named by `login`, once it is resolved.
    User {
        login: String,
        act: UserAction,
    },
    Channel(ChannelAction),
    /// Deletes the picked (or replied-to) message.
    Delete,
    /// Opens the user's card.
    Card {
        login: String,
    },
    /// Lists the commands.
    Help,
}

/// A Twitch login from what was typed: an optional `@`, any case, 1 to 25 letters, digits or underscores.
pub fn login(typed: &str) -> Option<String> {
    let login = typed.trim_start_matches('@').to_ascii_lowercase();
    let valid = (1..=25).contains(&login.len())
        && login
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    valid.then_some(login)
}

/// A duration such as `90`, `30s`, `5m`, `1h`, `2d` or `1w`, in seconds; a bare number counts `bare` seconds each.
pub(crate) fn duration(typed: &str, bare: u32) -> Option<u32> {
    let typed = typed.to_ascii_lowercase();
    let (number, unit) = match typed.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((at, _)) => typed.split_at(at),
        None => (typed.as_str(), ""),
    };
    let unit = match unit {
        "" => bare,
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 604_800,
        _ => return None,
    };
    number.parse::<u32>().ok()?.checked_mul(unit)
}

/// The rest of the line after the first `count` words, trimmed.
fn rest(args: &str, count: usize) -> String {
    let mut rest = args.trim();
    for _ in 0..count {
        rest = rest
            .split_once(char::is_whitespace)
            .map_or("", |(_, after)| after.trim_start());
    }
    rest.trim().to_string()
}

/// Parses a composer line. `None`: not a command (no leading slash); otherwise the command, or why it cannot be sent.
pub fn parse(text: &str) -> Option<Result<ChatCommand, String>> {
    let body = text.trim().strip_prefix('/')?;
    let (name, args) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
    let Some(spec) = find(name) else {
        return Some(Err(format!(
            "/{name} is not a chat command. Type /help for the list; nothing was sent."
        )));
    };
    Some(command(spec, args.trim()))
}

fn usage(spec: &Spec) -> String {
    format!("Use {}. Nothing was sent.", spec.usage)
}

fn command(spec: &Spec, args: &str) -> Result<ChatCommand, String> {
    let words: Vec<&str> = args.split_whitespace().collect();
    let user = |act: UserAction| match words.first().and_then(|typed| login(typed)) {
        Some(login) => Ok(ChatCommand::User { login, act }),
        None => Err(usage(spec)),
    };
    let channel = |change: ChannelAction| Ok(ChatCommand::Channel(change));
    let bare = |command: ChatCommand| {
        if words.is_empty() {
            Ok(command)
        } else {
            Err(format!(
                "{} takes nothing after it. Nothing was sent.",
                spec.usage
            ))
        }
    };
    let reason = |after: usize| {
        let reason = rest(args, after);
        if reason.chars().count() > MAX_MESSAGE {
            Err(format!(
                "Keep the reason to {MAX_MESSAGE} characters. Nothing was sent."
            ))
        } else {
            Ok(reason)
        }
    };
    let announce = |color: Color| {
        let message = args.trim().to_string();
        match message.chars().count() {
            0 => Err(usage(spec)),
            count if count > MAX_MESSAGE => Err(format!(
                "Announcements are limited to {MAX_MESSAGE} characters. Nothing was sent."
            )),
            _ => channel(ChannelAction::Announce { color, message }),
        }
    };
    match spec.name {
        "ban" => user(UserAction::Ban { reason: reason(1)? }),
        "unban" | "untimeout" => user(UserAction::Unban),
        "timeout" => {
            let (seconds, after) = match words.get(1).and_then(|typed| duration(typed, 1)) {
                Some(seconds) => (seconds, 2),
                None => (DEFAULT_TIMEOUT, 1),
            };
            if !(1..=MAX_TIMEOUT).contains(&seconds) {
                return Err(
                    "Timeouts last from 1 second to 14 days (2w). Nothing was sent.".into(),
                );
            }
            user(UserAction::Timeout {
                seconds,
                reason: reason(after)?,
            })
        }
        "warn" => match reason(1)? {
            reason if reason.is_empty() => Err(usage(spec)),
            reason => user(UserAction::Warn { reason }),
        },
        "delete" => bare(ChatCommand::Delete),
        "clear" => bare(ChatCommand::Channel(ChannelAction::Clear)),
        "slow" => {
            let seconds = match words.as_slice() {
                [] => DEFAULT_SLOW,
                [typed] => duration(typed, 1).ok_or_else(|| usage(spec))?,
                _ => return Err(usage(spec)),
            };
            if !(3..=120).contains(&seconds) {
                return Err("Slow mode waits 3 to 120 seconds. Nothing was sent.".into());
            }
            channel(ChannelAction::Slow(Some(seconds)))
        }
        "slowoff" => bare(ChatCommand::Channel(ChannelAction::Slow(None))),
        "followers" => {
            let seconds = match words.as_slice() {
                [] => 0,
                [typed] => duration(typed, 60).ok_or_else(|| usage(spec))?,
                _ => return Err(usage(spec)),
            };
            let minutes = seconds / 60;
            if seconds % 60 != 0 || minutes > MAX_FOLLOWERS {
                return Err(
                    "Followers-only takes whole minutes, up to 90 days. Nothing was sent.".into(),
                );
            }
            channel(ChannelAction::Followers(Some(minutes)))
        }
        "followersoff" => bare(ChatCommand::Channel(ChannelAction::Followers(None))),
        "subscribers" => bare(ChatCommand::Channel(ChannelAction::Subscribers(true))),
        "subscribersoff" => bare(ChatCommand::Channel(ChannelAction::Subscribers(false))),
        "emoteonly" => bare(ChatCommand::Channel(ChannelAction::EmoteOnly(true))),
        "emoteonlyoff" => bare(ChatCommand::Channel(ChannelAction::EmoteOnly(false))),
        "uniquechat" => bare(ChatCommand::Channel(ChannelAction::UniqueChat(true))),
        "uniquechatoff" => bare(ChatCommand::Channel(ChannelAction::UniqueChat(false))),
        "announce" => announce(Color::Primary),
        "announceblue" => announce(Color::Blue),
        "announcegreen" => announce(Color::Green),
        "announceorange" => announce(Color::Orange),
        "announcepurple" => announce(Color::Purple),
        "shoutout" => user(UserAction::Shoutout),
        "raid" => user(UserAction::Raid),
        "unraid" => bare(ChatCommand::Channel(ChannelAction::Unraid)),
        "marker" => {
            let description = args.trim().to_string();
            if description.chars().count() > MAX_MARKER {
                return Err(format!(
                    "Marker descriptions are limited to {MAX_MARKER} characters. Nothing was sent."
                ));
            }
            channel(ChannelAction::Marker(description))
        }
        "mod" => user(UserAction::Mod),
        "unmod" => user(UserAction::Unmod),
        "vip" => user(UserAction::Vip),
        "unvip" => user(UserAction::Unvip),
        "user" => match words.first().and_then(|typed| login(typed)) {
            Some(login) => Ok(ChatCommand::Card { login }),
            None => Err(usage(spec)),
        },
        "me" => Err(
            "Twitch's chat API cannot send /me actions, so nothing was sent. Send the text without /me.".into(),
        ),
        _ => bare(ChatCommand::Help),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> ChatCommand {
        match parse(text) {
            Some(Ok(command)) => command,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn err(text: &str) -> String {
        match parse(text) {
            Some(Err(message)) => message,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn user(login: &str, act: UserAction) -> ChatCommand {
        ChatCommand::User {
            login: login.into(),
            act,
        }
    }

    #[test]
    fn plain_messages_are_not_commands() {
        assert_eq!(parse("hello /ban"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn user_commands_take_a_login_with_or_without_an_at_sign() {
        assert_eq!(
            ok("/ban @Viewer spam links"),
            user(
                "viewer",
                UserAction::Ban {
                    reason: "spam links".into()
                }
            )
        );
        assert_eq!(
            ok("/BAN viewer"),
            user(
                "viewer",
                UserAction::Ban {
                    reason: String::new()
                }
            )
        );
        assert_eq!(ok("/unban viewer"), user("viewer", UserAction::Unban));
        assert_eq!(ok("/untimeout viewer"), user("viewer", UserAction::Unban));
        assert_eq!(ok("/mod viewer"), user("viewer", UserAction::Mod));
        assert_eq!(ok("/unmod viewer"), user("viewer", UserAction::Unmod));
        assert_eq!(ok("/vip viewer"), user("viewer", UserAction::Vip));
        assert_eq!(ok("/unvip viewer"), user("viewer", UserAction::Unvip));
        assert_eq!(ok("/raid membera"), user("membera", UserAction::Raid));
        assert_eq!(
            ok("/shoutout @MemberA"),
            user("membera", UserAction::Shoutout)
        );
        assert_eq!(
            ok("/user Viewer"),
            ChatCommand::Card {
                login: "viewer".into()
            }
        );
        for missing in [
            "/ban",
            "/unban",
            "/mod",
            "/vip",
            "/raid",
            "/shoutout",
            "/user",
        ] {
            assert!(err(missing).starts_with("Use /"), "{missing}");
        }
        assert!(err("/ban not-a-login").starts_with("Use /ban user"));
        assert!(err(&format!("/ban {}", "a".repeat(26))).starts_with("Use /ban"));
    }

    #[test]
    fn timeouts_read_an_optional_duration_then_the_reason() {
        let timeout = |seconds: u32, reason: &str| {
            user(
                "viewer",
                UserAction::Timeout {
                    seconds,
                    reason: reason.into(),
                },
            )
        };
        assert_eq!(ok("/timeout viewer"), timeout(600, ""));
        assert_eq!(ok("/timeout viewer 90"), timeout(90, ""));
        assert_eq!(ok("/timeout viewer 5m caps"), timeout(300, "caps"));
        assert_eq!(ok("/timeout viewer 1h"), timeout(3600, ""));
        assert_eq!(ok("/timeout viewer 2d"), timeout(172_800, ""));
        assert_eq!(ok("/timeout viewer 2w"), timeout(MAX_TIMEOUT, ""));
        // A word that is not a duration starts the reason.
        assert_eq!(
            ok("/timeout viewer spam  again"),
            timeout(600, "spam  again")
        );
        assert!(err("/timeout viewer 3w").contains("14 days"));
        assert!(err("/timeout viewer 0").contains("14 days"));
    }

    #[test]
    fn warnings_need_a_reason() {
        assert_eq!(
            ok("/warn viewer read the rules"),
            user(
                "viewer",
                UserAction::Warn {
                    reason: "read the rules".into()
                }
            )
        );
        assert!(err("/warn viewer").starts_with("Use /warn user reason"));
        assert!(err(&format!("/ban viewer {}", "x".repeat(501))).contains("500"));
    }

    #[test]
    fn channel_modes_take_twitchs_ranges() {
        let channel = |change| ChatCommand::Channel(change);
        assert_eq!(ok("/slow"), channel(ChannelAction::Slow(Some(30))));
        assert_eq!(ok("/slow 10"), channel(ChannelAction::Slow(Some(10))));
        assert_eq!(ok("/slow 2m"), channel(ChannelAction::Slow(Some(120))));
        assert!(err("/slow 2").contains("3 to 120"));
        assert!(err("/slow fast").starts_with("Use /slow"));
        assert_eq!(ok("/slowoff"), channel(ChannelAction::Slow(None)));
        assert_eq!(ok("/followers"), channel(ChannelAction::Followers(Some(0))));
        assert_eq!(
            ok("/followers 10"),
            channel(ChannelAction::Followers(Some(10)))
        );
        assert_eq!(
            ok("/followers 1h"),
            channel(ChannelAction::Followers(Some(60)))
        );
        assert_eq!(
            ok("/followers 1w"),
            channel(ChannelAction::Followers(Some(10_080)))
        );
        assert!(err("/followers 30s").contains("whole minutes"));
        assert!(err("/followers 13w").contains("90 days"));
        assert_eq!(ok("/followersoff"), channel(ChannelAction::Followers(None)));
        assert_eq!(
            ok("/subscribers"),
            channel(ChannelAction::Subscribers(true))
        );
        assert_eq!(
            ok("/subscribersoff"),
            channel(ChannelAction::Subscribers(false))
        );
        assert_eq!(ok("/emoteonly"), channel(ChannelAction::EmoteOnly(true)));
        assert_eq!(
            ok("/emoteonlyoff"),
            channel(ChannelAction::EmoteOnly(false))
        );
        assert_eq!(ok("/uniquechat"), channel(ChannelAction::UniqueChat(true)));
        assert_eq!(
            ok("/uniquechatoff"),
            channel(ChannelAction::UniqueChat(false))
        );
        assert_eq!(ok("/clear"), channel(ChannelAction::Clear));
        assert_eq!(ok("/unraid"), channel(ChannelAction::Unraid));
        assert!(err("/clear now").contains("takes nothing"));
        assert_eq!(ok("/delete"), ChatCommand::Delete);
        assert_eq!(ok("/help"), ChatCommand::Help);
    }

    #[test]
    fn announcements_and_markers_keep_their_text() {
        assert_eq!(
            ok("/announcepurple Hunt  starts now"),
            ChatCommand::Channel(ChannelAction::Announce {
                color: Color::Purple,
                message: "Hunt  starts now".into()
            })
        );
        assert_eq!(
            ok("/announce gl"),
            ChatCommand::Channel(ChannelAction::Announce {
                color: Color::Primary,
                message: "gl".into()
            })
        );
        assert!(err("/announceblue").starts_with("Use /announceblue message"));
        assert_eq!(
            ok("/marker"),
            ChatCommand::Channel(ChannelAction::Marker(String::new()))
        );
        assert_eq!(
            ok("/marker max win"),
            ChatCommand::Channel(ChannelAction::Marker("max win".into()))
        );
        assert!(err(&format!("/marker {}", "m".repeat(141))).contains("140"));
    }

    #[test]
    fn me_and_unknown_commands_explain_why_nothing_was_sent() {
        assert!(err("/me waves").contains("cannot send /me"));
        assert!(err("/bann viewer").starts_with("/bann is not a chat command"));
    }

    #[test]
    fn each_command_maps_to_the_services_moderation_command() {
        let cases: Vec<(&str, Action, Value)> = vec![
            (
                "/ban v spam",
                Action::Ban,
                json!({ "kind": "ban", "userId": "9", "reason": "spam" }),
            ),
            (
                "/unban v",
                Action::Unban,
                json!({ "kind": "unban", "userId": "9" }),
            ),
            (
                "/untimeout v",
                Action::Unban,
                json!({ "kind": "unban", "userId": "9" }),
            ),
            (
                "/timeout v 1m",
                Action::Timeout,
                json!({ "kind": "timeout", "userId": "9", "seconds": 60, "reason": "" }),
            ),
            (
                "/warn v rules",
                Action::Warn,
                json!({ "kind": "warn", "userId": "9", "reason": "rules" }),
            ),
            (
                "/mod v",
                Action::AddModerator,
                json!({ "kind": "add_moderator", "userId": "9" }),
            ),
            (
                "/unmod v",
                Action::RemoveModerator,
                json!({ "kind": "remove_moderator", "userId": "9" }),
            ),
            (
                "/vip v",
                Action::AddVip,
                json!({ "kind": "add_vip", "userId": "9" }),
            ),
            (
                "/unvip v",
                Action::RemoveVip,
                json!({ "kind": "remove_vip", "userId": "9" }),
            ),
            (
                "/raid v",
                Action::Raid,
                json!({ "kind": "raid", "userId": "9" }),
            ),
            (
                "/shoutout v",
                Action::Shoutout,
                json!({ "kind": "shoutout", "userId": "9" }),
            ),
            ("/clear", Action::Clear, json!({ "kind": "clear" })),
            (
                "/slow 5",
                Action::Slow,
                json!({ "kind": "slow", "setting": { "kind": "on", "seconds": 5 } }),
            ),
            (
                "/slowoff",
                Action::Slow,
                json!({ "kind": "slow", "setting": { "kind": "off" } }),
            ),
            (
                "/followers 10m",
                Action::Followers,
                json!({ "kind": "followers", "setting": { "kind": "on", "minutes": 10 } }),
            ),
            (
                "/followersoff",
                Action::Followers,
                json!({ "kind": "followers", "setting": { "kind": "off" } }),
            ),
            (
                "/subscribers",
                Action::Subscribers,
                json!({ "kind": "subscribers", "enabled": true }),
            ),
            (
                "/subscribersoff",
                Action::Subscribers,
                json!({ "kind": "subscribers", "enabled": false }),
            ),
            (
                "/emoteonly",
                Action::EmotesOnly,
                json!({ "kind": "emotes_only", "enabled": true }),
            ),
            (
                "/emoteonlyoff",
                Action::EmotesOnly,
                json!({ "kind": "emotes_only", "enabled": false }),
            ),
            (
                "/uniquechat",
                Action::Unique,
                json!({ "kind": "unique", "enabled": true }),
            ),
            (
                "/uniquechatoff",
                Action::Unique,
                json!({ "kind": "unique", "enabled": false }),
            ),
            (
                "/announcegreen hi",
                Action::Announcement,
                json!({ "kind": "announcement", "message": "hi", "color": "green" }),
            ),
            (
                "/unraid",
                Action::CancelRaid,
                json!({ "kind": "cancel_raid" }),
            ),
            (
                "/marker clip",
                Action::Marker,
                json!({ "kind": "marker", "description": "clip" }),
            ),
        ];
        for (text, action, expected) in cases {
            let (needs, sent) = match ok(text) {
                ChatCommand::User { act, .. } => (act.action(), act.command("9")),
                ChatCommand::Channel(change) => (change.action(), change.command()),
                other => panic!("{text}: {other:?}"),
            };
            assert_eq!((needs, sent), (action, expected), "{text}");
        }
    }

    #[test]
    fn suggests_the_permitted_commands_starting_with_what_was_typed() {
        let names = |text: &str, allowed: &[Action]| {
            suggestions(text, |action| allowed.contains(&action))
                .map(|found| found.into_iter().map(|spec| spec.name).collect::<Vec<_>>())
        };
        assert_eq!(names("hello", &[]), None);
        assert_eq!(names("/ban viewer", &[Action::Ban]), None);
        assert_eq!(
            names("/un", &[Action::Unban]),
            Some(vec!["unban", "untimeout"])
        );
        assert_eq!(
            names(
                "/UN",
                &[
                    Action::Unban,
                    Action::CancelRaid,
                    Action::RemoveModerator,
                    Action::RemoveVip
                ]
            ),
            Some(vec!["unban", "untimeout", "unraid", "unmod", "unvip"])
        );
        // A viewer sees only what needs no moderation.
        assert_eq!(names("/", &[]), Some(vec!["user", "me", "help"]));
        assert_eq!(names("/zz", &[]), Some(vec![]));
        assert_eq!(
            named("/timeout viewer").map(|spec| spec.name),
            Some("timeout")
        );
        assert_eq!(named("/timeout"), None);
        assert_eq!(COMMANDS.len(), 33);
        for spec in COMMANDS {
            assert!(
                spec.usage.starts_with(&format!("/{}", spec.name)),
                "{}",
                spec.name
            );
        }
    }
}
