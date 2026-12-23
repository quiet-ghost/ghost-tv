//! Drives `twitch_core`'s account state machine for one command: device sign-in or restore,
//! saving tokens bound to this client id and user. Only validated tokens are ever used.

use crate::catalog::{self, ListError};
use crate::transport::{Request, Transport};
use crate::vault::Vault;
use crate::wire::{Code, Op, Reply, Video};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::time::{Duration, Instant};
use twitch_core::auth::{Account, Effect};
use twitch_core::helix::{self, Answer, Call, CallError, DeviceCode, Outcome, Tokens, Validation};
use twitch_core::valid_login;

const ID: &str = "https://id.twitch.tv/oauth2";
/// Following only; `helix::SCOPES` also asks about subscriptions, which this mode never shows.
pub const SCOPE: &str = "user:read:follows";
const LOGIN_LIMIT: Duration = Duration::from_secs(1800);
const TOKEN_LIMIT: usize = 2048;
const DEVICE_CODE_LIMIT: usize = 512;
const EXPIRY_LIMIT: u64 = 3600;
const INTERVAL_LIMIT: u64 = 60;

pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&mut self, duration: Duration);
    /// The process that asked has gone, so nothing more may be saved.
    fn orphaned(&self) -> bool;
}

pub struct SystemClock {
    parent: u32,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            parent: std::os::unix::process::parent_id(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn orphaned(&self) -> bool {
        std::os::unix::process::parent_id() != self.parent
    }
}

/// The keyring item. Secret.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    v: u8,
    client_id: String,
    user_id: String,
    login: String,
    access_token: String,
    refresh_token: String,
}

fn usable(tokens: &Tokens) -> bool {
    [&tokens.access_token, &tokens.refresh_token]
        .iter()
        .all(|t| !t.is_empty() && t.len() <= TOKEN_LIMIT && t.bytes().all(|b| b.is_ascii_graphic()))
}

/// Checked before `twitch_core` sees it, which adds both durations to an `Instant`.
fn plausible(device: &DeviceCode) -> bool {
    let code = &device.user_code;
    (1..=DEVICE_CODE_LIMIT).contains(&device.device_code.len())
        && device.device_code.bytes().all(|b| b.is_ascii_graphic())
        && (4..=16).contains(&code.len())
        && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
        && (1..=EXPIRY_LIMIT).contains(&device.expires_in)
        && (1..=INTERVAL_LIMIT).contains(&device.interval)
}

fn message_of(body: &str) -> String {
    let json: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    json.get("message").and_then(serde_json::Value::as_str).unwrap_or("").to_owned()
}

/// Answers the state machine must not see: it would forget a good sign-in on a rate limit or a
/// bad client id.
fn refuse(status: u16, message: &str) -> Result<(), Code> {
    match status {
        403 | 429 => Err(Code::Blocked),
        300..=399 => Err(Code::Failed),
        400.. if message == "invalid client" => Err(Code::Config),
        _ => Ok(()),
    }
}

fn failure_code(call: &Call, status: u16, message: &str, error: &CallError) -> Code {
    if matches!(call, Call::DeviceToken { .. }) {
        match message {
            "access_denied" | "authorization_declined" => return Code::Denied,
            "expired_token" | "invalid device code" => return Code::Expired,
            _ => {}
        }
    }
    match error {
        CallError::Unauthorized => Code::Auth,
        CallError::Refused(_) => Code::Failed,
        CallError::Unavailable(_) if status >= 500 => Code::Offline,
        CallError::Unavailable(_) => Code::Invalid,
    }
}

fn sender<'a>(next: &'a mut u64, pending: &'a mut Option<(u64, Call)>) -> impl FnMut(Call) -> u64 + 'a {
    move |call| {
        *next += 1;
        *pending = Some((*next, call));
        *next
    }
}

/// The account a saved or validated sign-in belongs to.
struct Bound {
    user_id: String,
    login: String,
}

pub struct Flow<'a> {
    client_id: &'a str,
    transport: &'a mut dyn Transport,
    vault: &'a mut dyn Vault,
    clock: &'a mut dyn Clock,
    account: Account,
    pending: Option<(u64, Call)>,
    next: u64,
    /// Set once saved or validated; later tokens must be the same user's.
    bound: Option<Bound>,
    refreshed: bool,
}

impl<'a> Flow<'a> {
    pub fn new(client_id: &'a str, transport: &'a mut dyn Transport, vault: &'a mut dyn Vault, clock: &'a mut dyn Clock) -> Self {
        Self {
            client_id,
            transport,
            vault,
            clock,
            account: Account::SignedOut { notice: None },
            pending: None,
            next: 0,
            bound: None,
            refreshed: false,
        }
    }

