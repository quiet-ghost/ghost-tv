//! Highlights and ignores, Chatterino-style, from the owner's saved chat customization (`ChatPreferences`): mentions
//! of the owner, a first-time chatter's intro, and their own keyword, phrase and user rules (each with a colour), and
//! an ignore list that hides or dims messages from users or with phrases. The first matching ignore wins, then the
//! first matching highlight; a hidden message is never highlighted. Saved regex rules stay saved but match nothing
//! here.

use rune::Color;
use stream_contract::{
    ChatPreferences, ChatPreferencesHighlightsItemMatcher as HighlightMatcher,
    ChatPreferencesIgnoresItemAction as IgnoreAction,
    ChatPreferencesIgnoresItemMatcher as IgnoreMatcher, TwitchChatMessage, TwitchChatMessageStyle,
    TwitchMessagePart,
};

use crate::app::theme;

/// What a rule looks for, in the desktop's terms: a word or phrase in the text, or a sender.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Matcher {
    /// Anywhere in the text; `word` keeps it from matching inside a longer word.
    Phrase {
        value: String,
        case_sensitive: bool,
        word: bool,
    },
    /// The sender's login, without `@`, lowercased.
    User(String),
    /// A saved regex rule: kept as saved, never matched here.
    Unsupported,
}

impl Matcher {
    fn from_highlight(matcher: &HighlightMatcher) -> Self {
        match matcher {
            HighlightMatcher::User { value } => Self::User(value.to_lowercase()),
            HighlightMatcher::Contains {
                case_sensitive,
                value,
            } => Self::Phrase {
                value: value.to_string(),
                case_sensitive: *case_sensitive,
                word: false,
            },
            HighlightMatcher::Word {
                case_sensitive,
                value,
            } => Self::Phrase {
                value: value.to_string(),
                case_sensitive: *case_sensitive,
                word: true,
            },
            HighlightMatcher::Regex { .. } => Self::Unsupported,
        }
    }

    fn from_ignore(matcher: &IgnoreMatcher) -> Self {
        match matcher {
            IgnoreMatcher::User { value } => Self::User(value.to_lowercase()),
            IgnoreMatcher::Contains {
                case_sensitive,
                value,
            } => Self::Phrase {
                value: value.to_string(),
                case_sensitive: *case_sensitive,
                word: false,
            },
            IgnoreMatcher::Word {
                case_sensitive,
                value,
            } => Self::Phrase {
                value: value.to_string(),
                case_sensitive: *case_sensitive,
                word: true,
            },
            IgnoreMatcher::Regex { .. } => Self::Unsupported,
        }
    }

    /// Whether a message from `login` saying `text` matches.
    pub fn matches(&self, login: &str, text: &str) -> bool {
        match self {
            Self::User(user) => login.eq_ignore_ascii_case(user),
            Self::Phrase {
                value,
                case_sensitive,
                word,
            } => phrase_in(text, value, *case_sensitive, *word),
            Self::Unsupported => false,
        }
    }
}

/// A letter, digit or underscore: the characters a whole-word match may not touch.
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `needle` occurs in `text`; with `word`, only where neither side touches a letter, digit or underscore.
pub fn phrase_in(text: &str, needle: &str, case_sensitive: bool, word: bool) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    let (text, needle) = if case_sensitive {
        (text.to_string(), needle.to_string())
    } else {
        (text.to_lowercase(), needle.to_lowercase())
    };
    if !word {
        return text.contains(&needle);
    }
    text.match_indices(&needle).any(|(at, found)| {
        let before = text[..at].chars().next_back();
        let after = text[at + found.len()..].chars().next();
        !before.is_some_and(word_char) && !after.is_some_and(word_char)
    })
}

/// Why a message stands out, and in which colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// It names the owner.
    Mention,
    /// A first-time chatter's intro.
    First,
    /// A channel-points highlighted message.
    Highlighted,
    /// One of the owner's own rules, in its colour.
    Rule(Color),
}

impl Mark {
    pub fn color(self) -> Color {
        let r = theme::rose();
        match self {
            Self::Mention => r.love,
            Self::First => r.foam,
            Self::Highlighted => r.iris,
            Self::Rule(color) => color,
        }
    }

