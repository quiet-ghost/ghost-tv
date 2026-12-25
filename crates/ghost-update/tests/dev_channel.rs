//! The dev channel end to end against a loopback server: the pointer, numbered builds, and nothing
//! crossing between the channels.

// allow-unwrap-in-tests covers only #[test] functions; the helpers here are test code too.
#![allow(clippy::unwrap_used)]

mod common;

use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use common::{Pair, Server, Setup, TARGET, pair, sign, until, v};
use ghost_update::appimage::AppImage;
use ghost_update::http::{Client, Sha256};
use ghost_update::marker::{self, Marker, Stage};
use ghost_update::service::check;
use ghost_update::state::Store;
use ghost_update::tools::PointerError;
use ghost_update::{Bucket, Channel, Command, Decision, Event, FeedError, Fetch, Keys, Next, Policy, Probe, Service, SignatureError, Source, Start, Transport, UpdateError, Version};

struct World {
    server: Server,
    stable: (Pair, Pair),
    dev: (Pair, Pair),
}

fn world() -> World {
    World { server: Server::start(), stable: (pair(), pair()), dev: (pair(), pair()) }
}

fn feed_path(n: u64) -> String {
    format!("/dev/dev-{n}/dev.json")
}

fn image_path(n: u64) -> String {
    format!("/dev/dev-{n}/ghost-tv.AppImage")
}

impl World {
    fn keys(&self, channel: Channel) -> Keys {
        let (current, spare) = match channel {
            Channel::Stable => &self.stable,
            Channel::Dev => &self.dev,
        };
        Keys::from_text(channel, &current.public, &spare.public).unwrap()
    }

    fn source(&self) -> Source {
        Channel::Dev.test_source(&self.server.url("/dev"))
    }

    /// Puts build `n`'s signed feed and AppImage up, as `edit` leaves the feed; the pointer stays.
    fn release_as(&self, n: u64, key: &Pair, artifact: &[u8], edit: impl FnOnce(&mut serde_json::Value)) {
        let mut feed = serde_json::json!({
            "schema": 1,
            "app": "ghost-tv",
            "channel": "dev",
            "version": Version::dev(n).to_string(),
            "targets": {
                TARGET: { "url": self.server.url(&image_path(n)), "size": artifact.len(), "sha256": Sha256::of(artifact), "rollout_percent": 100 }
            }
        });
        edit(&mut feed);
        let bytes = serde_json::to_vec(&feed).unwrap();
        self.server.put(&format!("{}.minisig", feed_path(n)), sign(key, &bytes));
        self.server.put(&feed_path(n), bytes);
        self.server.put(&image_path(n), artifact.to_vec());
    }

    fn point(&self, n: u64) {
        self.server.put("/dev/latest", format!("{n}\n"));
    }

    fn publish(&self, n: u64, artifact: &[u8]) {
        self.release_as(n, &self.dev.0, artifact, |_| {});
        self.point(n);
    }

    fn check(&self, running: &str) -> Result<Decision, UpdateError> {
        let client = Client::new(Transport::AllowLoopback, &v(running));
        check(&client, &self.keys(Channel::Dev), &self.source(), Transport::AllowLoopback, &v(running), TARGET, Bucket::new(0).unwrap())
    }

    fn service(&self, running: &str, probe: Probe, dir: &Path) -> (Service, mpsc::Receiver<()>, AppImage) {
        common::start(Setup { source: self.source(), keys: self.keys(Channel::Dev), running: v(running), probe, auto: true }, dir)
    }
}

/// Asks for a check and waits for what became of it.
fn outcome(service: &Service, woken: &mpsc::Receiver<()>) -> Vec<Event> {
    service.send(Command::Check { manual: false });
    until(service, woken, |e| match e {
        Event::CheckFailed { .. } | Event::Ready { .. } | Event::Failed { .. } => true,
        Event::Checked { next, .. } => !matches!(next, Next::Fetch(_)),
        Event::Checking { .. } | Event::Downloading { .. } => false,
    })
}

