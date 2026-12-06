//! The tools list, `tools.json`, schema 1 (format in docs/releasing.md): one version of each
//! managed tool per platform, signed with the tools list's own key ([`crate::keys::ToolsKeys`]).
//! Unknown fields and tools are ignored so later lists can add some; another schema is refused.

use std::collections::BTreeMap;
use std::fmt;

use ghost_sys::managed::{ToolVersion, safe_relative};
use ghost_sys::tools::Tool;
use serde::Deserialize;

use crate::feed::{Transport, loopback};

/// yt-dlp's onedir zip is about 40 MB and Streamlink about 40 MB; past this a list is broken.
pub const MAX_TOOL_BYTES: u64 = 512 << 20;

/// yt-dlp's own release downloads: `<tag>/<file>` follows.
pub const YTDLP_RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/download/";

/// The highest `sequence` a list may carry. Seconds since 1970 reach it in about 3,100 years;
/// milliseconds passed it in 1973, so a list signed with milliseconds by mistake is refused
/// rather than freezing every install that took it.
pub const MAX_SEQUENCE: u64 = 100_000_000_000;

/// Accepted sequences are kept per epoch (`.sequence-<epoch>` in the tools folder). A release that
/// raises it starts counting anew, the way out if a list ever carried a sequence far too high.
pub const SEQUENCE_EPOCH: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    /// Only ever goes up: a list older than one already accepted is a replay.
    pub sequence: u64,
    pub tools: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub tool: Tool,
    pub version: ToolVersion,
    /// Lets this version replace a newer one, or the shipped one: how a bad upstream release is
    /// taken back.
    pub rollback: bool,
    pub targets: BTreeMap<String, Artifact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub url: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    /// The program inside the unpacked zip, `/`-separated.
    pub exe: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListError {
    Json(String),
    Schema(Option<u64>),
    WrongApp(String),
    WrongKind(String),
    Tool { tool: String, problem: String },
    /// A download from somewhere the tool's files don't come from.
    Url { tool: String, url: String, allowed: &'static str },
    Sequence(u64),
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ListError::Json(e) => write!(f, "not valid JSON: {e}"),
            ListError::Schema(Some(n)) => write!(f, "schema {n}, and this version reads schema 1; a newer ghost-tv may read it"),
            ListError::Schema(None) => write!(f, "no schema number"),
            ListError::WrongApp(app) => write!(f, "it's for {app:?}, not ghost-tv"),
            ListError::WrongKind(kind) => write!(f, "it's a {kind:?} file, not a tools list"),
            ListError::Tool { tool, problem } => write!(f, "{tool}: {problem}"),
            ListError::Url { tool, url, allowed } => write!(f, "{tool} would be downloaded from {url}, and its files only come from {allowed}"),
            ListError::Sequence(n) => write!(f, "its sequence {n} is past {MAX_SEQUENCE}, so it was signed with a wrong one (milliseconds?)"),
        }
    }
}

impl std::error::Error for ListError {}

#[derive(Deserialize)]
struct RawList {
    app: String,
    kind: String,
    sequence: u64,
    #[serde(default)]
    tools: BTreeMap<String, RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    version: String,
    #[serde(default)]
    rollback: bool,
    #[serde(default)]
    targets: BTreeMap<String, RawArtifact>,
}

#[derive(Deserialize)]
struct RawArtifact {
    url: String,
    size: u64,
    sha256: String,
    exe: String,
}

/// Where `tool`'s files come from: yt-dlp's own releases, or the `tools` release we repack
/// Streamlink's builds into (both its Linux and Windows builds are changed, so both are ours).
pub fn allowed_prefix(tool: Tool) -> &'static str {
    match tool {
        Tool::YtDlp => YTDLP_RELEASES,
        Tool::Streamlink | Tool::Qjs => crate::tools::TOOLS_RELEASE,
    }
}

