//! First run, in the manner of Hex's onboarding: one centred step at a time (a title, one line, one card), Back at
//! the top, one primary action below, and a short roll between steps. It starts whenever this device has no owner
//! signed in and ends with the app. Streamers sign in, see hosting, choose whether they track gambling, and (if they
//! do) can bring in history; crew sign in and join the workspace they were invited to.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::tok::TextStyle;
use rune::{El, Spring, SpringPair, Transition, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Spinner, Switch, TextInput};
use stream_contract::{HostJoinStatus, HostSignInStatus};

use super::pages::workspaces;
use super::state::{Command, Page, Pending, State, Target};
use super::{icons, settings, theme, ui};

/// The column every step sits in.
const WIDTH: f32 = 440.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Welcome,
    SignIn,
    /// Crew only: join the workspace from the invite link.
    Join,
    /// Streamers only: hosting for crew.
    Hosting,
    /// Streamers only: whether the gambling and ledger tools show.
    Gambling,
    /// Streamers who track gambling: bring in Rainbet history (optional).
    History,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Onboarding {
    pub step: Step,
    /// Chose "I have an invite" on the welcome step.
    pub crew: bool,
    /// The owner signing in again because their saved tokens stopped opening: only sign-in, then ready.
    pub returning: bool,
}

impl Onboarding {
    pub fn start() -> Self {
        Self {
            step: Step::Welcome,
            crew: false,
            returning: false,
        }
    }

    /// The owner of this install signs in again; ownership, history and crew are unchanged.
    pub fn reconnect() -> Self {
        Self {
            step: Step::SignIn,
            crew: false,
            returning: true,
        }
    }

    /// The step after this one; `gambling` is whether the owner tracks gambling (history is only offered then).
    fn next(self, gambling: bool) -> Step {
        if self.returning {
            return Step::Ready;
        }
        match (self.step, self.crew) {
            (Step::Welcome, _) => Step::SignIn,
            (Step::SignIn, true) => Step::Join,
            (Step::SignIn, false) => Step::Hosting,
            (Step::Join, _) => Step::Ready,
            (Step::Hosting, _) => Step::Gambling,
            (Step::Gambling, _) if gambling => Step::History,
            (Step::Gambling | Step::History | Step::Ready, _) => Step::Ready,
        }
    }

    fn previous(self, gambling: bool) -> Option<Step> {
        if self.returning {
            return (self.step == Step::Ready).then_some(Step::SignIn);
        }
        match (self.step, self.crew) {
            (Step::Welcome, _) => None,
            (Step::SignIn, _) => Some(Step::Welcome),
            (Step::Join | Step::Hosting, _) => Some(Step::SignIn),
            (Step::Gambling, _) => Some(Step::Hosting),
            (Step::History, _) => Some(Step::Gambling),
            (Step::Ready, true) => Some(Step::Join),
            (Step::Ready, false) if gambling => Some(Step::History),
            (Step::Ready, false) => Some(Step::Gambling),
        }
    }
}

/// Steps roll up into place and fade; leaving ones roll up and out. No bounce, as Hex's product motion.
fn roll() -> Transition {
    let fade = |y: f32| Transition::offset(0.0, y).combined(Transition::opacity());
    Transition::asymmetric(fade(8.0), fade(-8.0)).springs(SpringPair::new(
        Spring::new(0.34, 0.0),
        Spring::new(0.26, 0.0),
    ))
}

fn go(s: &mut State, step: Step) {
    if let Some(onboarding) = &mut s.onboarding {
        onboarding.step = step;
    }
}

fn advance(s: &mut State) {
    if let Some(onboarding) = s.onboarding {
        go(s, onboarding.next(settings::tracks_gambling(s)));
    }
}

/// Leaves the first run for the app, on `page` (and, for crew, inside the joined workspace).
fn finish(s: &mut State, page: Page) {
    let joined = match &s.workspaces.join {
        Some(HostJoinStatus::Joined { workspace }) => Some(workspace.id.to_string()),
        _ => None,
    };
    s.onboarding = None;
    match joined {
        Some(id) if s.target == Target::Local => s.switch(Target::Remote(id)),
        _ => s.open(page),
    }
}