/// Drops the service and waits for its worker to get through what it was sent.
fn finish(service: Service, woken: &mpsc::Receiver<()>) {
    drop(service);
    loop {
        match woken.recv_timeout(Duration::from_secs(20)) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the worker didn't end"),
        }
    }
}

/// The AppImage is as it was, with no download, marker or kept copy beside it.
fn assert_untouched(image: &AppImage, dir: &Path) {
    assert_eq!(std::fs::read(image.path()).unwrap(), b"old");
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n != "state").collect();
    names.sort();
    assert_eq!(names, ["ghost-tv.AppImage"]);
}

#[test]
fn a_dev_build_takes_the_next_one_in_the_background() {
    for (running, n) in [("0.0.0-dev-33", 34), ("0.0.0-dev-9", 10), ("0.0.0-dev-32-test", 32), ("0.0.0-dev-32-test", 33)] {
        let w = world();
        w.publish(n, b"new");
        let dir = tempfile::tempdir().unwrap();
        let (service, woken, image) = w.service(running, common::accepts, dir.path());
        let events = outcome(&service, &woken);
        assert!(events.iter().any(|e| matches!(e, Event::Ready { version, .. } if *version == Version::dev(n))), "{running}: {events:?}");
        assert_eq!(std::fs::read(image.path()).unwrap(), b"new", "{running}");
        assert_eq!(image.start(&Version::dev(n)), Start::Trial { from: v(running), to: Version::dev(n) });
    }
}

#[test]
fn an_older_build_and_the_spare_key() {
    let w = world();
    w.publish(31, b"new");
    assert_eq!(w.check("0.0.0-dev-32-test"), Ok(Decision::UpToDate), "older than the test build");
    w.release_as(33, &w.dev.1, b"new", |_| {});
    w.point(33);
    assert!(matches!(w.check("0.0.0-dev-32"), Ok(Decision::Update(o)) if o.version == Version::dev(33)), "signed with the spare after a rotation");
}

#[test]
fn a_stable_install_takes_nothing_of_the_dev_channel() {
    let w = world();
    let stable = |key: &Pair, channel: &str, version: &str| {
        let feed = serde_json::json!({ "schema": 1, "app": "ghost-tv", "channel": channel, "version": version, "targets": {} });
        let bytes = serde_json::to_vec(&feed).unwrap();
        w.server.put("/stable.json.minisig", sign(key, &bytes));
        w.server.put("/stable.json", bytes);
        let client = Client::new(Transport::AllowLoopback, &v("0.1.0"));
        let source = Channel::Stable.test_source(&w.server.url("/stable.json"));
        check(&client, &w.keys(Channel::Stable), &source, Transport::AllowLoopback, &v("0.1.0"), TARGET, Bucket::new(0).unwrap())
    };
    assert_eq!(stable(&w.stable.0, "stable", "0.2.0"), Ok(Decision::NoBuild { version: v("0.2.0") }), "the feed these cases change");
    assert_eq!(stable(&w.dev.0, "stable", "0.2.0"), Err(UpdateError::Signature(SignatureError::UnknownKey)), "signed with the dev key");
    assert_eq!(stable(&w.dev.1, "stable", "0.2.0"), Err(UpdateError::Signature(SignatureError::UnknownKey)));
    assert_eq!(stable(&w.stable.0, "dev", "0.2.0"), Err(UpdateError::Feed(FeedError::WrongChannel { found: "dev".into(), expected: Channel::Stable })));
    assert_eq!(stable(&w.stable.0, "stable", "0.0.0-dev-40"), Err(UpdateError::Feed(FeedError::WrongVersion { version: Version::dev(40), channel: Channel::Stable })));
}

