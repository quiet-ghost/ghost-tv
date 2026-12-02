//! The Twitch account: Twitch's device sign-in (the app shows a code, the person enters it at
//! twitch.tv/activate in their browser, the app polls for the tokens), token checks on start and
//! hourly as Twitch requires, refreshes, and the tokens in the OS keyring.
//!
//! The transitions are pure: calls go out through a `send` closure that returns their request id,
//! and side effects come back as [`Effect`]s, so tests drive the whole flow without Twitch.

use crate::helix::{Answer, Call, CallError, DeviceCode, Outcome, Tokens};
use std::time::{Duration, Instant};

/// Twitch asks apps to check a token at least hourly.
const VALIDATE_EVERY: Duration = Duration::from_secs(60 * 60);
/// Added to the poll interval when Twitch says to slow down.
const SLOW_DOWN: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub login: String,
    pub id: String,
    /// What the person allowed the app (`crate::helix::SCOPES`, or less for a sign-in from before a
    /// scope was added).
    pub scopes: Vec<String>,
}

impl User {
    /// Whether the token may read the account's subscriptions.
    pub fn sees_subscriptions(&self) -> bool {
        self.scopes.iter().any(|s| s == crate::helix::SUBSCRIPTIONS_SCOPE)
    }
}

pub enum Account {
    /// No client id to ask Twitch with: `TWITCH_CLIENT_ID` isn't a client id
    /// (`helix::InvalidClientId`), or nothing was started (scenes and tests).
    Unconfigured,
    /// Reading saved tokens from the keyring at launch; [`Account::restored`] ends it with what was read.
    Restoring,
    SignedOut { notice: Option<String> },
    /// Asked Twitch for a code.
    Starting { request: u64 },
    /// Showing `device.user_code`; asking for the tokens every `interval` (`request` while asking).
    Authorizing { device: DeviceCode, interval: Duration, next_poll: Instant, expires: Instant, request: Option<u64> },
    /// Checking tokens: restored, just issued (`fresh`: saved once they check out) or refreshed.
    Validating { request: u64, tokens: Tokens, fresh: bool },
    Refreshing { request: u64 },
    /// `check`: an hourly validation in flight.
    SignedIn { user: User, tokens: Tokens, validated: Instant, check: Option<u64> },
}

/// What the account wants done outside it.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Open the activation page (with the code filled in) in the person's browser.
    Open(String),
    /// Keep these tokens in the keyring (secret).
    Save(Tokens),
    /// Delete the saved tokens.
    Forget,
    /// Just signed in (or back in after a refresh): load what needed the account.
    SignedIn,
}

impl Account {
    /// The launch state: configured or not, reading the keyring when there's a client id.
    pub fn restored(result: Result<Option<String>, String>, send: &mut impl FnMut(Call) -> u64) -> Account {
        match result {
            Ok(Some(json)) => match serde_json::from_str::<Tokens>(&json) {
                Ok(tokens) => Account::Validating { request: send(Call::Validate { access_token: tokens.access_token.clone() }), tokens, fresh: false },
                Err(_) => Account::SignedOut { notice: Some("The saved Twitch sign-in couldn't be read. Sign in again.".into()) },
            },
            Ok(None) => Account::SignedOut { notice: None },
            Err(e) => Account::SignedOut { notice: Some(e) },
        }
    }

    pub fn user(&self) -> Option<&User> {
        match self {
            Account::SignedIn { user, .. } => Some(user),
            _ => None,
        }
    }

    /// The token and user id Helix calls need, once signed in. Secret.
    pub fn access(&self) -> Option<(&str, &str)> {
        match self {
            Account::SignedIn { user, tokens, .. } => Some((tokens.access_token.as_str(), user.id.as_str())),
            _ => None,
        }
    }

    /// Whether sign-in is under way (a code shown, tokens being checked).
    pub fn busy(&self) -> bool {
        matches!(self, Account::Restoring | Account::Starting { .. } | Account::Authorizing { .. } | Account::Validating { .. } | Account::Refreshing { .. })
    }

    pub fn sign_in(&mut self, send: &mut impl FnMut(Call) -> u64) {
        if matches!(self, Account::SignedOut { .. }) {
            *self = Account::Starting { request: send(Call::DeviceStart) };
        }
    }