fn title(k: &Kit, copy: &str) -> El {
    text(copy)
        .key("heading")
        .font(TextStyle {
            size: 26.0,
            weight: 600.0,
            line_height: 32.0,
            ..k.ty.body_medium
        })
        .color(k.c.text_base)
}

fn lead(k: &Kit, copy: &str) -> El {
    let line = text(copy)
        .font(TextStyle {
            size: 15.0,
            line_height: 22.0,
            ..k.ty.body
        })
        .color(k.c.text_muted);
    // Rune has no centred text: a line that fits sits centred by its column; longer copy wraps at the column width.
    if copy.chars().count() <= 60 {
        line
    } else {
        line.wrap().w(WIDTH)
    }
}

fn card(k: &Kit) -> El {
    col()
        .w(WIDTH)
        .gap(12.0)
        .padding(20.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
}

fn primary(k: &Kit, key: &'static str, label: &str, enabled: bool, f: fn(&mut State)) -> El {
    Button::new(label)
        .variant(ButtonVariant::Contrast)
        .disabled(!enabled)
        .on_press(move |s: &mut Shell| f(s.stream_mut()))
        .build(k)
        .key(key)
}

fn welcome(k: &Kit) -> (El, El) {
    let r = theme::rose();
    let features = [
        (
            &icons::CHAT,
            "Chat and moderation with your own Twitch sign-in",
        ),
        (
            &icons::TARGET,
            "Bonus hunts, game calls and giveaways, live on stream",
        ),
        (
            &icons::CHART,
            "Profit and RTP from your Rainbet history, kept on this computer",
        ),
    ];
    let list = features.iter().fold(card(k), |card, (glyph, copy)| {
        card.child(
            row()
                .gap(12.0)
                .center_y()
                .child(icon(glyph, 18.0).color(r.rose))
                .child(
                    text(*copy)
                        .wrap()
                        .w(WIDTH - 80.0)
                        .font(k.ty.ui)
                        .color(k.c.text_base),
                ),
        )
    });
    let actions = row()
        .gap(10.0)
        .child(
            Button::new("I have an invite from a streamer")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    if let Some(onboarding) = &mut s.onboarding {
                        onboarding.crew = true;
                    }
                    advance(s);
                })
                .build(k)
                .key("onboarding-crew"),
        )
        .child(primary(
            k,
            "onboarding-continue",
            "Get started",
            true,
            advance,
        ));
    (list, actions)
}

fn sign_in(s: &State, k: &Kit) -> (El, El) {
    let busy = s.pending == Some(Pending::SignIn);
    let start = |label: &str| {
        Button::new(label)
            .variant(ButtonVariant::Neutral)
            .disabled(busy)
            .on_press(|s: &mut Shell| {
                let s = s.stream_mut();
                s.send(Command::StartSignIn, Some(Pending::SignIn))
            })
            .build(k)
            .key("sign-in")
    };
    let mut body = card(k);
    body = match &s.sign_in {
        Some(HostSignInStatus::Waiting { user_code, verification_uri, .. }) => {
            let (code, uri) = (user_code.clone(), verification_uri.clone());
            body.child(ui::caption(k, "Enter this code on Twitch"))
                .child(
                    text(user_code)
                        .key("user-code")
                        .selectable(true)
                        .font(TextStyle { size: 28.0, ..k.ty.mono })
                        .color(k.c.text_base),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new("Open Twitch")
                                .variant(ButtonVariant::Neutral)
                                .on_press_tx(move |s: &mut Shell, tx| { let s = s.stream_mut();
                                    if tx.open_url(&uri).is_err() {
                                        s.notice = Some(format!("Could not open the browser. Visit {uri} and enter the code."));
                                    }
                                })
                                .build(k)
                                .key("open-twitch"),
                        )
                        .child(
                            Button::new("Copy code")
                                .variant(ButtonVariant::Ghost)
                                .on_press_tx(move |_: &mut Shell, tx| tx.copy(code.clone()))
                                .build(k)
                                .key("copy-code"),
                        ),
                )
                .child(row().gap(8.0).center_y().child(Spinner::new().build(k)).child(ui::caption(k, "Waiting for Twitch…")))
        }
        Some(HostSignInStatus::SignedIn { owner }) => body.child(
            row()
                .gap(10.0)
                .center_y()
                .child(icon(&rune_kit::glyphs::CHECK, 18.0).color(theme::rose().foam))
                .child(ui::line(k, "signed-in", format!("Signed in as {}", owner.login))),
        ),
        Some(HostSignInStatus::Failed { message, .. }) => {
            body.child(ui::error_text(k, "sign-in-failed", message)).child(start("Try again"))
        }
        Some(HostSignInStatus::Reconnect { owner, message }) => body
            .child(ui::paragraph(k, message))
            .child(start(&format!("Sign in as {}", owner.login))),
        Some(HostSignInStatus::SignedOut { owner: Some(owner) }) => body
            .child(ui::paragraph(
                k,
                &format!(
                    "Your history, crew, chat logs and settings are still on this computer. This install belongs to @{}: sign in with that Twitch account to use them again.",
                    owner.login
                ),
            ))
            .child(start(&format!("Sign in as {}", owner.login))),
        _ => body
            .child(ui::paragraph(
                k,
                "The first account that signs in owns this install: its channel, history and crew. Your Twitch tokens never leave this computer.",
            ))
            .child(start("Sign in with Twitch")),
    };
    if let Some(notice) = &s.notice {
        body = body.child(ui::error_text(k, "notice", notice));
    }
    (
        body,
        primary(k, "onboarding-continue", "Continue", s.signed_in(), advance),
    )
}

