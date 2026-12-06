//! The tools updater end to end: signed lists on a loopback server laid out as published (the
//! pointer at `/latest`, each list in `/tools-<sequence>/`), stub tools in zips, temp folders. Keys are made per test and never kept; nothing reaches the network.

// allow-unwrap-in-tests covers only #[test] functions; the helpers here are test code too.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ghost_sys::managed::{self, Host, Mode, Slot, ToolVersion};
use ghost_sys::tools::Tool;
use ghost_update::Fetch;
use ghost_update::http::{Client, Sha256};
use ghost_update::tools::list::{self, Artifact};
use ghost_update::tools::service::{Command, Config, Event, Service};
use ghost_update::tools::{self as t, Attempts, Change, Context, PointerError, Source, ToolError, ToolsError, ToolsFolder};
use ghost_update::{SignatureError, ToolsKeys, Transport, UpdateError, Version};

const TARGET: &str = "linux-x86_64";

type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

struct Server {
    base: String,
    files: Files,
    hits: Arc<Mutex<u32>>,
    /// Bytes to send instead of a path's own, keeping its declared length (a lying server).
    lie: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let files: Files = Arc::default();
        let hits: Arc<Mutex<u32>> = Arc::default();
        let lie: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let (f, h, l) = (files.clone(), hits.clone(), lie.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (f, h, l) = (f.clone(), h.clone(), l.clone());
                std::thread::spawn(move || serve(stream, &f, &h, &l));
            }
        });
        Self { base, files, hits, lie }
    }

    fn put(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.to_owned(), bytes.into());
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn hits(&self) -> u32 {
        *self.hits.lock().unwrap()
    }
}

fn serve(stream: std::net::TcpStream, files: &Files, hits: &Mutex<u32>, lie: &Mutex<HashMap<String, Vec<u8>>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).ok();
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
    }
    *hits.lock().unwrap() += 1;
    let body = lie.lock().unwrap().get(&path).cloned().or_else(|| files.lock().unwrap().get(&path).cloned());
    let mut out = stream;
    let response = match body {
        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        Some(body) => {
            let mut r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
            r.extend_from_slice(&body);
            r
        }
    };
    out.write_all(&response).ok();
}

struct Pair {
    public: String,
    pk: minisign::PublicKey,
    sk: minisign::SecretKey,
}

fn pair() -> Pair {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    Pair { public: kp.pk.to_base64(), pk: kp.pk, sk: kp.sk }
}

fn sign(p: &Pair, data: &[u8]) -> String {
    minisign::sign(Some(&p.pk), &p.sk, std::io::Cursor::new(data), Some("tools.json"), None).unwrap().into_string()
}

fn v(s: &str) -> ToolVersion {
    ToolVersion::parse(s).unwrap()
}

/// A tool's zip: its program prints `version` and exits with `code`.
fn tool_zip(exe: &str, version: &str, code: u8) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut w = zip::ZipWriter::new(&mut out);
    let o = SimpleFileOptions::default();
    w.start_file(exe, o.unix_permissions(0o755)).unwrap();
    w.write_all(format!("#!/bin/sh\necho {version}\nexit {code}\n").as_bytes()).unwrap();
    w.start_file("_internal/data.txt", o.unix_permissions(0o644)).unwrap();
    w.write_all(version.as_bytes()).unwrap();
    w.finish().unwrap();
    out.into_inner()
}

struct World {
    server: Server,
    key: Pair,
    keys: ToolsKeys,
    client: Client,
    _dir: tempfile::TempDir,
    folder: ToolsFolder,
}

fn world() -> World {
    let (key, spare) = (pair(), pair());
    let keys = ToolsKeys::from_text(&key.public, &spare.public).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let folder = ToolsFolder::new(dir.path().join("ghost-tv").join("tools"));
    World { server: Server::start(), key, keys, client: Client::new(Transport::AllowLoopback, &Version::parse("0.1.0").unwrap()), _dir: dir, folder }
}

fn shipped(tool: Tool) -> Option<ToolVersion> {
    match tool {
        Tool::YtDlp => Some(v("2026.11.23")),
        Tool::Streamlink => Some(v("8.6.3-1")),
        Tool::Qjs => None,
    }
}