    pub fn cancel(&mut self) {
        if matches!(self, Account::Starting { .. } | Account::Authorizing { .. }) {
            *self = Account::SignedOut { notice: None };
        }
    }

    pub fn sign_out(&mut self) -> Vec<Effect> {
        if matches!(self, Account::Unconfigured) {
            return Vec::new();
        }
        *self = Account::SignedOut { notice: None };
        vec![Effect::Forget]
    }

    /// A Helix call said the token is no longer good: refresh it.
    pub fn unauthorized(&mut self, send: &mut impl FnMut(Call) -> u64) {
        if let Account::SignedIn { tokens, .. } = self {
            *self = Account::Refreshing { request: send(Call::Refresh { refresh_token: tokens.refresh_token.clone() }) };
        }
    }

    /// Time passing: poll for the code's tokens, give up on an expired code, check hourly.
    /// Returns when it next needs a tick.
    pub fn tick(&mut self, now: Instant, send: &mut impl FnMut(Call) -> u64) -> Option<Duration> {
        match self {
            Account::Authorizing { expires, .. } if now >= *expires => {
                *self = Account::SignedOut { notice: Some("The sign-in code expired. Sign in again for a new one.".into()) };
                None
            }
            Account::Authorizing { device, next_poll, request, .. } => {
                if request.is_none() && now >= *next_poll {
                    *request = Some(send(Call::DeviceToken { device_code: device.device_code.clone() }));
                }
                Some(next_poll.saturating_duration_since(now).max(Duration::from_millis(250)))
            }
            Account::SignedIn { tokens, validated, check, .. } => {
                if check.is_none() && now.duration_since(*validated) >= VALIDATE_EVERY {
                    *check = Some(send(Call::Validate { access_token: tokens.access_token.clone() }));
                }
                Some((*validated + VALIDATE_EVERY).saturating_duration_since(now).max(Duration::from_secs(1)))
            }
            _ => None,
        }
    }

    /// Whether `id` is a call this account is waiting on.
    pub fn awaits(&self, id: u64) -> bool {
        match self {
            Account::Starting { request } | Account::Validating { request, .. } | Account::Refreshing { request, .. } => *request == id,
            Account::Authorizing { request, .. } => *request == Some(id),
            Account::SignedIn { check, .. } => *check == Some(id),
            _ => false,
        }
    }

