//! Twitch's documented APIs: the OAuth endpoints for the device sign-in (`id.twitch.tv`) and Helix
//! for the catalog (`api.twitch.tv/helix`). Calls run one at a time on a thread and answer through
//! `drain`, like the YouTube worker. The app is registered as a public client: there is no client
//! secret, and every Helix call carries the signed-in user's token. Tokens are secrets: never log
//! a call's arguments or a response body.

use crate::Waker;
use serde::Deserialize;
use serde_json::Value;
use std::sync::mpsc;
use std::time::Duration;

const ID: &str = "https://id.twitch.tv/oauth2";
const HELIX: &str = "https://api.twitch.tv/helix";
/// What the app asks the account for: who it follows, and whether it subscribes to a channel
/// (read-only; Helix can't follow or subscribe). Tokens issued before a scope was added lack it
/// until the person signs in to Twitch again.
pub const SCOPES: &str = "user:read:follows user:read:subscriptions";
/// The scope "Subscribed" on a channel page needs.
pub const SUBSCRIPTIONS_SCOPE: &str = "user:read:subscriptions";
/// Request ids start here so they never equal the YouTube worker's (both answer in `poll`).
const FIRST_ID: u64 = 1 << 40;
/// Thumbnail size asked of Twitch's preview template: sharp on the widest card at 2× scale.
const PREVIEW: (u32, u32) = (960, 540);

/// ghost-tv's own registered Twitch application: a Public client (device sign-in, no secret), so
/// its id isn't secret. The streamer tools' service signs in with the same app: its
/// `BUILT_IN_TWITCH_CLIENT_ID` (modules/stream-legacy) and `builtInTwitchClientId` (the host
/// service's settings) must stay equal to this, which a test below checks.
pub const BUILT_IN_CLIENT_ID: &str = "4w2n6x6uxch9j90duf8wx4kp8yct3i";

/// `TWITCH_CLIENT_ID` is set to something that isn't a Twitch client id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidClientId;

impl InvalidClientId {
    pub const MESSAGE: &str = "Twitch sign-in is off: TWITCH_CLIENT_ID isn't a Twitch client id (lowercase letters and digits). \
Unset it to use ghost-tv's own, or correct it, then restart ghost-tv.";
}

impl std::fmt::Display for InvalidClientId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::MESSAGE)
    }
}

impl std::error::Error for InvalidClientId {}

/// The client id the app signs in with: `TWITCH_CLIENT_ID` when set (development), else
/// [`BUILT_IN_CLIENT_ID`]. Never logged.
pub fn client_id() -> Result<String, InvalidClientId> {
    client_id_from(std::env::var("TWITCH_CLIENT_ID").ok())
}

/// [`client_id`] given the variable's value: a blank one counts as unset.
fn client_id_from(var: Option<String>) -> Result<String, InvalidClientId> {
    let id = var.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).unwrap_or_else(|| BUILT_IN_CLIENT_ID.to_owned());
    if is_client_id(&id) { Ok(id) } else { Err(InvalidClientId) }
}

/// Twitch's client ids are lowercase letters and digits (the host service checks the same).
fn is_client_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

pub enum Call {
    /// Starts a device sign-in.
    DeviceStart,
    /// Asks whether the person has entered the code yet.
    DeviceToken { device_code: String },
    Refresh { refresh_token: String },
    /// Checks a token and says whose it is (Twitch requires this on start and hourly).
    Validate { access_token: String },
    /// Live channels the user follows.
    Followed { access_token: String, user_id: String, cursor: Option<String> },
    /// Channels' profiles (their avatars), at most `USERS_PER_CALL` logins.
    Users { access_token: String, logins: Vec<String> },
    /// The most watched categories (Browse), a page at a time.
    TopGames { access_token: String, cursor: Option<String> },
    /// Live streams, most viewers first: all of Twitch, or one category's, in one language or all.
    Streams { access_token: String, game_id: Option<String>, language: Option<String>, cursor: Option<String> },
    /// Every channel the user follows, live or not (live state from `/streams`, a batch per page).
    FollowedChannels { access_token: String, user_id: String, cursor: Option<String> },
    /// Channels matching `query` (`channels` a page); on the first page also `categories` of the
    /// matching categories (0: none).
    Search { access_token: String, query: String, cursor: Option<String>, channels: u32, categories: u32 },
    /// A channel's page: its profile, follower count, stream, title and category, and whether
    /// `viewer_id` follows it (and subscribes, when the token may say: `subscriptions`).
    Channel { access_token: String, viewer_id: String, login: String, subscriptions: bool },
}

/// The most logins Helix's `/users` takes in one call.
pub const USERS_PER_CALL: usize = 100;

