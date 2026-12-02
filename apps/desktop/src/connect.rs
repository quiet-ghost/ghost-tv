//! The Connect dialog's flow, after opencode-rune's (`features/connect`: `dialog.rs` around
//! `machine.rs`): a searchable list of services, then the picked one's sign-in (its ways to sign
//! in, waiting on the one picked, a failure with Try again), then its accounts once connected.
//!
//! Pure: the app runs the [`Effect`]s with the sign-in mechanisms it already has (the sign-in
//! window, browser imports, Twitch's device code) and passes where every account stands, as a
//! [`Snapshot`], to each [`transition`]; [`Event::Observed`] is "the accounts changed". Another
//! service (Kick, a streamer tool) is another [`Service`] with its own [`Method`]s; the steps stay.

use crate::app::App;
use ghost_module_youtube::Account;
use crate::platform::Mode;

/// A service the dialog connects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    YouTube,
    Twitch,
}

impl Service {
    /// In the list's order.
    pub const ALL: [Service; 2] = [Service::YouTube, Service::Twitch];

    pub fn label(self) -> &'static str {
        match self {
            Service::YouTube => "YouTube",
            Service::Twitch => "Twitch",
        }
    }

    /// For element keys.
    pub fn id(self) -> &'static str {
        match self {
            Service::YouTube => "youtube",
            Service::Twitch => "twitch",
        }
    }

    pub fn of(mode: Mode) -> Service {
        match mode {
            Mode::YouTube => Service::YouTube,
            Mode::Twitch => Service::Twitch,
        }
    }

    pub fn mode(self) -> Mode {
        match self {
            Service::YouTube => Mode::YouTube,
            Service::Twitch => Mode::Twitch,
        }
    }
}

/// What a sign-in connects: the service's account, or Twitch's web session (Streamlink plays as
/// you with it: Turbo and subscriptions skip ads).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Account,
    Perks,
}

/// A way to sign in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    /// A browser window on a throwaway profile, at the service's login page.
    Window,
    /// The session read once from a browser profile already signed in: `profile` indexes the
    /// profiles found (`app::Browsers`), `from` is its label.
    Import { profile: usize, from: String },
    /// Twitch's device code, entered at twitch.tv/activate.
    DeviceCode,
}

/// Where an account stands, as the app has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    SignedOut { notice: Option<String> },
    /// Signing in, or checking a saved sign-in.
    Busy,
    SignedIn,
}

/// Every account the dialog follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub youtube: Status,
    pub twitch: Status,
    pub perks: Status,
}

impl Snapshot {
    pub fn status(&self, service: Service, goal: Goal) -> &Status {
        match (service, goal) {
            (Service::YouTube, _) => &self.youtube,
            (Service::Twitch, Goal::Account) => &self.twitch,
            (Service::Twitch, Goal::Perks) => &self.perks,
        }
    }

    /// Something of the service is signed in (Twitch: its account or its perks).
    pub fn connected(&self, service: Service) -> bool {
        match service {
            Service::YouTube => self.youtube == Status::SignedIn,
            Service::Twitch => self.twitch == Status::SignedIn || self.perks == Status::SignedIn,
        }
    }

    /// The app's accounts now.
    pub fn of(s: &App) -> Snapshot {
        use ghost_module_twitch::auth::Account as Twitch;
        use ghost_module_twitch::web::Web;
        let youtube = match &s.youtube.account {
            Account::SignedIn { .. } => Status::SignedIn,
            Account::SignedOut { notice } => Status::SignedOut { notice: notice.clone() },
            Account::Restoring { .. } | Account::SigningIn { .. } | Account::Importing { .. } | Account::Connecting { .. } => Status::Busy,
        };
        let twitch = match &s.twitch.account {
            Twitch::SignedIn { .. } => Status::SignedIn,
            Twitch::SignedOut { notice } => Status::SignedOut { notice: notice.clone() },
            Twitch::Unconfigured => Status::SignedOut { notice: None },
            Twitch::Restoring | Twitch::Starting { .. } | Twitch::Authorizing { .. } | Twitch::Validating { .. } | Twitch::Refreshing { .. } => {
                Status::Busy
            }
        };
        let perks = match &s.twitch.web {
            Web::On { .. } => Status::SignedIn,
            Web::Off { notice } => Status::SignedOut { notice: notice.clone() },
            Web::Restoring | Web::Importing { .. } | Web::Window { .. } | Web::Checking { .. } => Status::Busy,
        };
        Snapshot { youtube, twitch, perks }
    }
}

