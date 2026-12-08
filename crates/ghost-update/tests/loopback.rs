//! The updater end to end against a loopback feed. Keys are made per test and never kept.

// allow-unwrap-in-tests covers only #[test] functions; the helpers here are test code too.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ghost_update::appimage::AppImage;
use ghost_update::http::{Client, Sha256};
use ghost_update::service::check;
use ghost_update::state::Store;
use ghost_update::{Bucket, Command, Config, Decision, Event, Fetch, Install, Keys, Next, Policy, Service, SignatureError, Transport, UpdateError, Version};

const TARGET: &str = "linux-x86_64";

type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Serves each path's bytes, with an `ETag` from their hash and 304 on a match.
struct Server {
    base: String,
    files: Files,
    hits: Arc<Mutex<HashMap<String, u32>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let files: Files = Arc::default();
        let hits: Arc<Mutex<HashMap<String, u32>>> = Arc::default();
        let (f, h) = (files.clone(), hits.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (f, h) = (f.clone(), h.clone());
                std::thread::spawn(move || serve(stream, &f, &h));
            }
        });
        Self { base, files, hits }
    }

    fn put(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.to_owned(), bytes.into());
    }

    fn remove(&self, path: &str) {
        self.files.lock().unwrap().remove(path);
    }

    fn hits(&self, path: &str) -> u32 {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

fn serve(stream: std::net::TcpStream, files: &Files, hits: &Mutex<HashMap<String, u32>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).ok();
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut if_none_match = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("if-none-match")
        {
            if_none_match = Some(value.trim().to_owned());
        }
    }
    *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
    let body = files.lock().unwrap().get(&path).cloned();
    let mut out = stream;
    let response = match body {
        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        Some(body) => {
            let etag = format!("\"{}\"", Sha256::of(&body));
            if if_none_match.as_deref() == Some(etag.as_str()) {
                format!("HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nConnection: close\r\n\r\n").into_bytes()
            } else {
                let mut r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: {etag}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
                r.extend_from_slice(&body);
                r
            }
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
    minisign::sign(Some(&p.pk), &p.sk, std::io::Cursor::new(data), None, None).unwrap().into_string()
}

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

fn publish(server: &Server, key: &Pair, version: &str, artifact: &[u8], edit: impl FnOnce(&mut serde_json::Value)) {
    let mut feed = serde_json::json!({
        "schema": 1,
        "app": "ghost-tv",
        "channel": "stable",
        "version": version,
        "targets": {
            TARGET: { "url": server.url("/ghost-tv.AppImage"), "size": artifact.len(), "sha256": Sha256::of(artifact), "rollout_percent": 100 }
        }
    });
    edit(&mut feed);
    let bytes = serde_json::to_vec(&feed).unwrap();
    server.put("/stable.json.minisig", sign(key, &bytes));
    server.put("/stable.json", bytes);
    server.put("/ghost-tv.AppImage", artifact.to_vec());
}

struct World {
    server: Server,
    current: Pair,
    spare: Pair,
    keys: Keys,
    client: Client,
}

fn world() -> World {
    let (current, spare) = (pair(), pair());
    let keys = Keys::from_text(&current.public, &spare.public).unwrap();
    World { server: Server::start(), current, spare, keys, client: Client::new(Transport::AllowLoopback, &v("0.1.0")) }
}

impl World {
    fn check(&self) -> Result<Decision, UpdateError> {
        check(&self.client, &self.keys, &self.server.url("/stable.json"), Transport::AllowLoopback, &v("0.1.0"), TARGET, Bucket::new(0).unwrap())
    }
}

#[test]
fn checks_a_signed_feed_and_refuses_the_rest() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    assert!(matches!(w.check(), Ok(Decision::Update(o)) if o.version == v("0.2.0")));

    publish(&w.server, &w.spare, "0.2.1", b"new", |_| {});
    assert!(matches!(w.check(), Ok(Decision::Update(o)) if o.version == v("0.2.1")), "the spare key verifies too");

    publish(&w.server, &pair(), "0.2.2", b"new", |_| {});
    assert_eq!(w.check(), Err(UpdateError::Signature(SignatureError::UnknownKey)), "a stranger's key");

    publish(&w.server, &w.current, "0.2.3", b"new", |_| {});
    let tampered = String::from_utf8(w.server.files.lock().unwrap()["/stable.json"].clone()).unwrap().replace("0.2.3", "9.9.9");
    w.server.put("/stable.json", tampered);
    assert_eq!(w.check(), Err(UpdateError::Signature(SignatureError::Invalid)), "a feed changed after signing");

    publish(&w.server, &w.current, "0.2.4", b"new", |_| {});
    w.server.remove("/stable.json.minisig");
    assert_eq!(w.check(), Err(UpdateError::Status { fetch: Fetch::Signature, status: 404 }), "unsigned");

    w.server.remove("/stable.json");
    assert_eq!(w.check(), Err(UpdateError::Status { fetch: Fetch::Feed, status: 404 }));

    publish(&w.server, &w.current, "0.1.0", b"same", |_| {});
    assert_eq!(w.check(), Ok(Decision::UpToDate));
}

