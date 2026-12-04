//! The worker's JSON-lines protocol (`sidecars/youtube-worker/src/worker-protocol.ts`), as typed Rust values.
//! Session cookies cross this boundary only on the worker's private pipe: never log them.

use browser_signin::{CookieKeyField, Site};
use media_core::Video;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};

/// The HTTPS hosts YouTube's images come from (the URLs come from YouTube's pages via the worker).
pub const IMAGE_HOSTS: &[&str] = &["https://i.ytimg.com/", "https://i9.ytimg.com/", "https://yt3.ggpht.com/", "https://yt3.googleusercontent.com/"];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Playlist {
    pub playlist_id: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub metadata: String,
}

/// The order of a channel's uploads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelSort {
    #[default]
    Newest,
    Oldest,
    Popular,
}

impl ChannelSort {
    /// YouTube's chip order.
    pub const ALL: [ChannelSort; 3] = [ChannelSort::Newest, ChannelSort::Popular, ChannelSort::Oldest];

    pub fn label(self) -> &'static str {
        match self {
            ChannelSort::Newest => "Latest",
            ChannelSort::Popular => "Popular",
            ChannelSort::Oldest => "Oldest",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            ChannelSort::Newest => "newest",
            ChannelSort::Oldest => "oldest",
            ChannelSort::Popular => "popular",
        }
    }
}

/// A channel page's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelTab {
    #[default]
    Videos,
    Shorts,
    Live,
    Playlists,
}

impl ChannelTab {
    pub fn label(self) -> &'static str {
        match self {
            ChannelTab::Videos => "Videos",
            ChannelTab::Shorts => "Shorts",
            ChannelTab::Live => "Live",
            ChannelTab::Playlists => "Playlists",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            ChannelTab::Videos => "videos",
            ChannelTab::Shorts => "shorts",
            ChannelTab::Live => "live",
            ChannelTab::Playlists => "playlists",
        }
    }

    /// Whether its uploads can be sorted (Shorts and Playlists can't, here).
    pub fn sortable(self) -> bool {
        matches!(self, ChannelTab::Videos | ChannelTab::Live)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Sorting {
    pub selected: ChannelSort,
    pub options: Vec<ChannelSort>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ChannelInfo {
    pub channel_id: String,
    pub title: String,
    pub handle: String,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub subscribers: String,
    pub video_count: String,
    pub description: String,
    pub tabs: Vec<ChannelTab>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct VideoDetails {
    pub video_id: String,
    pub channel_id: Option<String>,
    pub channel_name: String,
    pub channel_avatar: Option<String>,
    pub subscribers: String,
    pub views: String,
    pub published: String,
    pub likes: Option<u64>,
    pub description: String,
}

/// The replies this app asks for; a reply of another kind fails to parse and surfaces as a
/// worker error.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerResult {
    Status {
        account: String,
        account_name: Option<String>,
        /// `@handle`, empty when the account has no channel.
        #[serde(default)]
        account_handle: String,
        /// The account photo, on YouTube's image hosts.
        #[serde(default)]
        account_avatar: Option<String>,
    },
    VideoPage {
        continuation: Option<String>,
        videos: Vec<Video>,
        #[serde(default)]
        sorting: Option<Sorting>,
    },
    PlaylistPage {
        continuation: Option<String>,
        playlists: Vec<Playlist>,
    },
    ChannelInfo(ChannelInfo),
    VideoDetails(VideoDetails),
    /// Secret: a browser profile's session for the site asked (YouTube's cookie header, or
    /// Twitch's `auth-token` cookie), once signed in.
    BrowserSession {
        cookie: Option<String>,
    },
    /// YouTube's autocomplete for `query`, in its order.
    SearchSuggestions {
        query: String,
        suggestions: Vec<String>,
    },
    /// Said before a browser import's reply (same id, the reply still to come): it's waiting on
    /// the keyring's unlock prompt.
    KeyringPrompt,
    /// A [`Request::Cancel`]'s answer; the cancelled import replied `cancelled` first.
    Cancelled,
}

#[derive(Clone, Debug, Deserialize)]
pub struct WorkerError {
    pub code: String,
    pub message: String,
}

/// Secret: a renewed cookie header the worker saw YouTube set. Vault only.
#[derive(Deserialize)]
pub struct SessionUpdate {
    pub cookie: String,
}

#[derive(Deserialize)]
pub struct Envelope {
    pub id: Option<String>,
    pub ok: bool,
    pub result: Option<WorkerResult>,
    pub error: Option<WorkerError>,
    pub session_update: Option<SessionUpdate>,
}

/// Account feeds the worker serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Home,
    Subscriptions,
    Shorts,
    History,
    WatchLater,
    Liked,
}

impl Section {
    fn wire(self) -> &'static str {
        match self {
            Section::Home => "home",
            Section::Subscriptions => "subscriptions",
            Section::Shorts => "shorts",
            Section::History => "history",
            Section::WatchLater => "watch_later",
            Section::Liked => "liked",
        }
    }
}

