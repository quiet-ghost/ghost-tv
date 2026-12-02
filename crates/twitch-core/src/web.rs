//! Twitch's web session: the `auth-token` cookie twitch.tv sets when you sign in there. Streamlink
//! sends it (`twitch-api-header=Authorization=OAuth <token>`, in its private config) so streams play
//! as your account: Turbo and channel subscriptions skip ads, subscriber-only streams open. It
//! comes from a browser, imported from a profile you use or captured in the sign-in window, and is
//! kept in its own keyring entry. Helix (Following) uses the device sign-in's tokens instead
//! (`auth`); either works without the other.
//!
//! Transitions take the token check as a closure, so tests drive them without Twitch.

use crate::helix::{Answer, CallError, Outcome};
use browser_signin::{Check, ImportWait, SessionAnswer, SignIn};
use serde::{Deserialize, Serialize};
use std::sync::mpsc::Receiver;

/// Starts a token check; its answer arrives on the receiver.
pub type Validate<'a> = &'a mut dyn FnMut(String) -> Receiver<Outcome>;

/// The session in use: the account's login and its token. Secret: `Debug` hides the token.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    token: String,
    pub login: String,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Session({}, …)", self.login)
    }
}

/// Twitch's web tokens are letters and digits; anything else is refused, since the token
/// becomes a line of Streamlink's config.
pub fn valid_token(token: &str) -> bool {
    (16..=128).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Session {
    pub fn new(token: String, login: String) -> Option<Self> {
        valid_token(&token).then_some(Self { token, login })
    }

    /// Streamlink's config line that makes it play as this account. Secret.
    pub fn streamlink_line(&self) -> String {
        format!("twitch-api-header=Authorization=OAuth {}", self.token)
    }

    fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }
}

pub enum Web {
    /// Reading the saved session from the keyring at launch; [`Web::restored`] ends it with what was read.
    Restoring,
    Off { notice: Option<String> },
    /// The session is being read from `from` (a browser profile's label): the browser read
    /// `ticket` (`browser_signin::ReadSession`).
    Importing { ticket: u64, from: String, wait: ImportWait },
    /// The sign-in window is open on twitch.tv's login page; `check` asks whether it has signed in
    /// (its `Asking` request is the browser read's ticket).
    Window { browser: SignIn, check: Check },
    /// A token just read from a browser, being checked with Twitch before it's kept.
    Checking { token: String, answer: Receiver<Outcome> },
    /// In use. `check`: the launch check of a restored session, while it runs.
    On { session: Session, check: Option<Receiver<Outcome>> },
}

/// What the session wants done outside it.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Keep this (JSON of the session; secret) in the keyring.
    Save(String),
    Forget,
    /// Just turned on from a browser.
    Activated,
}

impl Web {
    pub fn login(&self) -> Option<&str> {
        match self {
            Web::On { session, .. } => Some(&session.login),
            _ => None,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Web::Restoring | Web::Importing { .. } | Web::Window { .. } | Web::Checking { .. })
    }

    /// Streamlink's private config lines for this session: the account header while on.
    pub fn streamlink_config(&self) -> Vec<String> {
        match self {
            Web::On { session, .. } => vec![session.streamlink_line()],
            _ => Vec::new(),
        }
    }

    /// The saved session, at launch: on at once (so perks work offline), checked in the
    /// background.
    pub fn restored(result: Result<Option<String>, String>, validate: Validate<'_>) -> (Web, Vec<Effect>) {
        match result {
            Ok(None) => (Web::Off { notice: None }, vec![]),
            Err(e) => (Web::Off { notice: Some(e) }, vec![]),
            Ok(Some(json)) => match serde_json::from_str::<Session>(&json).ok().filter(|s| valid_token(&s.token)) {
                Some(session) => {
                    let check = Some(validate(session.token.clone()));
                    (Web::On { session, check }, vec![])
                }
                None => (
                    Web::Off { notice: Some("The saved Twitch web session couldn't be read. Import it again for your Twitch perks.".into()) },
                    vec![Effect::Forget],
                ),
            },
        }
    }

