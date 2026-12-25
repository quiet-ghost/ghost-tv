//! What the window shows, folded from the worker's events. No rune here, so it's tested headless.

use std::time::SystemTime;

use crate::channel::THIS_BUILD;
use crate::decide::{Decision, Next};
use crate::marker::Start;
use crate::service::Event;
use crate::version::Version;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    None,
    /// `link`: the download page, for an install that can't replace itself.
    Available { version: Version, link: Option<String> },
    Downloading { version: Version, percent: u8 },
    Ready { version: Version },
    Failed { message: String },
    RolledBack { bad: Version },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub notice: Notice,
    pub last_check: Option<SystemTime>,
    pub checking: bool,
    /// Closed; a different notice shows again.
    pub dismissed: bool,
    /// The version of the last failed update.
    failed: Option<Version>,
    /// The version whose failure was closed: the app's own retries of it stay closed.
    closed: Option<Version>,
}

impl Status {
    pub fn new(last_check: Option<SystemTime>) -> Self {
        Self { notice: Notice::None, last_check, checking: false, dismissed: false, failed: None, closed: None }
    }

    fn show(&mut self, notice: Notice) {
        if notice != self.notice {
            self.dismissed = false;
        }
        // An offer is asked for from its notice, so what follows it is shown.
        if matches!(notice, Notice::Available { .. }) {
            self.closed = None;
        }
        self.notice = notice;
    }

    /// After showing `version`'s download or failure.
    fn keep_closed(&mut self, version: &Version) {
        if self.closed.as_ref() == Some(version) {
            self.dismissed = true;
        }
    }

    pub fn shown(&self) -> Option<&Notice> {
        (!self.dismissed && self.notice != Notice::None).then_some(&self.notice)
    }

    pub fn dismiss(&mut self) {
        self.dismissed = true;
        if matches!(self.notice, Notice::Failed { .. }) {
            self.closed.clone_from(&self.failed);
        }
    }

    pub fn started(&mut self, start: &Start, running: &Version) {
        match start {
            Start::RolledBack { bad } => self.show(Notice::RolledBack { bad: bad.clone() }),
            Start::ApplyFailed { version, message } => {
                let (version, running) = (version.short(), running.short());
                self.show(Notice::Failed { message: format!("Couldn't put ghost-tv {version} in place: {message}. ghost-tv {running} still works.") });
            }
            Start::NoAnswer { version } => {
                let (version, running) = (version.short(), running.short());
                self.show(Notice::Failed {
                    message: format!("ghost-tv {version} didn't start in time after the update (a virus scan of its new files can do that), so ghost-tv {running} came back. The next check offers {version} again."),
                });
            }
            Start::Normal | Start::Trial { .. } | Start::RollingBack { .. } => {}
        }
    }