/// Accepts any program: for tests that aren't about the start-up check.
fn accept(_: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn real_check(exe: &Path) -> Result<(), String> {
    managed::self_check(exe, Duration::from_secs(10))
}

impl World {
    /// Publishes a signed list naming yt-dlp `version` (`zip` its archive) in its own release,
    /// moves the pointer to it, and returns its JSON.
    fn publish(&self, sequence: u64, version: &str, rollback: bool, zip: &[u8]) -> Vec<u8> {
        let bytes = self.release(sequence, version, rollback, zip);
        self.point(&format!("{sequence}\n"));
        bytes
    }

    /// The release `tools-<sequence>` alone, the pointer left where it is.
    fn release(&self, sequence: u64, version: &str, rollback: bool, zip: &[u8]) -> Vec<u8> {
        let path = format!("/yt-dlp-{version}.zip");
        self.server.put(&path, zip.to_vec());
        let list = serde_json::json!({
            "schema": 1, "app": "ghost-tv", "kind": "tools", "sequence": sequence, "published": "2026-12-05T00:00:00Z",
            "tools": { "yt-dlp": { "version": version, "rollback": rollback, "targets": {
                TARGET: { "url": self.server.url(&path), "size": zip.len(), "sha256": Sha256::of(zip), "exe": "yt-dlp_linux" }
            } } }
        });
        let bytes = serde_json::to_vec_pretty(&list).unwrap();
        self.server.put(&format!("/tools-{sequence}/tools.json.minisig"), sign(&self.key, &bytes));
        self.server.put(&format!("/tools-{sequence}/tools.json"), bytes.clone());
        bytes
    }

    fn point(&self, body: &str) {
        self.server.put("/latest", body);
    }

    fn source(&self) -> Source {
        Source::test(&self.server.base)
    }

    fn check_with(&self, check: &dyn Fn(&Path) -> Result<(), String>) -> Result<Vec<t::Outcome>, ToolsError> {
        self.check_keeping(check, &mut Attempts::default())
    }

    /// As one running app does: what failed this run stays known between checks.
    fn check_keeping(&self, check: &dyn Fn(&Path) -> Result<(), String>, attempts: &mut Attempts) -> Result<Vec<t::Outcome>, ToolsError> {
        let cx = Context { target: TARGET, shipped: &shipped, check, passed: &|_| {} };
        t::check(&self.client, &self.keys, &self.source(), Transport::AllowLoopback, &self.folder, &cx, attempts, &mut |_, _, _| {})
    }

    fn check(&self) -> Result<Vec<t::Outcome>, ToolsError> {
        self.check_with(&accept)
    }

    fn ytdlp(&self) -> Option<PathBuf> {
        managed::pick(self.folder.root(), Tool::YtDlp, shipped(Tool::YtDlp).as_ref(), &Quiet, Mode::Check)
    }
}

struct Quiet;

impl Host for Quiet {
    fn known(&self, _: &Path) -> Option<Result<(), String>> {
        Some(Ok(()))
    }
    fn check(&self, _: &Path) -> Result<(), String> {
        Ok(())
    }
    fn hold(&self, _: &Path) {}
    fn report(&self, _: String) {}
}

/// The folders holding copies of yt-dlp `version`, any archive.
fn copies(w: &World, version: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(w.folder.root().join("yt-dlp")) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{version}_")))).collect();
    found.sort();
    found
}

/// The one folder holding yt-dlp `version`.
fn copy(w: &World, version: &str) -> PathBuf {
    let found = copies(w, version);
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].clone()
}

fn change(outcomes: &[t::Outcome]) -> &Result<Change, (ToolVersion, ToolError)> {
    &outcomes.iter().find(|o| o.tool == Tool::YtDlp).unwrap().result
}

#[cfg(unix)]
#[test]
fn a_signed_list_updates_the_tool_and_it_resolves_to_the_new_version() {
    let w = world();
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    assert_eq!(w.ytdlp(), None, "before: the shipped copy");
    let outcomes = w.check_with(&real_check).unwrap();
    assert_eq!(change(&outcomes), &Ok(Change::Updated { version: v("2026.12.01") }));
    let exe = w.ytdlp().unwrap();
    assert_eq!(exe, copy(&w, "2026.12.01").join("yt-dlp_linux"));
    let name = exe.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name, format!("2026.12.01_{}", &Sha256::of(&tool_zip("yt-dlp_linux", "2026.12.01", 0))[..12]), "named by version and archive");
    let out = std::process::Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "2026.12.01");
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&exe), 0o700);
        assert_eq!(mode(&exe.with_file_name("_internal").join("data.txt")), 0o600);
    }
    // The same list again changes nothing and downloads nothing.
    let before = w.server.hits();
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Nothing { in_use: Some(v("2026.12.01")) }));
    assert_eq!(w.server.hits() - before, 3, "after a restart: the pointer, the list and its signature");
}

