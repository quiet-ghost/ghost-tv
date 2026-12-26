//! The stdin command and stdout replies, and the text rules for anything shown on screen.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};

/// Room for a 200-unit query with every character JSON-escaped.
const COMMAND_LIMIT: u64 = 8192;
const QUERY_BYTES: usize = 1024;
const QUERY_UTF16: usize = 200;

/// The only failure detail that leaves the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Code {
    Auth,
    Blocked,
    Invalid,
    Tool,
    Offline,
    Timeout,
    Failed,
    Denied,
    Expired,
    Vault,
    Config,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Login,
    Following,
    Streams,
    Search,
    Logout,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub op: Op,
    #[serde(default)]
    pub query: String,
}

impl Command {
    pub fn read(input: impl BufRead) -> Result<Self, Code> {
        let mut line = Vec::new();
        input
            .take(COMMAND_LIMIT + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| Code::Invalid)?;
        if line.len() as u64 > COMMAND_LIMIT {
            return Err(Code::Invalid);
        }
        let command: Command = serde_json::from_slice(&line).map_err(|_| Code::Invalid)?;
        if command.op == Op::Search && !valid_query(&command.query) {
            return Err(Code::Invalid);
        }
        Ok(command)
    }
}

fn valid_query(query: &str) -> bool {
    !query.is_empty()
        && query.trim() == query
        && query.len() <= QUERY_BYTES
        && query.encode_utf16().count() <= QUERY_UTF16
        && !query
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') || is_bidi(c))
}

fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// One line of plain text within `limit` bytes: no controls, bidi overrides or links.
pub fn clean(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    for word in words {
        let word: String = word.chars().filter(|&c| !is_bidi(c)).collect();
        let lower = word.to_ascii_lowercase();
        if word.is_empty() || lower.contains("://") || lower.starts_with("www.") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word);
    }
    let mut end = out.len().min(limit);
    while !out.is_char_boundary(end) {
        end -= 1;
    }
    out.truncate(end);
    out.truncate(out.trim_end().len());
    if out.is_empty() { "\u{2014}".to_owned() } else { out }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Video {
    pub login: String,
    pub title: String,
    pub author: String,
    pub metadata: String,
    pub thumbnail: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Reply {
    Device { code: String },
    Ready { login: String, videos: Vec<Video> },
    Signedout,
    Error { code: Code },
}

impl Reply {
    /// Flushed at once: the device code has to reach the screen while polling continues.
    pub fn write(&self, out: &mut dyn Write) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(self)?;
        line.push(b'\n');
        out.write_all(&line)?;
        out.flush()
    }
}