    /// The token a browser gave (import or window): checked before it's kept.
    pub fn token_read(&mut self, token: String, validate: Validate<'_>) {
        self.close_window();
        *self = if valid_token(&token) {
            Web::Checking { answer: validate(token.clone()), token }
        } else {
            Web::Off { notice: Some("The browser's Twitch session looked wrong (not a Twitch token). Sign in to twitch.tv there again, then import it.".into()) }
        };
    }

    /// Whether `ticket` is a browser read this session waits on: an import, or the sign-in
    /// window's check.
    pub fn awaits(&self, ticket: u64) -> bool {
        match self {
            Web::Importing { ticket: t, .. } | Web::Window { check: Check::Asking { request: t, .. }, .. } => *t == ticket,
            _ => false,
        }
    }

    /// A browser read's answer (for a ticket it [`Web::awaits`]): a token is checked with Twitch
    /// before it's kept; none, or a failure, ends this sign-in saying why. The window is asked
    /// again until it closes.
    pub fn read(&mut self, answer: &SessionAnswer, validate: Validate<'_>) {
        match (&mut *self, answer) {
            (Web::Importing { .. } | Web::Window { .. }, SessionAnswer::Found(token)) => self.token_read(token.clone(), validate),
            (Web::Importing { .. } | Web::Window { .. }, SessionAnswer::Failed(message)) => self.fail(message.clone()),
            // More to come: the keyring's prompt is up.
            (Web::Importing { wait, .. }, SessionAnswer::KeyringPrompt) => *wait = ImportWait::Keyring,
            (Web::Importing { from, .. }, SessionAnswer::Nothing) => {
                let notice = format!("{from} isn't signed in to Twitch. Sign in at twitch.tv there and import again, or sign in in a new window.");
                self.fail(notice);
            }
            (Web::Window { check: Check::Asking { last: true, .. }, .. }, SessionAnswer::Nothing | SessionAnswer::KeyringPrompt) => {
                self.fail("The sign-in window closed before Twitch finished signing in.".into());
            }
            (Web::Window { check, .. }, SessionAnswer::Nothing | SessionAnswer::KeyringPrompt) => *check = Check::soon(),
            _ => {}
        }
    }

    /// Stops a sign-in in progress (closing the window); a session in use stays.
    pub fn cancel(&mut self) {
        if matches!(self, Web::Importing { .. } | Web::Window { .. } | Web::Checking { .. }) {
            self.close_window();
            *self = Web::Off { notice: None };
        }
    }

    /// Forgets the session (and stops any sign-in).
    pub fn turn_off(&mut self) -> Vec<Effect> {
        self.close_window();
        *self = Web::Off { notice: None };
        vec![Effect::Forget]
    }

    /// Ends this sign-in with `notice` (closing the window).
    pub fn fail(&mut self, notice: String) {
        self.close_window();
        *self = Web::Off { notice: Some(notice) };
    }

    fn close_window(&mut self) {
        if let Web::Window { .. } = self
            && let Web::Window { browser, .. } = std::mem::replace(self, Web::Off { notice: None })
        {
            browser.finish();
        }
    }