#[test]
fn the_list_must_be_signed_with_the_built_in_key() {
    let w = world();
    let bytes = w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    let stranger = pair();
    w.server.put("/tools-1/tools.json.minisig", sign(&stranger, &bytes));
    assert_eq!(w.check(), Err(ToolsError::Signature(SignatureError::UnknownKey)), "another key");
    w.server.put("/tools-1/tools.json.minisig", sign(&w.key, &bytes));
    let mut tampered = bytes.clone();
    let at = tampered.windows(10).position(|win| win == b"2026.12.01").unwrap();
    tampered[at + 9] = b'9';
    w.server.put("/tools-1/tools.json", tampered);
    assert_eq!(w.check(), Err(ToolsError::Signature(SignatureError::Invalid)), "changed after signing");
    w.server.files.lock().unwrap().remove("/tools-1/tools.json.minisig");
    assert!(matches!(w.check(), Err(ToolsError::Fetch(UpdateError::Status { fetch: Fetch::ToolsListSignature, status: 404 }))), "unsigned");
    assert_eq!(w.ytdlp(), None, "nothing changed");
    let message = ToolsError::Signature(SignatureError::UnknownKey).to_string();
    assert!(message.contains("tools list") && !message.contains("update feed"), "{message}");
}

#[test]
fn an_older_list_is_refused_after_a_newer_one() {
    let w = world();
    let old = w.publish(5, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    let old_sig = sign(&w.key, &old);
    w.publish(6, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Updated { version: v("2026.12.05") }));
    // The pointer moved back to an older list, still validly signed in its release: nothing new,
    // and nothing fetched but the pointer.
    w.point("5\n");
    let before = w.server.hits();
    assert_eq!(w.check(), Ok(Vec::new()));
    assert_eq!(w.server.hits() - before, 1, "only the pointer");
    // The older list itself, played back to the updater: refused.
    let parsed = list::parse(&old, Transport::AllowLoopback).unwrap();
    let cx = Context { target: TARGET, shipped: &shipped, check: &accept, passed: &|_| {} };
    let mut no_fetch = |_: Tool, _: &Artifact, _: &Path| -> Result<(), UpdateError> { unreachable!("nothing is downloaded") };
    assert_eq!(t::apply(&w.folder, &parsed, &cx, &mut Attempts::default(), &mut no_fetch), Err(ToolsError::Replayed { got: 5, seen: 6 }));
    // The pointer moved on, but that release holds the older list.
    w.point("7\n");
    w.server.put("/tools-7/tools.json", old);
    w.server.put("/tools-7/tools.json.minisig", old_sig);
    assert_eq!(w.check(), Err(ToolsError::Mismatch { pointer: 7, list: 5 }));
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.05"));
    assert_eq!(w.folder.sequence(), 6);
}

#[test]
fn a_download_that_is_too_large_or_wrong_is_discarded() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    w.publish(1, "2026.12.01", false, &zip);
    let mut longer = zip.clone();
    longer.extend_from_slice(&[0; 4096]);
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.01.zip".into(), longer);
    let outcomes = w.check().unwrap();
    assert!(matches!(change(&outcomes), Err((_, ToolError::Update(UpdateError::TooLarge { fetch: Fetch::Tool, .. })))), "{outcomes:?}");
    let mut other = zip.clone();
    let last = other.len() - 30;
    other[last] ^= 0xff;
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.01.zip".into(), other);
    let outcomes = w.check().unwrap();
    assert!(matches!(change(&outcomes), Err((_, ToolError::Update(UpdateError::Hash)))), "{outcomes:?}");
    assert_eq!(w.ytdlp(), None, "the shipped copy still runs");
    assert!(copies(&w, "2026.12.01").is_empty());
    let message = change(&outcomes).as_ref().unwrap_err().1.to_string();
    assert!(message.contains("SHA-256"), "{message}");
}

#[test]
fn an_interrupted_download_or_unpack_leaves_the_previous_version_in_use() {
    let w = world();
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    w.check().unwrap();
    let previous = w.ytdlp().unwrap();
    // The connection drops part way.
    let zip = tool_zip("yt-dlp_linux", "2026.12.05", 0);
    w.publish(2, "2026.12.05", false, &zip);
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.05.zip".into(), zip[..zip.len() / 2].to_vec());
    assert!(change(&w.check().unwrap()).is_err());
    assert_eq!(w.ytdlp(), Some(previous.clone()));
    // A crash part way through unpacking: what it left is never used, and cleared next time.
    let half = w.folder.root().join(".tmp").join("yt-dlp-1-1");
    std::fs::create_dir_all(half.join("_internal")).unwrap();
    std::fs::write(half.join("yt-dlp_linux"), "half").unwrap();
    let unmarked = w.folder.root().join("yt-dlp").join(Slot::new(&v("2026.12.05"), &Sha256::of(&zip)).dir_name());
    std::fs::create_dir_all(&unmarked).unwrap();
    std::fs::write(unmarked.join("yt-dlp_linux"), "half").unwrap();
    assert_eq!(w.ytdlp(), Some(previous));
    w.server.lie.lock().unwrap().clear();
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Updated { version: v("2026.12.05") }));
    assert!(!half.exists(), "the leftover is cleared");
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.05"));
}