#[test]
fn a_dev_install_takes_nothing_of_the_stable_channel() {
    let w = world();
    w.point(40);
    let refused = |key: &Pair, edit: &dyn Fn(&mut serde_json::Value), expected: UpdateError| {
        w.release_as(40, key, b"new", edit);
        assert_eq!(w.check("0.0.0-dev-39"), Err(expected));
    };
    refused(&w.stable.0, &|_| {}, UpdateError::Signature(SignatureError::UnknownKey));
    refused(&w.stable.1, &|_| {}, UpdateError::Signature(SignatureError::UnknownKey));
    let wrong_channel = FeedError::WrongChannel { found: "stable".into(), expected: Channel::Dev };
    refused(&w.dev.0, &|f| f["channel"] = "stable".into(), wrong_channel.into());
    for version in ["0.1.0", "0.0.0-dev-40-test"] {
        let wrong_version = FeedError::WrongVersion { version: v(version), channel: Channel::Dev };
        refused(&w.dev.0, &|f| f["version"] = version.into(), wrong_version.into());
    }
    w.release_as(40, &w.dev.0, b"new", |_| {});
    assert!(matches!(w.check("0.0.0-dev-39"), Ok(Decision::Update(_))), "unedited, it's taken");
}

#[test]
fn a_wrong_key_a_changed_feed_or_no_signature() {
    let w = world();
    w.point(40);
    w.release_as(40, &pair(), b"new", |_| {});
    assert_eq!(w.check("0.0.0-dev-39"), Err(UpdateError::Signature(SignatureError::UnknownKey)), "a stranger's key");

    w.release_as(40, &w.dev.0, b"new", |_| {});
    let tampered = String::from_utf8(w.server.get(&feed_path(40))).unwrap().replace(&Sha256::of(b"new"), &Sha256::of(b"other"));
    w.server.put(&feed_path(40), tampered);
    assert_eq!(w.check("0.0.0-dev-39"), Err(UpdateError::Signature(SignatureError::Invalid)), "changed after signing");

    w.release_as(40, &w.dev.0, b"new", |_| {});
    w.server.remove(&format!("{}.minisig", feed_path(40)));
    assert_eq!(w.check("0.0.0-dev-39"), Err(UpdateError::Status { fetch: Fetch::Signature, status: 404 }), "unsigned");
}

#[test]
fn a_pointer_that_isnt_ahead_fetches_no_feed() {
    let w = world();
    for n in [39, 40] {
        w.publish(n, b"new");
        assert_eq!(w.check("0.0.0-dev-40"), Ok(Decision::UpToDate), "pointer at {n}");
        assert_eq!((w.server.hits(&feed_path(n)), w.server.hits(&image_path(n))), (0, 0));
    }
    assert_eq!(w.server.hits("/dev/latest"), 2, "the pointer alone");
}

#[test]
fn a_replayed_feed_is_not_the_build_the_pointer_named() {
    let w = world();
    // Build 40's feed, properly signed, put up again where 42's belongs: newer than what runs.
    w.release_as(40, &w.dev.0, b"new", |_| {});
    for path in ["", ".minisig"] {
        w.server.put(&format!("{}{path}", feed_path(42)), w.server.get(&format!("{}{path}", feed_path(40))));
    }
    w.point(42);
    for running in ["0.0.0-dev-39", "0.0.0-dev-41"] {
        let error = w.check(running).unwrap_err();
        assert_eq!(error, UpdateError::Mismatch { pointed: 42, signed: Version::dev(40) }, "{running}");
    }
}

#[test]
fn a_pointer_that_cannot_be_read_is_an_error() {
    let w = world();
    let status = |status| UpdateError::Status { fetch: Fetch::Pointer, status };
    assert_eq!(w.check("0.0.0-dev-39"), Err(status(404)), "nothing published");
    for (body, error) in [
        (&b"<html>"[..], UpdateError::Pointer(PointerError::NotDigits)),
        (b"dev-40\n", UpdateError::Pointer(PointerError::NotDigits)),
        (b"", UpdateError::Pointer(PointerError::Empty)),
        (b"040\n", UpdateError::Pointer(PointerError::LeadingZero)),
        (b"999999999999\n", UpdateError::Pointer(PointerError::TooHigh)),
        (&[b'4'; 64], UpdateError::TooLarge { fetch: Fetch::Pointer, limit: 32 }),
    ] {
        w.server.put("/dev/latest", body);
        assert_eq!(w.check("0.0.0-dev-39"), Err(error), "{:?}", String::from_utf8_lossy(body));
    }
}