    /// The short label drawn with the row, when the mark has one.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::First => Some("First message"),
            Self::Highlighted => Some("Highlighted"),
            Self::Mention | Self::Rule(_) => None,
        }
    }
}

/// How a message is drawn after the rules: hidden, dimmed, or shown with an optional mark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Class {
    Hidden,
    Dimmed,
    Shown(Option<Mark>),
}

struct Rule {
    matcher: Matcher,
    color: Color,
}

struct Ignore {
    matcher: Matcher,
    hide: bool,
}

/// The rules compiled once per view from the saved preferences.
pub struct Rules {
    mentions: bool,
    first: bool,
    highlights: Vec<Rule>,
    ignores: Vec<Ignore>,
}

impl Rules {
    pub fn new(preferences: &ChatPreferences) -> Self {
        Self {
            mentions: preferences.highlight_mentions,
            first: preferences.highlight_first_messages,
            highlights: preferences
                .highlights
                .iter()
                .filter(|rule| rule.enabled)
                .map(|rule| Rule {
                    matcher: Matcher::from_highlight(&rule.matcher),
                    color: rune::color::hex(rule.color.as_str()).unwrap_or(theme::rose().gold),
                })
                .collect(),
            ignores: preferences
                .ignores
                .iter()
                .filter(|rule| rule.enabled)
                .map(|rule| Ignore {
                    matcher: Matcher::from_ignore(&rule.matcher),
                    hide: matches!(rule.action, IgnoreAction::Hide),
                })
                .collect(),
        }
    }

    /// How `message` is drawn for the owner (`owner` is their Twitch user ID and login). The owner's own messages are
    /// never ignored.
    pub fn classify(&self, message: &TwitchChatMessage, owner: Option<(&str, &str)>) -> Class {
        let login = message.login.as_str();
        let text = message.text.as_str();
        let own = owner.is_some_and(|(id, _)| message.user_id.as_str() == id);
        if !own
            && let Some(ignore) = self
                .ignores
                .iter()
                .find(|ignore| ignore.matcher.matches(login, text))
        {
            return if ignore.hide {
                Class::Hidden
            } else {
                Class::Dimmed
            };
        }
        if self.mentions && !own && owner.is_some_and(|owner| mentions(message, owner)) {
            return Class::Shown(Some(Mark::Mention));
        }
        if self.first && matches!(message.style, Some(TwitchChatMessageStyle::Intro)) {
            return Class::Shown(Some(Mark::First));
        }
        if matches!(message.style, Some(TwitchChatMessageStyle::Highlighted)) {
            return Class::Shown(Some(Mark::Highlighted));
        }
        Class::Shown(
            self.highlights
                .iter()
                .find(|rule| rule.matcher.matches(login, text))
                .map(|rule| Mark::Rule(rule.color)),
        )
    }
}