#[test]
fn hostile_archives_are_refused_before_anything_runs() {
    let w = world();
    let mut out = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut out);
    z.start_file("yt-dlp_linux", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.start_file("../../escaped", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.finish().unwrap();
    w.publish(1, "2026.12.01", false, &out.into_inner());
    let ran = Mutex::new(false);
    let check = |_: &Path| {
        *ran.lock().unwrap() = true;
        Ok(())
    };
    assert!(matches!(change(&w.check_with(&check).unwrap()), Err((_, ToolError::Update(UpdateError::Archive { .. })))));
    assert!(!*ran.lock().unwrap(), "never started");
    assert!(!w.folder.root().parent().unwrap().join("escaped").exists());
    assert_eq!(w.ytdlp(), None);
}

#[cfg(unix)]
#[test]
fn a_version_that_fails_its_start_up_check_is_not_used_or_tried_again() {
    let w = world();
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    w.check_with(&real_check).unwrap();
    w.publish(2, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 1));
    let outcomes = w.check_with(&real_check).unwrap();
    assert!(matches!(change(&outcomes), Err((version, ToolError::SelfCheck(_))) if *version == v("2026.12.05")), "{outcomes:?}");
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.01"), "the previous one");
    assert!(copies(&w, "2026.12.05").is_empty());
    let before = w.server.hits();
    w.check_with(&real_check).unwrap();
    assert_eq!(w.server.hits() - before, 3, "not downloaded again: the pointer, the list and its signature");
    let message = format!("Couldn't update yt-dlp to 2026.12.05: {}", change(&outcomes).as_ref().unwrap_err().1);
    assert!(message.contains("didn't start"), "{message}");
}

#[test]
fn a_rollback_list_moves_users_back_and_a_later_list_moves_them_on() {
    let w = world();
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    w.check().unwrap();
    w.publish(2, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    w.check().unwrap();
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.05"));
    // 2026.12.05 turns out bad: CI holds yt-dlp at 2026.12.01 with a newer list.
    w.publish(3, "2026.12.01", true, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::RolledBack { version: v("2026.12.01") }));
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.01"));
    assert_eq!(managed::read_pointer(w.folder.root(), Tool::YtDlp).previous, None, "no falling back onto the bad one");
    // Pointing back at the bad list, though its release is still there, changes nothing.
    w.point("2\n");
    assert_eq!(w.check(), Ok(Vec::new()));
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.01"));
    w.point("3\n");
    // Even below the shipped version, then back to the shipped one.
    w.publish(4, "2026.11.01", true, &tool_zip("yt-dlp_linux", "2026.11.01", 0));
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::RolledBack { version: v("2026.11.01") }));
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.11.01"));
    w.publish(5, "2026.11.23", true, &tool_zip("yt-dlp_linux", "2026.11.23", 0));
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Shipped));
    assert_eq!(w.ytdlp(), None);
    // The next ordinary list moves on.
    w.publish(6, "2026.12.09", false, &tool_zip("yt-dlp_linux", "2026.12.09", 0));
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Updated { version: v("2026.12.09") }));
    assert!(!managed::read_pointer(w.folder.root(), Tool::YtDlp).pinned);
}

#[test]
fn a_version_in_use_is_kept_until_released() {
    let w = world();
    for (seq, ver) in [(1, "2026.12.01"), (2, "2026.12.05")] {
        w.publish(seq, ver, false, &tool_zip("yt-dlp_linux", ver, 0));
        w.check().unwrap();
    }
    // A play (here or in another ghost-tv) runs 2026.12.01, now the previous version.
    let oldest = copy(&w, "2026.12.01");
    let held = managed::hold_shared(&oldest).unwrap();
    w.publish(3, "2026.12.09", false, &tool_zip("yt-dlp_linux", "2026.12.09", 0));
    w.check().unwrap();
    assert!(oldest.join("yt-dlp_linux").exists(), "not removed while in use");
    drop(held);
    w.publish(4, "2026.12.10", false, &tool_zip("yt-dlp_linux", "2026.12.10", 0));
    w.check().unwrap();
    assert!(!oldest.exists(), "removed once free");
    let left: Vec<PathBuf> = std::fs::read_dir(w.folder.root().join("yt-dlp")).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    let mut left = left;
    left.sort();
    assert_eq!(left, [copy(&w, "2026.12.09"), copy(&w, "2026.12.10")], "current and previous");
}