/// How far a sign-in has come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The ways to sign in.
    Choosing,
    /// A saved sign-in the app is checking (at launch, after a refresh): not one this dialog
    /// started, so not the dialog's to cancel.
    Checking,
    /// The picked way is under way.
    Waiting(Method),
    Failed { method: Method, error: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The searchable list of services.
    Picker,
    /// `followup`: Twitch's perks, offered right after its account connected ("Not now" skips them).
    SignIn { service: Service, goal: Goal, phase: Phase, followup: bool },
    /// The service's accounts; `confirming` asks before signing out.
    Accounts { service: Service, confirming: bool },
}

impl Step {
    pub fn service(&self) -> Option<Service> {
        match self {
            Step::Picker => None,
            Step::SignIn { service, .. } | Step::Accounts { service, .. } => Some(*service),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub step: Step,
}

/// The dialog while it's open, and its inputs: the list's search and lit row, and whether the
/// device code was just copied.
#[derive(Default)]
pub struct Connect {
    pub dialog: Option<Dialog>,
    pub search: rune::TextEdit,
    pub active: Option<Service>,
    pub copied: bool,
}

/// Where a breadcrumb or Back goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Picker,
    /// The ways to sign in, from a sign-in under way or failed.
    Methods,
    Accounts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Picked(Service),
    MethodPicked(Method),
    /// The picked way couldn't start (no browser, no worker): why.
    StartFailed(String),
    /// The accounts changed (the snapshot passed along says how).
    Observed,
    /// Stops the sign-in under way.
    Cancel,
    Retry,
    Navigate(Target),
    SignOutAsked,
    SignOutCancelled,
    SignOutConfirmed,
    /// Twitch's accounts: turn its perks on.
    PerksOn,
    PerksOff,
    /// Skips the perks offered after Twitch connected.
    NotNow,
    /// Escape, the close cross, a press outside.
    Disposed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Start { service: Service, goal: Goal, method: Method },
    Cancel { service: Service, goal: Goal },
    SignOut(Service),
    PerksOff,
    /// Look for browser profiles again (the import rows).
    Rescan,
    /// Just signed in: say so.
    Connected { service: Service, goal: Goal },
    Close,
}

pub type Transition = (Dialog, Vec<Effect>);

/// The ways `service` has to reach `goal`, given the browser profiles found to import from (their
/// labels). The window is always offered: without a Chromium-family browser it fails, saying so.
pub fn methods(service: Service, goal: Goal, profiles: &[String]) -> Vec<Method> {
    if (service, goal) == (Service::Twitch, Goal::Account) {
        return vec![Method::DeviceCode];
    }
    let imports = profiles.iter().enumerate().map(|(profile, from)| Method::Import { profile, from: from.clone() });
    // The window first: Google accepts it without a browser of yours signed in.
    std::iter::once(Method::Window).chain(imports).collect()
}

/// Opens the dialog: on the list, or on `service` (its accounts when connected, else its sign-in).
pub fn open(service: Option<Service>, snap: &Snapshot) -> Transition {
    match service {
        None => (Dialog { step: Step::Picker }, vec![Effect::Rescan]),
        Some(service) => entry(service, snap, true),
    }
}

/// Opens straight on Twitch's perks (Settings › Accounts' Turn on).
pub fn open_perks(snap: &Snapshot) -> Transition {
    let phase = if snap.perks == Status::Busy { Phase::Checking } else { Phase::Choosing };
    (Dialog { step: Step::SignIn { service: Service::Twitch, goal: Goal::Perks, phase, followup: false } }, vec![Effect::Rescan])
}

/// The first step for `service`. `auto`: a single way to sign in starts at once, as
/// opencode-rune's one-method providers do (Twitch's code opens twitch.tv/activate).
fn entry(service: Service, snap: &Snapshot, auto: bool) -> Transition {
    if snap.connected(service) {
        return (Dialog { step: Step::Accounts { service, confirming: false } }, vec![Effect::Rescan]);
    }
    // Twitch's account always: its client id is built in. One that isn't a client id
    // (a bad `TWITCH_CLIENT_ID`) fails the start, saying so.
    let goal = Goal::Account;
    let phase = if *snap.status(service, goal) == Status::Busy { Phase::Checking } else { Phase::Choosing };
    if phase == Phase::Choosing && auto && (service, goal) == (Service::Twitch, Goal::Account) {
        return start(service, goal, Method::DeviceCode, false);
    }
    (Dialog { step: Step::SignIn { service, goal, phase, followup: false } }, vec![Effect::Rescan])
}

fn start(service: Service, goal: Goal, method: Method, followup: bool) -> Transition {
    let effect = Effect::Start { service, goal, method: method.clone() };
    (Dialog { step: Step::SignIn { service, goal, phase: Phase::Waiting(method), followup } }, vec![effect])
}

fn at(step: Step) -> Transition {
    (Dialog { step }, vec![])
}

/// Stops what the step left running: a sign-in it started.
pub fn cleanup(step: &Step) -> Vec<Effect> {
    match step {
        Step::SignIn { service, goal, phase: Phase::Waiting(_), .. } => vec![Effect::Cancel { service: *service, goal: *goal }],
        _ => vec![],
    }
}

/// Where Back goes from the step; none from the list.
pub fn back_target(d: &Dialog, snap: &Snapshot) -> Option<Target> {
    let Step::SignIn { service, goal, phase, .. } = &d.step else {
        return matches!(d.step, Step::Accounts { .. }).then_some(Target::Picker);
    };
    let started = matches!(phase, Phase::Waiting(_) | Phase::Failed { .. });
    match (service, goal) {
        // Twitch's account has one way in: back from it is the list.
        (Service::Twitch, Goal::Account) => Some(Target::Picker),
        _ if started => Some(Target::Methods),
        (_, Goal::Perks) if snap.connected(*service) => Some(Target::Accounts),
        _ => Some(Target::Picker),
    }
}

/// A sign-in for `service`'s `goal` went through: Twitch's account goes on to its perks while they're
/// off; anything else shows the accounts.
fn signed_in(service: Service, goal: Goal, snap: &Snapshot) -> Transition {
    let connected = Effect::Connected { service, goal };
    if (service, goal) == (Service::Twitch, Goal::Account) && snap.perks != Status::SignedIn {
        let step = Step::SignIn { service, goal: Goal::Perks, phase: Phase::Choosing, followup: true };
        return (Dialog { step }, vec![connected, Effect::Rescan]);
    }
    (Dialog { step: Step::Accounts { service, confirming: false } }, vec![connected])
}

pub fn transition(d: &Dialog, snap: &Snapshot, event: Event) -> Transition {
    let same = || (d.clone(), vec![]);
    match event {
        Event::Disposed => return (d.clone(), [cleanup(&d.step), vec![Effect::Close]].concat()),
        Event::Navigate(target) => {
            if back_target(d, snap) != Some(target) && target != Target::Picker {
                return same();
            }
            let leave = cleanup(&d.step);
            let (next, effects) = match (target, &d.step) {
                (Target::Picker, _) => (Dialog { step: Step::Picker }, vec![]),
                (Target::Accounts, Step::SignIn { service, .. }) => at(Step::Accounts { service: *service, confirming: false }),
                (Target::Methods, Step::SignIn { service, goal, followup, .. }) => {
                    at(Step::SignIn { service: *service, goal: *goal, phase: Phase::Choosing, followup: *followup })
                }
                _ => return same(),
            };
            return (next, [leave, effects].concat());
        }
        _ => {}
    }
    match (&d.step, event) {
        (Step::Picker, Event::Picked(service)) => entry(service, snap, true),
        (Step::SignIn { service, goal, phase, followup }, event) => sign_in(d, snap, *service, *goal, phase, *followup, event),
        (Step::Accounts { service, confirming }, event) => accounts(d, snap, *service, *confirming, event),
        _ => same(),
    }
}

fn sign_in(d: &Dialog, snap: &Snapshot, service: Service, goal: Goal, phase: &Phase, followup: bool, event: Event) -> Transition {
    let step = |phase: Phase| Step::SignIn { service, goal, phase, followup };
    let status = snap.status(service, goal);
    match (phase, event) {
        (Phase::Choosing | Phase::Failed { .. }, Event::MethodPicked(method)) => start(service, goal, method, followup),
        (Phase::Failed { method, .. }, Event::Retry) => start(service, goal, method.clone(), followup),
        (Phase::Waiting(method), Event::StartFailed(error)) => at(step(Phase::Failed { method: method.clone(), error })),
        (Phase::Waiting(_), Event::Cancel) => (Dialog { step: step(Phase::Choosing) }, cleanup(&d.step)),
        (Phase::Choosing, Event::NotNow) if followup => at(Step::Accounts { service, confirming: false }),
        (Phase::Waiting(method), Event::Observed) => match status {
            Status::SignedIn => signed_in(service, goal, snap),
            Status::SignedOut { notice: Some(error) } => at(step(Phase::Failed { method: method.clone(), error: error.clone() })),
            // Stopped elsewhere (the top bar's Cancel sign-in).
            Status::SignedOut { notice: None } => at(step(Phase::Choosing)),
            Status::Busy => (d.clone(), vec![]),
        },
        (Phase::Checking, Event::Observed) => match status {
            Status::SignedIn => at(Step::Accounts { service, confirming: false }),
            Status::SignedOut { .. } => at(step(Phase::Choosing)),
            Status::Busy => (d.clone(), vec![]),
        },
        // Signed in some other way meanwhile (a restore that finished late).
        (Phase::Choosing | Phase::Failed { .. }, Event::Observed) if *status == Status::SignedIn => at(Step::Accounts { service, confirming: false }),
        _ => (d.clone(), vec![]),
    }
}

fn accounts(d: &Dialog, snap: &Snapshot, service: Service, confirming: bool, event: Event) -> Transition {
    let here = |confirming| at(Step::Accounts { service, confirming });
    match event {
        // Signed out elsewhere (or Twitch ended the session): its sign-in, without starting one.
        Event::Observed if !snap.connected(service) => entry(service, snap, false),
        Event::SignOutAsked => here(true),
        Event::SignOutCancelled if confirming => here(false),
        // Signed out, the list shows it as not connected.
        Event::SignOutConfirmed if confirming => (Dialog { step: Step::Picker }, vec![Effect::SignOut(service)]),
        Event::PerksOn if service == Service::Twitch && snap.perks != Status::SignedIn => {
            at(Step::SignIn { service, goal: Goal::Perks, phase: Phase::Choosing, followup: false })
        }
        Event::PerksOff if service == Service::Twitch => (d.clone(), vec![Effect::PerksOff]),
        _ => (d.clone(), vec![]),
    }
}

/// A sign-in this dialog started is under way: a stray press beside the dialog mustn't drop it.
pub fn authorizing(d: &Dialog) -> bool {
    matches!(d.step, Step::SignIn { phase: Phase::Waiting(_), .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out() -> Status {
        Status::SignedOut { notice: None }
    }

    fn snap() -> Snapshot {
        Snapshot { youtube: out(), twitch: out(), perks: out() }
    }

    fn sign_in_step(d: &Dialog) -> (Service, Goal, Phase) {
        match &d.step {
            Step::SignIn { service, goal, phase, .. } => (*service, *goal, phase.clone()),
            other => panic!("not a sign-in: {other:?}"),
        }
    }

    #[test]
    fn the_list_picks_youtube_whose_ways_to_sign_in_wait_for_a_pick() {
        let (d, fx) = open(None, &snap());
        assert_eq!(d.step, Step::Picker);
        assert_eq!(fx, [Effect::Rescan]);
        let (d, fx) = transition(&d, &snap(), Event::Picked(Service::YouTube));
        assert_eq!(sign_in_step(&d), (Service::YouTube, Goal::Account, Phase::Choosing));
        assert_eq!(fx, [Effect::Rescan], "nothing starts before a pick");
        assert_eq!(back_target(&d, &snap()), Some(Target::Picker));
    }

    #[test]
    fn methods_put_the_window_first_and_twitch_s_account_has_only_the_code() {
        let profiles = ["Helium".to_owned(), "Firefox".to_owned()];
        assert_eq!(
            methods(Service::YouTube, Goal::Account, &profiles),
            [Method::Window, Method::Import { profile: 0, from: "Helium".into() }, Method::Import { profile: 1, from: "Firefox".into() }]
        );
        assert_eq!(methods(Service::Twitch, Goal::Perks, &[]), [Method::Window]);
        assert_eq!(methods(Service::Twitch, Goal::Account, &profiles), [Method::DeviceCode]);
    }

    #[test]
    fn a_window_sign_in_waits_then_shows_the_account() {
        let (d, _) = open(Some(Service::YouTube), &snap());
        let (d, fx) = transition(&d, &snap(), Event::MethodPicked(Method::Window));
        assert_eq!(fx, [Effect::Start { service: Service::YouTube, goal: Goal::Account, method: Method::Window }]);
        assert!(authorizing(&d));
        assert_eq!(back_target(&d, &snap()), Some(Target::Methods));
        let busy = Snapshot { youtube: Status::Busy, ..snap() };
        let (d, fx) = transition(&d, &busy, Event::Observed);
        assert!(fx.is_empty() && authorizing(&d), "still waiting");
        let done = Snapshot { youtube: Status::SignedIn, ..snap() };
        let (d, fx) = transition(&d, &done, Event::Observed);
        assert_eq!(d.step, Step::Accounts { service: Service::YouTube, confirming: false });
        assert_eq!(fx, [Effect::Connected { service: Service::YouTube, goal: Goal::Account }]);
    }

    #[test]
    fn cancel_stops_the_sign_in_and_goes_back_to_the_ways() {
        let (d, _) = open(Some(Service::YouTube), &snap());
        let (d, _) = transition(&d, &snap(), Event::MethodPicked(Method::Window));
        let (d, fx) = transition(&d, &snap(), Event::Cancel);
        assert_eq!(sign_in_step(&d).2, Phase::Choosing);
        assert_eq!(fx, [Effect::Cancel { service: Service::YouTube, goal: Goal::Account }]);
        // Closing while waiting cancels too; closing at rest only closes.
        let (d, _) = transition(&d, &snap(), Event::MethodPicked(Method::Window));
        let (_, fx) = transition(&d, &snap(), Event::Disposed);
        assert_eq!(fx, [Effect::Cancel { service: Service::YouTube, goal: Goal::Account }, Effect::Close]);
        let (picker, _) = open(None, &snap());
        assert_eq!(transition(&picker, &snap(), Event::Disposed).1, [Effect::Close]);
    }

    #[test]
    fn a_failure_says_why_and_try_again_starts_the_same_way_again() {
        let import = Method::Import { profile: 1, from: "Brave".into() };
        let (d, _) = open(Some(Service::YouTube), &snap());
        let (d, _) = transition(&d, &snap(), Event::MethodPicked(import.clone()));
        let failed = Snapshot { youtube: Status::SignedOut { notice: Some("Brave isn't signed in to YouTube.".into()) }, ..snap() };
        let (d, _) = transition(&d, &failed, Event::Observed);
        assert_eq!(sign_in_step(&d).2, Phase::Failed { method: import.clone(), error: "Brave isn't signed in to YouTube.".into() });
        let (d, fx) = transition(&d, &failed, Event::Retry);
        assert_eq!(fx, [Effect::Start { service: Service::YouTube, goal: Goal::Account, method: import }]);
        let (d, _) = transition(&d, &snap(), Event::StartFailed("No browser.".into()));
        assert!(matches!(sign_in_step(&d).2, Phase::Failed { error, .. } if error == "No browser."));
        // Back from a failure is the ways to sign in, then the list.
        let (d, fx) = transition(&d, &snap(), Event::Navigate(Target::Methods));
        assert!(fx.is_empty(), "nothing was running");
        assert_eq!(sign_in_step(&d).2, Phase::Choosing);
        let (d, _) = transition(&d, &snap(), Event::Navigate(Target::Picker));
        assert_eq!(d.step, Step::Picker);
    }

    #[test]
    fn twitch_starts_its_code_at_once_then_offers_the_perks() {
        let (d, fx) = transition(&open(None, &snap()).0, &snap(), Event::Picked(Service::Twitch));
        assert_eq!(sign_in_step(&d), (Service::Twitch, Goal::Account, Phase::Waiting(Method::DeviceCode)));
        assert_eq!(fx, [Effect::Start { service: Service::Twitch, goal: Goal::Account, method: Method::DeviceCode }]);
        assert_eq!(back_target(&d, &snap()), Some(Target::Picker), "one way in: back is the list");
        let signed_in = Snapshot { twitch: Status::SignedIn, ..snap() };
        let (d, fx) = transition(&d, &signed_in, Event::Observed);
        assert_eq!(d.step, Step::SignIn { service: Service::Twitch, goal: Goal::Perks, phase: Phase::Choosing, followup: true });
        assert_eq!(fx, [Effect::Connected { service: Service::Twitch, goal: Goal::Account }, Effect::Rescan]);
        assert_eq!(back_target(&d, &signed_in), Some(Target::Accounts));
        let (accounts, _) = transition(&d, &signed_in, Event::NotNow);
        assert_eq!(accounts.step, Step::Accounts { service: Service::Twitch, confirming: false });
        // Or the perks, by window, then the accounts.
        let (d, fx) = transition(&d, &signed_in, Event::MethodPicked(Method::Window));
        assert_eq!(fx, [Effect::Start { service: Service::Twitch, goal: Goal::Perks, method: Method::Window }]);
        let both = Snapshot { perks: Status::SignedIn, ..signed_in };
        let (d, fx) = transition(&d, &both, Event::Observed);
        assert_eq!(d.step, Step::Accounts { service: Service::Twitch, confirming: false });
        assert_eq!(fx, [Effect::Connected { service: Service::Twitch, goal: Goal::Perks }]);
    }

    #[test]
    fn an_expired_code_fails_with_its_message_and_try_again_asks_for_a_new_one() {
        let (d, _) = open(Some(Service::Twitch), &snap());
        let expired = Snapshot { twitch: Status::SignedOut { notice: Some("The sign-in code expired.".into()) }, ..snap() };
        let (d, _) = transition(&d, &expired, Event::Observed);
        assert!(matches!(sign_in_step(&d).2, Phase::Failed { method: Method::DeviceCode, .. }));
        let (_, fx) = transition(&d, &expired, Event::Retry);
        assert_eq!(fx, [Effect::Start { service: Service::Twitch, goal: Goal::Account, method: Method::DeviceCode }]);
    }

    #[test]
    fn twitch_opens_on_its_account_and_a_start_that_fails_says_why() {
        let (d, fx) = open(Some(Service::Twitch), &snap());
        assert_eq!(sign_in_step(&d), (Service::Twitch, Goal::Account, Phase::Waiting(Method::DeviceCode)));
        assert_eq!(fx, [Effect::Start { service: Service::Twitch, goal: Goal::Account, method: Method::DeviceCode }]);
        let (d, _) = transition(&d, &snap(), Event::StartFailed("TWITCH_CLIENT_ID isn't a Twitch client id.".into()));
        assert!(matches!(sign_in_step(&d).2, Phase::Failed { method: Method::DeviceCode, error } if error.contains("TWITCH_CLIENT_ID")));
    }

    #[test]
    fn a_connected_service_opens_on_its_accounts_where_sign_out_asks_first() {
        let signed_in = Snapshot { youtube: Status::SignedIn, ..snap() };
        let (d, _) = open(Some(Service::YouTube), &signed_in);
        assert_eq!(d.step, Step::Accounts { service: Service::YouTube, confirming: false });
        let (d, fx) = transition(&d, &signed_in, Event::SignOutConfirmed);
        assert!(fx.is_empty(), "not without asking");
        let (d, _) = transition(&d, &signed_in, Event::SignOutAsked);
        let (kept, _) = transition(&d, &signed_in, Event::SignOutCancelled);
        assert_eq!(kept.step, Step::Accounts { service: Service::YouTube, confirming: false });
        let (d, fx) = transition(&d, &signed_in, Event::SignOutConfirmed);
        assert_eq!(fx, [Effect::SignOut(Service::YouTube)]);
        assert_eq!(d.step, Step::Picker);
    }

    #[test]
    fn accounts_signed_out_elsewhere_fall_back_to_the_sign_in_without_starting_it() {
        let both = Snapshot { twitch: Status::SignedIn, perks: Status::SignedIn, ..snap() };
        let (d, _) = open(Some(Service::Twitch), &both);
        let (d, fx) = transition(&d, &snap(), Event::Observed);
        assert_eq!(sign_in_step(&d), (Service::Twitch, Goal::Account, Phase::Choosing));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Start { .. })), "{fx:?}");
    }