impl Call {
    /// For diagnostics: the call's name, never its arguments (tokens).
    pub fn name(&self) -> &'static str {
        match self {
            Call::DeviceStart => "device_start",
            Call::DeviceToken { .. } => "device_token",
            Call::Refresh { .. } => "refresh",
            Call::Validate { .. } => "validate",
            Call::Followed { .. } => "followed",
            Call::Users { .. } => "users",
            Call::TopGames { .. } => "games_top",
            Call::Streams { .. } => "streams",
            Call::FollowedChannels { .. } => "channels_followed",
            Call::Search { .. } => "search",
            Call::Channel { .. } => "channel",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

/// The account's tokens. Secret: `Debug` doesn't print them.
#[derive(Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tokens(…)")
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Validation {
    pub login: String,
    pub user_id: String,
    /// Seconds the token has left.
    pub expires_in: u64,
    /// What the person allowed the app.
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// One live stream, as Helix lists it (fields the app doesn't use are ignored).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct LiveStream {
    #[serde(default)]
    pub user_id: String,
    pub user_login: String,
    pub user_name: String,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub viewer_count: u64,
    #[serde(default)]
    pub language: String,
    /// `…-{width}x{height}.jpg`.
    #[serde(default)]
    pub thumbnail_url: String,
}

/// A channel's profile, as Helix's `/users` lists it (the fields the app uses).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct User {
    #[serde(default)]
    pub id: String,
    pub login: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    /// `partner`, `affiliate` or empty.
    #[serde(default)]
    pub broadcaster_type: String,
    /// `…-profile_image-300x300.png`; empty when Twitch gives none.
    #[serde(default)]
    pub profile_image_url: String,
    /// What twitch.tv shows in the player while the channel is offline (1920×1080); often empty.
    /// The nearest thing to a banner Helix has: it has no profile banner.
    #[serde(default)]
    pub offline_image_url: String,
}

/// The sizes Twitch serves a profile image at, besides its 300×300 original.
const AVATAR_SIZES: [u32; 3] = [70, 150, 300];

/// A profile image URL at the smallest size Twitch serves that is at least `px` device pixels
/// across (300×300 at most). URLs without Twitch's size suffix come back as they are.
pub fn avatar_sized(url: &str, px: f32) -> String {
    let size = AVATAR_SIZES.into_iter().find(|&s| s as f32 >= px).unwrap_or(300);
    match url.rsplit_once("-300x300.") {
        Some((head, ext)) => format!("{head}-{size}x{size}.{ext}"),
        None => url.to_owned(),
    }
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Device(DeviceCode),
    Tokens(Tokens),
    /// The code hasn't been entered yet.
    Pending,
    /// Polling too fast; wait longer between asks.
    SlowDown,
    Validated(Validation),
    Streams { streams: Vec<LiveStream>, cursor: Option<String> },
    Users(Vec<User>),
    Categories { categories: Vec<Category>, cursor: Option<String> },
    Channels { channels: Vec<ChannelEntry>, cursor: Option<String> },
    Search { channels: Vec<ChannelEntry>, categories: Vec<Category>, cursor: Option<String> },
    Channel(Box<ChannelProfile>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum CallError {
    /// The token is no longer valid (refresh it, or sign in again).
    Unauthorized,
    /// Twitch refused for good (an expired code, a revoked refresh token): its message.
    Refused(String),
    /// Twitch couldn't be reached, or answered with a server error; worth retrying later.
    Unavailable(String),
}

impl CallError {
    pub fn message(&self) -> String {
        match self {
            CallError::Unauthorized => "Twitch no longer accepts this sign-in. Sign in again.".into(),
            CallError::Refused(m) => m.clone(),
            CallError::Unavailable(m) => m.clone(),
        }
    }
}

pub type Outcome = Result<Answer, CallError>;

fn message_of(body: &Value) -> String {
    body.get("message").and_then(Value::as_str).unwrap_or("").to_owned()
}

/// Reads an answer from its status and JSON body. Pure, so the tests cover every shape.
pub fn read(call: &Call, status: u16, body: &str) -> Outcome {
    let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = message_of(&json);
    if let Call::DeviceToken { .. } = call
        && status == 400
    {
        return match message.as_str() {
            "authorization_pending" => Ok(Answer::Pending),
            "slow_down" => Ok(Answer::SlowDown),
            "invalid device code" | "expired_token" | "access_denied" => {
                Err(CallError::Refused("The sign-in code expired or was declined. Sign in again for a new one.".into()))
            }
            _ => Err(CallError::Refused(format!("Twitch refused the sign-in ({message}). Sign in again."))),
        };
    }
    if let Call::DeviceStart = call
        && status == 400
        && message == "invalid client"
    {
        return Err(CallError::Refused(
            "Twitch doesn't accept this app's client id, so sign-in can't start. If TWITCH_CLIENT_ID is set, check it; \
otherwise update ghost-tv."
                .into(),
        ));
    }
    match status {
        200..=299 => {}
        401 => return Err(CallError::Unauthorized),
        400 | 403 if matches!(call, Call::Refresh { .. }) => return Err(CallError::Unauthorized),
        400..=499 => return Err(CallError::Refused(format!("Twitch refused the request ({status} {message})."))),
        _ => return Err(CallError::Unavailable(format!("Twitch had a problem ({status}). Try again in a moment."))),
    }
    let bad = |what: &str| CallError::Unavailable(format!("Twitch's answer to {what} couldn't be read."));
    match call {
        Call::DeviceStart => serde_json::from_value(json).map(Answer::Device).map_err(|_| bad("the sign-in request")),
        Call::DeviceToken { .. } | Call::Refresh { .. } => serde_json::from_value(json).map(Answer::Tokens).map_err(|_| bad("the sign-in")),
        Call::Validate { .. } => serde_json::from_value(json).map(Answer::Validated).map_err(|_| bad("the token check")),
        Call::Followed { .. } => {
            let streams = json.get("data").cloned().map(serde_json::from_value::<Vec<LiveStream>>).ok_or_else(|| bad("followed channels"))?;
            let streams = streams.map_err(|_| bad("followed channels"))?;
            let cursor = json.pointer("/pagination/cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned);
            Ok(Answer::Streams { streams, cursor })
        }
        Call::Users { .. } => {
            let users = json.get("data").cloned().map(serde_json::from_value::<Vec<User>>).ok_or_else(|| bad("channel profiles"))?;
            users.map(Answer::Users).map_err(|_| bad("channel profiles"))
        }
        // Pages of several GETs: read part by part in `run`.
        Call::TopGames { .. } | Call::Streams { .. } | Call::FollowedChannels { .. } | Call::Search { .. } | Call::Channel { .. } => Err(bad("a page")),
    }
}

/// A category (a game, or Just Chatting and the like), as `/games/top` and `/search/categories`
/// list it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    /// `…/ttv-boxart/509658-{width}x{height}.jpg` from `/games/top`; `/search/categories` gives it
    /// at a fixed 52×72 instead.
    #[serde(default)]
    pub box_art_url: String,
}

impl Category {
    /// The box art (3:4) at `w`×`h` pixels: Helix's template filled in, a fixed size swapped for
    /// it, or Twitch's id-based URL when Helix gave none.
    pub fn art(&self, w: u32, h: u32) -> String {
        box_art(&self.id, &self.box_art_url, w, h)
    }
}

/// See [`Category::art`].
pub fn box_art(id: &str, url: &str, w: u32, h: u32) -> String {
    let size = format!("{w}x{h}");
    if url.contains("{width}") {
        return url.replace("{width}", &w.to_string()).replace("{height}", &h.to_string());
    }
    // `…/33214-52x72.jpg` → `…/33214-{w}x{h}.jpg`.
    if let Some((head, tail)) = url.rsplit_once('-')
        && let Some((dims, ext)) = tail.split_once('.')
        && dims.split_once('x').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && (a.to_owned() + b).bytes().all(|c| c.is_ascii_digit()))
    {
        return format!("{head}-{size}.{ext}");
    }
    format!("https://static-cdn.jtvnw.net/ttv-boxart/{id}-{size}.jpg")
}

/// A channel in a list (the followed channels, search results): live or not.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelEntry {
    pub id: String,
    pub login: String,
    pub name: String,
    pub live: Option<OnAir>,
    /// The profile image, when the listing carried it (search does; followed channels don't).
    pub avatar: Option<String>,
}

/// What a live channel is streaming.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OnAir {
    pub title: String,
    pub game: String,
    /// `/search/channels` doesn't say.
    pub viewers: Option<u64>,
}

/// Whether the viewer follows (or subscribes to) a channel.
#[derive(Clone, Debug, PartialEq)]
pub enum Relation {
    /// Twitch couldn't say, or the token may not ask (subscriptions without their scope).
    Unknown,
    No,
    /// Yes, with the detail to show: the follow's date (`2023-03-14T…`) or the tier (`Tier 1`).
    Yes(String),
}

/// A channel's page, as Helix can fill it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelProfile {
    pub user: User,
    /// `/channels/followers`' total (any token may read it).
    pub followers: Option<u64>,
    /// The stream on now.
    pub live: Option<LiveStream>,
    /// The channel's title and category (`/channels`), kept while offline.
    pub title: String,
    pub game_id: String,
    pub game: String,
    pub following: Relation,
    pub subscription: Relation,
}

