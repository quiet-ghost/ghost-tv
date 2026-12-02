//! Twitch's state while the window is open: the Helix client, the account (Twitch's device
//! sign-in, `twitch_core::auth`), the web session that gives Streamlink the account's perks
//! (`twitch_core::web`), channels' avatars, and the feed and search requests in flight.

use crate::avatars::Avatars;
use crate::page::Page;
use browser_signin::SessionRead;
use ghost_kernel::{Pending, Vault, VaultError, VaultKey};
use media_core::Video;
use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use twitch_core::auth::{self, Account, Effect};
use twitch_core::helix::{self, Answer, Call, CallError, Client};
use twitch_core::{Waker, web};

/// The HTTPS hosts Twitch's images come from (live previews, avatars and box art from Helix).
pub const IMAGE_HOSTS: &[&str] = &["https://static-cdn.jtvnw.net/"];

/// Shown when there's no client id to sign in with (`Account::Unconfigured`): `TWITCH_CLIENT_ID`
/// overrides the built-in one with something that isn't a client id.
pub const UNCONFIGURED: &str = helix::InvalidClientId::MESSAGE;

/// What a Twitch page lists besides its streams (the app's `Feed::twitch`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    /// Browse's categories, a search's.
    pub categories: Vec<helix::Category>,
    /// The followed channels, a search's.
    pub channels: Vec<helix::ChannelEntry>,
    /// A channel page's profile.
    pub profile: Option<Box<helix::ChannelProfile>>,
}

impl Listing {
    pub fn is_empty(&self) -> bool {
        self.categories.is_empty() && self.channels.is_empty() && self.profile.is_none()
    }
}

/// One page of a Twitch listing, as the feed takes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    /// Live streams, as cards.
    pub videos: Vec<Video>,
    pub categories: Vec<helix::Category>,
    pub channels: Vec<helix::ChannelEntry>,
    pub profile: Option<Box<helix::ChannelProfile>>,
    pub cursor: Option<String>,
}

/// What the search field suggests in Twitch mode: channels and categories Twitch matched.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Matches {
    pub channels: Vec<helix::ChannelEntry>,
    pub categories: Vec<helix::Category>,
}

/// What the app needs to act on from the Twitch side.
pub enum Update {
    /// A page for the feed that asked (`request`).
    Page { request: u64, result: Result<Batch, String> },
    /// Twitch's matches for a query the search field asked about (`request`); `None` when it
    /// couldn't say (search still works).
    Suggestions { request: u64, matches: Option<Matches> },
    /// Signed in (or back after a refresh): reload what needs the account.
    SignedIn,
}

/// Where Twitch keeps its secrets: the shell's vault, and its two entries there (the app names
/// them, as it names its folders).
#[derive(Clone, Copy)]
pub struct Secrets {
    pub vault: &'static dyn Vault,
    /// The device sign-in's tokens (JSON; `helix::Tokens`).
    pub tokens: VaultKey,
    /// The twitch.tv web session Streamlink plays with (JSON; `web::Session`).
    pub web: VaultKey,
}

/// Search suggestions asked of Twitch: a few of each.
const SUGGEST_CHANNELS: u32 = 5;
const SUGGEST_CATEGORIES: u32 = 3;
/// A search results page: channels a page, categories once.
const SEARCH_CHANNELS: u32 = 40;
const SEARCH_CATEGORIES: u32 = 24;

type Saved = Pending<Result<Option<String>, VaultError>>;