#[test]
fn a_pointer_ahead_of_its_release_waits_for_it() {
    let w = world();
    w.point(40);
    let dir = tempfile::tempdir().unwrap();
    let (service, woken, image) = w.service("0.0.0-dev-39", common::accepts, dir.path());
    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::CheckFailed { error: UpdateError::Status { fetch: Fetch::Feed, status: 404 }, .. })), "{events:?}");
    assert_untouched(&image, dir.path());
    w.release_as(40, &w.dev.0, b"new", |_| {});
    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::Ready { .. })), "{events:?}");
    assert_eq!(std::fs::read(image.path()).unwrap(), b"new");
}

#[test]
fn a_download_that_isnt_the_signed_one_changes_nothing() {
    let signed = b"the new build";
    let size = signed.len() as u64;
    let cut = &signed[..5];
    type Break<'a> = Box<dyn Fn(&Server) + 'a>;
    type Expected = Box<dyn Fn(&UpdateError) -> bool>;
    let cases: [(&str, Break<'_>, Expected); 4] = [
        ("a short file", Box::new(|s: &Server| s.put(&image_path(40), cut.to_vec())), Box::new(move |e: &UpdateError| *e == UpdateError::Size { expected: size, actual: 5 })),
        (
            "a connection cut before its Content-Length",
            Box::new(|s: &Server| s.put_claiming(&image_path(40), signed.len(), cut)),
            Box::new(|e: &UpdateError| matches!(e, UpdateError::Network { fetch: Fetch::Download, .. })),
        ),
        (
            "a longer file",
            Box::new(|s: &Server| s.put(&image_path(40), b"the new build and more".to_vec())),
            Box::new(move |e: &UpdateError| *e == UpdateError::TooLarge { fetch: Fetch::Download, limit: size }),
        ),
        ("another file of the same size", Box::new(|s: &Server| s.put(&image_path(40), b"the bad build".to_vec())), Box::new(|e: &UpdateError| *e == UpdateError::Hash)),
    ];
    for (name, break_it, expected) in cases {
        let w = world();
        w.publish(40, signed);
        break_it(&w.server);
        let dir = tempfile::tempdir().unwrap();
        let (service, woken, image) = w.service("0.0.0-dev-39", common::accepts, dir.path());
        let events = outcome(&service, &woken);
        assert!(events.iter().any(|e| matches!(e, Event::Failed { error, .. } if expected(error))), "{name}: {events:?}");
        assert_untouched(&image, dir.path());
    }
}

#[test]
fn offline_changes_nothing_and_the_next_check_recovers() {
    // A port with nothing listening, which a server takes later.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut w = world();
    let source = Channel::Dev.test_source(&format!("http://{address}/dev"));
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup { source, keys: w.keys(Channel::Dev), running: v("0.0.0-dev-39"), probe: common::accepts, auto: true };
    let (service, woken, image) = common::start(setup, dir.path());
    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::CheckFailed { error: UpdateError::Network { fetch: Fetch::Pointer, .. }, .. })), "{events:?}");
    assert_untouched(&image, dir.path());

    w.server = Server::on(TcpListener::bind(address).unwrap());
    w.publish(40, b"new");
    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::Ready { .. })), "{events:?}");
    assert_eq!(std::fs::read(image.path()).unwrap(), b"new");
}