fn join(s: &State, k: &Kit) -> (El, El) {
    let mut body = card(k).child(
        TextInput::new(&s.workspaces.invite)
            .placeholder("https://….opentunnel.xyz/invite/…")
            .label("Invite link")
            .on_edit(|s: &mut Shell| {
                let s = s.stream_mut();
                &mut s.workspaces.invite
            })
            .on_submit(|s: &mut Shell, _| {
                let s = s.stream_mut();
                workspaces::join(s)
            })
            .build(k)
            .key("invite-url"),
    );
    let joined = matches!(s.workspaces.join, Some(HostJoinStatus::Joined { .. }));
    body = match &s.workspaces.join {
        Some(HostJoinStatus::Waiting {
            user_code,
            verification_uri,
            ..
        }) => {
            let uri = verification_uri.clone();
            body.child(ui::caption(
                k,
                "Confirm this code on Twitch to prove who you are",
            ))
            .child(
                text(user_code.clone())
                    .font(TextStyle {
                        size: 24.0,
                        ..k.ty.mono
                    })
                    .color(k.c.text_base),
            )
            .child(
                Button::new("Open Twitch")
                    .variant(ButtonVariant::Neutral)
                    .on_press_tx(move |_: &mut Shell, tx| {
                        tx.open_url(&uri).ok();
                    })
                    .build(k),
            )
        }
        Some(HostJoinStatus::Joined { workspace }) => body.child(
            row()
                .gap(10.0)
                .center_y()
                .child(icon(&rune_kit::glyphs::CHECK, 18.0).color(theme::rose().foam))
                .child(ui::line(
                    k,
                    "joined",
                    format!("Joined {}'s workspace", workspace.host.login),
                )),
        ),
        Some(HostJoinStatus::Failed { message }) => {
            body.child(ui::error_text(k, "join-failed", message))
        }
        _ => body.child(
            Button::new("Join")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut Shell| workspaces::join(s.stream_mut()))
                .build(k)
                .key("join-button"),
        ),
    };
    if let Some(error) = &s.workspaces.error {
        body = body.child(ui::error_text(k, "workspaces-error", error));
    }
    (
        body,
        primary(k, "onboarding-continue", "Continue", joined, advance),
    )
}

fn hosting(s: &State, k: &Kit) -> (El, El) {
    (
        card(k).child(settings::hosting(s, k, "onboarding-hosting")),
        primary(k, "onboarding-continue", "Continue", true, advance),
    )
}