#[test]
fn two_ghost_tvs_updating_at_once_do_not_collide() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    let bytes = w.publish(1, "2026.12.01", false, &zip);
    let parsed = list::parse(&bytes, Transport::AllowLoopback).unwrap();
    let started = Arc::new(std::sync::Barrier::new(2));
    let (folder, list_a, gate) = (w.folder.clone(), parsed.clone(), started.clone());
    let zip_a = zip.clone();
    let slow = std::thread::spawn(move || {
        let cx = Context { target: TARGET, shipped: &shipped, check: &accept, passed: &|_| {} };
        t::apply(&folder, &list_a, &cx, &mut Attempts::default(), &mut |_, _: &Artifact, dest: &Path| {
            gate.wait();
            std::thread::sleep(Duration::from_millis(300));
            std::fs::write(dest, &zip_a).map_err(|e| UpdateError::io("write", dest, &e))
        })
    });
    started.wait();
    let cx = Context { target: TARGET, shipped: &shipped, check: &accept, passed: &|_| {} };
    let second = t::apply(&w.folder, &parsed, &cx, &mut Attempts::default(), &mut |_, _: &Artifact, dest: &Path| std::fs::write(dest, &zip).map_err(|e| UpdateError::io("write", dest, &e)));
    assert_eq!(second, Err(ToolsError::Busy), "the other one does the work");
    assert_eq!(change(&slow.join().unwrap().unwrap()), &Ok(Change::Updated { version: v("2026.12.01") }));
    assert!(w.ytdlp().is_some());
}

#[test]
fn turned_off_it_checks_nothing_and_turned_on_it_checks() {
    let w = world();
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    let store = ghost_update::state::Store::new(w.folder.root().parent().unwrap().join("tools-update.json"));
    let config = Config {
        source: w.source(),
        transport: Transport::AllowLoopback,
        keys: w.keys.clone(),
        folder: w.folder.clone(),
        target: TARGET.into(),
        running: Version::parse("0.1.0").unwrap(),
        store,
        enabled: false,
        first_check: Duration::ZERO,
        interval: Duration::from_secs(3600),
        retry: Duration::from_secs(60),
    };
    let service = Service::start(config, || {});
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.server.hits(), 0, "off: nothing is asked");
    service.send(Command::Enabled(true));
    let mut checked = false;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(50));
        if service.events().iter().any(|e| matches!(e, Event::Checked { .. })) {
            checked = true;
            break;
        }
    }
    assert!(checked, "on: it checks");
    assert!(w.server.hits() >= 2);
}
#[test]
fn a_broken_entry_is_downloaded_once_per_list() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    w.publish(1, "2026.12.01", false, &zip);
    let mut other = zip.clone();
    let last = other.len() - 30;
    other[last] ^= 0xff;
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.01.zip".into(), other);
    let mut attempts = Attempts::default();
    let before = w.server.hits();
    for _ in 0..3 {
        let outcomes = w.check_keeping(&accept, &mut attempts).unwrap();
        assert!(matches!(change(&outcomes), Err((_, ToolError::Update(UpdateError::Hash)))), "{outcomes:?}");
    }
    assert_eq!(w.server.hits() - before, 3 + 1 + 1 + 1, "the pointer each time; the list, its signature and the archive once");
    // A new list (here the same entry, signed again) gets one more try.
    w.publish(2, "2026.12.01", false, &zip);
    let before = w.server.hits();
    w.check_keeping(&accept, &mut attempts).unwrap();
    assert_eq!(w.server.hits() - before, 4);
}

#[cfg(unix)]
#[test]
fn a_rollback_to_a_version_that_failed_here_goes_to_the_shipped_copy() {
    let w = world();
    // 2026.12.01 doesn't start on this machine; 2026.12.05 does, and turns out bad for everyone.
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 1));
    assert!(matches!(change(&w.check_with(&real_check).unwrap()), Err((_, ToolError::SelfCheck(_)))));
    w.publish(2, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    w.check_with(&real_check).unwrap();
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.05"));
    // The list rolls back to 2026.12.01, which can't run here: off 2026.12.05 all the same.
    w.publish(3, "2026.12.01", true, &tool_zip("yt-dlp_linux", "2026.12.01", 1));
    assert_eq!(change(&w.check_with(&real_check).unwrap()), &Ok(Change::Shipped));
    assert_eq!(w.ytdlp(), None);
}

#[cfg(unix)]
#[test]
fn a_failure_belongs_to_its_archive() {
    let w = world();
    w.publish(1, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 1));
    assert!(change(&w.check_with(&real_check).unwrap()).is_err());
    // The same version rebuilt (another archive): tried, not skipped as failed.
    let fixed = tool_zip("yt-dlp_linux", "2026.12.05", 0);
    w.publish(2, "2026.12.05", false, &fixed);
    assert_eq!(change(&w.check_with(&real_check).unwrap()), &Ok(Change::Updated { version: v("2026.12.05") }));
}