#[test]
fn confirming_a_trial_leaves_the_next_updates_roll_back() {
    let w = world();
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (Version::dev(33), Version::dev(34), Version::dev(35));
    let (service, woken, image) = w.service("0.0.0-dev-34", common::accepts, dir.path());
    // A has put B in place, and B has made its first start.
    image.install(&a, &b, |dest| std::fs::write(dest, b"B").map_err(|e| UpdateError::io("write", dest, &e))).unwrap();
    assert_eq!(image.start(&b), Start::Trial { from: a, to: b.clone() });

    // B's check puts C in place before the confirmation of B's start reaches the worker.
    w.publish(35, b"C");
    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::Ready { .. })), "{events:?}");
    service.send(Command::Confirm);
    finish(service, &woken);

    let left: Marker = marker::read(&image.marker()).unwrap();
    assert_eq!((left.from, left.to, left.stage), (b.to_string(), c.to_string(), Stage::Applied));
    assert_eq!(std::fs::read(image.previous()).unwrap(), b"B");
    assert_eq!(image.start(&c), Start::Trial { from: b.clone(), to: c.clone() });
    // C never confirms.
    assert_eq!(image.start(&c), Start::RollingBack { bad: c, back_to: b, relaunch: Some(image.path().to_owned()) });
    assert_eq!(std::fs::read(image.path()).unwrap(), b"B");
}

/// A dev build 33 offered build 34, whose download isn't what was signed.
fn broken_download(interval: Duration, dir: &Path) -> (World, Service, mpsc::Receiver<()>) {
    let w = world();
    w.publish(34, b"the new build");
    w.server.put(&image_path(34), b"the bad build".to_vec());
    let setup = Setup { source: w.source(), keys: w.keys(Channel::Dev), running: v("0.0.0-dev-33"), probe: common::accepts, auto: true };
    let (service, woken, _) = common::start_every(setup, interval, dir);
    (w, service, woken)
}

fn failed(events: &[Event]) -> bool {
    events.iter().any(|e| matches!(e, Event::Failed { .. }))
}

#[test]
fn a_download_that_keeps_failing_is_fetched_less_and_less_often() {
    let dir = tempfile::tempdir().unwrap();
    let (w, service, woken) = broken_download(Duration::from_millis(100), dir.path());
    service.send(Command::Check { manual: false });
    let mut events = Vec::new();
    while events.iter().filter(|e| matches!(e, Event::Checked { .. })).count() < 8 {
        events.extend(until(&service, &woken, |e| matches!(e, Event::Checked { .. })));
    }
    service.send(Command::Policy(Policy { check: false, auto: true }));
    finish(service, &woken);
    // On time that's checks 1, 2, 4 and 8. A slow machine spreads the checks out, so more of them
    // find the wait over; the schedule itself is `Backoff`'s test.
    let fetched = w.server.hits(&image_path(34));
    assert!((3..8).contains(&fetched), "{fetched} downloads in 8 checks");
    assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Nothing, .. })), "a check that waits says nothing new: {events:?}");
}

#[test]
fn asking_and_a_newer_build_fetch_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (w, service, woken) = broken_download(Duration::from_secs(3600), dir.path());
    assert!(failed(&outcome(&service, &woken)));
    for _ in 0..3 {
        let events = outcome(&service, &woken);
        assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Nothing, .. })), "{events:?}");
    }
    assert_eq!(w.server.hits(&image_path(34)), 1, "not again for an hour");

    service.send(Command::Check { manual: true });
    until(&service, &woken, |e| matches!(e, Event::Failed { .. }));
    assert_eq!(w.server.hits(&image_path(34)), 2);
    // Still offered, though the last timed check said nothing.
    assert!(!failed(&outcome(&service, &woken)));
    service.send(Command::Install);
    until(&service, &woken, |e| matches!(e, Event::Failed { .. }));
    assert_eq!(w.server.hits(&image_path(34)), 3);

    w.publish(35, b"newer");
    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::Ready { version, .. } if *version == Version::dev(35))), "{events:?}");
}

fn gives_no_answer(_: &Path, _: &Version) -> Result<(), UpdateError> {
    Err(UpdateError::NoAnswer { detail: "it didn't answer --version within 60 s".into() })
}

