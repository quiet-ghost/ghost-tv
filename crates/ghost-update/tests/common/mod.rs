//! A loopback server, throwaway keys and a running [`Service`], for the updater's end-to-end tests.

// Each test binary uses its own part of this, and allow-unwrap-in-tests covers only #[test]
// functions; these helpers are test code too.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ghost_update::appimage::AppImage;
use ghost_update::http::Sha256;
use ghost_update::state::Store;
use ghost_update::{Config, Event, Install, Keys, Policy, Probe, Service, Source, Transport, UpdateError, Version};

pub const TARGET: &str = "linux-x86_64";

#[derive(Clone)]
enum Reply {
    /// Served with its length and an `ETag`.
    File(Vec<u8>),
    /// Written as it is, then the connection closes: a response that lies or stops short.
    Raw(Vec<u8>),
}

type Files = Arc<Mutex<HashMap<String, Reply>>>;

/// Serves each path's bytes, with an `ETag` from their hash and 304 on a match.
pub struct Server {
    base: String,
    files: Files,
    hits: Arc<Mutex<HashMap<String, u32>>>,
}

impl Server {
    pub fn start() -> Self {
        Self::on(TcpListener::bind("127.0.0.1:0").unwrap())
    }

    pub fn on(listener: TcpListener) -> Self {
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

    pub fn put(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.to_owned(), Reply::File(bytes.into()));
    }

    /// A `200` claiming `length` bytes and sending `body`.
    pub fn put_claiming(&self, path: &str, length: usize, body: &[u8]) {
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").into_bytes();
        response.extend_from_slice(body);
        self.files.lock().unwrap().insert(path.to_owned(), Reply::Raw(response));
    }

    /// What [`Server::put`] left at `path`.
    pub fn get(&self, path: &str) -> Vec<u8> {
        match self.files.lock().unwrap().get(path) {
            Some(Reply::File(bytes)) => bytes.clone(),
            _ => panic!("no file at {path}"),
        }
    }

    pub fn remove(&self, path: &str) {
        self.files.lock().unwrap().remove(path);
    }

    pub fn hits(&self, path: &str) -> u32 {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    pub fn url(&self, path: &str) -> String {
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
    let reply = files.lock().unwrap().get(&path).cloned();
    let mut out = stream;
    let response = match reply {
        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        Some(Reply::Raw(response)) => response,
        Some(Reply::File(body)) => {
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

pub struct Pair {
    pub public: String,
    pk: minisign::PublicKey,
    sk: minisign::SecretKey,
}

pub fn pair() -> Pair {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    Pair { public: kp.pk.to_base64(), pk: kp.pk, sk: kp.sk }
}

pub fn sign(p: &Pair, data: &[u8]) -> String {
    minisign::sign(Some(&p.pk), &p.sk, std::io::Cursor::new(data), None, None).unwrap().into_string()
}

pub fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

/// A probe for downloads that aren't programs.
pub fn accepts(_: &Path, _: &Version) -> Result<(), UpdateError> {
    Ok(())
}

/// What a [`Service`] over a fresh AppImage is made of.
pub struct Setup {
    pub source: Source,
    pub keys: Keys,
    pub running: Version,
    pub probe: Probe,
    pub auto: bool,
}

/// The AppImage in `dir` holds `old`; the checks happen when asked.
pub fn start(setup: Setup, dir: &Path) -> (Service, mpsc::Receiver<()>, AppImage) {
    start_every(setup, Duration::from_secs(3600), dir)
}

/// [`start`], with timed checks `interval` apart once the first has been asked for.
pub fn start_every(setup: Setup, interval: Duration, dir: &Path) -> (Service, mpsc::Receiver<()>, AppImage) {
    let image = AppImage::new(dir.join("ghost-tv.AppImage"));
    std::fs::write(image.path(), b"old").unwrap();
    let config = Config {
        source: setup.source,
        transport: Transport::AllowLoopback,
        keys: setup.keys,
        running: setup.running,
        target: TARGET.into(),
        install: Install::AppImage(image.clone()),
        probe: setup.probe,
        store: Store::new(dir.join("state").join("update.json")),
        policy: Policy { check: true, auto: setup.auto },
        first_check: Duration::from_secs(3600),
        interval,
    };
    let (wake, woken) = mpsc::channel();
    let service = Service::start(config, move || {
        wake.send(()).ok();
    });
    (service, woken, image)
}

pub fn until(service: &Service, woken: &mpsc::Receiver<()>, done: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut all = Vec::new();
    while woken.recv_timeout(Duration::from_secs(20)).is_ok() {
        all.extend(service.events());
        if all.iter().any(&done) {
            return all;
        }
    }
    panic!("timed out; events so far: {all:?}");
}