impl ChannelProfile {
    pub fn name(&self) -> &str {
        if self.user.display_name.is_empty() { &self.user.login } else { &self.user.display_name }
    }
}

/// One Helix GET: its path and query. Arguments only, no token.
#[derive(Clone, Debug, PartialEq)]
pub enum Get {
    TopGames { first: u32, cursor: Option<String> },
    Streams { game_id: Option<String>, language: Option<String>, user_ids: Vec<String>, first: u32, cursor: Option<String> },
    FollowedChannels { user_id: String, broadcaster_id: Option<String>, cursor: Option<String> },
    SearchChannels { query: String, first: u32, cursor: Option<String> },
    SearchCategories { query: String, first: u32 },
    Users { logins: Vec<String> },
    Channel { broadcaster_id: String },
    Followers { broadcaster_id: String },
    Subscription { broadcaster_id: String, user_id: String },
}

/// Page sizes: a few screens of cards a call.
const STREAMS_PAGE: u32 = 40;
const GAMES_PAGE: u32 = 60;

impl Get {
    pub fn path(&self) -> &'static str {
        match self {
            Get::TopGames { .. } => "games/top",
            Get::Streams { .. } => "streams",
            Get::FollowedChannels { .. } => "channels/followed",
            Get::SearchChannels { .. } => "search/channels",
            Get::SearchCategories { .. } => "search/categories",
            Get::Users { .. } => "users",
            Get::Channel { .. } => "channels",
            Get::Followers { .. } => "channels/followers",
            Get::Subscription { .. } => "subscriptions/user",
        }
    }

    pub fn query(&self) -> Vec<(&'static str, String)> {
        let mut q = Vec::new();
        let page = |q: &mut Vec<(&'static str, String)>, first: u32, cursor: &Option<String>| {
            q.push(("first", first.to_string()));
            if let Some(c) = cursor {
                q.push(("after", c.clone()));
            }
        };
        match self {
            Get::TopGames { first, cursor } => page(&mut q, *first, cursor),
            Get::Streams { game_id, language, user_ids, first, cursor } => {
                q.extend(game_id.iter().map(|g| ("game_id", g.clone())));
                q.extend(language.iter().map(|l| ("language", l.clone())));
                q.extend(user_ids.iter().map(|u| ("user_id", u.clone())));
                page(&mut q, *first, cursor);
            }
            Get::FollowedChannels { user_id, broadcaster_id, cursor } => {
                q.push(("user_id", user_id.clone()));
                q.extend(broadcaster_id.iter().map(|b| ("broadcaster_id", b.clone())));
                page(&mut q, 100, cursor);
            }
            Get::SearchChannels { query, first, cursor } => {
                q.push(("query", query.clone()));
                page(&mut q, *first, cursor);
            }
            Get::SearchCategories { query, first } => {
                q.push(("query", query.clone()));
                page(&mut q, *first, &None);
            }
            Get::Users { logins } => q.extend(logins.iter().map(|l| ("login", l.clone()))),
            Get::Channel { broadcaster_id } => q.push(("broadcaster_id", broadcaster_id.clone())),
            Get::Followers { broadcaster_id } => {
                q.push(("broadcaster_id", broadcaster_id.clone()));
                q.push(("first", "1".into()));
            }
            Get::Subscription { broadcaster_id, user_id } => {
                q.push(("broadcaster_id", broadcaster_id.clone()));
                q.push(("user_id", user_id.clone()));
            }
        }
        q
    }
}

/// A Helix list: `data`, `pagination.cursor` and, where Helix counts, `total`.
#[derive(Debug, PartialEq)]
pub struct List<T> {
    pub data: Vec<T>,
    pub cursor: Option<String>,
    pub total: Option<u64>,
}

fn status_error(status: u16, body: &str) -> Option<CallError> {
    let message = message_of(&serde_json::from_str(body).unwrap_or(Value::Null));
    match status {
        200..=299 => None,
        401 => Some(CallError::Unauthorized),
        400..=499 => Some(CallError::Refused(format!("Twitch refused the request ({status} {message})."))),
        _ => Some(CallError::Unavailable(format!("Twitch had a problem ({status}). Try again in a moment."))),
    }
}

