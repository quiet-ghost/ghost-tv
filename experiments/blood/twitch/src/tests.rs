//! Whole commands against a scripted transport and an in-memory keyring; dummy data only.

use crate::execute;
use crate::flow::{Clock, SCOPE};
use crate::transport::{Request, Transport};
use crate::vault::Vault;
use crate::wire::{Code, Command, Op, Reply, clean};
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

const CLIENT: &str = "testclient";

type Step = (&'static str, Result<(u16, String), Code>);

#[derive(Default)]
struct Script {
    steps: VecDeque<Step>,
    forms: Vec<Vec<(&'static str, String)>>,
    authorizations: Vec<String>,
    /// The asking process goes away while this request (counted from 1) is in flight.
    cancel_at: Option<usize>,
    sent: usize,
    orphaned: Rc<Cell<bool>>,
}

impl Script {
    fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl Transport for Script {
    fn send(&mut self, request: &Request) -> Result<(u16, String), Code> {
        let (path, answer) = self.steps.pop_front().expect("an unscripted request");
        assert!(request.url.ends_with(path), "expected {path}");
        assert!(request.url.starts_with("https://id.twitch.tv/") || request.url.starts_with("https://api.twitch.tv/"));
        if let Some(form) = &request.form {
            self.forms.push(form.clone());
        }
        self.authorizations.extend(request.authorization.clone());
        self.sent += 1;
        if self.cancel_at == Some(self.sent) {
            self.orphaned.set(true);
        }
        answer
    }
}

#[derive(Default)]
struct Memory {
    secret: Option<String>,
    locked: bool,
    stores: u32,
}

impl Vault for Memory {
    fn load(&mut self) -> Result<Option<String>, Code> {
        if self.locked { Err(Code::Vault) } else { Ok(self.secret.clone()) }
    }

    fn store(&mut self, secret: &str) -> Result<(), Code> {
        if self.locked {
            return Err(Code::Vault);
        }
        self.stores += 1;
        self.secret = Some(secret.to_owned());
        Ok(())
    }

    fn delete(&mut self) -> Result<(), Code> {
        if self.locked {
            return Err(Code::Vault);
        }
        self.secret = None;
        Ok(())
    }
}

struct Manual(Instant, Rc<Cell<bool>>);

impl Clock for Manual {
    fn now(&self) -> Instant {
        self.0
    }

    fn sleep(&mut self, duration: Duration) {
        self.0 += duration;
    }

    fn orphaned(&self) -> bool {
        self.1.get()
    }
}

fn run(op: Op, script: &mut Script, vault: &mut Memory) -> (Reply, String) {
    let mut out = Vec::new();
    let command = Command {
        op,
        query: if op == Op::Search { "dummy".into() } else { String::new() },
    };
    let mut clock = Manual(Instant::now(), script.orphaned.clone());
    let reply = execute(&command, Ok(CLIENT.into()), script, vault, &mut clock, &mut out);
    assert!(script.steps.is_empty(), "scripted requests left over: {reply:?}");
    let mut shown = out.clone();
    reply.write(&mut shown).expect("a vector");
    let shown = String::from_utf8(shown).expect("utf-8");
    for secret in ["dummyaccess", "dummyrefresh", "dummydevice"] {
        assert!(!shown.contains(secret), "secret in output");
    }
    (reply, shown)
}

fn ok(path: &'static str, body: &str) -> Step {
    (path, Ok((200, body.to_owned())))
}

fn status(path: &'static str, code: u16, message: &str) -> Step {
    (path, Ok((code, format!(r#"{{"status":{code},"message":"{message}"}}"#))))
}

fn device(interval: u64, expires_in: u64) -> Step {
    ok(
        "/device",
        &format!(
            r#"{{"device_code":"dummydevice","user_code":"ABCD-EFGH","verification_uri":"x","interval":{interval},"expires_in":{expires_in}}}"#
        ),
    )
}

fn tokens(tag: &str) -> Step {
    ok(
        "/token",
        &format!(r#"{{"access_token":"dummyaccess{tag}","refresh_token":"dummyrefresh{tag}"}}"#),
    )
}

fn valid_for(user: &str) -> Step {
    ok(
        "/validate",
        &format!(r#"{{"client_id":"{CLIENT}","login":"fixture","user_id":"{user}","expires_in":100,"scopes":["{SCOPE}"]}}"#),
    )
}

fn followed() -> Step {
    ok(
        "/streams/followed",
        r#"{"data":[{"user_id":"2","user_login":"localone","user_name":"Local One","title":"line\nbreak https://example.invalid/x",
            "viewer_count":1,"thumbnail_url":"https://static-cdn.jtvnw.net/previews-ttv/live_user_localone-{width}x{height}.jpg"}]}"#,
    )
}

fn saved() -> Memory {
    let secret = format!(
        r#"{{"v":1,"client_id":"{CLIENT}","user_id":"42","login":"fixture","access_token":"dummyaccess","refresh_token":"dummyrefresh"}}"#
    );
    Memory {
        secret: Some(secret),
        ..Memory::default()
    }
}

fn error(code: Code) -> Reply {
    Reply::Error { code }
}

#[test]
fn device_sign_in_waits_saves_validated_tokens_and_lists_following() {
    let mut script = Script::new([
        device(5, 600),
        status("/token", 400, "authorization_pending"),
        ("/token", Err(Code::Offline)),
        tokens("new"),
        valid_for("42"),
        followed(),
    ]);
    let mut vault = Memory::default();
    let (reply, shown) = run(Op::Login, &mut script, &mut vault);
    assert!(shown.starts_with("{\"state\":\"device\",\"code\":\"ABCD-EFGH\"}\n"));
    let Reply::Ready { login, videos } = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(login, "fixture");
    assert_eq!(videos[0].title, "line break");
    assert_eq!(videos[0].metadata, "1 viewer");
    assert_eq!(
        videos[0].thumbnail.as_deref(),
        Some("https://static-cdn.jtvnw.net/previews-ttv/live_user_localone-960x540.jpg")
    );
    assert!(vault.secret.as_deref().is_some_and(|s| s.contains("dummyaccessnew")));
    assert!(script.forms[0].contains(&("scopes", SCOPE.to_owned())));
}

#[test]
fn denial_expiry_and_an_invalid_client_save_nothing() {
    for (steps, code) in [
        (vec![device(30, 60), status("/token", 400, "access_denied")], Code::Denied),
        (vec![device(30, 60), status("/token", 400, "authorization_pending")], Code::Expired),
        (vec![device(30, 60), status("/token", 400, "invalid device code")], Code::Expired),
        (vec![status("/device", 400, "invalid client")], Code::Config),
        (vec![status("/device", 429, "slow")], Code::Blocked),
    ] {
        let mut vault = Memory::default();
        let (reply, _) = run(Op::Login, &mut Script::new(steps), &mut vault);
        assert_eq!(reply, error(code));
        assert!(vault.secret.is_none());
    }
}

#[test]
fn a_locked_keyring_stops_before_any_request() {
    for op in [Op::Login, Op::Following, Op::Logout] {
        let mut vault = saved();
        vault.locked = true;
        assert_eq!(run(op, &mut Script::default(), &mut vault).0, error(Code::Vault));
        assert!(vault.secret.is_some());
    }
}

#[test]
fn restore_refreshes_once_and_keeps_the_new_pair_only_if_accepted() {
    let mut script = Script::new([
        status("/validate", 401, "invalid access token"),
        tokens("new"),
        valid_for("42"),
        followed(),
    ]);
    let mut vault = saved();
    assert!(matches!(run(Op::Following, &mut script, &mut vault).0, Reply::Ready { .. }));
    // Once as soon as it was issued, once after validation.
    assert_eq!(vault.stores, 2);

    let mut script = Script::new([
        status("/validate", 401, "invalid access token"),
        tokens("new"),
        status("/validate", 401, "invalid access token"),
    ]);
    let mut vault = saved();
    assert_eq!(run(Op::Following, &mut script, &mut vault).0, error(Code::Auth));
    assert!(vault.secret.is_none());
}

fn holds_new_pair(vault: &Memory) -> bool {
    vault.secret.as_deref().is_some_and(|s| {
        s.contains("dummyaccessnew")
            && s.contains("dummyrefreshnew")
            && s.contains(&format!(r#""client_id":"{CLIENT}""#))
            && s.contains(r#""user_id":"42""#)
    })
}

fn stale() -> Step {
    status("/validate", 401, "invalid access token")
}

#[test]
fn a_refreshed_pair_survives_a_failed_validation_and_is_validated_on_restart() {
    for (answer, code) in [
        (("/validate", Err(Code::Offline)), Code::Offline),
        (("/validate", Err(Code::Timeout)), Code::Timeout),
        (status("/validate", 503, "unavailable"), Code::Offline),
        (status("/validate", 429, "slow down"), Code::Blocked),
        (status("/validate", 201, "unexpected"), Code::Invalid),
    ] {
        let mut vault = saved();
        let mut script = Script::new([stale(), tokens("new"), answer]);
        assert_eq!(run(Op::Following, &mut script, &mut vault).0, error(code));
        assert!(holds_new_pair(&vault));

        let mut script = Script::new([valid_for("42"), followed()]);
        assert!(matches!(run(Op::Following, &mut script, &mut vault).0, Reply::Ready { .. }));
        assert_eq!(script.authorizations[0], "OAuth dummyaccessnew");
    }
}

#[test]
fn cancelling_during_validation_leaves_the_refreshed_pair() {
    let mut vault = saved();
    let mut script = Script::new([stale(), tokens("new"), valid_for("42")]);
    script.cancel_at = Some(3);
    assert_eq!(run(Op::Following, &mut script, &mut vault).0, error(Code::Failed));
    assert!(holds_new_pair(&vault));
    assert_eq!(vault.stores, 1);
}

#[test]
fn cancelling_during_a_refresh_saves_nothing() {
    let mut vault = saved();
    let mut script = Script::new([stale(), tokens("new")]);
    script.cancel_at = Some(2);
    assert_eq!(run(Op::Following, &mut script, &mut vault).0, error(Code::Failed));
    assert_eq!(vault.stores, 0);
}

#[test]
fn a_first_sign_in_saves_nothing_until_validated_even_after_a_refresh() {
    let mut script = Script::new([
        device(5, 600),
        tokens("old"),
        stale(),
        tokens("new"),
        ("/validate", Err(Code::Offline)),
    ]);
    let mut vault = Memory::default();
    assert_eq!(run(Op::Login, &mut script, &mut vault).0, error(Code::Offline));
    assert!(vault.secret.is_none());
}

#[test]
fn a_token_without_this_apps_identity_and_scope_is_never_saved_or_kept() {
    let valid = format!(r#"{{"client_id":"{CLIENT}","login":"fixture","user_id":"42","expires_in":100,"scopes":["{SCOPE}"]}}"#);
    let refused = [
        valid.replace(CLIENT, "otherclient"),
        valid.replace("client_id", "unknown"),
        valid.replace(SCOPE, "user:read:email"),
        valid.replace(&format!(r#"["{SCOPE}"]"#), "[]"),
        valid.replace(r#""scopes""#, r#""unknown""#),
        valid.replace(r#""42""#, r#""x42""#),
        valid.replace("fixture", "Not A Login"),
    ];
    for body in &refused {
        let mut vault = Memory::default();
        let mut script = Script::new([device(5, 600), tokens("new"), ok("/validate", body)]);
        assert_eq!(run(Op::Login, &mut script, &mut vault).0, error(Code::Auth), "{body}");
        assert!(vault.secret.is_none());

        for steps in [vec![ok("/validate", body)], vec![stale(), tokens("new"), ok("/validate", body)]] {
            let mut vault = saved();
            assert_eq!(
                run(Op::Following, &mut Script::new(steps), &mut vault).0,
                error(Code::Auth),
                "{body}"
            );
            assert!(vault.secret.is_none());
        }
    }

    let mut vault = Memory::default();
    let mut script = Script::new([device(5, 600), tokens("new"), status("/validate", 204, "")]);
    assert_eq!(run(Op::Login, &mut script, &mut vault).0, error(Code::Invalid));
    assert!(vault.secret.is_none());
}

#[test]
fn an_out_of_range_device_answer_is_refused_without_a_poll() {
    let answer = |device_code: &str| {
        ok(
            "/device",
            &format!(r#"{{"device_code":"{device_code}","user_code":"ABCD-EFGH","verification_uri":"x","interval":5,"expires_in":600}}"#),
        )
    };
    for step in [
        device(5, 0),
        device(5, 3601),
        device(5, u64::MAX),
        device(0, 600),
        device(61, 600),
        device(u64::MAX, 600),
        answer(""),
        answer("dummy device"),
        answer("dummy\\u00e9"),
        answer(&"d".repeat(513)),
    ] {
        let mut vault = Memory::default();
        let (reply, shown) = run(Op::Login, &mut Script::new([step]), &mut vault);
        assert_eq!(reply, error(Code::Invalid));
        assert!(!shown.contains("ABCD-EFGH"));
        assert!(vault.secret.is_none());
    }
}

#[test]
fn a_short_code_is_not_polled_past_its_expiry() {
    let mut script = Script::new([device(5, 10), status("/token", 400, "authorization_pending")]);
    assert_eq!(run(Op::Login, &mut script, &mut Memory::default()).0, error(Code::Expired));
}

#[test]
fn a_revoked_or_foreign_sign_in_is_deleted_but_a_rate_limit_keeps_it() {
    for steps in [vec![stale(), status("/token", 400, "Invalid refresh token")], vec![valid_for("43")]] {
        let mut vault = saved();
        assert_eq!(run(Op::Following, &mut Script::new(steps), &mut vault).0, error(Code::Auth));
        assert!(vault.secret.is_none());
    }
    let mut vault = saved();
    let mut script = Script::new([stale(), status("/token", 429, "slow down")]);
    assert_eq!(run(Op::Following, &mut script, &mut vault).0, error(Code::Blocked));
    assert!(vault.secret.is_some());
}

#[test]
fn another_client_ids_sign_in_is_not_used() {
    let mut vault = saved();
    vault.secret = vault.secret.map(|s| s.replace(CLIENT, "otherclient"));
    assert_eq!(run(Op::Following, &mut Script::default(), &mut vault).0, Reply::Signedout);
    assert!(vault.secret.is_some());
}

#[test]
fn a_rejected_listing_refreshes_once() {
    let mut script = Script::new([
        valid_for("42"),
        status("/streams", 401, "invalid access token"),
        tokens("new"),
        valid_for("42"),
        ok("/streams", r#"{"data":[]}"#),
    ]);
    let mut vault = saved();
    let reply = run(Op::Streams, &mut script, &mut vault).0;
    assert_eq!(
        reply,
        Reply::Ready {
            login: "fixture".into(),
            videos: Vec::new()
        }
    );
}

#[test]
fn search_lists_only_live_matches() {
    let mut script = Script::new([
        valid_for("42"),
        ok(
            "/search/channels",
            r#"{"data":[{"id":"1","broadcaster_login":"offline","is_live":false},{"id":"2","broadcaster_login":"localtwo","is_live":true}]}"#,
        ),
        ok(
            "/streams",
            r#"{"data":[{"user_id":"2","user_login":"localtwo","user_name":"Local Two"}]}"#,
        ),
    ]);
    let Reply::Ready { videos, .. } = run(Op::Search, &mut script, &mut saved()).0 else {
        panic!("not ready")
    };
    assert_eq!(videos.len(), 1);
    assert_eq!(videos[0].login, "localtwo");
}

#[test]
fn logout_deletes_and_later_reads_signed_out() {
    let mut vault = saved();
    assert_eq!(run(Op::Logout, &mut Script::default(), &mut vault).0, Reply::Signedout);
    assert!(vault.secret.is_none());
    assert_eq!(run(Op::Following, &mut Script::default(), &mut vault).0, Reply::Signedout);
}

#[test]
fn commands_are_bounded_and_text_is_plain() {
    assert!(Command::read(&b"{\"op\":\"search\",\"query\":\"ok\"}\n"[..]).is_ok());
    for line in [
        &b"{\"op\":\"search\",\"query\":\"\"}"[..],
        &b"{\"op\":\"search\",\"query\":\"a\\nb\"}"[..],
        &b"{\"op\":\"delete\"}"[..],
        &[b' '; 9000][..],
    ] {
        assert_eq!(Command::read(line).err(), Some(Code::Invalid));
    }
    assert_eq!(clean("a\u{202E}b\u{7}c", 100), "ab c");
    assert_eq!(clean("\u{e9}\u{e9}", 3), "\u{e9}");
    assert_eq!(clean("www.example.invalid", 100), "\u{2014}");
}
