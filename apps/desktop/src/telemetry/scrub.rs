//! What a crash or error report must never carry, removed before it leaves (`telemetry`'s
//! `before_send`, `before_breadcrumb` and `before_send_log`): credential and session-cookie
//! values, stream-URL queries, `edl://` URLs, emails, handles, the signed-in accounts' names and
//! home-folder paths. The worker's `sentry-scrub.ts` applies the same rules in the same order.
//!
//! Reports are scrubbed as JSON, every string value and every key, so a field Sentry adds later is
//! covered too; a report that can't be scrubbed is dropped, never sent as it was.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

const FILTERED: &str = "[Filtered]";

/// Headers whose whole value is a credential: it runs to the end of the line.
const HEADERS: &[&str] = &["cookie", "set-cookie", "authorization", "proxy-authorization"];

/// Keys whose value is a secret, in any case.
const SECRETS: &[&str] = &[
    "auth-token",
    "auth_token",
    "authtoken",
    "access_token",
    "access-token",
    "accesstoken",
    "refresh_token",
    "refresh-token",
    "refreshtoken",
    "id_token",
    "oauth_token",
    "token",
    "client_secret",
    "secret",
    "password",
    "passwd",
    "cookies",
    "sig",
    "signature",
    "persistent",
    "twilight-user",
];

/// Session cookies, as written (cookie names are case-sensitive).
const COOKIES: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "SIDCC",
    "LOGIN_INFO",
    "VISITOR_INFO1_LIVE",
    "VISITOR_PRIVACY_METADATA",
    "YSC",
];

/// Credential schemes that precede a token.
const SCHEMES: &[&str] = &["Bearer", "OAuth", "Basic"];

/// Top-level report fields that are ours and must stay as they are.
const KEEP: &[&str] = &["release", "environment", "dist"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Secret {
    /// Its value runs to the end of the line (or its closing quote).
    Header,
    /// Its value runs to the next separator.
    Token,
}

fn secret_key(key: &str) -> Option<Secret> {
    let lower = key.to_ascii_lowercase();
    if HEADERS.contains(&lower.as_str()) {
        return Some(Secret::Header);
    }
    let token = SECRETS.contains(&lower.as_str())
        || lower.ends_with("_token")
        || lower.ends_with("-token")
        || COOKIES.contains(&key)
        || key.starts_with("__Secure-")
        || key.starts_with("__Host-")
        || (key.len() > 3 && key.ends_with("SID"));
    token.then_some(Secret::Token)
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn is_quote(c: char) -> bool {
    c == '"' || c == '\''
}

/// Where a token value ends.
fn ends_token(c: char) -> bool {
    c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\'' | '}' | ']' | ')' | '<' | '>')
}

/// Where a URL ends in prose.
fn ends_url(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`')
}

/// What a report is scrubbed against: the home folder and the accounts signed in.
pub struct Scrub<'a> {
    pub home: Option<&'a str>,
    pub accounts: &'a [String],
}

impl Scrub<'_> {
    /// A report (`Event`, `Breadcrumb`, `Log`), scrubbed; `None` when it can't be.
    pub fn report<T: Serialize + DeserializeOwned>(&self, report: T) -> Option<T> {
        let mut value = serde_json::to_value(report).ok()?;
        if let Value::Object(map) = &mut value {
            // The machine's name: Sentry fills it from the hostname.
            map.remove("server_name");
            map.remove("user");
            for (key, v) in map.iter_mut() {
                if !KEEP.contains(&key.as_str()) {
                    self.value(key, v);
                }
            }
        }
        serde_json::from_value(value).ok()
    }

    /// A JSON value found under `key`.
    fn value(&self, key: &str, v: &mut Value) {
        if !v.is_null() && secret_key(key).is_some() {
            *v = Value::String(FILTERED.into());
            return;
        }
        match v {
            Value::String(s) => *s = self.text(s),
            Value::Array(items) => items.iter_mut().for_each(|i| self.value("", i)),
            Value::Object(map) => {
                let entries = std::mem::take(map);
                for (k, mut v) in entries {
                    self.value(&k, &mut v);
                    map.insert(self.text(&k), v);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    /// One string, every rule applied.
    pub fn text(&self, s: &str) -> String {
        let s = edl(s);
        let s = stream_urls(&s);
        let s = pairs(&s);
        let s = schemes(&s);
        let s = cookie_file(&s);
        let s = emails(&s);
        let s = handles(&s);
        let s = self.names(&s);
        home(&s, self.home)
    }

    fn names(&self, s: &str) -> String {
        let mut out = s.to_owned();
        for name in self.accounts.iter().map(|n| n.trim()).filter(|n| n.chars().count() >= 3) {
            out = out.replace(name, "[account]");
        }
        out
    }
}

/// `edl://…` up to where the URL ends.
fn edl(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find("edl://") {
        out.push_str(&rest[..at]);
        out.push_str("edl://");
        out.push_str(FILTERED);
        let tail = &rest[at + "edl://".len()..];
        rest = &tail[tail.find(ends_url).unwrap_or(tail.len())..];
    }
    out.push_str(rest);
    out
}

/// Stream URLs without their query or fragment.
fn stream_urls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find("://") {
        let scheme_start = rest[..at].rfind(|c: char| !c.is_ascii_alphabetic()).map_or(0, |i| i + 1);
        let url_end = rest[at..].find(ends_url).map_or(rest.len(), |i| at + i);
        out.push_str(&rest[..scheme_start]);
        out.push_str(&stream_url(&rest[scheme_start..url_end]));
        rest = &rest[url_end..];
    }
    out.push_str(rest);
    out
}

fn stream_url(url: &str) -> String {
    let Some((scheme, after)) = url.split_once("://") else { return url.to_owned() };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return url.to_owned();
    }
    let cut = after.find(['?', '#']);
    let before_query = cut.map_or(after, |i| &after[..i]);
    let host = before_query.split(['/', ':']).next().unwrap_or("").to_ascii_lowercase();
    let stream = host.ends_with("googlevideo.com") || host.ends_with("ttvnw.net") || before_query.to_ascii_lowercase().contains(".m3u8");
    match cut {
        Some(i) if stream => format!("{scheme}://{}?{FILTERED}", &after[..i]),
        _ => url.to_owned(),
    }
}