#[test]
fn an_unchanged_feed_is_revalidated_not_downloaded_again() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    w.check().unwrap();
    w.check().unwrap();
    assert_eq!((w.server.hits("/stable.json"), w.server.hits("/stable.json.minisig")), (2, 1), "the second check got a 304 and kept the signature");
}

#[test]
fn downloads_are_checked_against_the_signed_feed() {
    let w = world();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("download");
    let target = |size: u64, sha256: String| ghost_update::Target { url: w.server.url("/ghost-tv.AppImage"), size, sha256, rollout_percent: 100, required: false };
    w.server.put("/ghost-tv.AppImage", b"0123456789".to_vec());
    let mut seen = Vec::new();
    w.client.download(&target(10, Sha256::of(b"0123456789")), &dest, &mut |done, total| seen.push((done, total))).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"0123456789");
    assert_eq!(seen.first(), Some(&(0, 10)));
    assert_eq!(seen.last(), Some(&(10, 10)));

    let wrong_hash = w.client.download(&target(10, Sha256::of(b"something else")), &dest, &mut |_, _| {});
    assert_eq!(wrong_hash, Err(UpdateError::Hash));
    assert!(!dest.exists(), "a refused download leaves nothing behind");
    let short = w.client.download(&target(11, Sha256::of(b"0123456789")), &dest, &mut |_, _| {});
    assert_eq!(short, Err(UpdateError::Size { expected: 11, actual: 10 }));
    let long = w.client.download(&target(9, Sha256::of(b"0123456789")), &dest, &mut |_, _| {});
    assert_eq!(long, Err(UpdateError::TooLarge { fetch: Fetch::Download, limit: 9 }));
    assert!(!dest.exists());
}

fn service(w: &World, dir: &Path, auto: bool) -> (Service, mpsc::Receiver<()>, AppImage) {
    let image = AppImage::new(dir.join("ghost-tv.AppImage"));
    std::fs::write(image.path(), b"old").unwrap();
    let config = Config {
        feed_url: w.server.url("/stable.json"),
        transport: Transport::AllowLoopback,
        keys: w.keys.clone(),
        running: v("0.1.0"),
        target: TARGET.into(),
        install: Install::AppImage(image.clone()),
        store: Store::new(dir.join("state").join("update.json")),
        policy: Policy { check: true, auto },
        first_check: Duration::from_secs(3600),
        interval: Duration::from_secs(3600),
    };
    let (wake, woken) = mpsc::channel();
    let service = Service::start(config, move || {
        wake.send(()).ok();
    });
    (service, woken, image)
}

/// [`service`] with automatic updates on, after `saved` changed what the store holds.
fn service_with_store(w: &World, dir: &Path, saved: impl FnOnce(&mut ghost_update::state::Saved)) -> (Service, mpsc::Receiver<()>, AppImage) {
    Store::new(dir.join("state").join("update.json")).update(saved);
    service(w, dir, true)
}

fn until(service: &Service, woken: &mpsc::Receiver<()>, done: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut all = Vec::new();
    while woken.recv_timeout(Duration::from_secs(20)).is_ok() {
        all.extend(service.events());
        if all.iter().any(&done) {
            return all;
        }
    }
    panic!("timed out; events so far: {all:?}");
}

