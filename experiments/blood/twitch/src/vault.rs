//! The saved sign-in in the OS Secret Service, through `secret-tool`. Only static attributes go on
//! the command line; the secret travels over pipes. There is no file or environment fallback.

use crate::wire::Code;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TOOL: &str = "/usr/bin/secret-tool";
const LABEL: &str = "--label=ghost-tv Blood Twitch sign-in";
const ATTRIBUTES: [&str; 4] = ["service", "ghost-tv-blood.twitch-v1", "account", "twitch"];
/// Long enough to answer a keyring unlock prompt.
const TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: u64 = 16 * 1024;

pub trait Vault {
    /// `None` only when nothing is saved; a locked or missing keyring is an error.
    fn load(&mut self) -> Result<Option<String>, Code>;
    fn store(&mut self, secret: &str) -> Result<(), Code>;
    /// Succeeds only once no saved item remains.
    fn delete(&mut self) -> Result<(), Code>;
}

pub struct SecretTool {
    bus: Option<String>,
}

struct Ran {
    status: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Ran {
    /// How `secret-tool` reports "no match", as opposed to a failure with a message.
    fn silent_miss(&self) -> bool {
        self.status == Some(1) && self.stdout.is_empty() && self.stderr.is_empty()
    }
}

/// Whether `search` listed an item. It lists locked ones too, which `lookup` and `clear` silently
/// pass over; attributes go to stderr.
fn listed(search: &Ran) -> Result<bool, Code> {
    let listed = !search.stdout.is_empty() || search.stderr.windows(10).any(|w| w == b"attribute.");
    match search.status {
        _ if listed => Ok(true),
        Some(0) => Ok(false),
        _ if search.silent_miss() => Ok(false),
        _ => Err(Code::Vault),
    }
}

fn loaded(lookup: Ran, search: impl FnOnce() -> Result<Ran, Code>) -> Result<Option<String>, Code> {
    if lookup.status == Some(0) && !lookup.stdout.is_empty() {
        return String::from_utf8(lookup.stdout).map(Some).map_err(|_| Code::Vault);
    }
    if lookup.silent_miss() && !listed(&search()?)? {
        return Ok(None);
    }
    Err(Code::Vault)
}

fn stored(store: &Ran) -> Result<(), Code> {
    match store.status {
        Some(0) => Ok(()),
        _ => Err(Code::Vault),
    }
}

/// A successful `clear` can leave a locked item behind, so it is searched for.
fn cleared(clear: &Ran, search: impl FnOnce() -> Result<Ran, Code>) -> Result<(), Code> {
    if (clear.status == Some(0) || clear.silent_miss()) && !listed(&search()?)? {
        Ok(())
    } else {
        Err(Code::Vault)
    }
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if pipe.is_some_and(|pipe| pipe.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes).is_ok()) {
            send.send(bytes).ok();
        }
    });
    receive
}

impl SecretTool {
    pub fn from_env() -> Self {
        // Without an explicit local bus, libsecret would try to autolaunch one.
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|bus| bus.starts_with("unix:"));
        Self { bus }
    }

    fn run(&self, action: &[&str], input: Option<&str>) -> Result<Ran, Code> {
        let bus = self.bus.as_ref().ok_or(Code::Vault)?;
        let mut child = Command::new(TOOL)
            .args(action)
            .args(ATTRIBUTES)
            .env_clear()
            .env("DBUS_SESSION_BUS_ADDRESS", bus)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    Code::Tool
                } else {
                    Code::Vault
                }
            })?;
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let written = match (input, child.stdin.take()) {
            (Some(input), Some(mut stdin)) => stdin.write_all(input.as_bytes()).is_ok(),
            (None, _) => true,
            (Some(_), None) => false,
        };
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if written && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    child.kill().ok();
                    child.wait().ok();
                    return Err(Code::Vault);
                }
            }
        };
        let read = |pipe: mpsc::Receiver<Vec<u8>>| -> Result<Vec<u8>, Code> {
            let bytes = pipe.recv_timeout(Duration::from_secs(1)).map_err(|_| Code::Vault)?;
            if bytes.len() as u64 > OUTPUT_LIMIT {
                Err(Code::Vault)
            } else {
                Ok(bytes)
            }
        };
        Ok(Ran {
            status,
            stdout: read(stdout)?,
            stderr: read(stderr)?,
        })
    }
}