    #[test]
    fn twitch_accounts_turn_the_perks_on_and_off() {
        let account = Snapshot { twitch: Status::SignedIn, ..snap() };
        let (d, _) = open(Some(Service::Twitch), &account);
        let (perks, _) = transition(&d, &account, Event::PerksOn);
        assert_eq!(perks.step, Step::SignIn { service: Service::Twitch, goal: Goal::Perks, phase: Phase::Choosing, followup: false });
        assert_eq!(back_target(&perks, &account), Some(Target::Accounts));
        let (back, _) = transition(&perks, &account, Event::Navigate(Target::Accounts));
        assert_eq!(back.step, d.step);
        let both = Snapshot { perks: Status::SignedIn, ..account };
        assert_eq!(transition(&d, &both, Event::PerksOff).1, [Effect::PerksOff]);
    }

    #[test]
    fn a_saved_sign_in_being_checked_shows_as_checking_until_it_settles() {
        let busy = Snapshot { youtube: Status::Busy, ..snap() };
        let (d, _) = open(Some(Service::YouTube), &busy);
        assert_eq!(sign_in_step(&d).2, Phase::Checking);
        assert!(!authorizing(&d), "not the dialog's to cancel");
        assert_eq!(transition(&d, &busy, Event::Disposed).1, [Effect::Close]);
        let done = Snapshot { youtube: Status::SignedIn, ..snap() };
        assert_eq!(transition(&d, &done, Event::Observed).0.step, Step::Accounts { service: Service::YouTube, confirming: false });
    }

    #[test]
    fn a_stale_crumb_goes_nowhere_and_leaving_a_wait_cancels_it() {
        let (d, _) = open(Some(Service::YouTube), &snap());
        assert_eq!(transition(&d, &snap(), Event::Navigate(Target::Accounts)).0, d, "not connected: no accounts to go to");
        let (d, _) = transition(&d, &snap(), Event::MethodPicked(Method::Window));
        let (d, fx) = transition(&d, &snap(), Event::Navigate(Target::Picker));
        assert_eq!(d.step, Step::Picker);
        assert_eq!(fx, [Effect::Cancel { service: Service::YouTube, goal: Goal::Account }]);
    }
}
