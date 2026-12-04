//! The Connect dialog on screen. Its steps and states follow opencode-rune's connect dialog (a
//! searchable list, a breadcrumb per service, the ways in, waiting, failure, accounts); its look
//! is ghost-tv's own (`ghost_ui::style`): a tinted card with soft corners whose top edge stays put as
//! the steps change height, section labels with an accent tick, icon badges, pill buttons.

use ghost_ui::icons;
use ghost_ui::style::{self, Tint, radius, space, ty};
use crate::app::App;
use ghost_module_youtube::Account;
use browser_signin::ImportWait;
use crate::connect::{Event, Goal, Method, Phase, Service, Snapshot, Status, Step, Target};
use ghost_module_twitch::auth::Account as Twitch;
use ghost_module_twitch::web::Web;
use rune::tok::TextStyle;
use rune::{Color, Cursor, El, Key, KeyEvent, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Kit, Loader, TextInput};
use rune_theme_opencode::icons as ic;
use crate::shell::AppState;
use ghost_kernel::Shell;

const WIDTH: f32 = 600.0;
const MAX_H: f32 = 600.0;

/// Body copy.
fn body(k: &Kit) -> TextStyle {
    ty::subtitle(k)
}

/// A row's or a block's title.
fn body_medium(k: &Kit) -> TextStyle {
    ty::nav(k)
}

/// Second lines and notes.
fn small(k: &Kit) -> TextStyle {
    ty::detail(k)
}

/// A device code's characters: 28 pt mono, set bold.
fn digit(k: &Kit) -> TextStyle {
    TextStyle { size: 28.0, weight: 620.0, line_height: 32.0, ..k.ty.mono }
}

fn mark(service: Service) -> &'static rune::Icon {
    match service {
        Service::YouTube => &icons::YOUTUBE,
        Service::Twitch => &icons::TWITCH,
    }
}

/// The dialog over everything, while open; `win` is the window's size in points.
pub fn layer(s: &App, k: &'static Kit, win: [f32; 2], layer: &mut Vec<El>) {
    let Some(d) = &s.connect.dialog else { return };
    let snap = Snapshot::of(s);
    let authorizing = crate::connect::authorizing(d);
    let (head, content) = match &d.step {
        Step::Picker => (picker_header(k), picker(s, k)),
        step => (crumbs(s, &snap, step, k), steps(s, &snap, step, k)),
    };
    let [win_w, win_h] = win;
    let max_h = MAX_H.min(win_h - 64.0).max(240.0);
    let top = ((win_h - max_h) / 2.0).max(32.0);
    let tint = Tint::of(k);
    let panel = k
        .elevate(
            col()
                .key("connect-dialog")
                .role("dialog")
                .label(title(&d.step))
                .w(WIDTH.min(win_w - 32.0))
                .max_h(max_h)
                .radius(radius::CARD)
                .fill(tint.card)
                .border(1.0, tint.card_edge)
                .child(head)
                .child(col().key("connect-body").w_full().shrink().min_h(0.0).px(space::SM).pb(space::SM).child(content))
                .token_motion(k.motion.overlay),
            &k.elevation.overlay,
        )
        // A stray press beside it mustn't drop a sign-in the person is finishing in the browser.
        .modal(!authorizing, |s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::Disposed) });
    layer.push(el().key("connect-scrim").absolute(0.0, 0.0).w_full().h_full().fill(k.c.scrim).token_motion(k.motion.overlay).a11y_hidden());
    layer.push(col().key("connect-layer").absolute(0.0, 0.0).w_full().h_full().items_center().pt(top).child(panel));
}

/// The dialog's name: the list's, or the step's.
fn title(step: &Step) -> String {
    match step {
        Step::Picker => "Connect".into(),
        Step::SignIn { service, goal: Goal::Perks, .. } => format!("{} perks", service.label()),
        Step::SignIn { service, .. } | Step::Accounts { service, .. } => format!("Connect {}", service.label()),
    }
}

fn close_button(k: &Kit) -> El {
    el().key("connect-close")
        .role("button")
        .label("Close")
        .size(26.0, 26.0)
        .mr(-4.0)
        .radius(style::control(26.0))
        .center()
        .cursor(Cursor::Pointer)
        .hover(Tint::of(k).wash)
        .on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::Disposed) })
        .child(icon(&ic::CLOSE, 16.0).color(k.c.icon_muted))
}

fn picker_header(k: &Kit) -> El {
    row()
        .key("connect-header")
        .w_full()
        .pt(space::LG + 2.0)
        .px(space::LG + 2.0)
        .pb(space::MD)
        .gap(space::MD)
        .items_center()
        .child(style::icon_badge(&icons::USER, 34.0, k))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(text("Connect").font(ty::heading(k)).color(k.c.text_strong))
                .child(text("Sign in to the services ghost-tv plays from.").font(small(k)).color(k.c.text_muted)),
        )
        .child(close_button(k))
}