#[test]
fn an_archive_naming_the_apps_own_files_is_refused() {
    use zip::write::SimpleFileOptions;
    for reserved in [".lock", ".ghost-tv-tool"] {
        let w = world();
        let mut out = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut out);
        z.start_file("yt-dlp_linux", SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
        z.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        z.add_symlink(reserved, "yt-dlp_linux", SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
        w.publish(1, "2026.12.01", false, &out.into_inner());
        assert!(matches!(change(&w.check().unwrap()), Err((_, ToolError::Update(UpdateError::Archive { .. })))), "{reserved}");
        assert_eq!(w.ytdlp(), None);
    }
}

#[test]
fn sequences_are_kept_per_epoch_and_bounded() {
    let w = world();
    w.publish(1_796_472_000, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    w.check().unwrap();
    let kept = std::fs::read_to_string(w.folder.root().join(format!(".sequence-{}", list::SEQUENCE_EPOCH))).unwrap();
    assert_eq!(kept.trim(), "sequence 1796472000");
    // Signed with milliseconds by mistake: refused at the pointer, so it can't freeze this install.
    w.publish(1_796_472_000_000, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    assert_eq!(w.check(), Err(ToolsError::Pointer(PointerError::TooHigh)));
    assert_eq!(w.folder.sequence(), 1_796_472_000);
}

#[test]
fn a_new_version_is_usable_by_the_next_play_without_running_anything() {
    let w = world();
    w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    let passed = Mutex::new(Vec::new());
    let cx = Context { target: TARGET, shipped: &shipped, check: &accept, passed: &|exe| passed.lock().unwrap().push(exe.to_path_buf()) };
    t::check(&w.client, &w.keys, &w.source(), Transport::AllowLoopback, &w.folder, &cx, &mut Attempts::default(), &mut |_, _, _| {}).unwrap();
    let exe = copy(&w, "2026.12.01").join("yt-dlp_linux");
    assert_eq!(*passed.lock().unwrap(), vec![exe.clone()], "the checked program, at its final path");
    assert_eq!(managed::pick(w.folder.root(), Tool::YtDlp, shipped(Tool::YtDlp).as_ref(), &Quiet, Mode::Cached), Some(exe));
}

#[test]
fn a_list_signed_with_another_key_is_refused() {
    let w = world();
    let bytes = w.publish(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    // As if signed with the app update key: a key the tools keys don't hold.
    let update = pair();
    w.server.put("/tools-1/tools.json.minisig", sign(&update, &bytes));
    assert_eq!(w.check(), Err(ToolsError::Signature(SignatureError::UnknownKey)));
}

#[test]
fn a_re_published_archive_of_a_version_in_use_goes_in_beside_it() {
    let w = world();
    let first = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    w.publish(1, "2026.12.01", false, &first);
    w.check().unwrap();
    // A play holds it, as `pick` does.
    let held_dir = copy(&w, "2026.12.01");
    let held = managed::hold_shared(&held_dir).unwrap();
    // The same version, rebuilt: another archive.
    let second = {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut out);
        z.start_file("yt-dlp_linux", zip::write::SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
        z.write_all(b"#!/bin/sh\necho 2026.12.01 rebuilt\n").unwrap();
        z.finish().unwrap();
        out.into_inner()
    };
    w.publish(2, "2026.12.01", false, &second);
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Updated { version: v("2026.12.01") }), "installed while the other is held");
    let both = copies(&w, "2026.12.01");
    assert_eq!(both.len(), 2, "side by side: {both:?}");
    let pointer = managed::read_pointer(w.folder.root(), Tool::YtDlp);
    assert!(pointer.current.as_ref().is_some_and(|s| s.is(&Sha256::of(&second))), "switched to the new archive");
    assert!(w.ytdlp().unwrap().starts_with(w.folder.root().join("yt-dlp").join(Slot::new(&v("2026.12.01"), &Sha256::of(&second)).dir_name())));
    assert!(held_dir.exists(), "the held copy stays");
    drop(held);
    w.publish(3, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    w.check().unwrap();
    assert!(!held_dir.exists(), "removed once released and no longer current or previous");
}

#[test]
fn the_pointer_is_read_strictly() {
    let w = world();
    w.release(1, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    for (body, error) in [
        ("garbage\n", PointerError::NotDigits),
        ("-1\n", PointerError::NotDigits),
        (" 1\n", PointerError::NotDigits),
        ("1\r\n", PointerError::NotDigits),
        ("\u{feff}1\n", PointerError::NotDigits),
        ("1\nmore\n", PointerError::NotDigits),
        ("", PointerError::Empty),
        ("0\n", PointerError::LeadingZero),
        ("100000000001\n", PointerError::TooHigh),
    ] {
        w.point(body);
        assert_eq!(w.check(), Err(ToolsError::Pointer(error)), "{body:?}");
    }
    w.point(&format!("{}\n", "1".repeat(64)));
    assert!(matches!(w.check(), Err(ToolsError::Fetch(UpdateError::TooLarge { fetch: Fetch::ToolsPointer, .. }))), "read no further than a pointer can be");
    assert_eq!(w.ytdlp(), None);
    assert_eq!(w.folder.sequence(), 0);
    w.point("1\n");
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Updated { version: v("2026.12.01") }));
}

#[test]
fn the_same_pointer_fetches_nothing_new() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    w.publish(1, "2026.12.01", false, &zip);
    let mut attempts = Attempts::default();
    w.check_keeping(&accept, &mut attempts).unwrap();
    let before = w.server.hits();
    assert_eq!(change(&w.check_keeping(&accept, &mut attempts).unwrap()), &Ok(Change::Nothing { in_use: Some(v("2026.12.01")) }));
    assert_eq!(w.server.hits() - before, 1, "only the pointer");
    // A stale pointer (frozen, or not yet moved): a newer release nobody points at isn't taken.
    w.release(2, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    w.check_keeping(&accept, &mut attempts).unwrap();
    assert!(w.ytdlp().unwrap().to_string_lossy().contains("2026.12.01"));
    w.point("2\n");
    assert_eq!(change(&w.check_keeping(&accept, &mut attempts).unwrap()), &Ok(Change::Updated { version: v("2026.12.05") }));
}

#[test]
fn a_failed_download_is_retried_after_a_restart() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    w.publish(1, "2026.12.01", false, &zip);
    let mut wrong = zip.clone();
    let last = wrong.len() - 30;
    wrong[last] ^= 0xff;
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.01.zip".into(), wrong);
    let mut attempts = Attempts::default();
    assert!(matches!(change(&w.check_keeping(&accept, &mut attempts).unwrap()), Err((_, ToolError::Update(UpdateError::Hash)))));
    w.server.lie.lock().unwrap().clear();
    assert!(change(&w.check_keeping(&accept, &mut attempts).unwrap()).is_err(), "a wrong archive isn't fetched again this run");
    // A restart forgets this run's failures; the list is fetched again and the download retried.
    let mut restarted = Attempts::default();
    assert_eq!(change(&w.check_keeping(&accept, &mut restarted).unwrap()), &Ok(Change::Updated { version: v("2026.12.01") }));
}

#[test]
fn a_dropped_download_is_retried_on_the_next_check() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.01", 0);
    w.publish(1, "2026.12.01", false, &zip);
    // The connection drops part way: the server sends fewer bytes than the list's size.
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.01.zip".into(), zip[..zip.len() / 2].to_vec());
    let mut attempts = Attempts::default();
    let outcomes = w.check_keeping(&accept, &mut attempts).unwrap();
    let error = change(&outcomes).as_ref().unwrap_err().1.clone();
    assert!(!t::repeats(&error), "{error:?}");
    w.server.lie.lock().unwrap().clear();
    let before = w.server.hits();
    assert_eq!(change(&w.check_keeping(&accept, &mut attempts).unwrap()), &Ok(Change::Updated { version: v("2026.12.01") }), "same run, same Attempts");
    assert_eq!(w.server.hits() - before, 2, "the pointer and the archive; the list stays verified in memory");
}

