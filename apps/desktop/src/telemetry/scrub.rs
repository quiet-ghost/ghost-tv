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

/// Report fields that are dropped, at any depth: the machine's name, and who uses it.
const DROP: &[&str] = &["server_name", "user"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Secret {
    /// Its value runs to the end of the line (or its closing quote).
    Header,
    /// Its value runs to the next separator.
    Token,
}

/// A key's kind of secret; dotted span and log attributes go by their last part (`http.request.header.cookie`).
fn secret_key(dotted: &str) -> Option<Secret> {
    let key = dotted.rsplit('.').next().unwrap_or(dotted);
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
            for (key, v) in std::mem::take(map) {
                if KEEP.contains(&key.as_str()) {
                    map.insert(key, v);
                } else {
                    self.entry(map, key, v);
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
                for (k, v) in std::mem::take(map) {
                    self.entry(map, k, v);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    /// `key: v` into `map`, both scrubbed. Keys that scrub to the same key keep only the value of
    /// the last in key order (the order `map` iterates in); the others are dropped.
    fn entry(&self, map: &mut serde_json::Map<String, Value>, key: String, mut v: Value) {
        if DROP.contains(&key.as_str()) {
            return;
        }
        self.value(&key, &mut v);
        map.insert(self.text(&key), v);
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
        let scheme_start = rest[..at].trim_end_matches(|c: char| c.is_ascii_alphabetic()).len();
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
        // JSON inside a string quotes with `\"`, inside that with `\\\"`, and so on.
        let depth = value.len() - value.trim_start_matches('\\').len();
        let escaped = depth > 0 && value[depth..].starts_with(is_quote);
        let depth = if escaped { depth } else { 0 };
        let value = &value[depth..];
        let quote = value.chars().next().filter(|c| is_quote(*c));
        let body = quote.map_or(value, |q| &value[q.len_utf8()..]);
        let len = match (quote, kind) {
            (Some(q), _) => closing_quote(body, q, depth),
            (None, Secret::Header) => body.find(['\n', '\r']).unwrap_or(body.len()),
            (None, Secret::Token) => body.find(ends_token).unwrap_or(body.len()),
        };
        if len == 0 || &body[..len] == FILTERED {
            continue;
        }
        let start = sep + 1 + lead + depth + quote.map_or(0, char::len_utf8);
        out.push_str(&s[copied..start]);
        out.push_str(FILTERED);
        copied = start + len;
        i = copied;
    }
    out.push_str(&s[copied..]);
    out
}

/// Where a value quoted at `depth` ends: the first `quote` after `r` backslashes with
/// `r % (2 * (depth + 1)) == depth`; the rest escape a quote or end in an escaped backslash.
fn closing_quote(body: &str, quote: char, depth: usize) -> usize {
    let b = body.as_bytes();
    body.match_indices(quote)
        .find(|(at, _)| b[..*at].iter().rev().take_while(|c| **c == b'\\').count() % (2 * (depth + 1)) == depth)
        .map_or(body.len(), |(at, _)| at - depth)
}

/// The key that ends `s` (a closing quote, escaped as in JSON in a string or not, and spaces may
/// follow it).
fn key_before(s: &str) -> Option<&str> {
    let s = s.trim_end_matches([' ', '\t']);
    let s = s.strip_suffix(is_quote).map_or(s, |s| s.trim_end_matches('\\'));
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
        let local = copied + s[copied..at].trim_end_matches(is_email_local).len();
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

/// Home folders as `~`: this one, and any `C:\Users\<name>` (also as `/c/`, `/mnt/c/` or
/// `/cygdrive/c/`), `/home/<name>` or `/Users/<name>` (another user's, or a build machine's).
fn home(s: &str, home: Option<&str>) -> String {
    let own = home.map(|h| h.trim_end_matches(['/', '\\']));
    let out = match own {
        // Windows paths aren't case-sensitive, and come with either slash.
        Some(h) if is_windows_path(h) => {
            let mut out = s.to_owned();
            if h.chars().count() > 3 {
                let back = h.replace('/', "\\");
                for path in [back.replace('\\', "\\\\"), back.clone(), back.replace('\\', "/")] {
                    out = replace_path(&out, &path, true);
                }
            }
            out
        }
        Some(h) if h.len() > 1 => replace_path(s, h, false),
        _ => s.to_owned(),
    };
    posix_homes(&windows_profiles(&out))
}

/// `/home/<name>` and `/Users/<name>` as `~`, where no letter or digit comes before them.
fn posix_homes(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        let base = ["/home/", "/Users/"].into_iter().find(|base| s[i..].starts_with(base));
        // Right after a replaced name counts too: `/home/a/home/b` is two home folders.
        let boundary = i == copied || !b[i - 1].is_ascii_alphanumeric();
        let name = base.filter(|_| boundary).map_or(0, |base| {
            let tail = &s[i + base.len()..];
            tail.find(|c: char| c == '/' || ends_url(c)).unwrap_or(tail.len())
        });
        let Some(base) = base.filter(|_| name > 0) else {
            // Past this byte to the next character.
            i += s[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        out.push_str(&s[copied..i]);
        out.push('~');
        copied = i + base.len() + name;
        i = copied;
    }
    out.push_str(&s[copied..]);
    out
}

/// A drive (`C:`) or network (`\\server`) path.
fn is_windows_path(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || path.starts_with("\\\\")
}

/// `path` as `~` where a path starts with it. `windows` folds ASCII letters only, and also takes
/// `path` followed by punctuation that ends a phrase, unless that turns out to be the start of a
/// longer folder name (another profile's).
fn replace_path(s: &str, path: &str, windows: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut at = 0;
    while at + path.len() <= s.len() {
        let candidate = &s.as_bytes()[at..at + path.len()];
        let found = if windows { candidate.eq_ignore_ascii_case(path.as_bytes()) } else { candidate == path.as_bytes() };
        // A match starts on a character boundary: `path` starts with a whole character and ASCII
        // folding leaves every other byte as it is.
        if !found || path.is_empty() {
            at += 1;
            continue;
        }
        let end = at + path.len();
        out.push_str(&s[copied..at]);
        let ends = if windows { ends_windows_home(&s[end..]) } else { s[end..].chars().next().is_none_or(|c| c == '/' || c == '\\' || ends_url(c)) };
        if ends {
            out.push('~');
        } else {
            out.push_str(&s[at..end]);
        }
        copied = end;
        at = end;
    }
    out.push_str(&s[copied..]);
    out
}

/// Whether a Windows home folder ends where `rest` starts: at a separator or the end, or at a
/// space, quote or punctuation (`.` only before a space or the end) when what follows, up to the
/// next character a name can't have, isn't a longer folder's name (`Sample Viewer\` after
/// `C:\Users\Sample`).
fn ends_windows_home(rest: &str) -> bool {
    let mut chars = rest.chars();
    let next = chars.next();
    let phrase = match next {
        None | Some('/' | '\\') => return true,
        Some('.') => chars.next().is_none_or(char::is_whitespace),
        Some(c) => ends_url(c) || matches!(c, ',' | ';' | ')' | ']' | '}' | ':'),
    };
    phrase && !rest[rest.find(ends_profile_name).unwrap_or(rest.len())..].starts_with(['/', '\\'])
}

/// Where a Windows profile's name ends: a character Windows forbids in a file name. Spaces don't
/// end it, so `C:\Users\Sample Viewer` goes whole, even if that takes some words after it.
fn ends_profile_name(c: char) -> bool {
    c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// Where the name in a Windows profile path starting at `i` starts: `C:\Users\` in any case with
/// either slash, doubled or not (JSON in a message), or `/c/Users/`, `/mnt/c/Users/` and
/// `/cygdrive/c/Users/` (Git Bash, WSL, Cygwin).
fn profile_name_start(s: &str, i: usize) -> Option<usize> {
    let b = s.as_bytes();
    if i > 0 && b[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    let seps = |from: usize, sep: &dyn Fn(u8) -> bool| b.get(from..).map_or(0, |r| r.iter().take_while(|c| sep(**c)).count());
    let any_slash = |c: u8| c == b'\\' || c == b'/';
    let slash = |c: u8| c == b'/';
    let (users, sep): (usize, &dyn Fn(u8) -> bool) = if b[i].is_ascii_alphabetic() && b.get(i + 1) == Some(&b':') {
        // After a `/` only in a `file:` URL: elsewhere that's a URL's path (`https://x.test/a:/users/b`).
        let ends_with = |suffix: &[u8]| i >= suffix.len() && b[i - suffix.len()..i].eq_ignore_ascii_case(suffix);
        if i > 0 && b[i - 1] == b'/' && !(ends_with(b"file://") || ends_with(b"file:///")) {
            return None;
        }
        let n = seps(i + 2, &any_slash);
        if n == 0 {
            return None;
        }
        (i + 2 + n, &any_slash)
    } else if b[i] == b'/' {
        let rest = &s[i + 1..];
        let mount = if rest.starts_with("mnt/") { 4 } else if rest.starts_with("cygdrive/") { 9 } else { 0 };
        let drive = i + 1 + mount;
        if !(b.get(drive).is_some_and(u8::is_ascii_alphabetic) && b.get(drive + 1) == Some(&b'/')) {
            return None;
        }
        (drive + 2, &slash)
    } else {
        return None;
    };
    if !b.get(users..users + 5).is_some_and(|w| w.eq_ignore_ascii_case(b"users")) {
        return None;
    }
    let n = seps(users + 5, sep);
    (n > 0).then_some(users + 5 + n)
}

/// How long the profile name at the start of `s` is. Opened by a quote (`'`, `` ` ``), it ends at
/// that quote's first match followed by a space, punctuation or the end, unless a separator ends
/// what follows (then the quote is part of a folder's name).
fn profile_name_len(s: &str, quote: Option<u8>) -> usize {
    let run = s.find(ends_profile_name).unwrap_or(s.len());
    let Some(q) = quote.filter(|_| !s[run..].starts_with(['/', '\\'])) else { return run };
    let b = s.as_bytes();
    (0..run)
        .find(|&k| b[k] == q && (k + 1 == run || matches!(b[k + 1], b' ' | b',' | b';' | b'.' | b')' | b']' | b'}' | b'!')))
        .unwrap_or(run)
}

/// Windows profile paths (see [`profile_name_start`]) as `~`.
fn windows_profiles(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        // Every byte up to the name is ASCII, so it starts on a character boundary.
        let Some(name) = profile_name_start(s, i) else {
            i += 1;
            continue;
        };
        let quote = i.checked_sub(1).map(|p| b[p]).filter(|c| matches!(c, b'\'' | b'`'));
        let len = profile_name_len(&s[name..], quote);
        if len == 0 {
            i += 1;
            continue;
        }
        out.push_str(&s[copied..i]);
        out.push('~');
        copied = name + len;
        i = copied;
    }
    out.push_str(&s[copied..]);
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
    fn letters_beyond_ascii_before_an_email_or_url_are_kept() {
        assert_eq!(scrub("naïveuser@example.com"), "naï[email]");
        assert_eq!(scrub("éhttps://x.googlevideo.com/v?sig=FAKE"), "éhttps://x.googlevideo.com/v?[Filtered]");
    }

    #[test]
    fn secrets_in_escaped_json_lose_their_values() {
        assert_eq!(
            scrub(r#"body {\"access_token\":\"fakeaccess\",\"x\":1}"#),
            r#"body {\"access_token\":\"[Filtered]\",\"x\":1}"#
        );
        assert_eq!(scrub(r#"{\"Cookie\": \"SID=fake; a=b\"}"#), r#"{\"Cookie\": \"[Filtered]\"}"#);
        assert_eq!(scrub(r#"{\"token\":\"\"}"#), r#"{\"token\":\"\"}"#);
    }

    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum HomeCase {
        Text { home: Option<String>, input: String, expected: String },
        Report { home: Option<String>, report: Value, expected: Value },
    }

    #[test]
    fn home_folders_match_the_worker_cases() {
        // Shared with the worker's sentry-scrub.test.ts, which runs the same cases.
        let cases: Vec<HomeCase> = match serde_json::from_str(include_str!("../../../../sidecars/youtube-worker/src/sentry-scrub-home-cases.json")) {
            Ok(cases) => cases,
            Err(e) => panic!("the shared home-folder cases don't parse: {e}"),
        };
        assert!(!cases.is_empty());
        for case in cases {
            match case {
                HomeCase::Text { home, input, expected } => {
                    let out = Scrub { home: home.as_deref(), accounts: &[] }.text(&input);
                    assert_eq!(out, expected, "input {input:?}, home {home:?}");
                }
                HomeCase::Report { home, report, expected } => {
                    let out = Scrub { home: home.as_deref(), accounts: &[] }.report(report.clone());
                    assert_eq!(out, Some(expected), "report {report}, home {home:?}");
                }
            }
        }
    }

    #[test]
    fn json_maps_iterate_in_key_order() {
        // Which value wins when two keys scrub to the same key depends on this order.
        let map: serde_json::Map<String, Value> = [("b", 1), ("c", 2), ("a", 3)].into_iter().map(|(k, v)| (k.to_owned(), v.into())).collect();
        assert_eq!(map.keys().map(String::as_str).collect::<Vec<_>>(), ["a", "b", "c"]);
    }

    #[test]
    fn no_part_of_a_windows_profile_name_is_left_in_a_report() {
        let scrub = Scrub { home: Some(r"C:\Users\Sample Viewer"), accounts: &[] };
        let cookies = r"C:\Users\Sample Viewer\AppData\Local\Google\Chrome\User Data\Default\Network\Cookies";
        let json = serde_json::json!({ "path": cookies }).to_string();
        let event = sentry::protocol::Event {
            exception: vec![sentry::protocol::Exception {
                ty: "Error".into(),
                value: Some(format!("unable to open database file {cookies}")),
                ..Default::default()
            }]
            .into(),
            message: Some(format!("player failed: {json}")),
            breadcrumbs: vec![sentry::Breadcrumb {
                message: Some(r"reading c:\users\sample viewer\AppData\Local\Google\Chrome\User Data\Local State".into()),
                data: [("arguments".to_owned(), serde_json::json!([json, "C:/Users/Sample Viewer/AppData"]))].into_iter().collect(),
                ..Default::default()
            }]
            .into(),
            ..Default::default()
        };
        let crumb = sentry::Breadcrumb { message: Some(format!(r"copy {cookies} to C:\Users\SAMPLE~1\AppData\Local\Temp")), ..Default::default() };
        let log = sentry::protocol::Log {
            level: sentry::protocol::LogLevel::Error,
            body: format!("resolve failed: {cookies}"),
            trace_id: None,
            timestamp: std::time::SystemTime::UNIX_EPOCH,
            severity_number: None,
            attributes: [("file".to_owned(), sentry::protocol::LogAttribute(cookies.into()))].into_iter().collect(),
        };
        let reports = [
            scrub.report(event).map(|r| serde_json::to_string(&r)),
            scrub.report(crumb).map(|r| serde_json::to_string(&r)),
            scrub.report(log).map(|r| serde_json::to_string(&r)),
        ];
        for report in reports {
            let Some(Ok(out)) = report else { panic!("the report survives scrubbing") };
            let lower = out.to_ascii_lowercase();
            assert!(!lower.contains("sample") && !lower.contains("viewer"), "{out}");
            assert!(out.contains('~'), "{out}");
        }
    }

    #[test]
    fn loaded_images_keep_what_sentry_matches_and_lose_the_profile() {
        use sentry::protocol::{DebugImage, DebugMeta, SymbolicDebugImage};
        let scrub = Scrub { home: Some(r"C:\Users\Sample Viewer"), accounts: &[] };
        let image = SymbolicDebugImage {
            name: r"C:\Users\Sample Viewer\AppData\Local\Programs\ghost-tv\ghost-tv.exe".into(),
            arch: None,
            image_addr: 0x7ff6_1234_0000_u64.into(),
            image_size: 0x277_a000,
            image_vmaddr: 0_u64.into(),
            id: "68c5c829-d5d5-4595-b98e-ec6e00660016-1".parse().expect("a debug ID"),
            code_id: Some("6b1596ca277a000".parse().expect("a code ID")),
            debug_file: Some("ghost_tv.pdb".into()),
        };
        let event = sentry::protocol::Event { debug_meta: std::borrow::Cow::Owned(DebugMeta { images: vec![image.clone().into()], ..Default::default() }), ..Default::default() };
        let Some(out) = scrub.report(event) else { panic!("the event survives scrubbing") };
        let [DebugImage::Symbolic(kept)] = out.debug_meta.images.as_slice() else { panic!("one symbolic image: {:?}", out.debug_meta) };
        assert_eq!(kept.name, r"~\AppData\Local\Programs\ghost-tv\ghost-tv.exe");
        assert_eq!(SymbolicDebugImage { name: image.name.clone(), ..kept.clone() }, image, "the IDs, addresses and PDB name are as they were");
    }

    #[test]
    fn keys_are_scrubbed_the_last_in_key_order_winning_a_collision() {
        let scrub = Scrub { home: Some(r"C:\Users\Sample Viewer"), accounts: &[] };
        let files = serde_json::json!({ r"C:\Users\Sample Viewer\x": 1, "c:/users/sample viewer/x": 2, "~/x": 3, r"C:\Users\Sample Viewer\y": [4] });
        let event = sentry::protocol::Event { extra: [("files".to_owned(), files)].into_iter().collect(), ..Default::default() };
        let Some(out) = scrub.report(event) else { panic!("the event survives scrubbing") };
        assert_eq!(out.extra.get("files"), Some(&serde_json::json!({ r"~\x": 1, "~/x": 3, r"~\y": [4] })));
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