/// A crumb: a button when it goes somewhere.
fn crumb(content: El, key: &'static str, name: &str, target: Option<Target>) -> El {
    let e = content.key(key);
    match target {
        None => e,
        Some(target) => {
            e.role("button").label(name.to_owned()).cursor(Cursor::Pointer).on_press(move |s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::Navigate(target)) })
        }
    }
}

/// Connect › YouTube (› Perks), each a way back.
fn crumbs(s: &App, snap: &Snapshot, step: &Step, k: &Kit) -> El {
    let Some(service) = step.service() else { return row() };
    let back = s.connect.dialog.as_ref().and_then(|d| crate::connect::back_target(d, snap));
    let perks = matches!(step, Step::SignIn { goal: Goal::Perks, .. });
    let chevron = || icon(&ic::CHEVRON_RIGHT, 16.0).color(k.c.icon_muted);
    // The service's crumb leads to its accounts (from the perks) or its ways in (from a wait).
    let service_target = back.filter(|t| *t != Target::Picker && !(perks && *t == Target::Methods));
    let mut nav = row()
        .role("navigation")
        .label("Connect steps")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(4.0)
        .items_center()
        .child(crumb(text("Connect").font(body(k)).color(k.c.text_faint), "connect-crumb-root", "Connect", Some(Target::Picker)))
        .child(chevron())
        .child(crumb(
            row()
                .shrink()
                .min_w(0.0)
                .gap(6.0)
                .items_center()
                .child(icon(mark(service), 16.0).color(Tint::of(k).accent))
                .child(text(service.label()).font(ty::nav_on(k)).color(if perks { k.c.text_muted } else { k.c.text_strong }).truncate()),
            "connect-crumb-service",
            service.label(),
            service_target,
        ));
    if perks {
        let target = back.filter(|t| *t == Target::Methods);
        nav = nav.child(chevron()).child(crumb(text("Perks").font(ty::nav_on(k)).color(k.c.text_strong), "connect-crumb-perks", "Perks", target));
    }
    row().key("connect-header").w_full().pt(space::LG + 2.0).px(space::LG + 2.0).pb(space::MD).items_center().child(nav).child(close_button(k))
}

// ── The list ─────────────────────────────────────────────────────────────────────────────

/// What the list shows for a service.
struct Entry {
    service: Service,
    /// Signed in as: the account's name and picture.
    account: Option<ghost_kernel::Profile>,
    /// Its last sign-in ended with a problem (expired, revoked).
    needs_sign_in: bool,
    busy: bool,
}

fn entries(s: &App) -> Vec<Entry> {
    let snap = Snapshot::of(s);
    let query = s.connect.search.text.trim().to_lowercase();
    Service::ALL
        .into_iter()
        .filter(|sv| query.is_empty() || sv.label().to_lowercase().contains(&query))
        .map(|service| {
            let account = crate::modules::profile(s, service.mode());
            let status = snap.status(service, crate::connect::Goal::Account);
            Entry {
                service,
                needs_sign_in: account.is_none() && matches!(status, Status::SignedOut { notice: Some(_) }),
                busy: account.is_none() && *status == Status::Busy,
                account,
            }
        })
        .collect()
}

/// ↑ ↓ and ↵ in the list's search.
fn picker_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let ids: Vec<Service> = entries(s).iter().map(|e| e.service).collect();
    match ev.key {
        Key::Down | Key::Up if !ids.is_empty() => {
            let at = s.connect.active.and_then(|a| ids.iter().position(|i| *i == a));
            let n = ids.len();
            let next = match (at, ev.key == Key::Down) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(i), true) => (i + 1) % n,
                (Some(i), false) => (i + n - 1) % n,
            };
            s.connect.active = Some(ids[next]);
            tx.instant();
            true
        }
        Key::Enter => {
            let Some(service) = s.connect.active.or(ids.first().copied()) else { return false };
            s.connect_event(Event::Picked(service));
            true
        }
        _ => false,
    }
}