    /// Returns a toast line for an asked-for check that raised no notice.
    pub fn on(&mut self, event: &Event, running: &Version) -> Option<String> {
        match event {
            Event::Checking { .. } => {
                self.checking = true;
                None
            }
            Event::Checked { manual, at, decision, next } => {
                self.checking = false;
                self.last_check = Some(*at);
                if *manual {
                    self.closed = None;
                }
                match next {
                    Next::Notify(o) => self.show(Notice::Available { version: o.version.clone(), link: None }),
                    Next::Link(o) => {
                        let link = o.notes_url.clone().unwrap_or_else(|| THIS_BUILD.releases_url().to_owned());
                        self.show(Notice::Available { version: o.version.clone(), link: Some(link) });
                    }
                    Next::Fetch(o) => {
                        self.show(Notice::Downloading { version: o.version.clone(), percent: 0 });
                        self.keep_closed(&o.version);
                    }
                    Next::Nothing => {}
                }
                if *manual && *next != Next::Nothing {
                    // Asked: show the notice even if it was closed before.
                    self.dismissed = false;
                }
                if !*manual || *next != Next::Nothing {
                    return None;
                }
                let running = running.short();
                Some(match decision {
                    Decision::UpToDate | Decision::Update(_) => format!("ghost-tv {running} is up to date."),
                    Decision::Deferred { version } => format!("ghost-tv {} is rolling out; it reaches this computer within a few days.", version.short()),
                    Decision::NoBuild { version } => format!("ghost-tv {} is out, but not yet for this system.", version.short()),
                })
            }
            Event::CheckFailed { manual, error } => {
                self.checking = false;
                manual.then(|| format!("Couldn't check for updates: {error}."))
            }
            Event::Downloading { version, done, total } => {
                let percent = u8::try_from(done.saturating_mul(100).checked_div(*total).unwrap_or(0).min(100)).unwrap_or(100);
                self.show(Notice::Downloading { version: version.clone(), percent });
                self.keep_closed(version);
                None
            }
            Event::Ready { version, .. } => {
                self.show(Notice::Ready { version: version.clone() });
                None
            }
            Event::Failed { version, error } => {
                let (short, running) = (version.short(), running.short());
                self.failed = Some(version.clone());
                self.show(Notice::Failed { message: format!("Couldn't update to ghost-tv {short}: {error}. ghost-tv {running} still works.") });
                self.keep_closed(version);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decide::Offer;
    use crate::error::{Fetch, UpdateError};
    use crate::feed::Target;
    use crate::install::Restart;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn offer() -> Offer {
        Offer { version: v("0.2.0"), target: Target { url: "https://x/a".into(), size: 1, sha256: String::new(), rollout_percent: 100, required: false }, notes_url: None }
    }

    fn checked(manual: bool, decision: Decision, next: Next) -> Event {
        Event::Checked { manual, at: SystemTime::UNIX_EPOCH, decision, next }
    }

    #[test]
    fn notices_follow_the_update() {
        let running = v("0.1.0");
        let mut s = Status::new(None);
        assert_eq!(s.shown(), None);
        s.on(&checked(false, Decision::Update(offer()), Next::Notify(offer())), &running);
        assert_eq!(s.shown(), Some(&Notice::Available { version: v("0.2.0"), link: None }));
        assert_eq!(s.last_check, Some(SystemTime::UNIX_EPOCH));
        s.dismiss();
        assert_eq!(s.shown(), None, "closed");
        s.on(&checked(false, Decision::Update(offer()), Next::Notify(offer())), &running);
        assert_eq!(s.shown(), None, "the same offer stays closed after a timed check");
        s.on(&checked(true, Decision::Update(offer()), Next::Notify(offer())), &running);
        assert!(s.shown().is_some(), "a check the person asked for shows it again");
        s.on(&Event::Downloading { version: v("0.2.0"), done: 50, total: 200 }, &running);
        assert_eq!(s.shown(), Some(&Notice::Downloading { version: v("0.2.0"), percent: 25 }));
        s.on(&Event::Ready { version: v("0.2.0"), restart: Restart::Exec("/x".into()) }, &running);
        assert_eq!(s.shown(), Some(&Notice::Ready { version: v("0.2.0") }));
        s.on(&Event::Failed { version: v("0.3.0"), error: UpdateError::Hash }, &running);
        let Some(Notice::Failed { message }) = s.shown() else { panic!("{s:?}") };
        assert!(message.contains("SHA-256") && message.ends_with("ghost-tv 0.1.0 still works."), "{message}");
    }

    #[test]
    fn a_closed_failure_stays_closed_while_the_app_retries_it() {
        let running = v("0.1.0");
        let downloading = |version: &str| Event::Downloading { version: v(version), done: 1, total: 2 };
        let failed = |version: &str| Event::Failed { version: v(version), error: UpdateError::Hash };
        let retry = checked(false, Decision::Update(offer()), Next::Fetch(offer()));
        let closed = || {
            let mut s = Status::new(None);
            s.on(&failed("0.2.0"), &running);
            assert!(s.shown().is_some());
            s.dismiss();
            s
        };

        let mut s = closed();
        for _ in 0..2 {
            for event in [&retry, &downloading("0.2.0"), &failed("0.2.0"), &checked(false, Decision::Update(offer()), Next::Nothing)] {
                s.on(event, &running);
                assert_eq!(s.shown(), None, "{event:?}");
            }
        }
        s.on(&downloading("0.2.0"), &running);
        s.on(&Event::Ready { version: v("0.2.0"), restart: Restart::Exec("/x".into()) }, &running);
        assert_eq!(s.shown(), Some(&Notice::Ready { version: v("0.2.0") }), "a retry that worked");

        let mut s = closed();
        s.on(&downloading("0.3.0"), &running);
        assert!(s.shown().is_some(), "another version");
        let mut s = closed();
        s.on(&checked(true, Decision::Update(offer()), Next::Fetch(offer())), &running);
        assert!(s.shown().is_some(), "asked for");
        s.on(&failed("0.2.0"), &running);
        assert!(s.shown().is_some(), "and its failure is said");
        let mut s = closed();
        s.on(&checked(false, Decision::Update(offer()), Next::Notify(offer())), &running);
        s.on(&downloading("0.2.0"), &running);
        assert!(s.shown().is_some(), "Update, pressed on its offer");
    }

    #[test]
    fn an_install_that_cannot_replace_itself_links_the_download() {
        let mut s = Status::new(None);
        s.on(&checked(false, Decision::Update(offer()), Next::Link(offer())), &v("0.1.0"));
        assert_eq!(s.shown(), Some(&Notice::Available { version: v("0.2.0"), link: Some(THIS_BUILD.releases_url().into()) }));
    }

    #[test]
    fn asked_checks_answer_and_timed_ones_stay_quiet() {
        let running = v("0.1.0");
        let mut s = Status::new(None);
        assert_eq!(s.on(&Event::Checking { manual: true }, &running), None);
        assert!(s.checking);
        assert_eq!(s.on(&checked(true, Decision::UpToDate, Next::Nothing), &running).as_deref(), Some("ghost-tv 0.1.0 is up to date."));
        assert!(!s.checking);
        assert_eq!(s.on(&checked(false, Decision::UpToDate, Next::Nothing), &running), None);
        assert!(s.on(&checked(true, Decision::NoBuild { version: v("0.2.0") }, Next::Nothing), &running).unwrap().contains("not yet for this system"));
        let failed = Event::CheckFailed { manual: true, error: UpdateError::Status { fetch: Fetch::Feed, status: 404 } };
        assert_eq!(s.on(&failed, &running).as_deref(), Some("Couldn't check for updates: the update feed couldn't be downloaded (HTTP 404)."));
        assert_eq!(s.on(&Event::CheckFailed { manual: false, error: UpdateError::Hash }, &running), None, "a timed check that fails stays quiet");
        assert_eq!(s.on(&checked(true, Decision::Update(offer()), Next::Notify(offer())), &running), None, "the notice says it");
    }

    #[test]
    fn dev_builds_are_said_short() {
        let running = v("0.0.0-dev-33");
        let mut s = Status::new(None);
        let asked = s.on(&checked(true, Decision::UpToDate, Next::Nothing), &running);
        assert_eq!(asked.as_deref(), Some("ghost-tv dev-33 is up to date."));
        s.on(&Event::Failed { version: v("0.0.0-dev-34"), error: UpdateError::NotStarting { detail: "--version failed".into() } }, &running);
        assert_eq!(
            s.shown(),
            Some(&Notice::Failed { message: "Couldn't update to ghost-tv dev-34: the new version didn't start here (--version failed), so it wasn't installed. ghost-tv dev-33 still works.".into() })
        );
        let mismatch = UpdateError::Mismatch { pointed: 35, signed: v("0.0.0-dev-34") };
        let failed = s.on(&Event::CheckFailed { manual: true, error: mismatch }, &running);
        assert_eq!(failed.as_deref(), Some("Couldn't check for updates: the dev channel points at dev-35, but the signed feed there is for dev-34, so it was ignored."));
    }

    #[test]
    fn earlier_runs_are_reported_once() {
        let mut s = Status::new(None);
        s.started(&Start::RolledBack { bad: v("0.2.0") }, &v("0.1.0"));
        assert_eq!(s.shown(), Some(&Notice::RolledBack { bad: v("0.2.0") }));
        let mut s = Status::new(None);
        s.started(&Start::ApplyFailed { version: v("0.2.0"), message: "the folder is in use".into() }, &v("0.1.0"));
        assert!(matches!(s.shown(), Some(Notice::Failed { message }) if message.contains("folder is in use") && message.contains("0.1.0 still works")));
    }
}