/// `key=value` / `key: value` / `"key": "value"` with a secret key: the value goes.
fn pairs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while let Some(off) = s[i..].find([':', '=']) {
        let sep = i + off;
        i = sep + 1;
        let after = &s[sep + 1..];
        // `::` paths, `://` schemes and `==` aren't pairs.
        if s[..sep].ends_with([':', '=']) || after.starts_with([':', '/', '=']) {
            continue;
        }
        let Some(kind) = key_before(&s[copied..sep]).and_then(secret_key) else { continue };
        let lead = after.len() - after.trim_start_matches([' ', '\t']).len();
        let value = &after[lead..];
        let quote = value.chars().next().filter(|c| is_quote(*c));
        let body = quote.map_or(value, |q| &value[q.len_utf8()..]);
        let len = match (quote, kind) {
            (Some(q), _) => body.find(q).unwrap_or(body.len()),
            (None, Secret::Header) => body.find(['\n', '\r']).unwrap_or(body.len()),
            (None, Secret::Token) => body.find(ends_token).unwrap_or(body.len()),
        };
        if len == 0 || &body[..len] == FILTERED {
            continue;
        }
        let start = sep + 1 + lead + quote.map_or(0, char::len_utf8);
        out.push_str(&s[copied..start]);
        out.push_str(FILTERED);
        copied = start + len;
        i = copied;
    }
    out.push_str(&s[copied..]);
    out
}

/// The key that ends `s` (a closing quote and spaces may follow it).
fn key_before(s: &str) -> Option<&str> {
    let s = s.trim_end_matches([' ', '\t']);
    let s = s.strip_suffix(is_quote).unwrap_or(s);
    let start = s.char_indices().rev().find(|(_, c)| !is_key_char(*c)).map_or(0, |(i, c)| i + c.len_utf8());
    let key = &s[start..];
    (!key.is_empty()).then_some(key)
}

/// `Bearer <token>` and the like.
fn schemes(s: &str) -> String {
    let mut out = s.to_owned();
    for scheme in SCHEMES {
        let mut next = String::with_capacity(out.len());
        let mut rest = out.as_str();
        let pat = format!("{scheme} ");
        while let Some(at) = rest.find(&pat) {
            let boundary = rest[..at].chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric());
            let tail = &rest[at + pat.len()..];
            let len = tail.find(ends_token).unwrap_or(tail.len());
            next.push_str(&rest[..at + pat.len()]);
            if boundary && len > 0 && &tail[..len] != FILTERED {
                next.push_str(FILTERED);
                rest = &tail[len..];
            } else {
                rest = tail;
            }
        }
        next.push_str(rest);
        out = next;
    }
    out
}