fn picker(s: &App, k: &'static Kit) -> El {
    let field = TextInput::new(&s.connect.search)
        .placeholder("Search")
        .label("Search services")
        .leading_icon(&icons::SEARCH)
        .width(None)
        .height(36.0)
        .plain()
        .on_edit(|s: &mut Shell| { let s = s.app_mut(); &mut s.connect.search })
        .on_change(|s: &mut Shell, _| { let s = s.app_mut(); s.connect.active = None })
        .on_key(crate::shell::app_key(picker_key))
        .build(k)
        .key("connect-search");
    let all = entries(s);
    let (connected, rest): (Vec<&Entry>, Vec<&Entry>) = all.iter().partition(|e| e.account.is_some());
    let mut list = col().key("connect-groups").w_full().gap(space::XS).pb(space::SM);
    for (label, rows) in [("Connected", connected), ("Services", rest)] {
        if rows.is_empty() {
            continue;
        }
        list = list.child(
            col()
                .key(format!("connect-group-{}", label.to_lowercase()))
                .w_full()
                .gap(2.0)
                .child(el().px(space::MD).pt(space::MD).pb(space::XS).child(style::section_label(label, k)))
                .children(rows.into_iter().map(|e| service_row(s, e, s.connect.active == Some(e.service), k))),
        );
    }
    if all.is_empty() {
        list = list.child(row().key("connect-empty").w_full().h(96.0).center().child(text("No services found").font(body(k)).color(k.c.text_muted)));
    }
    let tint = Tint::of(k);
    col()
        .key("connect-picker")
        .w_full()
        .gap(2.0)
        .child(row().w_full().px(space::XS).child(el().w_full().radius(style::control(36.0)).fill(tint.well).px(space::XS).child(field)))
        .child(list)
}

fn service_row(s: &App, e: &Entry, active: bool, k: &Kit) -> El {
    let service = e.service;
    let tint = Tint::of(k);
    let mut r = row()
        .key(format!("connect-service-{}", service.id()))
        .role("button")
        .label(service.label())
        .w_full()
        .min_h(44.0)
        .py(space::XS + 2.0)
        .pl(space::SM)
        .pr(space::MD)
        .gap(space::MD)
        .items_center()
        .radius(radius::TILE)
        .cursor(Cursor::Pointer)
        .fill(if active { tint.wash } else { Color::TRANSPARENT })
        .on_hover_change(move |s: &mut Shell, inside, _| {
            let s = s.app_mut();
            if inside {
                s.connect.active = Some(service);
            }
        })
        .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::Picked(service)) })
        .child(style::icon_badge(mark(service), 30.0, k))
        .child(text(service.label()).font(body_medium(k)).color(k.c.text_strong).shrink().min_w(0.0).truncate());
    if let Some(p) = &e.account {
        r = r.child(
            row()
                .key(format!("connect-service-account-{}", service.id()))
                .shrink()
                .min_w(0.0)
                .gap(6.0)
                .items_center()
                .pl(3.0)
                .pr(10.0)
                .h(24.0)
                .radius(style::control(24.0))
                .fill(tint.well)
                .border(1.0, tint.card_edge)
                .child(super::avatar::round(s, p.avatar.as_deref(), &p.name, 18.0, k))
                .child(text(p.name.clone()).font(small(k)).color(k.c.text_muted).truncate()),
        );
    } else if e.needs_sign_in {
        r = r.child(spacer()).child(text("Needs sign-in").key("connect-service-status").font(body(k)).color(k.c.warning.fg).pr(4.0));
    } else if e.busy {
        r = r.child(spacer()).child(text("Signing in\u{2026}").key("connect-service-status").font(body(k)).color(k.c.text_muted).pr(4.0));
    }
    r
}

// ── A service's steps ────────────────────────────────────────────────────────────────────

fn step_text(words: impl Into<String>, k: &Kit) -> El {
    text(words.into()).font(body(k)).color(k.c.text_muted).wrap().w_full()
}

/// Actions at a step's end: the secondary ones first, the primary furthest right.
fn actions() -> El {
    row().key("connect-actions").w_full().justify_end().items_center().gap(8.0)
}

/// The disabled, spinning button a sign-in shows while the browser has it.
fn waiting(label: &str, k: &'static Kit) -> El {
    Button::new(label.to_owned()).variant(ButtonVariant::Loading).disabled(true).build(style::controls(k)).key("connect-waiting").role("status").busy(true)
}

/// A spinner in the accent beside muted words: a check under way.
fn status_row(key: &str, label: String, k: &Kit) -> El {
    row()
        .key(key.to_owned())
        .role("status")
        .label(label.clone())
        .gap(space::SM + 2.0)
        .items_center()
        .child(Loader::new().size(16.0).color(Tint::of(k).accent).build(k))
        .child(text(label).font(body(k)).color(k.c.text_muted))
}

/// A problem in plain words, after the ban sign.
fn problem(key: &str, words: String, k: &Kit) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .child(icon(&ic::CIRCLE_BAN_SIGN, 15.0).color(k.c.danger.fg).mt(2.5))
        .child(text(words).role("alert").font(body(k)).color(k.c.text_base).wrap().grow(1.0).shrink())
}

