//! The app's first state and its start: saved settings, then the worker, the player and the
//! accounts. A headless run (snapshots, scripts) starts none of it. Also what the YouTube session
//! keeps once the worker confirms or renews it.

use super::{App, Source};
use crate::platform::Mode;
use crate::shell::vault;
use ghost_module_youtube::Account;
use ghost_module_youtube::protocol::SessionUpdate;
use ghost_player::Playback;
use rune::Waker;

pub fn headless() -> bool {
    std::env::args().any(|a| matches!(a.as_str(), "--snap" | "--tree" | "--frames" | "--strip" | "--script"))
}

/// The first frame's state: saved settings and queue (small files), nothing else.
pub fn init() -> App {
    let mut s = App::new();
    if !headless() {
        (s.settings, s.queue) = crate::settings::load();
        crate::telemetry::set_consent(s.settings.error_reports);
        s.suggest.recent = crate::settings::load_searches();
        s.visits = crate::settings::load_visits();
    }
    s
}

pub fn setup(s: &mut App, waker: Waker) {
    if headless() {
        return;
    }
    if let Err(e) = s.youtube.start(waker.clone()) {
        s.notice = Some(e);
    }
    s.waker = Some(waker.clone());
    let native = crate::shell::native_video::get().cloned();
    let shader_cache = (cfg!(windows) && native.is_some()).then(|| ghost_sys::dirs::cache().join("shaders"));
    s.playback = Some(Playback::start(waker.clone(), s.settings.volume, s.settings.muted, native, shader_cache));
    vault::wake_on_failure(waker.clone());
    s.youtube.account = Account::Restoring { vault: vault::load(waker.clone()) };
    s.twitch = ghost_module_twitch::Twitch::start(waker, ghost_module_twitch::Secrets { vault: &vault::Keyring, tokens: vault::TWITCH, web: vault::TWITCH_WEB });
    // Twitch opens on Following (it says "Signing in…" until the saved sign-in checks out).
    if s.settings.mode == Mode::Twitch {
        s.load(Source::Twitch(ghost_module_twitch::Page::Following));
    }
    s.smoke = crate::smoke::Smoke::from_env();
}

impl App {
    /// A session the worker renewed (cookies YouTube rotated while answering `id`). Kept and saved
    /// while signed in; handed back when `id` is the sign-in being confirmed, for
    /// [`signed_in`]; otherwise dropped, as a reply that was on its way when the person signed
    /// out must not sign them back in.
    pub(super) fn renewed(&mut self, id: Option<u64>, update: Option<SessionUpdate>) -> Option<String> {
        let update = update?;
        match &mut self.youtube.account {
            Account::SignedIn { cookie, .. } => {
                cookie.clone_from(&update.cookie);
                self.share_session();
                vault::save(update.cookie);
                None
            }
            Account::Connecting { request, .. } if Some(*request) == id => Some(update.cookie),
            _ => None,
        }
    }
}

/// The cookie a confirmed sign-in keeps: the worker's renewal if it made one, else the one it
/// started with. Saved once, when the store doesn't hold it yet (a fresh sign-in or a renewal).
pub(super) fn signed_in(cookie: String, fresh: bool, renewed: Option<String>) -> String {
    let save = fresh || renewed.is_some();
    let cookie = renewed.unwrap_or(cookie);
    if save {
        vault::save(cookie.clone());
    }
    cookie
}

#[cfg(test)]
mod tests {
    use super::App;
    use crate::shell::vault::YOUTUBE;
    use crate::shell::vault::tests::{Requested, requested};
    use ghost_module_youtube::Account;
    use ghost_module_youtube::protocol::{SessionUpdate, WorkerResult};
    use ghost_module_youtube::worker::Reply;

    fn signed_in(cookie: &str) -> Account {
        Account::SignedIn { name: "Sample".into(), handle: "@sample".into(), avatar: None, cookie: cookie.into() }
    }

    fn connected(id: u64, renewed: Option<&str>) -> Reply {
        let status = WorkerResult::Status { account: "connected".into(), account_name: Some("Sample".into()), account_handle: "@sample".into(), account_avatar: None };
        Reply { id: Some(id), outcome: Ok(status), session_update: renewed.map(|c| SessionUpdate { cookie: c.into() }) }
    }

    fn cookie(s: &App) -> Option<&str> {
        match &s.youtube.account {
            Account::SignedIn { cookie, .. } => Some(cookie),
            _ => None,
        }
    }

    #[test]
    fn a_renewal_that_arrives_after_sign_out_is_dropped() {
        let mut s = App::new();
        s.youtube.account = signed_in("SID=1");
        s.sign_out();
        // A reply sent before the sign-out, carrying the renewed session.
        s.on_reply(Reply { id: Some(4), outcome: Ok(WorkerResult::KeyringPrompt), session_update: Some(SessionUpdate { cookie: "SID=2".into() }) });
        s.on_reply(Reply { id: None, outcome: Ok(WorkerResult::KeyringPrompt), session_update: Some(SessionUpdate { cookie: "SID=3".into() }) });
        assert_eq!(requested(), [Requested::Clear(YOUTUBE.service)], "the store ends empty");
        assert!(matches!(s.youtube.account, Account::SignedOut { .. }));
    }

    #[test]
    fn a_renewal_while_signed_in_is_kept_and_saved() {
        let mut s = App::new();
        s.youtube.account = signed_in("SID=1");
        s.on_reply(Reply { id: None, outcome: Ok(WorkerResult::KeyringPrompt), session_update: Some(SessionUpdate { cookie: "SID=2".into() }) });
        assert_eq!(requested(), [Requested::Save(YOUTUBE.service, "SID=2".into())]);
        assert_eq!(cookie(&s), Some("SID=2"));
    }

    #[test]
    fn a_sign_in_the_worker_renews_keeps_and_saves_the_renewed_cookie_once() {
        for fresh in [true, false] {
            let mut s = App::new();
            s.youtube.account = Account::Connecting { request: 7, cookie: "SID=old".into(), fresh };
            s.on_reply(connected(7, Some("SID=new")));
            assert_eq!(requested(), [Requested::Save(YOUTUBE.service, "SID=new".into())], "fresh: {fresh}");
            assert_eq!(cookie(&s), Some("SID=new"));
        }
    }

    #[test]
    fn a_sign_in_without_a_renewal_saves_only_a_fresh_cookie() {
        let mut s = App::new();
        s.youtube.account = Account::Connecting { request: 7, cookie: "SID=1".into(), fresh: true };
        s.on_reply(connected(7, None));
        assert_eq!(requested(), [Requested::Save(YOUTUBE.service, "SID=1".into())]);
        assert_eq!(cookie(&s), Some("SID=1"));
        // Restored from the store: already there.
        let mut s = App::new();
        s.youtube.account = Account::Connecting { request: 7, cookie: "SID=1".into(), fresh: false };
        s.on_reply(connected(7, None));
        assert_eq!(requested(), []);
        assert_eq!(cookie(&s), Some("SID=1"));
    }

    #[test]
    fn a_renewal_on_another_reply_while_signing_in_is_dropped() {
        let mut s = App::new();
        s.youtube.account = Account::Connecting { request: 7, cookie: "SID=new".into(), fresh: true };
        s.on_reply(Reply { id: Some(3), outcome: Ok(WorkerResult::KeyringPrompt), session_update: Some(SessionUpdate { cookie: "SID=older".into() }) });
        s.on_reply(connected(7, None));
        assert_eq!(requested(), [Requested::Save(YOUTUBE.service, "SID=new".into())]);
        assert_eq!(cookie(&s), Some("SID=new"));
    }
}