#[test]
fn off_notifies_and_update_replaces_in_place() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, image) = service(&w, dir.path(), false);
    service.send(Command::Check { manual: true });
    let events = until(&service, &woken, |e| matches!(e, Event::Checked { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Notify(o), .. } if o.version == v("0.2.0"))), "{events:?}");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(w.server.hits("/ghost-tv.AppImage"), 0, "off: nothing downloads by itself");
    assert_eq!(std::fs::read(image.path()).unwrap(), b"old");
    assert!(Store::new(dir.path().join("state").join("update.json")).load().last_check.is_some(), "the check time is kept");

    service.send(Command::Install);
    let events = until(&service, &woken, |e| matches!(e, Event::Ready { .. } | Event::Failed { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Ready { version, .. } if *version == v("0.2.0"))), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, Event::Downloading { .. })));
    assert_eq!(std::fs::read(image.path()).unwrap(), b"new", "replaced in place");
    assert_eq!(std::fs::read(image.previous()).unwrap(), b"old", "the previous version kept until the new one starts");
}

#[test]
fn on_fetches_and_replaces_in_the_background() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, image) = service(&w, dir.path(), true);
    service.send(Command::Check { manual: false });
    let events = until(&service, &woken, |e| matches!(e, Event::Ready { .. } | Event::Failed { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Fetch(_), .. })), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, Event::Ready { .. })), "{events:?}");
    assert_eq!(std::fs::read(image.path()).unwrap(), b"new");
    assert_eq!(image.start(&v("0.2.0")), ghost_update::Start::Trial { from: v("0.1.0"), to: v("0.2.0") });
}

#[test]
fn a_bad_download_leaves_the_app_as_it_was() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    w.server.put("/ghost-tv.AppImage", b"bad".to_vec());
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, image) = service(&w, dir.path(), true);
    service.send(Command::Check { manual: false });
    let events = until(&service, &woken, |e| matches!(e, Event::Ready { .. } | Event::Failed { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Failed { error: UpdateError::Hash, .. })), "{events:?}");
    assert_eq!(std::fs::read(image.path()).unwrap(), b"old");
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!names.iter().any(|n| n.contains("previous") || n.contains(".update")), "nothing left behind: {names:?}");
}

#[test]
fn turning_automatic_updates_on_fetches_what_was_offered() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, image) = service(&w, dir.path(), false);
    service.send(Command::Check { manual: false });
    until(&service, &woken, |e| matches!(e, Event::Checked { .. }));
    service.send(Command::Policy(Policy { check: true, auto: true }));
    until(&service, &woken, |e| matches!(e, Event::Ready { .. }));
    assert_eq!(std::fs::read(image.path()).unwrap(), b"new");
}

#[test]
fn a_rolled_back_version_is_not_fetched_by_itself_again() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, image) = service(&w, dir.path(), true);
    service.send(Command::Refuse(v("0.2.0")));
    service.send(Command::Check { manual: false });
    let events = until(&service, &woken, |e| matches!(e, Event::Checked { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Notify(_), .. })), "{events:?}");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(std::fs::read(image.path()).unwrap(), b"old");
    // Asked for, it's fetched all the same, and the refusal goes.
    service.send(Command::Install);
    let events = until(&service, &woken, |e| matches!(e, Event::Ready { .. } | Event::Failed { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Ready { .. })), "{events:?}");
    assert_eq!(std::fs::read(image.path()).unwrap(), b"new");
    assert_eq!(Store::new(dir.path().join("state").join("update.json")).load().refused, None);
}

#[test]
fn a_version_that_answered_too_slowly_is_fetched_by_itself_once_more() {
    let w = world();
    publish(&w.server, &w.current, "0.2.0", b"new", |_| {});
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, _image) = service(&w, dir.path(), true);
    let store = Store::new(dir.path().join("state").join("update.json"));
    service.send(Command::NoAnswer(v("0.2.0")));
    service.send(Command::Check { manual: false });
    let events = until(&service, &woken, |e| matches!(e, Event::Checked { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Fetch(_), .. })), "once more by itself: {events:?}");
    assert_eq!((store.load().slow.as_deref(), store.load().refused.as_deref()), (Some("0.2.0"), None));
    // Too slow a second time: offered, not fetched.
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, _image) = service_with_store(&w, dir.path(), |s| s.slow = Some("0.2.0".into()));
    service.send(Command::NoAnswer(v("0.2.0")));
    service.send(Command::Check { manual: false });
    let events = until(&service, &woken, |e| matches!(e, Event::Checked { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Notify(_), .. })), "{events:?}");
    assert_eq!(Store::new(dir.path().join("state").join("update.json")).load().refused.as_deref(), Some("0.2.0"));
}