fn steps(s: &App, snap: &Snapshot, step: &Step, k: &'static Kit) -> El {
    let content = match step {
        Step::Picker => col(),
        Step::Accounts { service, confirming } => return accounts(s, *service, *confirming, k),
        // The ways in reach the body's edge, as opencode-rune's method rows; their copy is inset.
        Step::SignIn { service, goal, phase: Phase::Choosing, followup } => return methods(s, snap, *service, *goal, *followup, k),
        Step::SignIn { service, goal, phase, .. } => match phase {
            Phase::Choosing => col(),
            Phase::Checking => status_row("connect-checking", "Checking your saved sign-in\u{2026}".into(), k),
            Phase::Waiting(method) => wait(s, *service, *goal, method, k),
            Phase::Failed { error, .. } => col()
                .key("connect-failed")
                .w_full()
                .gap(20.0)
                .child(problem("connect-error", format!("Sign-in failed: {error}"), k))
                .child(actions().child(
                    Button::new("Try again").variant(ButtonVariant::Submit).on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::Retry) }).build(style::controls(k)).key("connect-retry"),
                )),
        },
    };
    col().w_full().px(space::MD).pt(space::XS).pb(space::MD).child(content)
}

fn method_label(method: &Method) -> String {
    match method {
        Method::Window => "Sign in with browser".into(),
        Method::Import { from, .. } => format!("Import from {from}"),
        Method::DeviceCode => "Sign in with a code at twitch.tv/activate".into(),
    }
}

fn method_icon(method: &Method) -> &'static rune::Icon {
    match method {
        Method::Window => &ic::GLOBE,
        Method::Import { .. } => &icons::IMPORT,
        Method::DeviceCode => &icons::KEYBOARD,
    }
}

fn method_key(method: &Method) -> String {
    match method {
        Method::Window => "connect-method-window".into(),
        Method::Import { profile, .. } => format!("connect-method-import-{profile}"),
        Method::DeviceCode => "connect-method-code".into(),
    }
}

/// The ways to sign in: a row each, as opencode-rune's method list.
fn methods(s: &App, snap: &Snapshot, service: Service, goal: Goal, followup: bool, k: &'static Kit) -> El {
    let labels: Vec<String> = s.browsers.profiles.iter().map(browser_signin::Profile::label).collect();
    let tint = Tint::of(k);
    let mut e = col().key("connect-methods").w_full().gap(2.0).px(space::XS).pt(space::XS).pb(space::SM);
    let lead = match (service, goal) {
        (Service::Twitch, Goal::Perks) => {
            if followup {
                let name = s.twitch.account.user().map_or_else(String::new, |u| format!(" as {}", u.login));
                e = e.child(
                    row()
                        .key("connect-connected")
                        .role("status")
                        .gap(8.0)
                        .items_center()
                        .px(8.0)
                        .pb(12.0)
                        .child(icon(&ic::CIRCLE_CHECK, 16.0).color(k.c.success.fg))
                        .child(text(format!("Signed in to Twitch{name}")).font(body_medium(k)).color(k.c.text_strong)),
                );
            }
            e = e.child(text("Enable Twitch perks (ad-free with Turbo/subs)").font(ty::heading(k)).color(k.c.text_strong).px(8.0).pb(4.0));
            "Streamlink can play as you, so Turbo and channel subscriptions skip ads and subscriber-only streams open. \
             It needs your twitch.tv web session: sign in once more in a browser window, or import it from a browser you use."
                .to_owned()
        }
        _ => format!("Choose how to connect {}.", service.label()),
    };
    e = e.child(step_text(lead, k).px(8.0).pb(12.0));
    if let Status::SignedOut { notice: Some(n) } = snap.status(service, goal) {
        e = e.child(el().w_full().px(8.0).pb(12.0).child(problem("connect-notice", n.clone(), k)));
    }
    for method in crate::connect::methods(service, goal, &labels) {
        let label = method_label(&method);
        let key = method_key(&method);
        let glyph = method_icon(&method);
        e = e.child(
            row()
                .key(key)
                .role("button")
                .label(label.clone())
                .w_full()
                .h(42.0)
                .pl(space::SM)
                .pr(space::MD)
                .gap(space::MD)
                .items_center()
                .radius(radius::TILE)
                .cursor(Cursor::Pointer)
                .hover(tint.wash)
                .press(tint.selected)
                .on_press(move |s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::MethodPicked(method.clone())) })
                .child(style::icon_badge(glyph, 28.0, k))
                .child(text(label).font(body_medium(k)).color(k.c.text_strong).grow(1.0).shrink().min_w(0.0).truncate())
                .child(icon(&ic::CHEVRON_RIGHT, 16.0).color(k.c.icon_muted)),
        );
    }
    let reads = match (service, goal) {
        (Service::Twitch, Goal::Account) => None,
        (Service::YouTube, _) => Some(
            "The browser window uses a throwaway profile, deleted once you're signed in. Import reads only youtube.com's cookies from the profile you pick, once. Either way the session is checked with YouTube, then kept in your keyring.",
        ),
        (Service::Twitch, Goal::Perks) => Some(
            "The browser window uses a throwaway profile, deleted once you're signed in. Import reads only twitch.tv's auth-token cookie from the profile you pick, once. It's checked with Twitch, then kept in your keyring.",
        ),
    };
    if let Some(reads) = reads {
        e = e.child(text(reads).font(small(k)).color(k.c.text_faint).wrap().w_full().px(8.0).pt(10.0));
    }
    if followup {
        e = e.child(
            actions().pt(12.0).px(8.0).child(
                Button::new("Not now").variant(ButtonVariant::Ghost).on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::NotNow) }).build(style::controls(k)).key("connect-not-now"),
            ),
        );
    }
    e
}