/// The Twitch side of the window: the API client, the account, the web session and the feed
/// requests in flight.
pub struct Twitch {
    client: Option<Client>,
    pub account: Account,
    /// The twitch.tv session Streamlink plays with (Turbo, subscriptions). Needs no client id.
    pub web: web::Web,
    pages: HashSet<u64>,
    /// Search-field suggestion requests in flight.
    suggesting: HashSet<u64>,
    /// Channels' avatars, from Helix's `/users`.
    avatars: Avatars,
    /// The language filter last picked on Streams or a category (this session).
    pub language: Option<String>,
    /// The person's language from the locale, offered first among the filter chips.
    pub own_language: Option<String>,
    /// `None` while idle (scenes and tests): nothing is read from or written to the keyring.
    secrets: Option<Secrets>,
    /// The saved tokens and web session, while the keyring reads them at launch.
    saved_tokens: Option<Saved>,
    saved_web: Option<Saved>,
    waker: Option<Waker>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Twitch {
    /// Nothing started (scenes and tests).
    pub fn idle() -> Self {
        Self {
            client: None,
            account: Account::Unconfigured,
            web: web::Web::Off { notice: None },
            pages: HashSet::new(),
            suggesting: HashSet::new(),
            avatars: Avatars::default(),
            language: None,
            own_language: None,
            secrets: None,
            saved_tokens: None,
            saved_web: None,
            waker: None,
        }
    }

    /// Reads the client id (built in, or `TWITCH_CLIENT_ID`), the saved tokens and the saved web
    /// session (on threads).
    pub fn start(waker: Waker, secrets: Secrets) -> Self {
        let saved_web = Some(secrets.vault.load(secrets.web, waker.clone()));
        let started = Self { web: web::Web::Restoring, saved_web, secrets: Some(secrets), waker: Some(waker.clone()), ..Self::idle() };
        let Ok(id) = helix::client_id() else { return started };
        Self {
            client: Some(Client::new(id, waker.clone())),
            account: Account::Restoring,
            saved_tokens: Some(secrets.vault.load(secrets.tokens, waker)),
            own_language: crate::lang::locale_language(),
            ..started
        }
    }

    /// Whether the device sign-in can run (the client id is a client id).
    pub fn configured(&self) -> bool {
        !matches!(self.account, Account::Unconfigured)
    }

    /// A token a browser gave for the web session: checked with Twitch, then kept.
    pub fn web_token(&mut self, token: String) {
        let waker = self.waker.clone();
        self.web.token_read(token, &mut |t| helix::validate_once(t, waker.clone()));
    }

    /// A browser read's answer, if it's one the web session waits on (an import, or the sign-in
    /// window's check). Returns whether it was.
    pub fn session_read(&mut self, read: &SessionRead) -> bool {
        if !self.web.awaits(read.ticket) {
            return false;
        }
        let waker = self.waker.clone();
        self.web.read(&read.answer, &mut |t| helix::validate_once(t, waker.clone()));
        true
    }

    /// Forgets the web session: Streamlink plays signed out again.
    pub fn perks_off(&mut self) {
        let effects = self.web.turn_off();
        self.apply_web(effects);
    }

    pub fn sign_in(&mut self) {
        if let Some(c) = &mut self.client {
            self.account.sign_in(&mut |call| c.send(call));
        }
    }

    pub fn cancel_sign_in(&mut self) {
        self.account.cancel();
    }

    /// Signs out of both: the device sign-in's tokens and the web session.
    pub fn sign_out(&mut self) {
        let effects = self.account.sign_out();
        self.apply(effects);
        self.perks_off();
    }

    /// Asks for a page of `page` (the first, or the one at `cursor`). `Err`: why it can't be
    /// asked (no valid client id, signed out), for the page to say.
    pub fn page(&mut self, page: &Page, cursor: Option<&str>) -> Result<u64, String> {
        let call = self.page_call(page, cursor)?;
        let Some(client) = &mut self.client else { return Err(UNCONFIGURED.into()) };
        let id = client.send(call);
        self.pages.insert(id);
        Ok(id)
    }

    /// The call for a page of `page`, with the account's token.
    pub fn page_call(&self, page: &Page, cursor: Option<&str>) -> Result<Call, String> {
        if self.client.is_none() {
            return Err(UNCONFIGURED.into());
        }
        let Some((token, user_id)) = self.account.access() else {
            return Err(match (self.account.busy(), page) {
                (true, _) => "Signing in to Twitch…",
                (false, Page::Following) => "Sign in to Twitch to see which channels you follow are live.",
                (false, _) => "Sign in to Twitch to browse it.",
            }
            .into());
        };
        let (access_token, cursor) = (token.to_owned(), cursor.map(str::to_owned));
        Ok(match page {
            Page::Following => Call::Followed { access_token, user_id: user_id.to_owned(), cursor },
            Page::Browse => Call::TopGames { access_token, cursor },
            Page::Category { id, language, .. } => Call::Streams { access_token, game_id: Some(id.clone()), language: language.clone(), cursor },
            Page::Streams { language } => Call::Streams { access_token, game_id: None, language: language.clone(), cursor },
            Page::Channels => Call::FollowedChannels { access_token, user_id: user_id.to_owned(), cursor },
            Page::Search(query) => Call::Search { access_token, query: query.clone(), cursor, channels: SEARCH_CHANNELS, categories: SEARCH_CATEGORIES },
            Page::Channel { login } => Call::Channel {
                access_token,
                viewer_id: user_id.to_owned(),
                login: login.clone(),
                subscriptions: self.account.user().is_some_and(auth::User::sees_subscriptions),
            },
        })
    }

    /// Asks Twitch which channels and categories match `query`, for the search field. `None`
    /// when it can't ask (signed out): the field suggests from what the app has.
    pub fn suggest(&mut self, query: &str) -> Option<u64> {
        let (token, _) = self.account.access()?;
        let call = Call::Search { access_token: token.to_owned(), query: query.to_owned(), cursor: None, channels: SUGGEST_CHANNELS, categories: SUGGEST_CATEGORIES };
        let id = self.client.as_mut()?.send(call);
        self.suggesting.insert(id);
        Some(id)
    }

    /// The channel's profile image URL (Twitch's 300×300; size it with `helix::avatar_sized`),
    /// once Helix gave one.
    pub fn avatar(&self, login: &str) -> Option<&str> {
        self.avatars.url(login)
    }

    /// Asks for the channel's avatar (now, when signed in; else once the account is back).
    pub fn want_avatar(&mut self, login: &str) {
        self.avatars.want(login);
        if let Some(client) = &mut self.client {
            ask_avatars(client, &self.account, &mut self.avatars);
        }
    }

    /// Scenes and tests: a channel's avatar as if Helix had given it.
    pub fn set_avatar(&mut self, login: &str, url: &str) {
        self.avatars.want(login);
        self.avatars.asked(0, &[login.to_owned()]);
        self.avatars.answer(0, Ok(vec![helix::User { login: login.to_owned(), profile_image_url: url.to_owned(), ..helix::User::default() }]));
    }

    /// Who's signed in, as reports must not name them.
    pub fn account_names(&self) -> Vec<String> {
        self.account.user().map(|u| vec![u.login.clone(), u.id.clone()]).unwrap_or_default()
    }

    /// Applies what arrived. Returns whether the account changed, the updates for the app, and
    /// when to look again.
    pub fn poll(&mut self) -> (bool, Vec<Update>, Option<Duration>) {
        let waker = self.waker.clone();
        let mut validate = |t| helix::validate_once(t, waker.clone());
        let mut web_changed = false;
        if let Some(result) = self.saved_web.as_ref().and_then(Pending::take) {
            self.saved_web = None;
            let (next, effects) = web::Web::restored(result.map_err(|e| e.to_string()), &mut validate);
            self.web = next;
            self.apply_web(effects);
            web_changed = true;
        }
        let (polled, web_effects) = self.web.poll();
        self.apply_web(web_effects);
        let Some(client) = &mut self.client else { return (web_changed || polled, Vec::new(), None) };
        let mut changed = web_changed || polled;
        let mut updates = Vec::new();
        let mut effects = Vec::new();
        let now = Instant::now();
        if let Account::Restoring = self.account
            && let Some(result) = self.saved_tokens.as_ref().and_then(Pending::take)
        {
            self.saved_tokens = None;
            self.account = Account::restored(result.map_err(|e| e.to_string()), &mut |call| client.send(call));
            changed = true;
        }
        for (id, outcome) in client.drain() {
            if self.pages.remove(&id) {
                let result = match outcome {
                    Ok(answer) => page_of(answer, &mut self.avatars),
                    Err(CallError::Unauthorized) => {
                        self.account.unauthorized(&mut |call| client.send(call));
                        changed = true;
                        Err("Reconnecting to Twitch…".to_owned())
                    }
                    Err(e) => Err(e.message()),
                };
                updates.push(Update::Page { request: id, result });
            } else if self.suggesting.remove(&id) {
                let matches = match outcome {
                    Ok(Answer::Search { channels, categories, .. }) => {
                        seed_avatars(&mut self.avatars, &channels);
                        Some(Matches { channels, categories })
                    }
                    _ => None,
                };
                updates.push(Update::Suggestions { request: id, matches });
            } else if self.avatars.awaits(id) {
                let users = match outcome {
                    Ok(Answer::Users(users)) => Ok(users),
                    Ok(_) => Err(CallError::Unavailable("Twitch answered with something other than channel profiles.".into())),
                    Err(e) => Err(e),
                };
                if users.as_ref().is_err_and(|e| *e == CallError::Unauthorized) {
                    self.account.unauthorized(&mut |call| client.send(call));
                }
                self.avatars.answer(id, users);
                changed = true;
            } else if self.account.awaits(id) {
                effects.extend(self.account.answer(id, outcome, now, &mut |call| client.send(call)));
                changed = true;
            }
        }
        let wake = self.account.tick(now, &mut |call| client.send(call));
        ask_avatars(client, &self.account, &mut self.avatars);
        if effects.contains(&Effect::SignedIn) {
            updates.push(Update::SignedIn);
        }
        self.apply(effects);
        (changed, updates, wake)
    }

    fn apply_web(&mut self, effects: Vec<web::Effect>) {
        for effect in effects {
            match effect {
                web::Effect::Save(json) => self.save(|s| s.web, json),
                web::Effect::Forget => self.forget(|s| s.web),
                // Following needs the device sign-in too: start it when it isn't signed in
                // (its page opens in the browser, which is signed in to Twitch by now).
                web::Effect::Activated => self.sign_in(),
            }
        }
    }

    fn apply(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Open(url) => crate::open_url(&url),
                Effect::Save(tokens) => match serde_json::to_string(&tokens) {
                    Ok(json) => self.save(|s| s.tokens, json),
                    Err(e) => eprintln!("ghost-tv: the Twitch sign-in couldn't be prepared for the keyring ({e}); it lasts until the app closes."),
                },
                Effect::Forget => self.forget(|s| s.tokens),
                Effect::SignedIn => {}
            }
        }
    }

    fn save(&self, key: fn(&Secrets) -> VaultKey, secret: String) {
        if let Some(s) = &self.secrets {
            s.vault.save(key(s), secret);
        }
    }

    fn forget(&self, key: fn(&Secrets) -> VaultKey) {
        if let Some(s) = &self.secrets {
            s.vault.clear(key(s));
        }
    }
}