/// Whether `message` mentions the owner: a Twitch mention of their ID, or their `@login` as a whole word.
fn mentions(message: &TwitchChatMessage, (id, login): (&str, &str)) -> bool {
    message.parts.iter().any(
        |part| matches!(part, TwitchMessagePart::Mention { user_id, .. } if user_id.as_str() == id),
    ) || phrase_in(message.text.as_str(), &format!("@{login}"), false, true)
        || phrase_in(message.text.as_str(), login, false, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(login: &str, text: &str) -> TwitchChatMessage {
        serde_json::from_value(json!({
            "id": "m", "channelId": "1001", "userId": "3003", "name": login, "login": login, "text": text,
            "color": null, "badges": [], "parts": [{ "kind": "text", "text": text }], "reply": null, "source": null,
            "receivedAt": "2026-11-10T12:00:00.000Z"
        }))
        .expect("message")
    }

    fn preferences(value: serde_json::Value) -> ChatPreferences {
        serde_json::from_value(value).expect("preferences")
    }

    const OWNER: Option<(&str, &str)> = Some(("1001", "sampleviewer"));

    #[test]
    fn whole_words_and_case_match_as_asked() {
        assert!(phrase_in("GG wp", "gg", false, true));
        assert!(!phrase_in("GG wp", "gg", true, true), "case sensitive");
        assert!(phrase_in("ggs all", "gg", false, false));
        assert!(!phrase_in("ggs all", "gg", false, true), "inside a word");
        assert!(
            phrase_in("well, gg!", "gg", false, true),
            "punctuation is a boundary"
        );
        assert!(
            !phrase_in("egg_gg", "gg", false, true),
            "underscores join words"
        );
        assert!(phrase_in("max win", "max win", false, true));
        assert!(phrase_in("Ünïcode ÄÖ", "äö", false, true));
        assert!(
            !phrase_in("anything", "  ", false, false),
            "an empty rule matches nothing"
        );
    }

    #[test]
    fn ignores_win_then_mentions_then_rules() {
        let rules = Rules::new(&preferences(json!({
            "highlights": [
                { "id": "1", "matcher": { "kind": "word", "value": "bonus", "caseSensitive": false }, "color": "#9ccfd8" },
                { "id": "2", "matcher": { "kind": "user", "value": "membera" }, "color": "#c4a7e7" },
                { "id": "3", "matcher": { "kind": "regex", "value": "b.nus", "caseSensitive": false }, "color": "#eb6f92" },
                { "id": "4", "matcher": { "kind": "contains", "value": "off" }, "color": "#eb6f92", "enabled": false }
            ],
            "ignores": [
                { "id": "a", "matcher": { "kind": "user", "value": "nightbot" }, "action": "hide" },
                { "id": "b", "matcher": { "kind": "contains", "value": "spoiler", "caseSensitive": false }, "action": "dim" }
            ]
        })));
        let foam = rune::color::hex("#9ccfd8");
        assert_eq!(
            rules.classify(&message("viewer", "BONUS time"), OWNER),
            Class::Shown(foam.map(Mark::Rule))
        );
        assert_eq!(
            rules.classify(&message("viewer", "bonuses"), OWNER),
            Class::Shown(None)
        );
        assert_eq!(
            rules.classify(&message("membera", "hi"), OWNER),
            Class::Shown(rune::color::hex("#c4a7e7").map(Mark::Rule))
        );
        assert_eq!(
            rules.classify(&message("nightbot", "bonus @sampleviewer"), OWNER),
            Class::Hidden
        );
        assert_eq!(
            rules.classify(&message("viewer", "SPOILER: bonus"), OWNER),
            Class::Dimmed
        );
        assert_eq!(
            rules.classify(&message("viewer", "bonus for @SampleViewer"), OWNER),
            Class::Shown(Some(Mark::Mention)),
            "a mention outranks a rule"
        );
        assert_eq!(
            rules.classify(&message("viewer", "b0nus off"), OWNER),
            Class::Shown(None),
            "regex and disabled rules match nothing"
        );
    }

    #[test]
    fn marks_twitch_mentions_and_first_messages_unless_turned_off() {
        let mut mention = message("viewer", "hey you");
        mention.parts = serde_json::from_value(json!([
            { "kind": "mention", "userId": "1001", "text": "@Ghost" },
            { "kind": "text", "text": " hey you" }
        ]))
        .expect("parts");
        let mut first = message("newbie", "hello everyone");
        first.style = Some(TwitchChatMessageStyle::Intro);
        let on = Rules::new(&preferences(json!({})));
        assert_eq!(
            on.classify(&mention, OWNER),
            Class::Shown(Some(Mark::Mention))
        );
        assert_eq!(on.classify(&first, OWNER), Class::Shown(Some(Mark::First)));
        let off = Rules::new(&preferences(
            json!({ "highlightMentions": false, "highlightFirstMessages": false }),
        ));
        assert_eq!(off.classify(&mention, OWNER), Class::Shown(None));
        assert_eq!(off.classify(&first, OWNER), Class::Shown(None));
        // The owner's own messages neither mention themselves nor get ignored.
        let mut own = message("sampleviewer", "sampleviewer here");
        own.user_id = serde_json::from_value(json!("1001")).expect("id");
        let ignoring = Rules::new(&preferences(json!({ "ignores": [
            { "id": "a", "matcher": { "kind": "contains", "value": "here" }, "action": "hide" }
        ]})));
        assert_eq!(ignoring.classify(&own, OWNER), Class::Shown(None));
    }
}