#[test]
fn only_failures_that_would_repeat_are_remembered() {
    for error in [ToolError::SelfCheck("exit 1".into()), ToolError::Update(UpdateError::Hash), ToolError::Update(UpdateError::TooLarge { fetch: Fetch::Tool, limit: 1 }), ToolError::Update(UpdateError::Archive { detail: "x".into() })] {
        assert!(t::repeats(&error), "{error:?}");
    }
    for error in [
        ToolError::Update(UpdateError::Network { fetch: Fetch::Tool, detail: "reset".into() }),
        ToolError::Update(UpdateError::Status { fetch: Fetch::Tool, status: 503 }),
        ToolError::Update(UpdateError::Status { fetch: Fetch::Tool, status: 429 }),
        ToolError::Update(UpdateError::Size { expected: 10, actual: 5 }),
        ToolError::Update(UpdateError::Io { action: "write", path: PathBuf::from("/x"), detail: "disk full".into() }),
        ToolError::InUse,
    ] {
        assert!(!t::repeats(&error), "{error:?}");
    }
}

#[test]
fn a_pointer_below_the_taken_sequence_is_nothing_new() {
    let w = world();
    let zip = tool_zip("yt-dlp_linux", "2026.12.05", 0);
    w.publish(5, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    w.publish(6, "2026.12.05", false, &zip);
    let mut attempts = Attempts::default();
    // Sequence 6 is taken, but its download drops.
    w.server.lie.lock().unwrap().insert("/yt-dlp-2026.12.05.zip".into(), zip[..zip.len() / 2].to_vec());
    assert!(change(&w.check_keeping(&accept, &mut attempts).unwrap()).is_err());
    assert_eq!(w.folder.sequence(), 6);
    // A stale cache serves the older pointer: no error, and the list taken is applied again.
    w.point("5\n");
    w.server.lie.lock().unwrap().clear();
    assert_eq!(change(&w.check_keeping(&accept, &mut attempts).unwrap()), &Ok(Change::Updated { version: v("2026.12.05") }));
    assert_eq!(w.folder.sequence(), 6, "never lowered");
    // After a restart there's no list in memory: nothing to do, still no error.
    assert_eq!(w.check_keeping(&accept, &mut Attempts::default()), Ok(Vec::new()));
}

#[test]
fn the_service_shows_no_problem_for_an_older_pointer() {
    let w = world();
    w.publish(6, "2026.12.05", false, &tool_zip("yt-dlp_linux", "2026.12.05", 0));
    w.check().unwrap();
    w.point("5\n");
    let store = ghost_update::state::Store::new(w.folder.root().parent().unwrap().join("tools-update.json"));
    let config = Config {
        source: w.source(),
        transport: Transport::AllowLoopback,
        keys: w.keys.clone(),
        folder: w.folder.clone(),
        target: TARGET.into(),
        running: Version::parse("0.1.0").unwrap(),
        store,
        enabled: true,
        first_check: Duration::from_secs(3600),
        interval: Duration::from_secs(3600),
        retry: Duration::from_secs(3600),
    };
    let service = Service::start(config, || {});
    service.send(Command::Check { manual: true });
    let mut seen = None;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(20));
        if let Some(e) = service.events().into_iter().find(|e| !matches!(e, Event::Checking { .. })) {
            seen = Some(e);
            break;
        }
    }
    assert!(matches!(seen, Some(Event::Checked { ref outcomes, .. }) if outcomes.is_empty()), "{seen:?}");
}