/// `url` is a file under `tool`'s prefix (or loopback when the transport allows it): plain path
/// segments only, so nothing (`..`, `%2e`, a query) can lead a client elsewhere.
pub fn allowed_url(tool: Tool, url: &str, transport: Transport) -> bool {
    if transport == Transport::AllowLoopback && loopback(url) {
        return true;
    }
    let Some(rest) = url.strip_prefix(allowed_prefix(tool)) else { return false };
    let segments: Vec<&str> = rest.split('/').collect();
    let depth = if tool == Tool::YtDlp { 2 } else { 1 };
    segments.len() == depth
        && segments.iter().all(|s| !s.is_empty() && *s != "." && *s != ".." && s.len() <= 255 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)))
}

fn tool_named(name: &str) -> Option<Tool> {
    crate::tools::TOOLS.into_iter().find(|t| t.name() == name)
}

/// Only call with bytes whose signature checked out.
pub fn parse(bytes: &[u8], transport: Transport) -> Result<List, ListError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| ListError::Json(e.to_string()))?;
    match value.get("schema").and_then(serde_json::Value::as_u64) {
        Some(1) => {}
        other => return Err(ListError::Schema(other)),
    }
    let raw: RawList = serde_json::from_value(value).map_err(|e| ListError::Json(e.to_string()))?;
    if raw.app != crate::APP {
        return Err(ListError::WrongApp(raw.app));
    }
    if raw.kind != "tools" {
        return Err(ListError::WrongKind(raw.kind));
    }
    if raw.sequence > MAX_SEQUENCE {
        return Err(ListError::Sequence(raw.sequence));
    }
    let mut tools = Vec::new();
    for (name, entry) in raw.tools {
        let Some(tool) = tool_named(&name) else { continue };
        let problem = |problem: String| ListError::Tool { tool: name.clone(), problem };
        let version = ToolVersion::parse(&entry.version).ok_or_else(|| problem(format!("{:?} isn't a version like 2026.11.23 or 8.6.3-1", entry.version)))?;
        let mut targets = BTreeMap::new();
        for (target, a) in entry.targets {
            let problem = |p: &str| problem(format!("target {target}: {p}"));
            if !allowed_url(tool, &a.url, transport) {
                return Err(ListError::Url { tool: name.clone(), url: a.url, allowed: allowed_prefix(tool) });
            }
            if a.size == 0 || a.size > MAX_TOOL_BYTES {
                return Err(problem("size must be between 1 byte and 512 MiB"));
            }
            let sha256 = a.sha256.to_ascii_lowercase();
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(problem("sha256 must be 64 hex digits"));
            }
            if !safe_relative(&a.exe) || (target.starts_with("windows-") && !a.exe.ends_with(".exe")) {
                return Err(problem(&format!("{:?} isn't a program inside the zip", a.exe)));
            }
            targets.insert(target, Artifact { url: a.url, size: a.size, sha256, exe: a.exe });
        }
        tools.push(Entry { tool, version, rollback: entry.rollback, targets });
    }
    Ok(List { sequence: raw.sequence, tools })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    pub fn json(sequence: u64, ytdlp: &str) -> serde_json::Value {
        serde_json::json!({
            "schema": 1,
            "app": "ghost-tv",
            "kind": "tools",
            "sequence": sequence,
            "tools": {
                "yt-dlp": {
                    "version": ytdlp,
                    "targets": {
                        "linux-x86_64": { "url": "https://github.com/yt-dlp/yt-dlp/releases/download/x/yt-dlp_linux.zip", "size": 10, "sha256": SHA, "exe": "yt-dlp_linux" },
                        "windows-x86_64": { "url": "https://github.com/yt-dlp/yt-dlp/releases/download/x/yt-dlp_win.zip", "size": 10, "sha256": SHA, "exe": "yt-dlp.exe" }
                    }
                },
                "streamlink": {
                    "version": "8.6.3-1",
                    "targets": {
                        "linux-x86_64": { "url": "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/streamlink-8.6.3-1-linux-x86_64.zip", "size": 10, "sha256": SHA, "exe": "AppRun" }
                    }
                }
            }
        })
    }

    fn parse_json(value: &serde_json::Value) -> Result<List, ListError> {
        parse(&serde_json::to_vec(value).unwrap(), Transport::HttpsOnly)
    }

    #[test]
    fn reads_a_list() {
        let list = parse_json(&json(42, "2026.12.01")).unwrap();
        assert_eq!(list.sequence, 42);
        let names: Vec<_> = list.tools.iter().map(|e| e.tool).collect();
        assert_eq!(names, [Tool::Streamlink, Tool::YtDlp]);
        let y = &list.tools[1];
        assert_eq!((y.version.as_str(), y.rollback), ("2026.12.01", false));
        assert_eq!(y.targets["windows-x86_64"].exe, "yt-dlp.exe");
    }

    #[test]
    fn ignores_unknown_fields_and_tools() {
        let mut v = json(1, "2026.12.01");
        v["published"] = "2026-12-05T00:00:00Z".into();
        v["tools"]["deno"] = serde_json::json!({ "version": "2.9.8", "targets": {} });
        v["tools"]["yt-dlp"]["source"] = "https://github.com/yt-dlp/yt-dlp/releases/tag/x".into();
        v["tools"]["yt-dlp"]["targets"]["linux-x86_64"]["upstream_sha256"] = SHA.into();
        let list = parse_json(&v).unwrap();
        assert_eq!(list.tools.len(), 2);
    }

    #[test]
    fn refuses_what_it_cannot_trust() {
        type Edit = Box<dyn Fn(&mut serde_json::Value)>;
        let target = "linux-x86_64";
        let cases: Vec<(&str, Edit)> = vec![
            ("schema 2", Box::new(|v| v["schema"] = 2.into())),
            ("no schema", Box::new(|v| drop(v.as_object_mut().unwrap().remove("schema")))),
            ("other app", Box::new(|v| v["app"] = "opencode".into())),
            ("the update feed", Box::new(|v| drop(v.as_object_mut().unwrap().remove("kind")))),
            ("another kind", Box::new(|v| v["kind"] = "stable".into())),
            ("no sequence", Box::new(|v| drop(v.as_object_mut().unwrap().remove("sequence")))),
            ("negative sequence", Box::new(|v| v["sequence"] = (-1).into())),
            ("bad version", Box::new(|v| v["tools"]["yt-dlp"]["version"] = "latest".into())),
            ("path in version", Box::new(|v| v["tools"]["yt-dlp"]["version"] = "../../x".into())),
            ("http url", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["url"] = "http://github.com/a".into())),
            ("another host", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["url"] = "https://example.com/a.zip".into())),
            ("a host that only starts like github", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["url"] = "https://github.com.example.com/a.zip".into())),
            ("user info", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["url"] = "https://x@github.com/a.zip".into())),
            ("loopback without the test transport", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["url"] = "http://127.0.0.1:1/a".into())),
            ("short sha", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["sha256"] = "abc".into())),
            ("zero size", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["size"] = 0.into())),
            ("huge size", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["size"] = (MAX_TOOL_BYTES + 1).into())),
            ("exe outside", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["exe"] = "../yt-dlp".into())),
            ("absolute exe", Box::new(move |v| v["tools"]["yt-dlp"]["targets"][target]["exe"] = "/usr/bin/yt-dlp".into())),
            ("windows exe without .exe", Box::new(|v| v["tools"]["yt-dlp"]["targets"]["windows-x86_64"]["exe"] = "yt-dlp".into())),
            ("no exe", Box::new(move |v| drop(v["tools"]["yt-dlp"]["targets"][target].as_object_mut().unwrap().remove("exe")))),
        ];
        for (name, edit) in cases {
            let mut v = json(1, "2026.12.01");
            edit(&mut v);
            assert!(parse_json(&v).is_err(), "{name} should be refused");
        }
        assert!(matches!(parse(b"{", Transport::HttpsOnly), Err(ListError::Json(_))));
    }

    #[test]
    fn a_feed_is_not_a_list() {
        let feed = serde_json::to_vec(&crate::feed::tests::json("0.2.0", 100, false)).unwrap();
        assert!(parse(&feed, Transport::HttpsOnly).is_err(), "a signed stable.json can't be passed off as a tools list");
        let list = serde_json::to_vec(&json(1, "2026.12.01")).unwrap();
        assert!(crate::feed::parse(&list, Transport::HttpsOnly).is_err(), "nor the other way round");
    }

    #[test]
    fn reads_what_the_tools_workflow_writes() {
        // Written by scripts/tools/list.ts; its test checks the file is still what it writes.
        let list = parse(include_bytes!("../../../../scripts/tools/fixtures/tools.json"), Transport::HttpsOnly).unwrap();
        assert!(list.sequence > 0);
        let get = |tool: Tool| list.tools.iter().find(|e| e.tool == tool).unwrap();
        let (y, s) = (get(Tool::YtDlp), get(Tool::Streamlink));
        assert_eq!((y.version.as_str(), s.version.as_str(), y.rollback), ("2026.11.23", "8.6.3-1", false));
        assert_eq!(y.targets["windows-x86_64"].exe, "yt-dlp.exe");
        assert_eq!(s.targets["linux-x86_64"].exe, "AppRun");
        assert_eq!(s.targets["windows-x86_64"].exe, "bin/streamlink.exe");
        assert!(s.targets["linux-x86_64"].url.starts_with("https://github.com/quiet-ghost/ghost-tv/releases/download/tools/"));
    }

    #[test]
    fn loopback_only_for_tests() {
        let mut v = json(1, "2026.12.01");
        v["tools"]["yt-dlp"]["targets"]["linux-x86_64"]["url"] = "http://127.0.0.1:8080/a.zip".into();
        assert!(parse(&serde_json::to_vec(&v).unwrap(), Transport::AllowLoopback).is_ok());
    }

    #[test]
    fn each_tool_downloads_only_from_its_own_releases() {
        let ok = |tool, url: &str| allowed_url(tool, url, Transport::HttpsOnly);
        assert!(ok(Tool::YtDlp, "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp_linux.zip"));
        assert!(ok(Tool::Streamlink, "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/streamlink-8.6.3-1-linux-x86_64.zip"));
        assert!(crate::tools::LIST_URL.starts_with(crate::tools::TOOLS_RELEASE), "one source for the list's release");
        for (tool, url) in [
            (Tool::YtDlp, "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/yt-dlp_linux.zip"),
            (Tool::Streamlink, "https://github.com/yt-dlp/yt-dlp/releases/download/x/streamlink.zip"),
            (Tool::Streamlink, "https://github.com/streamlink/streamlink-appimage/releases/download/8.6.3-1/s.AppImage"),
            (Tool::YtDlp, "https://github.com/attacker/yt-dlp/releases/download/x/y.zip"),
            (Tool::YtDlp, "https://github.com/yt-dlp/yt-dlp/releases/download/x/../../../../attacker/r/releases/download/t/y.zip"),
            (Tool::YtDlp, "https://github.com/yt-dlp/yt-dlp/releases/download/x/%2e%2e/y.zip"),
            (Tool::YtDlp, "https://github.com/yt-dlp/yt-dlp/releases/download/x/y.zip?redirect=1"),
            (Tool::YtDlp, "https://github.com/yt-dlp/yt-dlp/releases/download/y.zip"),
            (Tool::Streamlink, "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/a/b.zip"),
            (Tool::Streamlink, "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/"),
            (Tool::Streamlink, "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/..zip/.."),
            (Tool::YtDlp, "https://github.com/yt-dlp/yt-dlp/releases/download/x/y.zip#f"),
        ] {
            assert!(!ok(tool, url), "{url}");
        }
        let mut v = json(1, "2026.12.01");
        v["tools"]["yt-dlp"]["targets"]["linux-x86_64"]["url"] = "https://github.com/attacker/x/releases/download/t/y.zip".into();
        assert!(matches!(parse_json(&v), Err(ListError::Url { .. })), "its own error");
    }

    #[test]
    fn a_sequence_signed_in_milliseconds_is_refused() {
        assert!(parse_json(&json(1_796_472_000, "2026.12.01")).is_ok(), "seconds");
        assert_eq!(parse_json(&json(1_796_472_000_000, "2026.12.01")), Err(ListError::Sequence(1_796_472_000_000)));
        assert!(parse_json(&json(MAX_SEQUENCE, "2026.12.01")).is_ok());
    }
}