fn cancel(k: &'static Kit) -> El {
    Button::new("Cancel").variant(ButtonVariant::GhostMuted).on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::Cancel) }).build(style::controls(k)).key("connect-cancel")
}

/// Waiting on the picked way: what's happening, and Cancel.
fn wait(s: &App, service: Service, goal: Goal, method: &Method, k: &'static Kit) -> El {
    if let Method::DeviceCode = method {
        return device_code(s, k);
    }
    let name = service.label();
    let checking = match (service, goal) {
        (Service::YouTube, _) => matches!(s.youtube.account, Account::Connecting { .. }),
        (Service::Twitch, Goal::Account) => matches!(s.twitch.account, Twitch::Validating { .. }),
        (Service::Twitch, Goal::Perks) => matches!(s.twitch.web, Web::Checking { .. }),
    };
    let wait = match (service, goal) {
        (Service::YouTube, _) => match s.youtube.account {
            Account::Importing { wait, .. } => wait,
            _ => ImportWait::Reading,
        },
        (Service::Twitch, Goal::Perks) => match s.twitch.web {
            Web::Importing { wait, .. } => wait,
            _ => ImportWait::Reading,
        },
        (Service::Twitch, Goal::Account) => ImportWait::Reading,
    };
    let (lead, button) = match method {
        _ if checking => (status_row("connect-verifying", format!("Checking the account with {name}\u{2026}"), k), "Waiting for sign-in"),
        Method::Import { from, .. } if wait == ImportWait::Keyring => (
            col()
                .w_full()
                .gap(space::SM)
                .child(status_row("connect-keyring", "Waiting for your keyring to unlock\u{2026}".into(), k))
                .child(step_text(
                    format!("{from} keeps its cookie key in your system keyring, which is locked. Unlock it in the prompt your desktop shows; after a minute this stops, importing nothing."),
                    k,
                )),
            "Waiting for keyring",
        ),
        Method::Import { from, .. } => (status_row("connect-reading", format!("Reading your {name} session from {from}\u{2026}"), k), "Waiting for sign-in"),
        _ => (step_text(window_step(name, browser_signin::Finish::HOST), k), "Waiting for sign-in"),
    };
    col().key("connect-wait").w_full().gap(20.0).child(lead).child(actions().child(cancel(k)).child(waiting(button, k)))
}

/// What the dialog says while the sign-in window for `name` is open.
fn window_step(name: &str, finish: browser_signin::Finish) -> String {
    match finish {
        browser_signin::Finish::ClosesItself => {
            format!("A browser window opens so you can sign in to {name}. It closes on its own once you're signed in; come back here then.")
        }
        browser_signin::Finish::PersonCloses => {
            format!("A browser window opens so you can sign in to {name}. Once you're signed in, close the window to finish; come back here then.")
        }
    }
}