#[test]
fn a_pointer_ahead_of_its_release_is_not_yet_an_error() {
    let w = world();
    w.point("3\n");
    let error = w.check().unwrap_err();
    assert!(matches!(error, ToolsError::Fetch(UpdateError::Status { fetch: Fetch::ToolsList, status: 404 })), "{error:?}");
    assert!(error.not_yet(), "retried soon, not shown");
    w.server.files.lock().unwrap().remove("/latest");
    let error = w.check().unwrap_err();
    assert!(error.not_yet(), "no pointer yet either: {error:?}");
    assert!(!ToolsError::Mismatch { pointer: 3, list: 2 }.not_yet());
    assert!(!ToolsError::Fetch(UpdateError::Status { fetch: Fetch::ToolsList, status: 500 }).not_yet());
    // The release appears.
    w.release(3, "2026.12.01", false, &tool_zip("yt-dlp_linux", "2026.12.01", 0));
    w.point("3\n");
    assert_eq!(change(&w.check().unwrap()), &Ok(Change::Updated { version: v("2026.12.01") }));
}

#[test]
fn the_service_says_not_yet_once_then_fails() {
    let w = world();
    w.point("3\n");
    let store = ghost_update::state::Store::new(w.folder.root().parent().unwrap().join("tools-update.json"));
    let config = Config {
        source: w.source(),
        transport: Transport::AllowLoopback,
        keys: w.keys.clone(),
        folder: w.folder.clone(),
        target: TARGET.into(),
        running: Version::parse("0.1.0").unwrap(),
        store,
        enabled: true,
        first_check: Duration::from_secs(3600),
        interval: Duration::from_secs(3600),
        retry: Duration::from_secs(3600),
    };
    let service = Service::start(config, || {});
    let mut seen = Vec::new();
    for _ in 0..3 {
        service.send(Command::Check { manual: false });
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(20));
            let events = service.events();
            if let Some(last) = events.into_iter().find(|e| !matches!(e, Event::Checking { .. })) {
                seen.push(last);
                break;
            }
        }
    }
    assert!(matches!(seen[..], [Event::NotYet { manual: false }, Event::CheckFailed { .. }, Event::CheckFailed { .. }]), "{seen:?}");
}