    pub fn handle(&self) -> Result<String, Code> {
        self.account.user().map(|user| user.login.clone()).ok_or(Code::Auth)
    }

    /// Shows a device code through `out` and waits for the person to approve it.
    pub fn login(&mut self, out: &mut dyn Write) -> Result<(), Code> {
        // Found before the person approves anything that couldn't be saved.
        self.vault.load()?;
        self.account.sign_in(&mut sender(&mut self.next, &mut self.pending));
        // Counted from before the request, so the code never outlives Twitch's expiry.
        let asked = self.clock.now();
        self.step()?;
        let (code, expires_in) = match &self.account {
            Account::Authorizing { device, .. } => (device.user_code.clone(), device.expires_in),
            _ => return Err(Code::Failed),
        };
        Reply::Device { code }.write(out).map_err(|_| Code::Failed)?;
        // `twitch_core` rounds a short expiry up, so this deadline is kept here too.
        let deadline = asked + Duration::from_secs(expires_in).min(LOGIN_LIMIT);
        while self.account.user().is_none() {
            if self.clock.orphaned() {
                return Err(Code::Failed);
            }
            if self.pending.is_some() {
                self.step()?;
                continue;
            }
            let now = self.clock.now();
            let wait = self.account.tick(now, &mut sender(&mut self.next, &mut self.pending));
            if now >= deadline || matches!(self.account, Account::SignedOut { .. }) {
                return Err(Code::Expired);
            }
            if self.pending.is_none() {
                self.clock.sleep(wait.ok_or(Code::Failed)?.min(Duration::from_secs(1)));
            }
        }
        Ok(())
    }

    /// Reads and revalidates the saved sign-in. `false`: there is none for this client id.
    pub fn restore(&mut self) -> Result<bool, Code> {
        let Some(secret) = self.vault.load()? else {
            return Ok(false);
        };
        let saved: Saved = serde_json::from_str(&secret).map_err(|_| Code::Auth)?;
        if saved.v != 1 || saved.client_id != self.client_id {
            return Ok(false);
        }
        let tokens = Tokens {
            access_token: saved.access_token,
            refresh_token: saved.refresh_token,
        };
        if !usable(&tokens) {
            return Err(Code::Auth);
        }
        let json = serde_json::to_string(&tokens).map_err(|_| Code::Auth)?;
        self.bound = Some(Bound {
            user_id: saved.user_id,
            login: saved.login,
        });
        self.account = Account::restored(Ok(Some(json)), &mut sender(&mut self.next, &mut self.pending));
        self.settle()?;
        Ok(true)
    }

    pub fn videos(&mut self, op: Op, query: &str) -> Result<Vec<Video>, Code> {
        match self.listing(op, query) {
            Ok(videos) => Ok(videos),
            Err(ListError::Failed(code)) => Err(code),
            Err(ListError::Unauthorized) => {
                self.account.unauthorized(&mut sender(&mut self.next, &mut self.pending));
                self.settle()?;
                self.listing(op, query).map_err(|error| match error {
                    ListError::Unauthorized => Code::Auth,
                    ListError::Failed(code) => code,
                })
            }
        }
    }

    fn listing(&mut self, op: Op, query: &str) -> Result<Vec<Video>, ListError> {
        let (token, user_id) = self.account.access().ok_or(ListError::Failed(Code::Auth))?;
        let session = catalog::Session {
            client_id: self.client_id,
            token,
            user_id,
        };
        catalog::list(op, query, &session, &mut *self.transport)
    }

    fn settle(&mut self) -> Result<(), Code> {
        while self.pending.is_some() {
            self.step()?;
        }
        if self.account.user().is_some() { Ok(()) } else { Err(Code::Failed) }
    }

    fn request(&self, call: &Call) -> Result<Request, Code> {
        let client = ("client_id", self.client_id.to_owned());
        let (path, form, authorization) = match call {
            Call::DeviceStart => ("device", Some(vec![client, ("scopes", SCOPE.to_owned())]), None),
            Call::DeviceToken { device_code } => (
                "token",
                Some(vec![
                    client,
                    ("scopes", SCOPE.to_owned()),
                    ("device_code", device_code.clone()),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code".to_owned()),
                ]),
                None,
            ),
            Call::Refresh { refresh_token } => (
                "token",
                Some(vec![
                    client,
                    ("grant_type", "refresh_token".to_owned()),
                    ("refresh_token", refresh_token.clone()),
                ]),
                None,
            ),
            Call::Validate { access_token } => ("validate", None, Some(format!("OAuth {access_token}"))),
            _ => return Err(Code::Failed),
        };
        Ok(Request {
            url: format!("{ID}/{path}"),
            query: Vec::new(),
            form,
            authorization,
            client_id: None,
        })
    }