/// Twitch's device code, large, with the page to enter it on (opencode-rune's Console sign-in).
fn device_code(s: &App, k: &'static Kit) -> El {
    let e = col().key("connect-device").w_full().gap(20.0);
    let device = match &s.twitch.account {
        Twitch::Authorizing { device, .. } => device,
        Twitch::Validating { .. } => {
            return e
                .child(status_row("connect-verifying", "Checking the sign-in with Twitch\u{2026}".into(), k))
                .child(actions().child(cancel(k)).child(waiting("Waiting for activation", k)));
        }
        _ => return e.child(step_text("Asking Twitch for a sign-in code\u{2026}", k)).child(actions().child(cancel(k)).child(waiting("Opening browser", k))),
    };
    let code = device.user_code.clone();
    let tint = Tint::of(k);
    let mut digits = row().key("connect-code").role("group").label(format!("Activation code: {code}")).w_full().gap(6.0);
    for ch in code.chars() {
        digits = digits.child(
            row()
                .h(64.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center()
                .radius(radius::TILE)
                .border(1.0, tint.edge)
                .fill(tint.badge)
                .child(text(ch.to_string()).font(digit(k)).color(tint.accent)),
        );
    }
    let uri = device.verification_uri.clone();
    let copy_label = if s.connect.copied { "Code copied" } else { "Copy code" };
    e.child(step_text(
        "Your browser opens twitch.tv/activate with this code filled in. Sign in there if it asks, check the code matches and press Activate; this continues on its own.",
        k,
    ))
    .child(col().w_full().gap(space::SM + 2.0).child(style::section_label("Activation code", k)).child(digits))
    .child(
        actions()
            .child(cancel(k))
            .child(spacer())
            .child(
                Button::new(copy_label)
                    .variant(ButtonVariant::Ghost)
                    .icon(&ic::COPY)
                    .on_press_tx(move |s: &mut Shell, tx: &mut Tx| {
                        let s = s.app_mut();
                        tx.copy(code.clone());
                        s.connect.copied = true;
                    })
                    .build(style::controls(k))
                    .key("connect-copy"),
            )
            .child(
                Button::new("Open twitch.tv/activate")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |_: &mut Shell| ghost_module_twitch::open_url(&uri))
                    .build(style::controls(k))
                    .key("connect-open"),
            )
            .child(waiting("Waiting for activation", k)),
    )
}

// ── Accounts ─────────────────────────────────────────────────────────────────────────────

fn accounts(s: &App, service: Service, confirming: bool, k: &'static Kit) -> El {
    let profile = crate::modules::profile(s, service.mode());
    let mut e = col().key("connect-accounts").role("group").label("Connected accounts").w_full().padding(space::XS).gap(2.0);
    if let Some(p) = profile {
        let account = row().key(format!("connect-account-{}", service.id())).w_full().min_h(56.0).px(space::MD).gap(space::MD).items_center().radius(radius::TILE);
        let account = if confirming {
            account
                .child(
                    text(format!("Sign out of {} ({})?", service.label(), p.name))
                        .role("alert")
                        .font(body(k))
                        .color(k.c.text_base)
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::SignOutCancelled) })
                        .build(style::controls(k))
                        .key("connect-sign-out-cancel"),
                )
                .child(
                    Button::new("Sign out")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::SignOutConfirmed) })
                        .build(style::controls(k))
                        .key("connect-sign-out-confirm"),
                )
        } else {
            account
                .role("group")
                .label(format!("{} \u{00b7} {}", p.name, p.secondary))
                .child(super::avatar::round(s, p.avatar.as_deref(), &p.name, 34.0, k))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .child(text(p.name.clone()).font(ty::heading(k)).color(k.c.text_strong).truncate())
                        .child(text(p.secondary.clone()).font(small(k)).color(k.c.text_muted).truncate()),
                )
                .child(
                    Button::new("Sign out")
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::SignOutAsked) })
                        .build(style::controls(k))
                        .key("connect-sign-out"),
                )
        };
        e = e.child(account);
    }
    if service == Service::Twitch {
        e = e.child(el().h(1.0).mx(space::MD).fill(Tint::of(k).card_edge)).child(perks_row(s, k));
    }
    col().w_full().px(space::MD).pt(space::XS).pb(space::MD).child(style::card(e.key("connect-accounts"), k))
}