/// An answer as a feed page; the channels it names get their avatars asked for.
fn page_of(answer: Answer, avatars: &mut Avatars) -> Result<Batch, String> {
    let now = now_secs();
    let cards = |streams: &[helix::LiveStream], avatars: &mut Avatars| -> Vec<Video> {
        streams
            .iter()
            .map(|s| {
                avatars.want(&s.user_login);
                helix::card(s, now)
            })
            .collect()
    };
    Ok(match answer {
        Answer::Streams { streams, cursor } => Batch { videos: cards(&streams, avatars), cursor, ..Batch::default() },
        Answer::Categories { categories, cursor } => Batch { categories, cursor, ..Batch::default() },
        Answer::Channels { channels, cursor } => {
            seed_avatars(avatars, &channels);
            Batch { channels, cursor, ..Batch::default() }
        }
        Answer::Search { channels, categories, cursor } => {
            seed_avatars(avatars, &channels);
            Batch { channels, categories, cursor, ..Batch::default() }
        }
        Answer::Channel(profile) => {
            let user = &profile.user;
            avatars.found(&user.login, &user.profile_image_url);
            let videos = profile.live.as_ref().map(|s| helix::card(s, now)).into_iter().collect();
            Batch { videos, profile: Some(profile), ..Batch::default() }
        }
        _ => return Err("Twitch answered with something other than this page.".to_owned()),
    })
}