/// Reads a Helix list answer (`what` names it in the error). Pure, for the tests.
pub fn list<T: serde::de::DeserializeOwned>(status: u16, body: &str, what: &str) -> Result<List<T>, CallError> {
    if let Some(e) = status_error(status, body) {
        return Err(e);
    }
    let bad = || CallError::Unavailable(format!("Twitch's answer to {what} couldn't be read."));
    let json: Value = serde_json::from_str(body).map_err(|_| bad())?;
    let data = json.get("data").cloned().ok_or_else(bad)?;
    let data = serde_json::from_value::<Vec<T>>(data).map_err(|_| bad())?;
    let cursor = json.pointer("/pagination/cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned);
    Ok(List { data, cursor, total: json.get("total").and_then(Value::as_u64) })
}

#[derive(Deserialize)]
struct Followed {
    broadcaster_id: String,
    broadcaster_login: String,
    #[serde(default)]
    broadcaster_name: String,
    #[serde(default)]
    followed_at: String,
}

#[derive(Deserialize)]
struct Found {
    id: String,
    broadcaster_login: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    is_live: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    game_name: String,
    /// The profile image.
    #[serde(default)]
    thumbnail_url: String,
}

#[derive(Deserialize)]
struct ChannelInfo {
    #[serde(default)]
    title: String,
    #[serde(default)]
    game_id: String,
    #[serde(default)]
    game_name: String,
}

#[derive(Deserialize)]
struct Subscription {
    #[serde(default)]
    tier: String,
    #[serde(default)]
    is_gift: bool,
}

/// One GET's status and body, or why it couldn't be made.
pub type Fetched = Result<(u16, String), CallError>;

/// A failed part of a page that can go without (the follower count, the follow state): an
/// expired token still fails the whole page, so it's refreshed.
fn optional<T>(r: Result<T, CallError>) -> Result<Option<T>, CallError> {
    match r {
        Ok(t) => Ok(Some(t)),
        Err(CallError::Unauthorized) => Err(CallError::Unauthorized),
        Err(_) => Ok(None),
    }
}

/// Runs the calls made of several GETs through `fetch` (one HTTP request each, on the API
/// thread; canned answers in the tests). `None` for the calls that aren't Helix pages.
pub fn run(call: &Call, fetch: &mut dyn FnMut(&Get) -> Fetched) -> Option<Outcome> {
    let mut get = |g: Get| fetch(&g);
    Some(match call {
        Call::TopGames { cursor, .. } => get(Get::TopGames { first: GAMES_PAGE, cursor: cursor.clone() }).and_then(|(st, b)| {
            let l = list::<Category>(st, &b, "top categories")?;
            Ok(Answer::Categories { categories: l.data, cursor: l.cursor })
        }),
        Call::Streams { game_id, language, cursor, .. } => {
            let g = Get::Streams { game_id: game_id.clone(), language: language.clone(), user_ids: Vec::new(), first: STREAMS_PAGE, cursor: cursor.clone() };
            get(g).and_then(|(st, b)| {
                let l = list::<LiveStream>(st, &b, "live streams")?;
                Ok(Answer::Streams { streams: l.data, cursor: l.cursor })
            })
        }
        Call::FollowedChannels { user_id, cursor, .. } => followed_channels(user_id, cursor.clone(), &mut get),
        Call::Search { query, cursor, channels, categories, .. } => search(query, cursor.clone(), *channels, *categories, &mut get),
        Call::Channel { viewer_id, login, subscriptions, .. } => channel(viewer_id, login, *subscriptions, &mut get),
        _ => return None,
    })
}

type GetFn<'a> = dyn FnMut(Get) -> Fetched + 'a;

fn followed_channels(user_id: &str, cursor: Option<String>, get: &mut GetFn) -> Outcome {
    let (st, b) = get(Get::FollowedChannels { user_id: user_id.to_owned(), broadcaster_id: None, cursor })?;
    let page = list::<Followed>(st, &b, "followed channels")?;
    // Which of this page are live: one `/streams` call for up to 100 ids.
    let ids: Vec<String> = page.data.iter().map(|f| f.broadcaster_id.clone()).collect();
    let live = if ids.is_empty() {
        Vec::new()
    } else {
        let (st, b) = get(Get::Streams { game_id: None, language: None, user_ids: ids, first: 100, cursor: None })?;
        list::<LiveStream>(st, &b, "which followed channels are live")?.data
    };
    let channels = page
        .data
        .into_iter()
        .map(|f| {
            let on = live.iter().find(|s| s.user_id == f.broadcaster_id).map(|s| OnAir { title: s.title.clone(), game: s.game_name.clone(), viewers: Some(s.viewer_count) });
            ChannelEntry { name: if f.broadcaster_name.is_empty() { f.broadcaster_login.clone() } else { f.broadcaster_name }, id: f.broadcaster_id, login: f.broadcaster_login, live: on, avatar: None }
        })
        .collect();
    Ok(Answer::Channels { channels, cursor: page.cursor })
}

fn search(query: &str, cursor: Option<String>, channels: u32, categories: u32, get: &mut GetFn) -> Outcome {
    let first_page = cursor.is_none();
    let (st, b) = get(Get::SearchChannels { query: query.to_owned(), first: channels, cursor })?;
    let found = list::<Found>(st, &b, "the channel search")?;
    let categories = if first_page && categories > 0 {
        let (st, b) = get(Get::SearchCategories { query: query.to_owned(), first: categories })?;
        list::<Category>(st, &b, "the category search")?.data
    } else {
        Vec::new()
    };
    let channels: Vec<ChannelEntry> = found
        .data
        .into_iter()
        .map(|f| ChannelEntry {
            name: if f.display_name.is_empty() { f.broadcaster_login.clone() } else { f.display_name },
            id: f.id,
            login: f.broadcaster_login,
            live: f.is_live.then_some(OnAir { title: f.title, game: f.game_name, viewers: None }),
            avatar: (!f.thumbnail_url.is_empty()).then_some(f.thumbnail_url),
        })
        .collect();
    // Twitch hands back a cursor on the last page too; an empty page ends it.
    let cursor = found.cursor.filter(|_| !channels.is_empty());
    Ok(Answer::Search { channels, categories, cursor })
}

fn channel(viewer_id: &str, login: &str, subscriptions: bool, get: &mut GetFn) -> Outcome {
    let (st, b) = get(Get::Users { logins: vec![login.to_owned()] })?;
    let user = list::<User>(st, &b, "the channel's profile")?
        .data
        .into_iter()
        .next()
        .ok_or_else(|| CallError::Refused(format!("There's no Twitch channel called {login}. Check the name and try again.")))?;
    let id = user.id.clone();
    let live = optional(get(Get::Streams { game_id: None, language: None, user_ids: vec![id.clone()], first: 1, cursor: None })
        .and_then(|(st, b)| list::<LiveStream>(st, &b, "the channel's stream")))?
    .and_then(|l| l.data.into_iter().next());
    let info = optional(get(Get::Channel { broadcaster_id: id.clone() }).and_then(|(st, b)| list::<ChannelInfo>(st, &b, "the channel")))?
        .and_then(|l| l.data.into_iter().next());
    let followers = optional(get(Get::Followers { broadcaster_id: id.clone() }).and_then(|(st, b)| list::<Value>(st, &b, "the follower count")))?
        .and_then(|l| l.total);
    let following = match optional(
        get(Get::FollowedChannels { user_id: viewer_id.to_owned(), broadcaster_id: Some(id.clone()), cursor: None })
            .and_then(|(st, b)| list::<Followed>(st, &b, "the follow")),
    )? {
        Some(l) => l.data.into_iter().next().map_or(Relation::No, |f| Relation::Yes(f.followed_at)),
        None => Relation::Unknown,
    };
    let subscription = if subscriptions { subscription(get(Get::Subscription { broadcaster_id: id, user_id: viewer_id.to_owned() })) } else { Relation::Unknown };
    let (title, game_id, game) = info.map_or_else(Default::default, |i| (i.title, i.game_id, i.game_name));
    Ok(Answer::Channel(Box::new(ChannelProfile { user, followers, live, title, game_id, game, following, subscription })))
}

/// `/subscriptions/user`: 200 with the tier when subscribed, 404 when not. Anything else (no
/// scope, Twitch down) can't say; never a reason to refresh the token.
pub fn subscription(fetched: Fetched) -> Relation {
    match fetched {
        Ok((200, body)) => match list::<Subscription>(200, &body, "the subscription").ok().and_then(|l| l.data.into_iter().next()) {
            Some(s) => {
                let tier = match s.tier.as_str() {
                    "1000" => "Tier 1".to_owned(),
                    "2000" => "Tier 2".to_owned(),
                    "3000" => "Tier 3".to_owned(),
                    other => format!("Tier {other}"),
                };
                Relation::Yes(if s.is_gift { format!("{tier} · gift") } else { tier })
            }
            None => Relation::Unknown,
        },
        Ok((404, _)) => Relation::No,
        _ => Relation::Unknown,
    }
}

/// `12345` → `12.3K`, as Twitch writes viewer counts.
pub fn compact(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => trim(format!("{:.1}", n as f64 / 1_000.0)) + "K",
        _ => trim(format!("{:.1}", n as f64 / 1_000_000.0)) + "M",
    }
}