    /// Applies a token check's answer. Returns whether it changed.
    pub fn poll(&mut self) -> (bool, Vec<Effect>) {
        match self {
            Web::Checking { answer, token } => {
                let Ok(outcome) = answer.try_recv() else { return (false, vec![]) };
                let token = std::mem::take(token);
                let (next, effects) = match outcome {
                    Ok(Answer::Validated(v)) => match Session::new(token, v.login) {
                        Some(session) => {
                            let mut effects: Vec<Effect> = session.to_json().map(Effect::Save).into_iter().collect();
                            effects.push(Effect::Activated);
                            (Web::On { session, check: None }, effects)
                        }
                        None => (Web::Off { notice: Some("The Twitch token couldn't be kept.".into()) }, vec![]),
                    },
                    Err(CallError::Unauthorized) => (
                        Web::Off {
                            notice: Some("Twitch didn't accept the browser's session (signed out there, or expired). Sign in to twitch.tv in that browser again, then import it.".into()),
                        },
                        vec![],
                    ),
                    Err(e) => (Web::Off { notice: Some(e.message()) }, vec![]),
                    Ok(_) => (Web::Off { notice: Some("Twitch answered the token check unexpectedly. Try again.".into()) }, vec![]),
                };
                *self = next;
                (true, effects)
            }
            Web::On { session, check } => {
                let Some(outcome) = check.as_ref().and_then(|rx| rx.try_recv().ok()) else { return (false, vec![]) };
                *check = None;
                match outcome {
                    Ok(Answer::Validated(v)) if v.login != session.login => {
                        session.login = v.login;
                        (true, session.to_json().map(Effect::Save).into_iter().collect())
                    }
                    Err(CallError::Unauthorized) => {
                        *self = Web::Off {
                            notice: Some("Twitch ended the web session (signed out on twitch.tv, or expired). Import it again for your Twitch perks.".into()),
                        };
                        (true, vec![Effect::Forget])
                    }
                    // Checked, or Twitch unreachable: keep it.
                    _ => (false, vec![]),
                }
            }
            Web::Restoring | Web::Off { .. } | Web::Importing { .. } | Web::Window { .. } => (false, vec![]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helix::Validation;
    use std::sync::mpsc;

    // Synthetic values only.
    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz0123";

    /// A validator that answers each check with the next outcome, recording the tokens asked.
    struct Checks {
        asked: Vec<String>,
        answers: Vec<Outcome>,
    }

    impl Checks {
        fn new(answers: Vec<Outcome>) -> Self {
            Self { asked: Vec::new(), answers }
        }

        fn validate(&mut self) -> impl FnMut(String) -> Receiver<Outcome> + '_ {
            move |token| {
                self.asked.push(token);
                let (tx, rx) = mpsc::channel();
                if !self.answers.is_empty() {
                    tx.send(self.answers.remove(0)).ok();
                }
                rx
            }
        }
    }

    fn valid(login: &str) -> Outcome {
        Ok(Answer::Validated(Validation { login: login.into(), user_id: "1".into(), expires_in: 0, scopes: Vec::new() }))
    }

    #[test]
    fn a_token_from_a_browser_is_checked_then_saved_and_given_to_streamlink() {
        let mut checks = Checks::new(vec![valid("someone")]);
        let mut web = Web::Off { notice: None };
        web.token_read(TOKEN.into(), &mut checks.validate());
        assert!(web.busy() && web.streamlink_config().is_empty(), "not used before Twitch accepts it");
        let (changed, effects) = web.poll();
        assert!(changed);
        assert_eq!(web.login(), Some("someone"));
        assert_eq!(web.streamlink_config(), [format!("twitch-api-header=Authorization=OAuth {TOKEN}")]);
        let [Effect::Save(json), Effect::Activated] = effects.as_slice() else { panic!("{effects:?}") };
        let saved: Session = serde_json::from_str(json).expect("json");
        assert_eq!(saved.login, "someone");
        assert_eq!(checks.asked, [TOKEN]);
        assert!(!format!("{saved:?}").contains(TOKEN), "Debug hides the token");
    }

    #[test]
    fn a_refused_or_malformed_token_is_not_kept() {
        let mut checks = Checks::new(vec![Err(CallError::Unauthorized)]);
        let mut web = Web::Off { notice: None };
        web.token_read(TOKEN.into(), &mut checks.validate());
        let (_, effects) = web.poll();
        assert!(effects.is_empty());
        assert!(matches!(&web, Web::Off { notice: Some(n) } if n.contains("didn't accept")));
        for bad in ["short", "abcdefghijklmnop\nqrstuvwxyz", "abcdefghijklmnop qrstuvwxyz"] {
            web.token_read(bad.into(), &mut checks.validate());
            assert!(matches!(web, Web::Off { notice: Some(_) }), "{bad:?}");
        }
        assert_eq!(checks.asked.len(), 1, "malformed tokens never reach Twitch");
    }

    #[test]
    fn a_restored_session_works_at_once_and_is_forgotten_when_twitch_ends_it() {
        let json = serde_json::to_string(&Session { token: TOKEN.into(), login: "someone".into() }).expect("json");
        let mut checks = Checks::new(vec![Err(CallError::Unauthorized)]);
        let (mut web, effects) = Web::restored(Ok(Some(json.clone())), &mut checks.validate());
        assert!(effects.is_empty());
        assert_eq!(web.login(), Some("someone"), "on before the check answers");
        let (_, effects) = web.poll();
        assert_eq!(effects, [Effect::Forget]);
        assert!(matches!(web, Web::Off { notice: Some(_) }));
        // Offline at launch: kept.
        let mut checks = Checks::new(vec![Err(CallError::Unavailable("offline".into()))]);
        let (mut web, _) = Web::restored(Ok(Some(json)), &mut checks.validate());
        assert_eq!(web.poll(), (false, vec![]));
        assert_eq!(web.login(), Some("someone"));
        // Unreadable or tampered entries are dropped.
        let tampered = r#"{"token":"abc\ndef ghi jkl mno","login":"x"}"#;
        let (web, effects) = Web::restored(Ok(Some(tampered.into())), &mut checks.validate());
        assert_eq!(effects, [Effect::Forget]);
        assert!(web.login().is_none());
    }

    #[test]
    fn turning_off_forgets_it() {
        let mut checks = Checks::new(vec![valid("someone")]);
        let mut web = Web::Off { notice: None };
        web.token_read(TOKEN.into(), &mut checks.validate());
        web.poll();
        assert_eq!(web.turn_off(), [Effect::Forget]);
        assert!(web.streamlink_config().is_empty());
    }

    #[test]
    fn an_import_waits_on_the_keyring_then_checks_the_token_it_read() {
        let mut checks = Checks::new(vec![valid("someone")]);
        let mut web = Web::Importing { ticket: 9, from: "Brave".into(), wait: ImportWait::Reading };
        assert!(web.awaits(9) && !web.awaits(8));
        web.read(&SessionAnswer::KeyringPrompt, &mut checks.validate());
        assert!(matches!(web, Web::Importing { wait: ImportWait::Keyring, .. }), "not taken for the answer");
        web.read(&SessionAnswer::Found(TOKEN.into()), &mut checks.validate());
        assert!(matches!(web, Web::Checking { .. }));
        assert_eq!(checks.asked, [TOKEN]);
    }

    #[test]
    fn an_import_that_finds_nothing_or_fails_says_why_and_a_bad_token_is_refused_before_any_check() {
        let mut checks = Checks::new(Vec::new());
        let importing = || Web::Importing { ticket: 3, from: "Firefox".into(), wait: ImportWait::Reading };
        let mut web = importing();
        web.read(&SessionAnswer::Nothing, &mut checks.validate());
        assert!(matches!(&web, Web::Off { notice: Some(n) } if n.starts_with("Firefox isn't signed in to Twitch")));
        let mut web = importing();
        web.read(&SessionAnswer::Failed("keyring locked".into()), &mut checks.validate());
        assert!(matches!(&web, Web::Off { notice: Some(n) } if n == "keyring locked"));
        let mut web = importing();
        web.read(&SessionAnswer::Found("not a token".into()), &mut checks.validate());
        assert!(matches!(web, Web::Off { notice: Some(_) }));
        assert!(web.streamlink_config().is_empty());
        assert!(checks.asked.is_empty(), "never sent to Twitch");
    }
}