/// Channels with their profile image in the listing need no `/users` call; the rest are asked.
fn seed_avatars(avatars: &mut Avatars, channels: &[helix::ChannelEntry]) {
    for c in channels {
        match &c.avatar {
            Some(url) => avatars.found(&c.login, url),
            None => avatars.want(&c.login),
        }
    }
}

/// Sends `/users` calls for the avatars wanted, once the account has a token.
fn ask_avatars(client: &mut Client, account: &Account, avatars: &mut Avatars) {
    let Some((token, _)) = account.access() else { return };
    for logins in avatars.due() {
        let id = client.send(Call::Users { access_token: token.to_owned(), logins: logins.clone() });
        avatars.asked(id, &logins);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_signin::SessionAnswer;

    #[test]
    fn pages_ask_helix_with_the_accounts_token_and_say_why_they_cant() {
        let mut t = Twitch::idle();
        assert_eq!(t.page_call(&Page::Browse, None).err().as_deref(), Some(UNCONFIGURED));
        // A client nothing is sent through: page_call only builds the call.
        t.client = Some(Client::new("id".into(), std::sync::Arc::new(|| {})));
        t.account = Account::SignedOut { notice: None };
        assert!(t.page_call(&Page::Browse, None).is_err_and(|e| e.contains("Sign in")));
        t.account = Account::SignedIn {
            user: auth::User { login: "me".into(), id: "7".into(), scopes: vec!["user:read:follows".into()] },
            tokens: helix::Tokens { access_token: "tok".into(), refresh_token: String::new() },
            validated: Instant::now(),
            check: None,
        };
        assert!(matches!(t.page_call(&Page::Streams { language: Some("en".into()) }, Some("c")),
            Ok(Call::Streams { game_id: None, language: Some(l), cursor: Some(c), .. }) if l == "en" && c == "c"));
        assert!(matches!(t.page_call(&Page::Category { id: "9".into(), name: "x".into(), language: None }, None),
            Ok(Call::Streams { game_id: Some(g), language: None, .. }) if g == "9"));
        assert!(matches!(t.page_call(&Page::Channels, None), Ok(Call::FollowedChannels { user_id, .. }) if user_id == "7"));
        assert!(matches!(t.page_call(&Page::Channel { login: "x".into() }, None), Ok(Call::Channel { subscriptions: false, .. })),
            "a sign-in from before the subscriptions scope doesn't ask");
        // (A YouTube page can't be asked of Twitch any more: `Page` holds only Twitch's.)
    }

    #[test]
    fn listed_profile_images_need_no_users_call() {
        let mut avatars = Avatars::default();
        let entry = |login: &str, avatar: Option<&str>| helix::ChannelEntry {
            id: login.into(),
            login: login.into(),
            name: login.into(),
            live: None,
            avatar: avatar.map(str::to_owned),
        };
        seed_avatars(&mut avatars, &[entry("has", Some("https://static-cdn.jtvnw.net/a-profile_image-300x300.png")), entry("lacks", None)]);
        assert_eq!(avatars.url("has"), Some("https://static-cdn.jtvnw.net/a-profile_image-300x300.png"));
        assert_eq!(avatars.due(), [vec!["lacks".to_owned()]]);
    }

    #[test]
    fn browser_reads_reach_the_web_session_only_for_its_own_tickets() {
        let mut t = Twitch::idle();
        t.web = web::Web::Importing { ticket: 8, from: "Firefox".into(), wait: browser_signin::ImportWait::Reading };
        assert!(!t.session_read(&SessionRead { ticket: 9, answer: SessionAnswer::Nothing }), "another read's");
        assert!(t.session_read(&SessionRead { ticket: 8, answer: SessionAnswer::Nothing }));
        assert!(matches!(&t.web, web::Web::Off { notice: Some(n) } if n.starts_with("Firefox isn't signed in to Twitch")));
    }
}
