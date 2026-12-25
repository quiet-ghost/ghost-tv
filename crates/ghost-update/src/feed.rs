//! The release feed, schema 1 (format in docs/releasing.md). Unknown fields are ignored so later
//! feeds can add some; another schema is refused. A feed names its channel inside what's signed,
//! and only versions that channel offers.
//!
//! Adapted from opencode-rune's `features/updater` (MIT, see `LICENSE.opencode-rune`).

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

use crate::channel::Channel;
use crate::version::Version;

/// Far above the AppImage's ~100 MB, so only a broken feed reaches it.
pub const MAX_ARTIFACT_BYTES: u64 = 2 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    HttpsOnly,
    /// Also loopback `http://`, for a debug build's test feed.
    AllowLoopback,
}

impl Transport {
    pub fn allows(self, url: &str) -> bool {
        url.starts_with("https://") || (self == Transport::AllowLoopback && loopback(url))
    }
}

pub fn loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = if let Some(after) = authority.strip_prefix('[') {
        let Some((h, tail)) = after.split_once(']') else {
            return false;
        };
        if !tail.is_empty() && !tail.starts_with(':') {
            return false;
        }
        h
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

pub fn target_name() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    pub version: Version,
    pub notes_url: Option<String>,
    pub targets: BTreeMap<String, Target>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub url: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    pub rollout_percent: u8,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedError {
    Json(String),
    Schema(Option<u64>),
    WrongApp(String),
    WrongChannel { found: String, expected: Channel },
    Version(String),
    /// A version of another kind than the channel's: a dev build in the stable feed, a release or a
    /// test build in the dev feed.
    WrongVersion { version: Version, channel: Channel },
    Target { name: String, problem: String },
    InsecureUrl(String),
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FeedError::Json(e) => write!(f, "not valid JSON: {e}"),
            FeedError::Schema(Some(n)) => write!(f, "schema {n}, and this version reads schema 1; a newer ghost-tv may read it"),
            FeedError::Schema(None) => write!(f, "no schema number"),
            FeedError::WrongApp(app) => write!(f, "it's for {app:?}, not ghost-tv"),
            FeedError::WrongChannel { found, expected } => write!(f, "it's the {found:?} channel, not {}", expected.name()),
            FeedError::Version(e) => write!(f, "its version: {e}"),
            FeedError::WrongVersion { version, channel } => write!(f, "it names {version}, which the {} channel doesn't offer", channel.name()),
            FeedError::Target { name, problem } => write!(f, "target {name}: {problem}"),
            FeedError::InsecureUrl(url) => write!(f, "{url} isn't HTTPS"),
        }
    }
}

impl std::error::Error for FeedError {}

#[derive(Deserialize)]
struct RawFeed {
    app: String,
    channel: String,
    version: String,
    #[serde(default)]
    notes_url: Option<String>,
    #[serde(default)]
    targets: BTreeMap<String, RawTarget>,
}

#[derive(Deserialize)]
struct RawTarget {
    url: String,
    size: u64,
    sha256: String,
    rollout_percent: u64,
    #[serde(default)]
    required: bool,
}