/// Netscape cookie-file lines (seven tab-separated fields): the value, last, goes.
fn cookie_file(s: &str) -> String {
    if !s.contains('\t') {
        return s.to_owned();
    }
    let lines: Vec<String> = s
        .split('\n')
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() == 7 { format!("{}\t{FILTERED}", fields[..6].join("\t")) } else { line.to_owned() }
        })
        .collect();
    lines.join("\n")
}

fn is_email_local(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
}

fn is_domain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
}

fn emails(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    for (at, _) in s.match_indices('@') {
        if at < copied {
            continue;
        }
        let local = s[copied..at].rfind(|c: char| !is_email_local(c)).map_or(copied, |i| copied + i + 1);
        let domain_len = s[at + 1..].find(|c: char| !is_domain(c)).unwrap_or(s.len() - at - 1);
        let domain = s[at + 1..at + 1 + domain_len].trim_end_matches(['.', '-']);
        let tld = domain.rsplit('.').next().unwrap_or("");
        if local == at || !domain.contains('.') || tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        out.push_str(&s[copied..local]);
        out.push_str("[email]");
        copied = at + 1 + domain.len();
    }
    out.push_str(&s[copied..]);
    out
}

fn handles(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    for (at, _) in s.match_indices('@') {
        let boundary = s[..at].chars().next_back().is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | ',' | ':' | '/'));
        let len = s[at + 1..].find(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))).unwrap_or(s.len() - at - 1);
        let name = s[at + 1..at + 1 + len].trim_end_matches('.');
        if !boundary || name.chars().count() < 3 {
            continue;
        }
        out.push_str(&s[copied..at + 1]);
        out.push_str("[handle]");
        copied = at + 1 + name.len();
    }
    out.push_str(&s[copied..]);
    out
}

/// Home folders as `~`: this one, and any `/home/<name>` or `/Users/<name>` (a build machine's).
fn home(s: &str, home: Option<&str>) -> String {
    let mut out = match home.map(|h| h.trim_end_matches('/')).filter(|h| h.len() > 1) {
        Some(h) => replace_path(s, h),
        None => s.to_owned(),
    };
    for base in ["/home/", "/Users/"] {
        let mut next = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(at) = rest.find(base) {
            let boundary = rest[..at].chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric());
            let tail = &rest[at + base.len()..];
            let name = tail.find(|c: char| c == '/' || ends_url(c)).unwrap_or(tail.len());
            next.push_str(&rest[..at]);
            if boundary && name > 0 {
                next.push('~');
                rest = &tail[name..];
            } else {
                next.push_str(base);
                rest = tail;
            }
        }
        next.push_str(rest);
        out = next;
    }
    out
}