/// A request to the worker. Deliberately no `Debug`: some carry a session cookie or a cookie key,
/// so only [`Request::method`] may be logged or put in an error.
pub enum Request<'a> {
    Connect { cookie: &'a str },
    Search { query: &'a str },
    Section(Section),
    NextPage { cursor: &'a str },
    /// Has the throwaway sign-in window (its `--user-data-dir`) signed in to `site`?
    /// `cookie_key`: its key, where the app reads it (Windows).
    BrowserSession { profile_dir: &'a str, site: Site, cookie_key: Option<&'a CookieKeyField> },
    /// Reads `site`'s session from a browser profile the person picked, once. `cookie_key`: a
    /// Chromium profile's key, where the app reads it (Windows).
    BrowserImport { profile: &'a browser_signin::Profile, site: Site, cookie_key: Option<&'a CookieKeyField> },
    Disconnect,
    Channel { channel_id: &'a str, tab: ChannelTab, sort: ChannelSort },
    ChannelInfo { channel_id: &'a str },
    Playlist { playlist_id: &'a str },
    VideoDetails { video_id: &'a str },
    SearchSuggestions { query: &'a str },
    /// Stops the browser import `request` (and its keyring prompt's wait) if it's still running.
    Cancel { request: u64 },
}

impl Request<'_> {
    pub fn to_json(&self, id: u64) -> Value {
        let id = id.to_string();
        match self {
            Request::Connect { cookie } => json!({
                "id": id, "method": "connect", "cookie": cookie, "history_sync": false, "account_index": 0,
            }),
            Request::Search { query } => json!({
                "id": id, "method": "search", "query": query,
                "filters": { "type": "video", "upload_date": "all", "duration": "all",
                    "prioritize": "relevance", "features": [] },
            }),
            Request::Section(section) => json!({ "id": id, "method": "section", "section": section.wire() }),
            Request::NextPage { cursor } => json!({ "id": id, "method": "next_page", "cursor": cursor }),
            Request::BrowserSession { profile_dir, site, cookie_key } => with_cookie_key(
                json!({ "id": id, "method": "browser_session", "profile_dir": profile_dir, "site": site.wire() }),
                *cookie_key,
            ),
            Request::BrowserImport { profile, site, cookie_key } => with_cookie_key(
                json!({
                    "id": id, "method": "browser_import", "engine": profile.engine.wire(),
                    "profile_dir": profile.dir.to_string_lossy(), "keyring": profile.keyring, "site": site.wire(),
                }),
                *cookie_key,
            ),
            Request::Disconnect => json!({ "id": id, "method": "disconnect" }),
            Request::Channel { channel_id, tab, sort } => json!({
                "id": id, "method": "channel", "channel_id": channel_id, "tab": tab.wire(), "sort": sort.wire(),
            }),
            Request::ChannelInfo { channel_id } => json!({ "id": id, "method": "channel_info", "channel_id": channel_id }),
            Request::Playlist { playlist_id } => json!({ "id": id, "method": "playlist", "playlist_id": playlist_id }),
            Request::VideoDetails { video_id } => json!({ "id": id, "method": "video_details", "video_id": video_id }),
            Request::SearchSuggestions { query } => json!({ "id": id, "method": "search_suggestions", "query": query }),
            Request::Cancel { request } => json!({ "id": id, "method": "cancel", "request": request.to_string() }),
        }
    }

    /// The line the worker reads: JSON and a newline, cleared when dropped (it can carry a
    /// session cookie or a cookie key). Written once at its final size, and the key's hex is
    /// cleared from the JSON value it came from. `Err` names the method only.
    pub fn to_line(&self, id: u64) -> Result<Zeroizing<Vec<u8>>, String> {
        let unencodable = || format!("Couldn't encode the {} request for the YouTube worker. Nothing was sent; try again.", self.method());
        let mut json = self.to_json(id);
        let mut size = Count(0);
        serde_json::to_writer(&mut size, &json).map_err(|_| unencodable())?;
        let mut line = Zeroizing::new(Vec::with_capacity(size.0 + 1));
        let written = serde_json::to_writer(&mut *line, &json);
        if let Some(Value::String(hex)) = json.pointer_mut("/cookie_key/key") {
            hex.zeroize();
        }
        written.map_err(|_| unencodable())?;
        line.push(b'\n');
        Ok(line)
    }

    /// For diagnostics: the method, never the arguments (a connect carries a secret).
    pub fn method(&self) -> &'static str {
        match self {
            Request::Connect { .. } => "connect",
            Request::Search { .. } => "search",
            Request::Section(_) => "section",
            Request::NextPage { .. } => "next_page",
            Request::BrowserSession { .. } => "browser_session",
            Request::BrowserImport { .. } => "browser_import",
            Request::Disconnect => "disconnect",
            Request::Channel { .. } => "channel",
            Request::ChannelInfo { .. } => "channel_info",
            Request::Playlist { .. } => "playlist",
            Request::VideoDetails { .. } => "video_details",
            Request::SearchSuggestions { .. } => "search_suggestions",
            Request::Cancel { .. } => "cancel",
        }
    }
}

/// Adds the cookie key the app read (Windows). Secret: the request goes only down the worker's
/// private pipe, as [`Request::to_line`] writes it.
fn with_cookie_key(mut request: Value, key: Option<&CookieKeyField>) -> Value {
    if let (Some(fields), Some(key)) = (request.as_object_mut(), key) {
        fields.insert("cookie_key".to_owned(), key.to_json());
    }
    request
}

/// Counts what a serializer writes, so the line it's written into is allocated once at its size.
struct Count(usize);

impl std::io::Write for Count {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_video_page_and_ignores_fields_it_does_not_use() {
        let line = r#"{"id":"3","ok":true,"result":{"kind":"video_page","feed_id":"2","page":0,"continuation":"2.1",
            "sorting":{"selected":"newest","options":[]},
            "videos":[{"video_id":"abcdefghijk","title":"T","author":"A","duration":"1:02","thumbnail_url":null,"metadata":"1 view"}]}}"#;
        let env: Envelope = serde_json::from_str(line).unwrap();
        assert_eq!(env.id.as_deref(), Some("3"));
        match env.result {
            Some(WorkerResult::VideoPage { continuation, videos, sorting }) => {
                assert_eq!(continuation.as_deref(), Some("2.1"));
                assert_eq!(sorting.map(|s| s.selected), Some(ChannelSort::Newest));
                assert_eq!(videos[0].channel_id, None, "absent channel ids read as none");
                assert_eq!(videos[0].channel_avatar, None, "and absent avatars");
                assert_eq!(videos[0].video_id, "abcdefghijk");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_channel_info_details_and_playlist_pages() {
        let info: Envelope = serde_json::from_str(r#"{"id":"1","ok":true,"result":{"kind":"channel_info","channel_id":"UCzgA9CBrIXPtkB2yNTTiy1w",
            "title":"Level 2 Jeff","handle":"@Level2Jeff","avatar_url":null,"banner_url":"https://yt3.googleusercontent.com/b",
            "subscribers":"177K subscribers","video_count":"137 videos","description":"d","tabs":["videos","shorts","playlists"]}}"#).unwrap();
        assert!(matches!(info.result, Some(WorkerResult::ChannelInfo(ref c)) if c.tabs == [ChannelTab::Videos, ChannelTab::Shorts, ChannelTab::Playlists]));
        let page: Envelope = serde_json::from_str(r#"{"id":"2","ok":true,"result":{"kind":"video_page","feed_id":"3","page":0,"continuation":null,
            "sorting":{"selected":"popular","options":["newest","oldest","popular"]},"videos":[]}}"#).unwrap();
        assert!(matches!(page.result, Some(WorkerResult::VideoPage { sorting: Some(ref s), .. }) if s.selected == ChannelSort::Popular));
        let details: Envelope = serde_json::from_str(r#"{"id":"3","ok":true,"result":{"kind":"video_details","video_id":"2wUJ-x8vR0s",
            "channel_id":"UCzgA9CBrIXPtkB2yNTTiy1w","channel_name":"Level 2 Jeff","channel_avatar":null,"subscribers":"177K subscribers",
            "views":"729,832 views","published":"2 weeks ago","likes":7150,"description":""}}"#).unwrap();
        assert!(matches!(details.result, Some(WorkerResult::VideoDetails(ref d)) if d.likes == Some(7150)));
        let req = Request::Channel { channel_id: "UCx", tab: ChannelTab::Live, sort: ChannelSort::Popular }.to_json(4);
        assert_eq!((req["tab"].as_str(), req["sort"].as_str()), (Some("live"), Some("popular")));
    }

    #[test]
    fn parses_connected_status_and_errors() {
        let ok: Envelope = serde_json::from_str(
            r#"{"id":"1","ok":true,"result":{"kind":"status","account":"connected","account_name":"Kev","history_sync":false}}"#,
        ).unwrap();
        assert!(matches!(ok.result, Some(WorkerResult::Status { ref account, ref account_handle, account_avatar: None, .. })
            if account == "connected" && account_handle.is_empty()), "an older worker's status still reads");
        let full: Envelope = serde_json::from_str(
            r#"{"id":"1","ok":true,"result":{"kind":"status","account":"connected","account_name":"Kev","account_handle":"@kev",
                "account_avatar":"https://yt3.ggpht.com/a=s120","history_sync":false}}"#,
        ).unwrap();
        assert!(matches!(full.result, Some(WorkerResult::Status { ref account_handle, account_avatar: Some(ref a), .. })
            if account_handle == "@kev" && a == "https://yt3.ggpht.com/a=s120"));
        let err: Envelope = serde_json::from_str(
            r#"{"id":null,"ok":false,"error":{"code":"invalid_request","message":"bad"}}"#,
        ).unwrap();
        assert!(!err.ok);
        assert_eq!(err.error.unwrap().code, "invalid_request");
    }

    #[test]
    fn connect_request_carries_the_cookie_only_in_its_body() {
        let r = Request::Connect { cookie: "SAPISID=x" };
        assert_eq!(r.method(), "connect");
        assert_eq!(r.to_json(7)["cookie"], "SAPISID=x");
        assert_eq!(r.to_json(7)["id"], "7");
    }

    #[test]
    fn a_browser_import_names_the_profile_its_engine_keyring_and_site() {
        let mut profile = browser_signin::Profile::sample("Helium", "Default", browser_signin::Engine::Chromium, false);
        profile.dir = "/home/u/.config/net.imput.helium/Default".into();
        profile.keyring = &["chromium", "helium"];
        let j = Request::BrowserImport { profile: &profile, site: Site::Twitch, cookie_key: None }.to_json(3);
        assert_eq!(
            j,
            json!({ "id": "3", "method": "browser_import", "engine": "chromium",
                "profile_dir": "/home/u/.config/net.imput.helium/Default", "keyring": ["chromium", "helium"], "site": "twitch" })
        );
        let w = Request::BrowserSession { profile_dir: "/run/p", site: Site::YouTube, cookie_key: None }.to_json(4);
        assert_eq!(w["site"], "youtube");
    }

    /// A key the app read is sent as given; without one there's no field, on Windows too: the
    /// request never looks at the profile itself.
    #[test]
    fn a_browser_read_carries_only_the_key_it_was_given() {
        let bare = Request::BrowserSession { profile_dir: "/run/p", site: Site::YouTube, cookie_key: None }.to_json(1);
        assert_eq!(bare.get("cookie_key"), None);
        let why = CookieKeyField::Unavailable(browser_signin::CookieKeyError::NoLocalState);
        let told = Request::BrowserSession { profile_dir: "/run/p", site: Site::YouTube, cookie_key: Some(&why) }.to_json(2);
        assert_eq!(told["cookie_key"], json!({ "kind": "unavailable", "reason": "no_local_state" }));
    }

    #[test]
    fn a_line_with_a_key_is_the_json_and_a_newline() {
        let key = CookieKeyField::Key(std::sync::Arc::new(browser_signin::CookieKey::from([0x5a; 32])));
        let profile = browser_signin::Profile::sample("Edge", "Default", browser_signin::Engine::Chromium, false);
        let request = Request::BrowserImport { profile: &profile, site: Site::YouTube, cookie_key: Some(&key) };
        let line = request.to_line(6).unwrap();
        assert_eq!(line.last(), Some(&b'\n'));
        assert_eq!(line.capacity(), line.len(), "allocated once at its size");
        let sent: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(sent, request.to_json(6));
        assert_eq!(sent["cookie_key"]["key"], "5a".repeat(32));
    }

    #[test]
    fn cancels_an_import_and_reads_its_keyring_wait_and_the_cancel_s_answer() {
        assert_eq!(Request::Cancel { request: 3 }.to_json(5), json!({ "id": "5", "method": "cancel", "request": "3" }));
        let wait: Envelope = serde_json::from_str(r#"{"id":"3","ok":true,"result":{"kind":"keyring_prompt"}}"#).unwrap();
        assert!(matches!(wait.result, Some(WorkerResult::KeyringPrompt)));
        let done: Envelope = serde_json::from_str(r#"{"id":"5","ok":true,"result":{"kind":"cancelled","request":"3","running":true}}"#).unwrap();
        assert!(matches!(done.result, Some(WorkerResult::Cancelled)));
    }

    #[test]
    fn the_shorts_section_asks_for_shorts() {
        assert_eq!(Request::Section(Section::Shorts).to_json(1)["section"], "shorts");
    }

    #[test]
    fn asks_for_and_parses_search_suggestions() {
        let req = Request::SearchSuggestions { query: "lofi" }.to_json(9);
        assert_eq!((req["method"].as_str(), req["query"].as_str()), (Some("search_suggestions"), Some("lofi")));
        let env: Envelope = serde_json::from_str(
            r#"{"id":"9","ok":true,"result":{"kind":"search_suggestions","query":"lofi","suggestions":["lofi girl","lofi café"]}}"#,
        )
        .unwrap();
        assert!(matches!(env.result, Some(WorkerResult::SearchSuggestions { ref query, ref suggestions })
            if query == "lofi" && suggestions == &["lofi girl", "lofi café"]));
    }
}