fn trim(s: String) -> String {
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

/// A live stream as a card: the preview filled in at `PREVIEW`, viewers and category under it.
pub fn card(s: &LiveStream, unix_secs: u64) -> media_core::Video {
    let thumb = (!s.thumbnail_url.is_empty())
        .then(|| s.thumbnail_url.replace("{width}", &PREVIEW.0.to_string()).replace("{height}", &PREVIEW.1.to_string()));
    let viewers = format!("{} {}", compact(s.viewer_count), if s.viewer_count == 1 { "viewer" } else { "viewers" });
    let metadata = if s.game_name.is_empty() { viewers } else { format!("{viewers} · {}", s.game_name) };
    let name = if s.user_name.is_empty() { s.user_login.clone() } else { s.user_name.clone() };
    crate::channel::live_video(&s.user_login, s.title.clone(), name, metadata, thumb, unix_secs)
}

/// Runs calls on one thread. Dropping it ends the thread once its queue is empty.
pub struct Client {
    tx: mpsc::Sender<(u64, Call)>,
    done: mpsc::Receiver<(u64, Outcome)>,
    next: u64,
}

impl Client {
    pub fn new(client_id: String, waker: Waker) -> Self {
        let (tx, jobs) = mpsc::channel::<(u64, Call)>();
        let (done_tx, done) = mpsc::channel();
        std::thread::Builder::new().name("twitch-api".into()).spawn(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(15)))
                .http_status_as_error(false)
                .build()
                .into();
            for (id, call) in jobs {
                let outcome = perform(&agent, &client_id, &call);
                if done_tx.send((id, outcome)).is_err() {
                    return;
                }
                waker();
            }
        }).ok();
        Self { tx, done, next: FIRST_ID }
    }

    pub fn send(&mut self, call: Call) -> u64 {
        self.next += 1;
        let id = self.next;
        if self.tx.send((id, call)).is_err() {
            eprintln!("ghost-tv: the Twitch API thread has stopped; request {id} won't be answered.");
        }
        id
    }

    pub fn drain(&self) -> Vec<(u64, Outcome)> {
        self.done.try_iter().collect()
    }
}

/// Checks one token on a thread of its own and answers once, then runs `waker`. Needs no client
/// id: Twitch's validate endpoint takes any of its tokens, the web session's too.
pub fn validate_once(access_token: String, waker: Option<Waker>) -> mpsc::Receiver<Outcome> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("twitch-validate".into()).spawn(move || {
        let agent: ureq::Agent =
            ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into();
        tx.send(perform(&agent, "", &Call::Validate { access_token })).ok();
        if let Some(waker) = waker {
            waker();
        }
    }).ok();
    rx
}

/// The token a Helix page call carries.
fn page_token(call: &Call) -> Option<&str> {
    match call {
        Call::TopGames { access_token, .. }
        | Call::Streams { access_token, .. }
        | Call::FollowedChannels { access_token, .. }
        | Call::Search { access_token, .. }
        | Call::Channel { access_token, .. } => Some(access_token),
        _ => None,
    }
}

/// One Helix GET with the user's token. Logs the path and status of a failure, never the query
/// (it can carry what the person searched for) or the body.
fn helix_get(agent: &ureq::Agent, client_id: &str, token: &str, g: &Get) -> Fetched {
    let response = agent
        .get(format!("{HELIX}/{}", g.path()))
        .header("Client-Id", client_id)
        .header("Authorization", format!("Bearer {token}"))
        .query_pairs(g.query())
        .call();
    let mut response = response.map_err(|e| CallError::Unavailable(format!("Twitch couldn't be reached ({e}). Check the connection and try again.")))?;
    let status = response.status().as_u16();
    let body = response.body_mut().with_config().limit(4 << 20).read_to_string().unwrap_or_default();
    // A subscription check answers 404 for "not subscribed": routine.
    if !(200..300).contains(&status) && status != 401 && !(matches!(g, Get::Subscription { .. }) && status == 404) {
        eprintln!("ghost-tv: Twitch {} answered {status}.", g.path());
    }
    Ok((status, body))
}