/// `path` as `~` where a path starts with it.
fn replace_path(s: &str, path: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find(path) {
        let tail = &rest[at + path.len()..];
        out.push_str(&rest[..at]);
        if tail.chars().next().is_none_or(|c| c == '/' || ends_url(c)) {
            out.push('~');
        } else {
            out.push_str(path);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic secrets only.
    fn scrub(s: &str) -> String {
        let accounts = ["Test Person".to_owned(), "testlogin".to_owned()];
        Scrub { home: Some("/home/tester"), accounts: &accounts }.text(s)
    }

    #[test]
    fn credential_headers_lose_their_values() {
        assert_eq!(scrub("Cookie: SID=abc123; HSID=def456\nnext"), "Cookie: [Filtered]\nnext");
        assert_eq!(scrub("authorization: Bearer xyz789"), "authorization: [Filtered]");
        assert_eq!(scrub(r#"{"Cookie":"SAPISID=s3cr3t; a=b","x":1}"#), r#"{"Cookie":"[Filtered]","x":1}"#);
        assert_eq!(scrub("set-cookie=YSC=zzz; Path=/"), "set-cookie=[Filtered]");
        assert_eq!(scrub("sent OAuth fakeoauthtoken1 and Bearer fake.jwt-token2"), "sent OAuth [Filtered] and Bearer [Filtered]");
    }

    #[test]
    fn session_cookies_and_tokens_lose_their_values() {
        assert_eq!(
            scrub("SID=aaa; __Secure-3PSID=bbb; __Secure-1PSIDTS=ccc; PREF=f6=40000000"),
            "SID=[Filtered]; __Secure-3PSID=[Filtered]; __Secure-1PSIDTS=[Filtered]; PREF=f6=40000000"
        );
        assert_eq!(scrub("auth-token=faketwitch; persistent=fake2"), "auth-token=[Filtered]; persistent=[Filtered]");
        assert_eq!(
            scrub(r#"{"access_token":"fakeaccess","refresh_token": "fakerefresh","expires_in":14820}"#),
            r#"{"access_token":"[Filtered]","refresh_token": "[Filtered]","expires_in":14820}"#
        );
        assert_eq!(scrub("x-youtube-identity-token: faketok"), "x-youtube-identity-token: [Filtered]");
        assert_eq!(scrub(".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tfakevalue"), ".youtube.com\tTRUE\t/\tTRUE\t0\tSID\t[Filtered]");
    }

    #[test]
    fn code_paths_and_plain_words_stay() {
        let s = "panicked at ghost_tv::twitch::auth::refresh failed: token expired (tokens: 2) sid http://x.test/a?b=c";
        assert_eq!(scrub(s), s);
        assert_eq!(scrub("a == b; key=value; PREF=x"), "a == b; key=value; PREF=x");
    }

    #[test]
    fn stream_urls_lose_their_query_and_edl_urls_go() {
        assert_eq!(
            scrub("GET https://rr3---sn-abc.googlevideo.com/videoplayback?expire=1&sig=FAKE&ip=1.2.3.4 failed"),
            "GET https://rr3---sn-abc.googlevideo.com/videoplayback?[Filtered] failed"
        );
        assert_eq!(
            scrub("\"https://usher.ttvnw.net/api/channel/hls/somechannel.m3u8?sig=FAKE&token=FAKE#x\""),
            "\"https://usher.ttvnw.net/api/channel/hls/somechannel.m3u8?[Filtered]\""
        );
        assert_eq!(scrub("https://cdn.test/live/index.m3u8?t=FAKE"), "https://cdn.test/live/index.m3u8?[Filtered]");
        assert_eq!(scrub("https://www.youtube.com/watch?v=abc"), "https://www.youtube.com/watch?v=abc");
        assert_eq!(scrub("https://www.youtube.com/watch?v=abc&token=FAKE"), "https://www.youtube.com/watch?v=abc&token=[Filtered]");
        assert_eq!(scrub("loadfile edl://!new_stream;%10%https://x.googlevideo.com/a?b=c failed"), "loadfile edl://[Filtered] failed");
    }

    #[test]
    fn people_and_home_folders_are_anonymous() {
        assert_eq!(scrub("signed in as someone.else+tv@example.com."), "signed in as [email].");
        assert_eq!(scrub("handle @fakehandle, channel youtube.com/@Some.Channel"), "handle @[handle], channel youtube.com/@[handle]");
        assert_eq!(scrub("hello Test Person (testlogin)"), "hello [account] ([account])");
        assert_eq!(scrub("ghost-tv@v0.0.1 x@y"), "ghost-tv@v0.0.1 x@y", "a release and short @s stay");
        assert_eq!(
            scrub("at /home/tester/dev/ghost-tv/apps/desktop/src/app.rs:10 and /home/builder/.cargo/x.rs, /Users/mac/y"),
            "at ~/dev/ghost-tv/apps/desktop/src/app.rs:10 and ~/.cargo/x.rs, ~/y"
        );
        assert_eq!(scrub("/home/testerx/a /home/tester"), "~/a ~");
    }

    #[test]
    fn reports_are_scrubbed_as_json_keys_and_values() {
        let accounts = Vec::new();
        let scrub = Scrub { home: Some("/home/tester"), accounts: &accounts };
        let event = sentry::protocol::Event {
            message: Some("cookie: SID=fakesid".into()),
            server_name: Some("my-laptop".into()),
            release: Some("ghost-tv@0.0.1".into()),
            extra: [("Authorization".to_owned(), "Basic fakebasic".into()), ("path".to_owned(), "/home/tester/.config/ghost-tv".into())]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let Some(out) = scrub.report(event) else { panic!("the event survives scrubbing") };
        assert_eq!(out.message.as_deref(), Some("cookie: [Filtered]"));
        assert_eq!(out.server_name, None);
        assert_eq!(out.release.as_deref(), Some("ghost-tv@0.0.1"));
        assert_eq!(out.extra.get("Authorization"), Some(&Value::String(FILTERED.into())));
        assert_eq!(out.extra.get("path"), Some(&Value::String("~/.config/ghost-tv".into())));
        let crumb = sentry::Breadcrumb { message: Some("GET https://x.googlevideo.com/v?sig=FAKE".into()), ..Default::default() };
        assert_eq!(scrub.report(crumb).and_then(|c| c.message).as_deref(), Some("GET https://x.googlevideo.com/v?[Filtered]"));
    }
}