/// One switch for the whole gambling and ledger group, saved to this install's preferences at once.
fn gambling(s: &State, k: &Kit) -> (El, El) {
    let on = settings::tracks_gambling(s);
    let mut body = card(k)
        .child(ui::item(
            ui::titled(k, "I track gambling", settings::GAMBLING_ADDS),
            Switch::new(on)
                .label("I track gambling")
                .hide_label()
                .disabled(s.settings.saving.is_some() || s.settings.preferences.is_none())
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    settings::set_gambling(s, !on)
                })
                .build(k)
                .key("onboarding-gambling"),
        ))
        .child(ui::caption(
            k,
            "Turn any of them on or off later in Settings. Turning one off keeps its data.",
        ));
    if let Some(error) = &s.settings.error {
        body = body.child(ui::error_text(k, "onboarding-gambling-error", error));
    }
    (
        body,
        primary(k, "onboarding-continue", "Continue", true, advance),
    )
}

fn history(k: &Kit) -> (El, El) {
    let body = card(k)
        .child(ui::paragraph(
            k,
            "Export your bets (and deposits, withdrawals and rewards) from Rainbet as CSV, then import them. Reports and the account balance check use them; they stay on this computer.",
        ))
        .child(
            Button::new("Import a CSV now")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut Shell| { let s = s.stream_mut(); finish(s, Page::Imports) })
                .build(k)
                .key("onboarding-import"),
        );
    (
        body,
        primary(k, "onboarding-continue", "Continue", true, advance),
    )
}

fn ready(s: &State, k: &Kit) -> (El, El) {
    let r = theme::rose();
    let line = match &s.workspaces.join {
        Some(HostJoinStatus::Joined { workspace }) if s.onboarding.is_some_and(|o| o.crew) => {
            format!(
                "You will open {}'s workspace. Pin chat beside any page from its header.",
                workspace.host.login
            )
        }
        _ => "Pin chat beside any page from its header, and find the OBS widget under Widgets."
            .to_string(),
    };
    let body = card(k).child(
        row()
            .gap(10.0)
            .center_y()
            .child(icon(&rune_kit::glyphs::CHECK, 18.0).color(r.foam))
            .child(ui::line(k, "ready", line)),
    );
    (
        body,
        primary(k, "onboarding-finish", "Open ghost-stream", true, |s| {
            finish(s, Page::Home)
        }),
    )
}