fn perform(agent: &ureq::Agent, client_id: &str, call: &Call) -> Outcome {
    if let Some(token) = page_token(call)
        && let Some(outcome) = run(call, &mut |g| helix_get(agent, client_id, token, g))
    {
        return outcome;
    }
    let response = match call {
        Call::DeviceStart => agent.post(format!("{ID}/device")).send_form([("client_id", client_id), ("scopes", SCOPES)]),
        Call::DeviceToken { device_code } => agent.post(format!("{ID}/token")).send_form([
            ("client_id", client_id),
            ("scopes", SCOPES),
            ("device_code", device_code.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ]),
        Call::Refresh { refresh_token } => agent.post(format!("{ID}/token")).send_form([
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.as_str()),
        ]),
        Call::Validate { access_token } => {
            agent.get(format!("{ID}/validate")).header("Authorization", format!("OAuth {access_token}")).call()
        }
        Call::Followed { access_token, user_id, cursor } => {
            let mut req = agent
                .get(format!("{HELIX}/streams/followed"))
                .header("Client-Id", client_id)
                .header("Authorization", format!("Bearer {access_token}"))
                .query("user_id", user_id)
                .query("first", "100");
            if let Some(c) = cursor {
                req = req.query("after", c);
            }
            req.call()
        }
        Call::Users { access_token, logins } => agent
            .get(format!("{HELIX}/users"))
            .header("Client-Id", client_id)
            .header("Authorization", format!("Bearer {access_token}"))
            .query_pairs(logins.iter().map(|l| ("login", l.as_str())))
            .call(),
        Call::TopGames { .. } | Call::Streams { .. } | Call::FollowedChannels { .. } | Call::Search { .. } | Call::Channel { .. } => {
            return Err(CallError::Unavailable("ghost-tv sent a Twitch page call down the wrong path; try again.".into()));
        }
    };
    let mut response = response.map_err(|e| CallError::Unavailable(format!("Twitch couldn't be reached ({e}). Check the connection and try again.")))?;
    let status = response.status().as_u16();
    let body = response.body_mut().with_config().limit(4 << 20).read_to_string().unwrap_or_default();
    let outcome = read(call, status, &body);
    // The call's name and status only: bodies and arguments can carry tokens. Expired tokens and
    // a pending sign-in are routine, not worth a line.
    if let Err(e) = &outcome
        && !matches!(e, CallError::Unauthorized)
        && !matches!(call, Call::DeviceToken { .. })
    {
        eprintln!("ghost-tv: Twitch {} answered {status}.", call.name());
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_id_is_the_built_in_one_unless_twitch_client_id_overrides_it() {
        assert_eq!(client_id_from(None).as_deref(), Ok(BUILT_IN_CLIENT_ID));
        assert_eq!(client_id_from(Some(" \n".into())).as_deref(), Ok(BUILT_IN_CLIENT_ID), "blank counts as unset");
        assert_eq!(client_id_from(Some(" abc123\n".into())).as_deref(), Ok("abc123"));
        assert!(is_client_id(BUILT_IN_CLIENT_ID));
    }

    #[test]
    fn an_override_that_isnt_a_client_id_is_an_error_not_a_fallback() {
        assert_eq!(client_id_from(Some("ABC-123".into())), Err(InvalidClientId));
        assert_eq!(client_id_from(Some("a".repeat(65))), Err(InvalidClientId));
        assert!(InvalidClientId.to_string().contains("TWITCH_CLIENT_ID"));
    }

    #[test]
    fn the_streamer_tools_sign_in_with_the_same_built_in_client_id() {
        let quoted = format!("\"{BUILT_IN_CLIENT_ID}\"");
        let supervisor = include_str!("../../../modules/stream-legacy/src/service/supervisor.rs");
        let service = include_str!("../../../sidecars/host-service/src/server/service-settings.ts");
        assert!(supervisor.contains(&format!("BUILT_IN_TWITCH_CLIENT_ID: &str = {quoted};")));
        assert!(service.contains(&format!("builtInTwitchClientId = {quoted};")));
    }

    #[test]
    fn twitch_refusing_the_client_id_says_so() {
        let refused = read(&Call::DeviceStart, 400, r#"{"status":400,"message":"invalid client"}"#);
        assert!(matches!(refused, Err(CallError::Refused(m)) if m.contains("client id")));
    }

    fn device_token() -> Call {
        Call::DeviceToken { device_code: "d".into() }
    }

    #[test]
    fn device_sign_in_answers_read_as_code_pending_and_tokens() {
        let body = r#"{"device_code":"ike3","expires_in":1800,"interval":5,"user_code":"ABCDEFGH","verification_uri":"https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH"}"#;
        assert!(matches!(read(&Call::DeviceStart, 200, body), Ok(Answer::Device(d)) if d.user_code == "ABCDEFGH" && d.interval == 5));
        assert_eq!(read(&device_token(), 400, r#"{"status":400,"message":"authorization_pending"}"#), Ok(Answer::Pending));
        assert_eq!(read(&device_token(), 400, r#"{"status":400,"message":"slow_down"}"#), Ok(Answer::SlowDown));
        assert!(matches!(read(&device_token(), 400, r#"{"status":400,"message":"invalid device code"}"#), Err(CallError::Refused(_))));
        let tokens = r#"{"access_token":"a","expires_in":14820,"refresh_token":"r","scope":["user:read:follows"],"token_type":"bearer"}"#;
        assert_eq!(
            read(&device_token(), 200, tokens),
            Ok(Answer::Tokens(Tokens { access_token: "a".into(), refresh_token: "r".into() }))
        );
        assert_eq!(format!("{:?}", Tokens { access_token: "secret".into(), refresh_token: "secret".into() }), "Tokens(…)");
    }

    #[test]
    fn validation_refresh_and_failures() {
        let v = r#"{"client_id":"c","login":"someone","scopes":["user:read:follows"],"user_id":"141981764","expires_in":5520838}"#;
        assert!(matches!(read(&Call::Validate { access_token: "a".into() }, 200, v), Ok(Answer::Validated(x)) if x.login == "someone" && x.user_id == "141981764"));
        assert_eq!(read(&Call::Validate { access_token: "a".into() }, 401, r#"{"status":401,"message":"invalid access token"}"#), Err(CallError::Unauthorized));
        assert_eq!(read(&Call::Refresh { refresh_token: "r".into() }, 400, r#"{"status":400,"message":"Invalid refresh token"}"#), Err(CallError::Unauthorized));
        assert!(matches!(read(&Call::DeviceStart, 503, ""), Err(CallError::Unavailable(_))));
        assert!(matches!(read(&Call::DeviceStart, 200, "not json"), Err(CallError::Unavailable(_))));
    }

    #[test]
    fn followed_streams_become_live_cards() {
        let body = r#"{"data":[{"id":"1","user_id":"2","user_login":"xqc","user_name":"xQc","game_id":"509658","game_name":"Just Chatting",
            "type":"live","title":"react","viewer_count":45210,"started_at":"2026-11-29T01:00:00Z","language":"en",
            "thumbnail_url":"https://static-cdn.jtvnw.net/previews-ttv/live_user_xqc-{width}x{height}.jpg","tags":["English"],"is_mature":false}],
            "pagination":{"cursor":"eyJiIjp7"}}"#;
        let call = Call::Followed { access_token: "a".into(), user_id: "u".into(), cursor: None };
        let Ok(Answer::Streams { streams, cursor }) = read(&call, 200, body) else { panic!("unread") };
        assert_eq!(cursor.as_deref(), Some("eyJiIjp7"));
        let v = card(&streams[0], 6_000);
        assert_eq!(v.title, "react");
        assert_eq!(v.author, "xQc");
        assert_eq!(v.metadata, "45.2K viewers · Just Chatting");
        assert_eq!(v.thumbnail_url.as_deref(), Some("https://static-cdn.jtvnw.net/previews-ttv/live_user_xqc-960x540.jpg"));
        assert!(v.is_live());
        assert_eq!(v.platform, media_core::Platform::TwitchLive { login: "xqc".into() });
        let empty = read(&call, 200, r#"{"data":[],"pagination":{}}"#);
        assert_eq!(empty, Ok(Answer::Streams { streams: vec![], cursor: None }));
    }

    #[test]
    fn user_profiles_read_and_avatars_size_to_the_pixels_drawn() {
        let body = r#"{"data":[{"id":"141981764","login":"twitchdev","display_name":"TwitchDev","type":"","broadcaster_type":"partner",
            "description":"d","profile_image_url":"https://static-cdn.jtvnw.net/jtv_user_pictures/8a6381c7-d0c0-4576-b179-38bd5ce1d6af-profile_image-300x300.png",
            "offline_image_url":"","view_count":5980557,"created_at":"2016-12-14T20:32:28Z"},{"id":"2","login":"bare"}]}"#;
        let call = Call::Users { access_token: "a".into(), logins: vec!["twitchdev".into(), "bare".into()] };
        let Ok(Answer::Users(users)) = read(&call, 200, body) else { panic!("unread") };
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].login, "twitchdev");
        assert_eq!(users[1].profile_image_url, "", "a profile without an image reads as empty");
        assert!(matches!(read(&call, 200, r#"{"error":"x"}"#), Err(CallError::Unavailable(_))));
        assert_eq!(read(&call, 401, ""), Err(CallError::Unauthorized));
        let url = &users[0].profile_image_url;
        let head = "https://static-cdn.jtvnw.net/jtv_user_pictures/8a6381c7-d0c0-4576-b179-38bd5ce1d6af-profile_image";
        assert_eq!(avatar_sized(url, 40.0), format!("{head}-70x70.png"));
        assert_eq!(avatar_sized(url, 70.0), format!("{head}-70x70.png"));
        assert_eq!(avatar_sized(url, 80.0), format!("{head}-150x150.png"));
        assert_eq!(avatar_sized(url, 151.0), format!("{head}-300x300.png"));
        assert_eq!(avatar_sized(url, 900.0), format!("{head}-300x300.png"));
        assert_eq!(avatar_sized("https://static-cdn.jtvnw.net/x.png", 40.0), "https://static-cdn.jtvnw.net/x.png");
    }

    /// Canned Helix answers by path; the GETs asked, in order.
    struct Canned {
        answers: Vec<(&'static str, u16, &'static str)>,
        asked: Vec<Get>,
    }

    impl Canned {
        fn new(answers: Vec<(&'static str, u16, &'static str)>) -> Self {
            Self { answers, asked: Vec::new() }
        }

        fn run(&mut self, call: &Call) -> Outcome {
            let answers = self.answers.clone();
            let asked = &mut self.asked;
            run(call, &mut |g| {
                asked.push(g.clone());
                let (_, st, body) = answers.iter().find(|(p, ..)| *p == g.path()).unwrap_or_else(|| panic!("nothing canned for {}", g.path()));
                Ok((*st, (*body).to_owned()))
            })
            .expect("a page call")
        }
    }

    const TOP_GAMES: &str = r#"{"data":[{"id":"509658","name":"Just Chatting","box_art_url":"https://static-cdn.jtvnw.net/ttv-boxart/509658-{width}x{height}.jpg","igdb_id":""},
        {"id":"32982","name":"Grand Theft Auto V","box_art_url":"https://static-cdn.jtvnw.net/ttv-boxart/32982_IGDB-{width}x{height}.jpg","igdb_id":"1020"}],
        "pagination":{"cursor":"eyJzIjoyMH0"}}"#;
    const STREAMS: &str = r#"{"data":[{"id":"4","user_id":"98","user_login":"lirik","user_name":"LIRIK","game_id":"509658","game_name":"Just Chatting","type":"live",
        "title":"hi","viewer_count":5100,"started_at":"2026-11-29T01:00:00Z","language":"en","thumbnail_url":"https://static-cdn.jtvnw.net/previews-ttv/live_user_lirik-{width}x{height}.jpg","tags":[],"is_mature":false}],
        "pagination":{"cursor":"c2"}}"#;

    #[test]
    fn top_games_read_as_categories_with_sized_box_art_and_a_cursor() {
        let mut c = Canned::new(vec![("games/top", 200, TOP_GAMES)]);
        let Ok(Answer::Categories { categories, cursor }) = c.run(&Call::TopGames { access_token: "t".into(), cursor: Some("prev".into()) }) else { panic!("unread") };
        assert_eq!(cursor.as_deref(), Some("eyJzIjoyMH0"));
        assert_eq!(categories[0].name, "Just Chatting");
        assert_eq!(categories[0].art(285, 380), "https://static-cdn.jtvnw.net/ttv-boxart/509658-285x380.jpg");
        assert_eq!(c.asked, [Get::TopGames { first: GAMES_PAGE, cursor: Some("prev".into()) }]);
        assert_eq!(c.asked[0].query(), [("first", "60".to_owned()), ("after", "prev".to_owned())]);
        // Search gives fixed-size art; it's resized, and a category without art gets Twitch's by id.
        assert_eq!(box_art("33214", "https://static-cdn.jtvnw.net/ttv-boxart/33214-52x72.jpg", 90, 120), "https://static-cdn.jtvnw.net/ttv-boxart/33214-90x120.jpg");
        assert_eq!(box_art("7", "", 90, 120), "https://static-cdn.jtvnw.net/ttv-boxart/7-90x120.jpg");
    }

    #[test]
    fn streams_filter_by_category_and_language() {
        let mut c = Canned::new(vec![("streams", 200, STREAMS)]);
        let call = Call::Streams { access_token: "t".into(), game_id: Some("509658".into()), language: Some("en".into()), cursor: None };
        let Ok(Answer::Streams { streams, cursor }) = c.run(&call) else { panic!("unread") };
        assert_eq!((streams[0].user_id.as_str(), streams[0].language.as_str(), cursor.as_deref()), ("98", "en", Some("c2")));
        assert_eq!(c.asked[0].query(), [("game_id", "509658".to_owned()), ("language", "en".to_owned()), ("first", "40".to_owned())]);
        assert!(c.run(&Call::Streams { access_token: "t".into(), game_id: None, language: None, cursor: None }).is_ok());
        assert_eq!(c.asked[1].query(), [("first", "40".to_owned())], "all of Twitch, all languages");
    }

    #[test]
    fn followed_channels_include_offline_ones_and_get_live_state_from_one_streams_batch() {
        let followed = r#"{"total":3,"data":[{"broadcaster_id":"98","broadcaster_login":"lirik","broadcaster_name":"LIRIK","followed_at":"2022-05-24T22:22:08Z"},
            {"broadcaster_id":"11","broadcaster_login":"quiet","broadcaster_name":"","followed_at":"2021-01-01T00:00:00Z"}],"pagination":{"cursor":"next"}}"#;
        let mut c = Canned::new(vec![("channels/followed", 200, followed), ("streams", 200, STREAMS)]);
        let Ok(Answer::Channels { channels, cursor }) = c.run(&Call::FollowedChannels { access_token: "t".into(), user_id: "1".into(), cursor: None }) else { panic!("unread") };
        assert_eq!(cursor.as_deref(), Some("next"));
        assert_eq!(channels[0].live, Some(OnAir { title: "hi".into(), game: "Just Chatting".into(), viewers: Some(5100) }));
        assert_eq!((channels[1].name.as_str(), channels[1].live.as_ref()), ("quiet", None), "offline, named by login when Twitch gives no name");
        assert_eq!(c.asked[1], Get::Streams { game_id: None, language: None, user_ids: vec!["98".into(), "11".into()], first: 100, cursor: None });
        let none = r#"{"total":0,"data":[],"pagination":{}}"#;
        let mut c = Canned::new(vec![("channels/followed", 200, none)]);
        assert_eq!(c.run(&Call::FollowedChannels { access_token: "t".into(), user_id: "1".into(), cursor: None }), Ok(Answer::Channels { channels: vec![], cursor: None }));
        assert_eq!(c.asked.len(), 1, "no streams call for an empty page");
    }

    #[test]
    fn search_reads_channels_with_their_images_and_categories_on_the_first_page_only() {
        let channels = r#"{"data":[{"broadcaster_language":"en","broadcaster_login":"loserfruit","display_name":"Loserfruit","game_id":"498000","game_name":"House Flipper",
            "id":"41245072","is_live":true,"tags":[],"thumbnail_url":"https://static-cdn.jtvnw.net/jtv_user_pictures/fd17325a-profile_image-300x300.png","title":"loserfruit","started_at":"2026-11-29T01:00:00Z"},
            {"broadcaster_login":"offline_one","display_name":"Offline_One","id":"5","is_live":false,"thumbnail_url":"","title":"old","game_name":"","started_at":""}],"pagination":{"cursor":"s2"}}"#;
        let categories = r#"{"data":[{"id":"33214","name":"Fortnite","box_art_url":"https://static-cdn.jtvnw.net/ttv-boxart/33214-52x72.jpg"}],"pagination":{}}"#;
        let mut c = Canned::new(vec![("search/channels", 200, channels), ("search/categories", 200, categories)]);
        let call = |cursor: Option<&str>| Call::Search { access_token: "t".into(), query: "fort nite".into(), cursor: cursor.map(str::to_owned), channels: 40, categories: 24 };
        let Ok(Answer::Search { channels, categories, cursor }) = c.run(&call(None)) else { panic!("unread") };
        assert_eq!(cursor.as_deref(), Some("s2"));
        assert_eq!(channels[0].avatar.as_deref(), Some("https://static-cdn.jtvnw.net/jtv_user_pictures/fd17325a-profile_image-300x300.png"));
        assert_eq!(channels[0].live.as_ref().map(|l| (l.game.as_str(), l.viewers)), Some(("House Flipper", None)), "search doesn't count viewers");
        assert_eq!((channels[1].live.as_ref(), channels[1].avatar.as_ref()), (None, None));
        assert_eq!(categories[0].name, "Fortnite");
        assert_eq!(c.asked[0].query()[0], ("query", "fort nite".to_owned()));
        let Ok(Answer::Search { categories, .. }) = c.run(&call(Some("s2"))) else { panic!("unread") };
        assert!(categories.is_empty());
        assert_eq!(c.asked.len(), 3, "a later page asks for channels alone");
        let mut empty = Canned::new(vec![("search/channels", 200, r#"{"data":[],"pagination":{"cursor":"x"}}"#), ("search/categories", 200, r#"{"data":[]}"#)]);
        assert!(matches!(empty.run(&call(None)), Ok(Answer::Search { cursor: None, .. })), "an empty page ends the search even with a cursor");
    }

    #[test]
    fn a_channel_page_reads_profile_followers_stream_and_relations() {
        let users = r#"{"data":[{"id":"98","login":"lirik","display_name":"LIRIK","type":"","broadcaster_type":"partner","description":"hi",
            "profile_image_url":"https://static-cdn.jtvnw.net/jtv_user_pictures/x-profile_image-300x300.png","offline_image_url":"https://static-cdn.jtvnw.net/jtv_user_pictures/y-channel_offline_image-1920x1080.png","created_at":"2009-01-01T00:00:00Z"}]}"#;
        let channel = r#"{"data":[{"broadcaster_id":"98","broadcaster_login":"lirik","game_id":"509658","game_name":"Just Chatting","title":"hi","broadcaster_language":"en"}]}"#;
        let followers = r#"{"total":2810000,"data":[{"user_id":"1","user_name":"a","user_login":"a","followed_at":"2026-01-01T00:00:00Z"}],"pagination":{"cursor":"z"}}"#;
        let follows = r#"{"total":1,"data":[{"broadcaster_id":"98","broadcaster_login":"lirik","broadcaster_name":"LIRIK","followed_at":"2022-05-24T22:22:08Z"}],"pagination":{}}"#;
        let sub = r#"{"data":[{"broadcaster_id":"98","broadcaster_name":"LIRIK","broadcaster_login":"lirik","is_gift":true,"tier":"1000"}]}"#;
        let mut c = Canned::new(vec![
            ("users", 200, users),
            ("streams", 200, STREAMS),
            ("channels", 200, channel),
            ("channels/followers", 200, followers),
            ("channels/followed", 200, follows),
            ("subscriptions/user", 200, sub),
        ]);
        let call = |subscriptions| Call::Channel { access_token: "t".into(), viewer_id: "1".into(), login: "lirik".into(), subscriptions };
        let Ok(Answer::Channel(p)) = c.run(&call(true)) else { panic!("unread") };
        assert_eq!((p.name(), p.followers, p.game.as_str()), ("LIRIK", Some(2_810_000), "Just Chatting"));
        assert!(p.user.offline_image_url.ends_with("1920x1080.png"));
        assert_eq!(p.live.as_ref().map(|l| l.viewer_count), Some(5100));
        assert_eq!(p.following, Relation::Yes("2022-05-24T22:22:08Z".into()));
        assert_eq!(p.subscription, Relation::Yes("Tier 1 · gift".into()));
        assert!(c.asked.contains(&Get::FollowedChannels { user_id: "1".into(), broadcaster_id: Some("98".into()), cursor: None }));
        // Without the subscriptions scope it isn't asked.
        let before = c.asked.len();
        let Ok(Answer::Channel(p)) = c.run(&call(false)) else { panic!("unread") };
        assert_eq!(p.subscription, Relation::Unknown);
        assert!(!c.asked[before..].iter().any(|g| matches!(g, Get::Subscription { .. })));
        // Not subscribed is a 404; a token without the scope (401 there) can't say, and never refreshes.
        assert_eq!(subscription(Ok((404, r#"{"error":"Not Found","status":404,"message":"lirik has no subscription"}"#.into()))), Relation::No);
        assert_eq!(subscription(Ok((401, String::new()))), Relation::Unknown);
        // No such channel.
        let mut missing = Canned::new(vec![("users", 200, r#"{"data":[]}"#)]);
        assert!(matches!(missing.run(&call(false)), Err(CallError::Refused(m)) if m.contains("lirik")));
        // Optional parts fail soft; an expired token fails the page so it refreshes.
        let mut soft = Canned::new(vec![("users", 200, users), ("streams", 200, STREAMS), ("channels", 500, ""), ("channels/followers", 200, followers), ("channels/followed", 503, "")]);
        let Ok(Answer::Channel(p)) = soft.run(&call(false)) else { panic!("unread") };
        assert_eq!((p.title.as_str(), &p.following), ("", &Relation::Unknown));
        let mut expired = Canned::new(vec![("users", 200, users), ("streams", 401, "")]);
        assert_eq!(expired.run(&call(false)), Err(CallError::Unauthorized));
    }

    #[test]
    fn helix_lists_read_status_and_total() {
        assert_eq!(list::<Category>(401, "", "x").err(), Some(CallError::Unauthorized));
        assert!(matches!(list::<Category>(400, r#"{"message":"bad"}"#, "x"), Err(CallError::Refused(m)) if m.contains("bad")));
        assert!(matches!(list::<Category>(503, "", "x"), Err(CallError::Unavailable(_))));
        assert!(matches!(list::<Category>(200, r#"{"nodata":1}"#, "x"), Err(CallError::Unavailable(_))));
        let l = list::<Value>(200, r#"{"total":5,"data":[],"pagination":{"cursor":""}}"#, "x").expect("a list");
        assert_eq!((l.total, l.cursor), (Some(5), None), "an empty cursor is the end");
    }

    #[test]
    fn viewer_counts_read_like_twitchs() {
        assert_eq!(compact(999), "999");
        assert_eq!(compact(1_000), "1K");
        assert_eq!(compact(45_210), "45.2K");
        assert_eq!(compact(2_310_000), "2.3M");
    }
}