    /// Sends the call the account is waiting on and hands it the answer.
    fn step(&mut self) -> Result<(), Code> {
        let Some((id, call)) = self.pending.take() else {
            return Ok(());
        };
        if matches!(call, Call::Refresh { .. }) {
            if self.refreshed {
                return Err(Code::Auth);
            }
            self.refreshed = true;
        }
        let request = self.request(&call)?;
        let (status, body) = match self.transport.send(&request) {
            Ok(response) => response,
            // As in the app, a dropped poll is asked again until the code expires.
            Err(_) if matches!(call, Call::DeviceToken { .. }) => {
                return self.apply(id, Err(CallError::Unavailable(String::new())));
            }
            Err(code) => return Err(code),
        };
        let message = message_of(&body);
        refuse(status, &message)?;
        if matches!(call, Call::Validate { .. }) {
            match status {
                200 => self.check(&body)?,
                201..=299 => return Err(Code::Invalid),
                // Just refreshed and already refused: forgotten, not refreshed again.
                401 if self.refreshed && self.bound.is_some() => {
                    self.vault.delete()?;
                    return Err(Code::Auth);
                }
                _ => {}
            }
        }
        let outcome = helix::read(&call, status, &body);
        match &outcome {
            Ok(Answer::Device(device)) if !plausible(device) => return Err(Code::Invalid),
            Ok(Answer::Tokens(tokens)) if !usable(tokens) => return Err(Code::Invalid),
            // Refreshing can revoke the old pair, so a known account's new one is kept before
            // validation can fail. Restoring validates it before any use.
            Ok(Answer::Tokens(tokens)) if matches!(call, Call::Refresh { .. }) && self.bound.is_some() => {
                self.save(tokens.clone())?;
            }
            _ => {}
        }
        let failure = outcome.as_ref().err().map(|error| failure_code(&call, status, &message, error));
        self.apply(id, outcome)?;
        match self.account {
            Account::SignedOut { .. } => Err(failure.unwrap_or(Code::Failed)),
            _ => Ok(()),
        }
    }

    /// Binds the account to a validated token; a known account's refused one is forgotten.
    fn check(&mut self, body: &str) -> Result<(), Code> {
        match self.identify(body) {
            Ok(bound) => {
                self.bound = Some(bound);
                Ok(())
            }
            Err(Code::Auth) if self.bound.is_some() => {
                self.vault.delete()?;
                Err(Code::Auth)
            }
            Err(code) => Err(code),
        }
    }

    /// The token must be this app's, follows-only, and still the same user's.
    fn identify(&self, body: &str) -> Result<Bound, Code> {
        let json: serde_json::Value = serde_json::from_str(body).map_err(|_| Code::Invalid)?;
        if json.get("client_id").and_then(serde_json::Value::as_str) != Some(self.client_id) {
            return Err(Code::Auth);
        }
        let valid: Validation = serde_json::from_value(json).map_err(|_| Code::Invalid)?;
        let numeric = (1..=20).contains(&valid.user_id.len()) && valid.user_id.bytes().all(|b| b.is_ascii_digit());
        if !numeric || !valid_login(&valid.login) || valid.scopes != [SCOPE] {
            return Err(Code::Auth);
        }
        if self.bound.as_ref().is_some_and(|bound| bound.user_id != valid.user_id) {
            return Err(Code::Auth);
        }
        Ok(Bound {
            user_id: valid.user_id,
            login: valid.login,
        })
    }

    fn apply(&mut self, id: u64, outcome: Outcome) -> Result<(), Code> {
        let now = self.clock.now();
        // Bound first: the sender's borrow must end before an effect is applied.
        let effects = self
            .account
            .answer(id, outcome, now, &mut sender(&mut self.next, &mut self.pending));
        for effect in effects {
            match effect {
                Effect::Save(tokens) => self.save(tokens)?,
                Effect::Forget => {
                    self.vault.delete()?;
                    return Err(Code::Auth);
                }
                // The person opens the fixed activation page themselves.
                Effect::Open(_) | Effect::SignedIn => {}
            }
        }
        Ok(())
    }

    fn save(&mut self, tokens: Tokens) -> Result<(), Code> {
        if self.clock.orphaned() {
            return Err(Code::Failed);
        }
        let bound = self.bound.as_ref().ok_or(Code::Auth)?;
        let saved = Saved {
            v: 1,
            client_id: self.client_id.to_owned(),
            user_id: bound.user_id.clone(),
            login: bound.login.clone(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
        };
        self.vault.store(&serde_json::to_string(&saved).map_err(|_| Code::Vault)?)
    }
}