impl Vault for SecretTool {
    fn load(&mut self) -> Result<Option<String>, Code> {
        let lookup = self.run(&["lookup"], None)?;
        loaded(lookup, || self.run(&["search"], None))
    }

    fn store(&mut self, secret: &str) -> Result<(), Code> {
        stored(&self.run(&["store", LABEL], Some(secret))?)
    }

    fn delete(&mut self) -> Result<(), Code> {
        let clear = self.run(&["clear"], None)?;
        cleared(&clear, || self.run(&["search"], None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(status: impl Into<Option<i32>>, stdout: &str, stderr: &str) -> Ran {
        Ran {
            status: status.into(),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    const ITEM: &str = "[/dummy]\nsecret = dummy\n";
    const ATTRIBUTE: &str = "attribute.account = twitch\n";
    const FAILURE: &str = "secret-tool: Cannot unlock the collection\n";

    fn failures() -> [Ran; 4] {
        [ran(1, "", FAILURE), ran(1, "partial", ""), ran(2, "", ""), ran(None, "", "")]
    }

    #[test]
    fn only_a_silent_miss_that_search_confirms_reads_as_nothing_saved() {
        let empty = || Ok(ran(0, "", ""));
        assert_eq!(loaded(ran(0, "dummy", ""), || panic!("no search needed")), Ok(Some("dummy".into())));
        assert_eq!(loaded(ran(1, "", ""), empty), Ok(None));
        assert_eq!(loaded(ran(1, "", ""), || Ok(ran(1, "", ""))), Ok(None));
        for lookup in failures().into_iter().chain([ran(0, "", "")]) {
            assert_eq!(loaded(lookup, empty), Err(Code::Vault));
        }
    }

    #[test]
    fn a_locked_item_or_a_failed_search_is_not_nothing_saved() {
        for search in [ran(0, ITEM, ""), ran(0, "", ATTRIBUTE), ran(1, ITEM, FAILURE)] {
            assert_eq!(loaded(ran(1, "", ""), || Ok(search)), Err(Code::Vault));
        }
        for search in [ran(1, "", FAILURE), ran(2, "", ""), ran(None, "", "")] {
            assert_eq!(loaded(ran(1, "", ""), || Ok(search)), Err(Code::Vault));
        }
        assert_eq!(loaded(ran(1, "", ""), || Err(Code::Tool)), Err(Code::Tool));
    }

    #[test]
    fn clear_succeeds_only_once_no_item_remains() {
        let empty = || Ok(ran(0, "", ""));
        assert_eq!(cleared(&ran(0, "", ""), empty), Ok(()));
        assert_eq!(cleared(&ran(1, "", ""), empty), Ok(()));
        for clear in [ran(0, "", ""), ran(1, "", "")] {
            assert_eq!(cleared(&clear, || Ok(ran(0, ITEM, ATTRIBUTE))), Err(Code::Vault));
            assert_eq!(cleared(&clear, || Ok(ran(1, "", FAILURE))), Err(Code::Vault));
        }
        for clear in failures() {
            assert_eq!(cleared(&clear, empty), Err(Code::Vault));
        }
    }

    #[test]
    fn store_needs_a_zero_exit() {
        assert_eq!(stored(&ran(0, "", "")), Ok(()));
        for store in failures().into_iter().chain([ran(1, "", "")]) {
            assert_eq!(stored(&store), Err(Code::Vault));
        }
    }
}