pub fn view(s: &State, k: &Kit) -> El {
    let Some(onboarding) = s.onboarding else {
        return col();
    };
    let (heading, copy) = match onboarding.step {
        Step::Welcome => (
            "Welcome to ghost-stream",
            "Your stream's tools in one place, running on this computer.",
        ),
        Step::SignIn
            if matches!(
                s.sign_in,
                Some(HostSignInStatus::SignedOut { owner: Some(_) })
            ) =>
        {
            (
                "You're logged out",
                "Sign in with Twitch to use ghost-stream again.",
            )
        }
        Step::SignIn if onboarding.returning => (
            "Sign in to Twitch again",
            "Twitch needs you to confirm your sign-in again. Nothing else changes.",
        ),
        Step::SignIn => (
            "Sign in with Twitch",
            "Twitch shows a code to confirm in your browser.",
        ),
        Step::Join => (
            "Join your streamer's workspace",
            "Paste the invite link they sent you. You will use the tools they granted.",
        ),
        Step::Hosting => (
            "Let your crew in",
            "Hosting makes this install reachable for the crew you invite. It stays on until you turn it off.",
        ),
        Step::Gambling => (
            "Do you track gambling?",
            "Ledger tools for streamers who play on stream.",
        ),
        Step::History => (
            "Bring in your history",
            "Optional: reports start from your Rainbet exports.",
        ),
        Step::Ready => ("You're all set", "Everything is ready."),
    };
    let (body, action) = match onboarding.step {
        Step::Welcome => welcome(k),
        Step::SignIn => sign_in(s, k),
        Step::Join => join(s, k),
        Step::Hosting => hosting(s, k),
        Step::Gambling => gambling(s, k),
        Step::History => history(k),
        Step::Ready => ready(s, k),
    };
    let mut bar = row().w_full().h(48.0).px(20.0).center_y();
    if let Some(previous) = onboarding.previous(settings::tracks_gambling(s)) {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    go(s, previous)
                })
                .build(k)
                .key("onboarding-back"),
        );
    }
    bar = bar.child(rune::spacer());
    if onboarding.step == Step::History {
        bar = bar.child(
            Button::new("Skip")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    go(s, Step::Ready)
                })
                .build(k)
                .key("onboarding-skip"),
        );
    }
    let step = col()
        .key(format!("onboarding-{:?}", onboarding.step))
        .gap(22.0)
        .items_center()
        .child(
            col()
                .gap(8.0)
                .items_center()
                .child(title(k, heading))
                .child(lead(k, copy)),
        )
        .child(body)
        .child(row().h(32.0).center_y().child(action))
        .transition(roll());
    col()
        .key("onboarding")
        .w_full()
        .h_full()
        .fill(k.c.page)
        .child(bar)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .items_center()
                .justify_center()
                .pb(48.0)
                .child(step),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_in(s: &mut State) {
        let owner = serde_json::json!({ "kind": "signed-in", "owner": { "userId": "1001", "login": "sampleviewer" } });
        if let Ok(status) = serde_json::from_value(owner) {
            s.set_sign_in(status);
        }
    }

    #[test]
    fn a_streamer_signs_in_then_sees_hosting_and_history() {
        let mut s = State::default();
        s.set_sign_in(HostSignInStatus::SignedOut { owner: None });
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::Welcome));
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::SignIn));
        signed_in(&mut s);
        assert!(s.signed_in());
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::Hosting));
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::Gambling));
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::History));
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::Ready));
        finish(&mut s, Page::Home);
        assert!(s.onboarding.is_none());
        assert_eq!(s.page, Page::Home);
    }

    #[test]
    fn an_owner_whose_tokens_stopped_opening_only_signs_in_again() {
        let mut s = State::default();
        let reconnect = serde_json::json!({
            "kind": "reconnect",
            "owner": { "userId": "1001", "login": "sampleviewer" },
            "message": "Sign in again as @sampleviewer.",
        });
        let Ok(status) = serde_json::from_value(reconnect) else {
            panic!("reconnect status parses");
        };
        s.set_sign_in(status);
        assert_eq!(s.onboarding, Some(Onboarding::reconnect()));
        assert!(!s.signed_in());
        assert_eq!(
            s.onboarding.and_then(|o| o.previous(true)),
            None,
            "no welcome to go back to"
        );
        signed_in(&mut s);
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::Ready));
    }

    #[test]
    fn crew_join_after_signing_in_and_skip_hosting() {
        let mut onboarding = Onboarding {
            step: Step::SignIn,
            crew: true,
            returning: false,
        };
        assert_eq!(onboarding.next(true), Step::Join);
        onboarding.step = Step::Join;
        assert_eq!(onboarding.next(true), Step::Ready);
        assert_eq!(onboarding.previous(true), Some(Step::SignIn));
        onboarding.step = Step::Ready;
        assert_eq!(
            onboarding.previous(false),
            Some(Step::Join),
            "crew never see the gambling step"
        );
        // A device already signed in never starts the first run.
        let mut s = State::default();
        signed_in(&mut s);
        assert!(s.onboarding.is_none());
    }

    #[test]
    fn a_streamer_who_does_not_track_gambling_skips_history_and_saves_the_choice() {
        let mut s = State::default();
        s.set_sign_in(HostSignInStatus::SignedOut { owner: None });
        signed_in(&mut s);
        let preferences = serde_json::json!({ "revision": 0, "enabledTools": ["hunts", "game-picker", "ante-prices", "reports", "imports", "account"], "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] }, "quickActions": ["poll", "prediction", "ad", "raid", "shoutout", "marker", "clip"] });
        settings::receive(&mut s, settings::Purpose::Load, Ok(preferences));
        go(&mut s, Step::Gambling);
        settings::set_gambling(&mut s, false);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no save")
        };
        assert_eq!(
            call.body,
            Some(serde_json::json!({ "expectedRevision": 0, "enabledTools": [] }))
        );
        assert!(!settings::tracks_gambling(&s));
        advance(&mut s);
        assert_eq!(s.onboarding.map(|o| o.step), Some(Step::Ready));
        assert_eq!(
            s.onboarding.and_then(|o| o.previous(false)),
            Some(Step::Gambling)
        );
    }
}