/// Twitch's perks: on (as whom) with Turn off, or off with Enable.
fn perks_row(s: &App, k: &'static Kit) -> El {
    let (detail, action) = match &s.twitch.web {
        Web::On { session, .. } => (
            format!("On: Streamlink plays as {}, so Turbo and subscriptions skip ads.", session.login),
            Button::new("Turn off").variant(ButtonVariant::GhostMuted).on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::PerksOff) }).build(style::controls(k)).key("connect-perks-off"),
        ),
        Web::Off { .. } => (
            "Off: streams play signed out of Twitch (ghost-tv still filters ads).".to_owned(),
            Button::new("Enable").variant(ButtonVariant::Submit).on_press(|s: &mut Shell| { let s = s.app_mut(); s.connect_event(Event::PerksOn) }).build(style::controls(k)).key("connect-perks-on"),
        ),
        _ => ("Checking the web session\u{2026}".to_owned(), el()),
    };
    row()
        .key("connect-perks")
        .w_full()
        .min_h(56.0)
        .px(space::MD)
        .gap(space::MD)
        .items_center()
        .radius(radius::TILE)
        .child(style::icon_badge(&icons::SPARKLE, 34.0, k))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(text("Twitch perks").font(ty::heading(k)).color(k.c.text_strong))
                .child(text(detail).font(small(k)).color(k.c.text_muted).wrap()),
        )
        .child(action)
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{App, Overlay, scene_grid};
    use ghost_module_youtube::Account;
    use browser_signin::ImportWait;
    use crate::connect::{Goal, Method, Phase, Service, Step};
    use rune::{Env, Runtime};

    #[test]
    fn the_window_step_says_to_close_the_window_where_it_does_not_close_itself() {
        use browser_signin::Finish;
        assert_eq!(
            super::window_step("Twitch", Finish::ClosesItself),
            "A browser window opens so you can sign in to Twitch. It closes on its own once you're signed in; come back here then."
        );
        assert_eq!(
            super::window_step("YouTube", Finish::PersonCloses),
            "A browser window opens so you can sign in to YouTube. Once you're signed in, close the window to finish; come back here then."
        );
    }

    fn runtime(scene: fn(&mut App)) -> Runtime<Shell> {
        let mut s = App::new();
        scene(&mut s);
        let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, (1440.0, 900.0), Env::new(true, 1.0));
        rt.on_key = Some(crate::shell::on_key);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn settle(rt: &mut Runtime<Shell>) {
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn step(rt: &Runtime<Shell>) -> Step {
        rt.state.app().connect.dialog.as_ref().map(|d| d.step.clone()).expect("the dialog is open")
    }

    #[test]
    fn the_list_opens_youtube_and_a_failed_window_says_why_then_crumbs_lead_back() {
        let mut rt = runtime(crate::app::scene_connect);
        assert_eq!(rt.state.app().overlay, Overlay::Connect);
        assert!(rt.find("connect-service-youtube").is_some() && rt.find("connect-service-twitch").is_some());
        assert!(rt.find("connect-service-account-youtube").is_some(), "YouTube's row shows the account it's signed in as");
        rt.update(|s, _| { let s = s.app_mut(); s.youtube.account = ghost_module_youtube::Account::SignedOut { notice: None } });
        settle(&mut rt);
        assert!(rt.find("connect-service-account-youtube").is_none());
        click(&mut rt, "connect-service-youtube");
        assert!(matches!(step(&rt), Step::SignIn { service: Service::YouTube, phase: Phase::Choosing, .. }), "{:?}", step(&rt));
        for key in ["connect-method-window", "connect-method-import-0", "connect-crumb-root", "connect-close"] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        let (_, window_y) = rt.find("connect-method-window").expect("window");
        let (_, import_y) = rt.find("connect-method-import-0").expect("import");
        assert!(window_y < import_y, "the window comes first");
        // No worker in tests: the import can't be read, and says why with Try again.
        click(&mut rt, "connect-method-import-0");
        assert!(matches!(step(&rt), Step::SignIn { phase: Phase::Failed { method: Method::Import { .. }, .. }, .. }), "{:?}", step(&rt));
        assert!(rt.find("connect-retry").is_some() && rt.find("connect-error").is_some());
        click(&mut rt, "connect-crumb-service");
        assert!(matches!(step(&rt), Step::SignIn { phase: Phase::Choosing, .. }), "the crumb goes back to the ways");
        click(&mut rt, "connect-crumb-root");
        assert_eq!(step(&rt), Step::Picker);
        click(&mut rt, "connect-close");
        assert_eq!(rt.state.app().overlay, Overlay::None);
        assert!(rt.state.app().connect.dialog.is_none());
    }

    #[test]
    fn a_wait_cancels_back_to_the_ways_and_escape_closes() {
        let mut rt = runtime(crate::app::scene_connect_youtube_waiting);
        assert!(rt.find("connect-waiting").is_some() && rt.find("connect-cancel").is_some());
        click(&mut rt, "connect-cancel");
        assert!(matches!(step(&rt), Step::SignIn { phase: Phase::Choosing, .. }), "{:?}", step(&rt));
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        settle(&mut rt);
        assert_eq!(rt.state.app().overlay, Overlay::None);
        assert!(rt.state.app().connect.dialog.is_none());
    }

    #[test]
    fn an_import_waiting_on_the_keyring_says_so_and_cancel_stops_it() {
        let mut rt = runtime(crate::app::scene_connect_youtube_waiting);
        assert!(rt.find("connect-reading").is_some() && rt.find("connect-keyring").is_none());
        // The worker says the keyring's unlock prompt is up.
        rt.update(|s, _| {
            let s = s.app_mut();
            let Account::Importing { request, .. } = s.youtube.account else { panic!("importing") };
            s.on_reply(ghost_module_youtube::worker::Reply { id: Some(request), outcome: Ok(ghost_module_youtube::protocol::WorkerResult::KeyringPrompt), session_update: None });
        });
        settle(&mut rt);
        assert!(matches!(rt.state.app().youtube.account, Account::Importing { wait: ImportWait::Keyring, .. }), "still importing, the reply to come");
        assert!(rt.find("connect-keyring").is_some() && rt.find("connect-reading").is_none());
        assert!(rt.find("connect-waiting").is_some() && rt.find("connect-cancel").is_some());
        click(&mut rt, "connect-cancel");
        assert!(matches!(step(&rt), Step::SignIn { phase: Phase::Choosing, .. }), "{:?}", step(&rt));
        assert!(matches!(rt.state.app().youtube.account, Account::SignedOut { notice: None }), "the import stopped");
        assert!(rt.find("connect-keyring").is_none());
        // Its late reply (the worker's "cancelled") changes nothing.
        rt.update(|s, _| {
            let s = s.app_mut();
            let cancelled = ghost_module_youtube::protocol::WorkerError { code: "cancelled".into(), message: "The browser import was cancelled.".into() };
            s.on_reply(ghost_module_youtube::worker::Reply { id: Some(0), outcome: Err(cancelled), session_update: None });
        });
        settle(&mut rt);
        assert!(matches!(rt.state.app().youtube.account, Account::SignedOut { notice: None }));
        assert!(matches!(step(&rt), Step::SignIn { phase: Phase::Choosing, .. }));
    }

    #[test]
    fn a_keyring_that_never_unlocks_fails_the_import_with_why() {
        let mut rt = runtime(crate::app::scene_connect_youtube_keyring);
        assert!(rt.find("connect-keyring").is_some());
        let message = "The system keyring didn't unlock within 60 seconds, so nothing was imported.";
        rt.update(|s, _| {
            let s = s.app_mut();
            let error = ghost_module_youtube::protocol::WorkerError { code: "browser_unreadable".into(), message: message.into() };
            s.on_reply(ghost_module_youtube::worker::Reply { id: Some(0), outcome: Err(error), session_update: None });
            s.connect_event(crate::connect::Event::Observed);
        });
        settle(&mut rt);
        assert!(matches!(step(&rt), Step::SignIn { phase: Phase::Failed { ref error, .. }, .. } if error == message), "{:?}", step(&rt));
        assert!(rt.find("connect-error").is_some() && rt.find("connect-retry").is_some());
    }

    #[test]
    fn twitch_shows_its_code_large_then_after_success_the_perks_then_the_account() {
        let mut rt = runtime(crate::app::scene_connect_twitch_code);
        assert!(rt.find("connect-code").is_some() && rt.find("connect-copy").is_some() && rt.find("connect-open").is_some());
        click(&mut rt, "connect-copy");
        assert!(rt.state.app().connect.copied, "the label says it's copied");
        // Twitch accepts the code.
        rt.update(|s, _| {
            let s = s.app_mut();
            crate::app::sample_twitch_account(s);
            s.connect_event(crate::connect::Event::Observed);
        });
        settle(&mut rt);
        assert!(matches!(step(&rt), Step::SignIn { service: Service::Twitch, goal: Goal::Perks, followup: true, .. }), "{:?}", step(&rt));
        assert!(rt.find("connect-connected").is_some() && rt.find("connect-not-now").is_some());
        assert!(rt.state.app().toast.is_some(), "signing in says so");
        click(&mut rt, "connect-not-now");
        assert_eq!(step(&rt), Step::Accounts { service: Service::Twitch, confirming: false });
        assert!(rt.find("connect-account-twitch").is_some() && rt.find("connect-perks-on").is_some());
        click(&mut rt, "connect-sign-out");
        click(&mut rt, "connect-sign-out-confirm");
        assert_eq!(step(&rt), Step::Picker);
        assert!(rt.state.app().twitch.account.user().is_none(), "signed out");
    }

    #[test]
    fn a_connected_youtube_opens_on_its_account() {
        let mut rt = runtime(scene_grid);
        rt.update(|s, _| { let s = s.app_mut(); s.open_connect(Some(Service::YouTube)) });
        settle(&mut rt);
        assert_eq!(step(&rt), Step::Accounts { service: Service::YouTube, confirming: false });
        assert!(rt.find("connect-account-youtube").is_some() && rt.find("connect-sign-out").is_some());
    }
}
