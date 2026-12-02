//! The app's side of Twitch while it holds Twitch's state and the player (`App::twitch`): its
//! pages opened from the app's own views, its sign-ins as the Connect dialog runs them, its
//! updates into the feed and the search field, its streams into the player, and the browser reads
//! other services ask the YouTube worker for (`browser_signin::ReadSession`, answered as
//! `SessionRead`s: Twitch's perks, without depending on the YouTube module).

use super::{App, NowPlaying, Start};
use crate::feed::Source;
use crate::platform::Mode;
use browser_signin::{ReadFrom, ReadSession};
use ghost_kernel::Shell;
use ghost_module_twitch::web::Web;
use ghost_module_twitch::{Page as TwitchPage, Update, relay};
use ghost_module_youtube::protocol::Request;
use ghost_player::{Opened, PlayError, Playback, Source as _};
use media_core::Paging;
use mpv_surface::Phase;
use rune::Tx;

impl App {
    /// A Twitch channel's page.
    pub fn open_twitch_channel(&mut self, login: &str) {
        self.open(Source::Twitch(TwitchPage::Channel { login: login.to_ascii_lowercase() }));
    }

    /// A Twitch category's live streams, in the language last picked.
    pub fn open_category(&mut self, id: &str, name: &str) {
        self.open(Source::Twitch(TwitchPage::Category { id: id.to_owned(), name: name.to_owned(), language: self.twitch.language.clone() }));
    }

    /// Twitch's device sign-in (a code at twitch.tv/activate): Following, without the perks.
    pub fn twitch_sign_in(&mut self) {
        self.twitch.sign_in();
    }

    /// Stops whichever Twitch sign-in is running: the code, the window or an import.
    pub fn twitch_cancel_sign_in(&mut self) {
        self.twitch.cancel_sign_in();
        self.cancel_twitch_web();
    }

    /// Stops the Twitch web session's sign-in (window, import or check); a session in use stays.
    pub fn cancel_twitch_web(&mut self) {
        if let Web::Importing { ticket, .. } = self.twitch.web {
            self.cancel_read(ticket);
        }
        self.twitch.web.cancel();
    }

    /// Forgets the Twitch web session (the device sign-in stays).
    pub fn twitch_perks_off(&mut self) {
        self.twitch.perks_off();
    }

    pub fn twitch_sign_out(&mut self) {
        self.twitch.sign_out();
        if let Some(source) = self.feed.as_ref().map(|f| f.source.clone()).filter(|s| s.twitch().is_some()) {
            self.load(source);
        }
    }

    /// The Twitch account and feed pages, and the watched stream's Streamlink run. True when
    /// what's shown changed.
    fn poll_twitch(&mut self, tx: &mut Tx) -> bool {
        let (mut changed, updates, wake) = self.twitch.poll();
        if let Some(w) = wake {
            tx.wake_after(w);
        }
        for update in updates {
            changed = true;
            match update {
                Update::Page { request, result } => {
                    if let Some(f) = &mut self.feed
                        && f.awaits(request)
                    {
                        match result {
                            Ok(page) => f.receive_twitch(page),
                            Err(message) => f.fail(message),
                        }
                    }
                }
                Update::Suggestions { request, matches } => self.suggest.receive_twitch(request, matches),
                Update::SignedIn => {
                    // The account's own picture, for the top bar and the account menu.
                    if let Some(login) = self.twitch.account.user().map(|u| u.login.clone()) {
                        self.twitch.want_avatar(&login);
                    }
                    // A Twitch page that was waiting for the account loads now.
                    let waiting = match &self.feed {
                        None => Some(Source::Twitch(TwitchPage::Following)),
                        Some(f) if f.source.twitch().is_some() && matches!(f.paging, Paging::Failed(_)) => Some(f.source.clone()),
                        Some(f) if f.source == Source::Twitch(TwitchPage::Following) => Some(Source::Twitch(TwitchPage::Following)),
                        _ => None,
                    };
                    if self.settings.mode == Mode::Twitch
                        && let Some(source) = waiting
                    {
                        self.load(source);
                    }
                }
            }
        }
        let mpv_playing = self.playback.as_ref().and_then(Playback::player).is_some_and(|p| p.status().phase == Phase::Playing);
        let (Some(NowPlaying { start: Start::Relayed(live), video, .. }), Some(playback)) = (&mut self.now, &mut self.playback) else {
            self.live_notice = None;
            return changed;
        };
        match live.advance(mpv_playing) {
            relay::Step::Start => {
                changed = true;
                match (relay::streamlink(), &self.waker) {
                    (None, _) => live.fail("Streamlink isn't installed, so Twitch streams can't play. Install it (pacman -S streamlink) or set GHOST_TV_STREAMLINK.".into()),
                    (Some(_), None) => live.fail("Playback is still starting. Try again in a moment.".into()),
                    (Some(exe), Some(waker)) => {
                        // The web session's account header (Turbo, subscriptions), when there is one.
                        let config = self.twitch.web.streamlink_config();
                        let source = relay::Streamlink { exe: &exe, config: &config, waker: waker.clone() };
                        match source.open(video, live.cap) {
                            Ok(Opened::Pipe(pipe, relay)) => {
                                playback.play_pipe(pipe);
                                live.started(relay);
                            }
                            Ok(Opened::Url(_)) => live.fail("Streamlink answered with a link instead of the stream. Try again.".into()),
                            Err(PlayError::Failed(message)) => live.fail(message),
                            Err(PlayError::Pending) => live.fail("Streamlink didn't start. Try again.".into()),
                        }
                    }
                }
            }
            relay::Step::Changed => changed = true,
            relay::Step::Nothing => {}
        }
        if let Some(w) = live.wake_in() {
            tx.wake_after(w);
        }
        let notice = live.notice();
        if notice != self.live_notice {
            self.live_notice = notice;
            changed = true;
        }
        changed
    }

    /// Asks the YouTube worker (the app's one reader of browsers) for the session `read` names;
    /// its answer goes back as a `SessionRead` with `read.ticket`. False when the worker isn't
    /// running.
    pub fn read_session(&mut self, read: &ReadSession) -> bool {
        let request = match &read.from {
            ReadFrom::Profile(profile) => self.send(Request::BrowserImport { profile, site: read.site }),
            ReadFrom::Window { profile_dir } => self.send(Request::BrowserSession { profile_dir, site: read.site }),
        };
        let Some(request) = request else { return false };
        self.reads.insert(request, read.ticket);
        true
    }

    /// Stops the browser read `ticket` (an import can wait on the keyring's prompt): the worker
    /// is told, and its late answer goes nowhere.
    fn cancel_read(&mut self, ticket: u64) {
        let requests: Vec<u64> = self.reads.iter().filter(|(_, t)| **t == ticket).map(|(r, _)| *r).collect();
        for request in requests {
            self.reads.remove(&request);
            self.youtube.cancel_import(request);
        }
    }
}

/// The frame's Twitch system: the account and feed pages, and the watched stream's Streamlink run.
pub fn poll_twitch(s: &mut App, tx: &mut Tx) -> bool {
    s.poll_twitch(tx)
}

/// Hands the browser reads' answers back to whoever asked (`SessionRead`, a kernel intent). True
/// when there were any.
pub fn deliver_reads(s: &mut Shell, tx: &mut Tx) -> bool {
    use crate::shell::AppState;
    let answers = std::mem::take(&mut s.app_mut().answers);
    for answer in &answers {
        s.emit(answer, tx);
    }
    !answers.is_empty()
}