#[test]
fn a_build_that_gives_no_answer_is_tried_once_more_by_itself() {
    let w = world();
    w.publish(34, b"new");
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup { source: w.source(), keys: w.keys(Channel::Dev), running: v("0.0.0-dev-33"), probe: gives_no_answer, auto: true };
    // Long enough to look at the store between two checks.
    let (service, woken, image) = common::start_every(setup, Duration::from_millis(1500), dir.path());
    let store = Store::new(dir.path().join("state").join("update.json"));

    let events = outcome(&service, &woken);
    assert!(events.iter().any(|e| matches!(e, Event::Failed { error: UpdateError::NoAnswer { .. }, .. })), "{events:?}");
    assert_eq!((store.load().slow.as_deref(), store.load().refused), (Some("0.0.0-dev-34"), None));
    assert_untouched(&image, dir.path());

    // The timed check tries it again, and that's the last time by itself.
    let events = until(&service, &woken, |e| matches!(e, Event::Failed { .. }));
    assert!(events.iter().any(|e| matches!(e, Event::Failed { error: UpdateError::NotStarting { .. }, .. })), "{events:?}");
    assert_eq!(store.load().refused(), Some(Version::dev(34)));
    until(&service, &woken, |e| matches!(e, Event::Checked { next: Next::Notify(_), .. }));
    assert_eq!(w.server.hits(&image_path(34)), 2);
    assert_untouched(&image, dir.path());
}

/// Shell scripts stand in for AppImages, run by the real probe.
#[cfg(unix)]
mod probe {
    use ghost_update::appimage::answers;

    use super::*;

    #[test]
    fn a_build_that_answers_is_installed() {
        let w = world();
        let script: &[u8] = b"#!/bin/sh\necho 'ghost-tv 0.0.0-dev-33'\n";
        w.publish(33, script);
        let dir = tempfile::tempdir().unwrap();
        let (service, woken, image) = w.service("0.0.0-dev-32", answers, dir.path());
        let events = outcome(&service, &woken);
        assert!(events.iter().any(|e| matches!(e, Event::Ready { .. })), "{events:?}");
        assert_eq!(std::fs::read(image.path()).unwrap(), script);
    }

    #[test]
    fn a_build_that_doesnt_start_is_not_installed_nor_fetched_again_by_itself() {
        for artifact in [&b"#!/bin/sh\necho 'ghost-tv 0.0.0-dev-33'\nexit 1\n"[..], b"#!/bin/sh\necho 'ghost-tv 0.0.0-dev-31'\n", b"\x7fELF, and nothing a program has after it"] {
            let shown = String::from_utf8_lossy(artifact);
            let w = world();
            w.publish(33, artifact);
            let dir = tempfile::tempdir().unwrap();
            let (service, woken, image) = w.service("0.0.0-dev-32", answers, dir.path());
            let failed = |events: &[Event]| events.iter().any(|e| matches!(e, Event::Failed { error: UpdateError::NotStarting { .. }, .. }));
            let events = outcome(&service, &woken);
            assert!(failed(&events), "{shown:?}: {events:?}");
            assert_untouched(&image, dir.path());
            let store = Store::new(dir.path().join("state").join("update.json"));
            assert_eq!(store.load().refused(), Some(Version::dev(33)));

            let events = outcome(&service, &woken);
            assert!(events.iter().any(|e| matches!(e, Event::Checked { next: Next::Notify(_), .. })), "offered, not fetched: {events:?}");
            assert_eq!(w.server.hits(&image_path(33)), 1);

            service.send(Command::Install);
            let events = until(&service, &woken, |e| matches!(e, Event::Ready { .. } | Event::Failed { .. }));
            assert!(failed(&events), "asked for, it's tried again: {events:?}");
            assert_eq!(w.server.hits(&image_path(33)), 2);
            assert_untouched(&image, dir.path());
        }
    }
}