    /// A call's answer. Answers for calls it isn't waiting on are ignored.
    pub fn answer(&mut self, id: u64, outcome: Outcome, now: Instant, send: &mut impl FnMut(Call) -> u64) -> Vec<Effect> {
        if !self.awaits(id) {
            return Vec::new();
        }
        let state = std::mem::replace(self, Account::SignedOut { notice: None });
        let (next, effects) = match (state, outcome) {
            (Account::Starting { .. }, Ok(Answer::Device(device))) => {
                let interval = Duration::from_secs(device.interval.max(1));
                let open = Effect::Open(device.verification_uri.clone());
                let expires = now + Duration::from_secs(device.expires_in.max(60));
                (Account::Authorizing { device, interval, next_poll: now + interval, expires, request: None }, vec![open])
            }
            (Account::Authorizing { device, interval, expires, .. }, Ok(Answer::Pending)) => {
                (Account::Authorizing { device, interval, next_poll: now + interval, expires, request: None }, vec![])
            }
            (Account::Authorizing { device, interval, expires, .. }, Ok(Answer::SlowDown)) => {
                let interval = interval + SLOW_DOWN;
                (Account::Authorizing { device, interval, next_poll: now + interval, expires, request: None }, vec![])
            }
            // A dropped connection while waiting: keep asking.
            (Account::Authorizing { device, interval, expires, .. }, Err(CallError::Unavailable(_))) => {
                (Account::Authorizing { device, interval, next_poll: now + interval, expires, request: None }, vec![])
            }
            (Account::Authorizing { .. } | Account::Refreshing { .. }, Ok(Answer::Tokens(tokens))) => {
                let request = send(Call::Validate { access_token: tokens.access_token.clone() });
                (Account::Validating { request, tokens, fresh: true }, vec![])
            }
            (Account::Validating { tokens, fresh, .. }, Ok(Answer::Validated(v))) => {
                let user = User { login: v.login, id: v.user_id, scopes: v.scopes };
                let mut effects = if fresh { vec![Effect::Save(tokens.clone())] } else { vec![] };
                effects.push(Effect::SignedIn);
                (Account::SignedIn { user, tokens, validated: now, check: None }, effects)
            }
            (Account::Validating { tokens, .. }, Err(CallError::Unauthorized)) => {
                let request = send(Call::Refresh { refresh_token: tokens.refresh_token.clone() });
                (Account::Refreshing { request }, vec![])
            }
            (Account::SignedIn { user, tokens, .. }, Ok(Answer::Validated(_))) => {
                (Account::SignedIn { user, tokens, validated: now, check: None }, vec![])
            }
            // The hourly check couldn't reach Twitch: stay signed in, check again later.
            (Account::SignedIn { user, tokens, .. }, Err(CallError::Unavailable(_))) => {
                (Account::SignedIn { user, tokens, validated: now, check: None }, vec![])
            }
            (Account::SignedIn { tokens, .. }, Err(CallError::Unauthorized)) => {
                let request = send(Call::Refresh { refresh_token: tokens.refresh_token.clone() });
                (Account::Refreshing { request }, vec![])
            }
            (Account::Refreshing { .. }, Err(CallError::Unauthorized | CallError::Refused(_))) => (
                Account::SignedOut { notice: Some("Twitch ended this sign-in (it expires after 30 days unused, or was revoked). Sign in again.".into()) },
                vec![Effect::Forget],
            ),
            // Twitch unreachable while restoring or refreshing: signed out for now, tokens kept
            // for the next launch.
            (_, Err(e)) => (Account::SignedOut { notice: Some(e.message()) }, vec![]),
            (_, Ok(_)) => (Account::SignedOut { notice: Some("Twitch answered the sign-in unexpectedly. Sign in again.".into()) }, vec![]),
        };
        *self = next;
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helix::Validation;

    /// Records each call; ids count up from 1.
    struct Calls(Vec<&'static str>);

    impl Calls {
        fn send(&mut self) -> impl FnMut(Call) -> u64 + '_ {
            move |call| {
                self.0.push(call.name());
                self.0.len() as u64
            }
        }
    }

    fn device() -> DeviceCode {
        DeviceCode {
            device_code: "dc".into(),
            user_code: "ABCDEFGH".into(),
            verification_uri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH".into(),
            interval: 5,
            expires_in: 1800,
        }
    }

    fn tokens(tag: &str) -> Tokens {
        Tokens { access_token: format!("a-{tag}"), refresh_token: format!("r-{tag}") }
    }

    fn validated() -> Answer {
        Answer::Validated(Validation { login: "someone".into(), user_id: "42".into(), expires_in: 14_000, scopes: vec!["user:read:follows".into()] })
    }

    #[test]
    fn the_device_flow_shows_the_code_polls_until_entered_then_saves_checked_tokens() {
        let mut calls = Calls(Vec::new());
        let t0 = Instant::now();
        let mut a = Account::SignedOut { notice: None };
        a.sign_in(&mut calls.send());
        assert!(a.awaits(1));
        let fx = a.answer(1, Ok(Answer::Device(device())), t0, &mut calls.send());
        assert_eq!(fx, [Effect::Open("https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH".into())]);
        assert!(matches!(&a, Account::Authorizing { device, .. } if device.user_code == "ABCDEFGH"));
        // Not before the interval.
        a.tick(t0 + Duration::from_secs(1), &mut calls.send());
        assert_eq!(calls.0, ["device_start"]);
        a.tick(t0 + Duration::from_secs(5), &mut calls.send());
        assert_eq!(calls.0, ["device_start", "device_token"]);
        a.answer(2, Ok(Answer::Pending), t0 + Duration::from_secs(5), &mut calls.send());
        a.tick(t0 + Duration::from_secs(10), &mut calls.send());
        a.answer(3, Ok(Answer::SlowDown), t0 + Duration::from_secs(10), &mut calls.send());
        a.tick(t0 + Duration::from_secs(15), &mut calls.send());
        assert_eq!(calls.0.len(), 3, "slow_down adds 5 s to the interval");
        a.tick(t0 + Duration::from_secs(20), &mut calls.send());
        assert_eq!(calls.0.len(), 4);
        assert!(a.answer(4, Ok(Answer::Tokens(tokens("1"))), t0, &mut calls.send()).is_empty());
        assert_eq!(calls.0.last(), Some(&"validate"));
        let fx = a.answer(5, Ok(validated()), t0, &mut calls.send());
        assert_eq!(fx, [Effect::Save(tokens("1")), Effect::SignedIn]);
        assert_eq!(a.user(), Some(&User { login: "someone".into(), id: "42".into(), scopes: vec!["user:read:follows".into()] }));
        assert!(!a.user().is_some_and(User::sees_subscriptions), "a token from before the scope was added can't say");
        assert_eq!(a.access(), Some(("a-1", "42")));
    }

    #[test]
    fn an_expired_code_or_a_declined_one_signs_out_with_a_message() {
        let mut calls = Calls(Vec::new());
        let t0 = Instant::now();
        let mut a = Account::SignedOut { notice: None };
        a.sign_in(&mut calls.send());
        a.answer(1, Ok(Answer::Device(device())), t0, &mut calls.send());
        a.tick(t0 + Duration::from_secs(1801), &mut calls.send());
        assert!(matches!(&a, Account::SignedOut { notice: Some(n) } if n.contains("expired")));
        let mut b = Account::SignedOut { notice: None };
        b.sign_in(&mut calls.send());
        let start = calls.0.len() as u64;
        b.answer(start, Ok(Answer::Device(device())), t0, &mut calls.send());
        b.tick(t0 + Duration::from_secs(5), &mut calls.send());
        b.answer(calls.0.len() as u64, Err(CallError::Refused("declined".into())), t0, &mut calls.send());
        assert!(matches!(&b, Account::SignedOut { notice: Some(n) } if n == "declined"));
    }

    #[test]
    fn restored_tokens_are_checked_refreshed_when_stale_and_forgotten_when_revoked() {
        let mut calls = Calls(Vec::new());
        let t0 = Instant::now();
        let json = serde_json::to_string(&tokens("old")).unwrap();
        let mut a = Account::restored(Ok(Some(json)), &mut calls.send());
        assert!(matches!(a, Account::Validating { fresh: false, .. }));
        a.answer(1, Err(CallError::Unauthorized), t0, &mut calls.send());
        assert_eq!(calls.0, ["validate", "refresh"]);
        a.answer(2, Ok(Answer::Tokens(tokens("new"))), t0, &mut calls.send());
        let fx = a.answer(3, Ok(validated()), t0, &mut calls.send());
        assert_eq!(fx, [Effect::Save(tokens("new")), Effect::SignedIn], "refreshed tokens are saved");
        // An hour later the check runs; a 401 from Helix meanwhile refreshes.
        a.tick(t0 + VALIDATE_EVERY, &mut calls.send());
        assert_eq!(calls.0.last(), Some(&"validate"));
        a.answer(4, Ok(validated()), t0 + VALIDATE_EVERY, &mut calls.send());
        a.unauthorized(&mut calls.send());
        assert!(matches!(a, Account::Refreshing { .. }));
        let fx = a.answer(5, Err(CallError::Unauthorized), t0, &mut calls.send());
        assert_eq!(fx, [Effect::Forget]);
        assert!(matches!(a, Account::SignedOut { notice: Some(_) }));
    }

    #[test]
    fn offline_at_launch_keeps_the_tokens_and_stray_answers_are_ignored() {
        let mut calls = Calls(Vec::new());
        let t0 = Instant::now();
        let mut a = Account::restored(Ok(Some(serde_json::to_string(&tokens("x")).unwrap())), &mut calls.send());
        assert!(a.answer(99, Ok(validated()), t0, &mut calls.send()).is_empty(), "not its request");
        assert!(matches!(a, Account::Validating { .. }));
        let fx = a.answer(1, Err(CallError::Unavailable("offline".into())), t0, &mut calls.send());
        assert!(fx.is_empty(), "no Forget: the tokens stay for the next launch");
        assert!(matches!(&a, Account::SignedOut { notice: Some(n) } if n == "offline"));
        assert!(matches!(Account::restored(Ok(None), &mut calls.send()), Account::SignedOut { notice: None }));
        assert!(matches!(Account::restored(Ok(Some("{".into())), &mut calls.send()), Account::SignedOut { notice: Some(_) }));
    }
}