/// Only call with bytes whose signature checked out, with `channel` the signing keys' channel.
pub fn parse(bytes: &[u8], transport: Transport, channel: Channel) -> Result<Feed, FeedError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| FeedError::Json(e.to_string()))?;
    match value.get("schema").and_then(serde_json::Value::as_u64) {
        Some(1) => {}
        other => return Err(FeedError::Schema(other)),
    }
    let raw: RawFeed = serde_json::from_value(value).map_err(|e| FeedError::Json(e.to_string()))?;
    if raw.app != crate::APP {
        return Err(FeedError::WrongApp(raw.app));
    }
    if raw.channel != channel.name() {
        return Err(FeedError::WrongChannel { found: raw.channel, expected: channel });
    }
    let version = Version::parse(&raw.version).map_err(|e| FeedError::Version(e.to_string()))?;
    if !channel.offers(&version) {
        return Err(FeedError::WrongVersion { version, channel });
    }
    let notes_url = raw.notes_url.filter(|u| !u.is_empty());
    if let Some(url) = &notes_url
        && !transport.allows(url)
    {
        return Err(FeedError::InsecureUrl(url.clone()));
    }
    let mut targets = BTreeMap::new();
    for (name, t) in raw.targets {
        let problem = |problem: &str| FeedError::Target { name: name.clone(), problem: problem.to_owned() };
        if !transport.allows(&t.url) {
            return Err(FeedError::InsecureUrl(t.url));
        }
        if t.size == 0 || t.size > MAX_ARTIFACT_BYTES {
            return Err(problem("size must be between 1 byte and 2 GiB"));
        }
        let sha256 = t.sha256.to_ascii_lowercase();
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(problem("sha256 must be 64 hex digits"));
        }
        let rollout_percent = u8::try_from(t.rollout_percent).ok().filter(|p| *p <= 100).ok_or_else(|| problem("rollout_percent must be 0 to 100"))?;
        targets.insert(name, Target { url: t.url, size: t.size, sha256, rollout_percent, required: t.required });
    }
    Ok(Feed { version, notes_url, targets })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    pub fn json(version: &str, rollout: u8, required: bool) -> serde_json::Value {
        serde_json::json!({
            "schema": 1,
            "app": "ghost-tv",
            "channel": "stable",
            "version": version,
            "targets": {
                "linux-x86_64": { "url": "https://example.com/a.AppImage", "size": 10, "sha256": SHA, "rollout_percent": rollout, "required": required }
            }
        })
    }

    fn parse_json(value: &serde_json::Value) -> Result<Feed, FeedError> {
        parse(&serde_json::to_vec(value).unwrap(), Transport::HttpsOnly, Channel::Stable)
    }

    #[test]
    fn each_channel_reads_only_its_own_feed() {
        let dev = |channel: &str, version: &str| {
            let mut v = json(version, 100, false);
            v["channel"] = channel.into();
            parse(&serde_json::to_vec(&v).unwrap(), Transport::HttpsOnly, Channel::Dev)
        };
        assert_eq!(dev("dev", "0.0.0-dev-40").unwrap().version, Version::dev(40));
        let stable_feed = dev("stable", "0.0.0-dev-40").unwrap_err();
        assert_eq!(stable_feed, FeedError::WrongChannel { found: "stable".into(), expected: Channel::Dev });
        assert_eq!(stable_feed.to_string(), "it's the \"stable\" channel, not dev");
        let mut v = json("0.0.0-dev-40", 100, false);
        v["channel"] = "dev".into();
        assert_eq!(parse_json(&v).unwrap_err().to_string(), "it's the \"dev\" channel, not stable");
        for version in ["0.1.0", "0.0.0-dev-40-test"] {
            let error = dev("dev", version).unwrap_err();
            assert_eq!(error, FeedError::WrongVersion { version: Version::parse(version).unwrap(), channel: Channel::Dev });
        }
        for version in ["0.0.0-dev-40", "0.0.0-dev-40-test"] {
            let error = parse_json(&json(version, 100, false)).unwrap_err();
            assert_eq!(error.to_string(), format!("it names {version}, which the stable channel doesn't offer"));
        }
        assert!(matches!(dev("dev", "0.0.0-dev-040"), Err(FeedError::Version(_))));
    }

    #[test]
    fn reads_a_feed() {
        let feed = parse_json(&json("0.2.0", 50, true)).unwrap();
        assert_eq!(feed.version.to_string(), "0.2.0");
        let t = &feed.targets["linux-x86_64"];
        assert_eq!((t.size, t.rollout_percent, t.required, t.sha256.as_str()), (10, 50, true, SHA));
    }

    #[test]
    fn ignores_unknown_fields_and_defaults_required() {
        let mut v = json("0.2.0", 100, false);
        v["published"] = "2026-12-01".into();
        v["targets"]["linux-x86_64"]["zsync"] = "later".into();
        v["targets"]["linux-x86_64"].as_object_mut().unwrap().remove("required");
        assert!(!parse_json(&v).unwrap().targets["linux-x86_64"].required);
    }

    #[test]
    fn refuses_what_it_cannot_trust() {
        type Edit = Box<dyn Fn(&mut serde_json::Value)>;
        let cases: Vec<(&str, Edit)> = vec![
            ("schema 2", Box::new(|v| v["schema"] = 2.into())),
            ("no schema", Box::new(|v| drop(v.as_object_mut().unwrap().remove("schema")))),
            ("other app", Box::new(|v| v["app"] = "opencode".into())),
            ("other channel", Box::new(|v| v["channel"] = "beta".into())),
            ("bad version", Box::new(|v| v["version"] = "soon".into())),
            ("http url", Box::new(|v| v["targets"]["linux-x86_64"]["url"] = "http://example.com/a".into())),
            ("loopback url without the test transport", Box::new(|v| v["targets"]["linux-x86_64"]["url"] = "http://127.0.0.1:1/a".into())),
            ("short sha", Box::new(|v| v["targets"]["linux-x86_64"]["sha256"] = "abc".into())),
            ("non-hex sha", Box::new(|v| v["targets"]["linux-x86_64"]["sha256"] = SHA.replace('a', "z").into())),
            ("zero size", Box::new(|v| v["targets"]["linux-x86_64"]["size"] = 0.into())),
            ("huge size", Box::new(|v| v["targets"]["linux-x86_64"]["size"] = (MAX_ARTIFACT_BYTES + 1).into())),
            ("rollout over 100", Box::new(|v| v["targets"]["linux-x86_64"]["rollout_percent"] = 101.into())),
            ("no rollout", Box::new(|v| drop(v["targets"]["linux-x86_64"].as_object_mut().unwrap().remove("rollout_percent")))),
            ("http notes", Box::new(|v| v["notes_url"] = "http://example.com".into())),
        ];
        for (name, edit) in cases {
            let mut v = json("0.2.0", 100, false);
            edit(&mut v);
            assert!(parse_json(&v).is_err(), "{name} should be refused");
        }
        assert!(matches!(parse(b"{", Transport::HttpsOnly, Channel::Stable), Err(FeedError::Json(_))));
    }

    #[test]
    fn loopback_only_for_tests() {
        let mut v = json("0.2.0", 100, false);
        v["targets"]["linux-x86_64"]["url"] = "http://127.0.0.1:8080/a".into();
        assert!(parse(&serde_json::to_vec(&v).unwrap(), Transport::AllowLoopback, Channel::Stable).is_ok());
        for url in ["http://127.0.0.1/x", "http://localhost:1/x", "http://[::1]:9/x"] {
            assert!(loopback(url), "{url}");
        }
        for url in ["http://example.com/x", "http://user@127.0.0.1/x", "http://127.0.0.1.example.com/x", "https://127.0.0.1/x", "http://[::1]x/"] {
            assert!(!loopback(url), "{url}");
        }
    }

    #[test]
    fn names_this_target() {
        let name = target_name();
        assert!(name.starts_with(std::env::consts::OS) && name.contains('-'), "{name}");
    }
}
