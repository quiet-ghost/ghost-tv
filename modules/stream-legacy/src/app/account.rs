//! The account button at the foot of the sidebar: the owner's Twitch avatar and login, and where they are. Its menu
//! opens Settings, switches workspace, opens their channel, logs out (after a confirmation) and quits.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{Color, El, SurfaceFit, col, el, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, Kit, Menu, MenuItem, Placement, Spinner,
};
use stream_contract::{HostSignInStatus, HostSignOut, HostSignOutTwitch, HostTunnelState};

use super::pages::chat::fallback_color;
use super::pages::workspaces;
use super::state::{Command, Page, Pending, State, Target};
use super::{icons, settings, theme, ui};

/// What the account button shows besides itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Account {
    #[default]
    Closed,
    Menu,
    /// Asking before logging out; stays up while the service signs out.
    ConfirmLogOut,
}

/// The signed-in owner of this device: user ID and login.
fn owner(s: &State) -> Option<(String, String)> {
    match &s.sign_in {
        Some(HostSignInStatus::SignedIn { owner }) => {
            Some((owner.user_id.to_string(), owner.login.clone()))
        }
        _ => None,
    }
}

/// Where the person is, and its dot's colour: a joined workspace, or this device and its hosting.
fn whereabouts(s: &State) -> (String, Color) {
    let r = theme::rose();
    match (workspaces::current(s), &s.remote) {
        (Some(joined), _) => (format!("In @{}'s workspace", joined.host.login), r.iris),
        (None, Some(remote)) if matches!(remote.state, HostTunnelState::Online { .. }) => {
            ("This device · hosting".to_string(), r.foam)
        }
        (None, Some(remote)) if matches!(remote.state, HostTunnelState::Off) => {
            ("This device".to_string(), r.muted)
        }
        (None, Some(_)) => ("This device · connecting…".to_string(), r.gold),
        (None, None) => ("This device".to_string(), r.muted),
    }
}

/// The owner's round Twitch avatar once loaded (from chat's channel status), else their initial in a stable colour.
pub fn avatar(s: &State, k: &Kit, size: f32) -> El {
    let Some((id, login)) = owner(s) else {
        return el().w(size).h(size);
    };
    let pixels = s
        .chat
        .header
        .status
        .get(&id)
        .and_then(|status| status.avatar_url.as_ref())
        .and_then(|url| s.images.pixels(url));
    match pixels {
        Some(pixels) => el()
            .key("account-avatar")
            .w(size)
            .h(size)
            .radius(size / 2.0)
            .clip_soft(0.0)
            .pixels_fit(&pixels, SurfaceFit::Fill),
        None => {
            let tone = fallback_color(&id);
            let initial: String = login
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase())
                .into_iter()
                .collect();
            row()
                .key("account-avatar")
                .w(size)
                .h(size)
                .radius(size / 2.0)
                .fill(k.alpha(tone, 0.22))
                .center()
                .child(text(initial).font(k.ty.ui_medium).color(tone))
        }
    }
}

fn toggle(s: &mut State) {
    s.account = match s.account {
        Account::Menu => Account::Closed,
        _ => Account::Menu,
    };
}

/// Runs `f` with the menu closed first, so whatever it opens shows on its own.
fn closing(f: impl Fn(&mut Shell) + 'static) -> impl Fn(&mut Shell) + 'static {
    move |s: &mut Shell| {
        s.stream_mut().account = Account::Closed;
        f(s);
    }
}

fn trigger(s: &State, k: &Kit, open: bool) -> El {
    let login = owner(s).map(|(_, login)| login).unwrap_or_default();
    let (status, tone) = whereabouts(s);
    let lines = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(1.0)
        .child(
            text(login.clone())
                .key("account-login")
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .min_w(0.0)
                .child(row().w(6.0).h(6.0).radius(3.0).fill(tone))
                .child(
                    text(status.clone())
                        .key("account-status")
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate(),
                ),
        );
    let face = row()
        .w_full()
        .min_h(44.0)
        .px(8.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.md)
        .role("button")
        .label(format!("Account: {login}"))
        .description(status)
        .help("Account, workspaces and Settings")
        .expanded(open)
        .focusable(true)
        .child(avatar(s, k, 30.0))
        .child(lines)
        .child(icon(&icons::CHEVRONS_UP_DOWN, 14.0).color(k.c.icon_muted))
        .on_press(|s: &mut Shell| toggle(s.stream_mut()));
    let face = if open { face.fill(k.c.pressed) } else { face };
    k.interactive(face).key("account")
}

/// The account button and, while open, its menu above it.
pub fn button(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let open = s.account == Account::Menu;
    let settings_keys = if cfg!(target_os = "macos") {
        "⌘P"
    } else {
        "Ctrl+P"
    };
    let mut menu = Menu::new("account")
        .trigger(trigger(s, k, open))
        .open(open)
        .placement(Placement::TopStart)
        .min_width(240.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.account = Account::Closed
        })
        .item(
            MenuItem::new("Settings")
                .icon(&icons::SETTINGS)
                .shortcut(settings_keys)
                .on_select(closing(|s: &mut Shell| settings::open(s.stream_mut()))),
        );
    if let Some((_, login)) = owner(s) {
        let url = format!("https://www.twitch.tv/{login}");
        menu = menu.item(
            MenuItem::new("Open my channel on Twitch")
                .icon(&icons::EXTERNAL)
                .on_select_tx(move |s: &mut Shell, tx| {
                    let s = s.stream_mut();
                    s.account = Account::Closed;
                    if tx.open_url(&url).is_err() {
                        s.notice = Some(format!("Could not open the browser. Visit {url}."));
                    }
                }),
        );
    }
    // Every workspace is one arrow key away in the same list: this device's own, then each joined one.
    menu = menu.separator().group_label("Switch workspace").item(
        MenuItem::new("This device")
            .icon(&icons::LAPTOP)
            .checked(s.target == Target::Local)
            .on_select(closing(|s: &mut Shell| {
                let s = s.stream_mut();
                s.switch(Target::Local)
            })),
    );
    for joined in &s.workspaces.list {
        let id = joined.id.to_string();
        let target = Target::Remote(id.clone());
        menu = menu.item(
            MenuItem::new(format!("@{}", joined.host.login))
                .icon(&icons::RADIO)
                .checked(s.target == target)
                .on_select(closing(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    s.switch(Target::Remote(id.clone()))
                })),
        );
    }
    menu = menu.item(
        MenuItem::new("Join a workspace…")
            .icon(&icons::PLUS)
            .on_select(closing(|s: &mut Shell| {
                let s = s.stream_mut();
                s.open(Page::Workspaces)
            })),
    );
    let hosting = s
        .remote
        .as_ref()
        .is_some_and(|remote| !matches!(remote.state, HostTunnelState::Off));
    let mut quit = MenuItem::new("Quit ghost-stream")
        .icon(&icons::POWER)
        .on_select(closing(|s: &mut Shell| {
            let s = s.stream_mut();
            s.send(Command::Quit, Some(Pending::Quitting))
        }));
    if hosting {
        quit = quit.description("Stops the service, and hosting with it.");
    }
    menu = menu
        .separator()
        .item(
            MenuItem::new("Log out…")
                .icon(&icons::LOG_OUT)
                .disabled(owner(s).is_none())
                .on_select(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.account = Account::ConfirmLogOut
                }),
        )
        .item(quit);
    menu.build(k, layer)
}

/// Asks the service to sign the owner out; the dialog stays up, busy, until it answers.
pub fn log_out(s: &mut State) {
    s.send(Command::SignOut, Some(Pending::SigningOut));
}

/// The service signed the owner out: back to this device, whose sign-in screen shows next. A revocation Twitch did
/// not confirm is said there.
pub fn signed_out(s: &mut State, result: HostSignOut) {
    s.account = Account::Closed;
    s.pending = None;
    s.settings.open = false;
    s.settings.renewal = None;
    s.switch(Target::Local);
    s.set_sign_in(HostSignInStatus::SignedOut {
        owner: result.status.owner,
    });
    if let HostSignOutTwitch::Failed(message) = result.twitch {
        s.notice = Some(format!("Logged out on this computer. {message}"));
    }
}

/// The log-out confirmation, into the window's overlay layer while it is asked.
pub fn dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    if s.account != Account::ConfirmLogOut {
        return;
    }
    let login = owner(s).map(|(_, login)| login).unwrap_or_default();
    let busy = s.pending == Some(Pending::SigningOut);
    let points = [
        "ghost-stream forgets your Twitch sign-in on this computer and asks Twitch to revoke it.".to_string(),
        "Chat, moderation, the stream manager, whispers, giveaways and game calls stop until you sign in again; crew lose the tools that need your Twitch account.".to_string(),
        "Your history, crew, chat logs and settings stay on this computer.".to_string(),
        format!("This install still belongs to @{login}: sign back in with that Twitch account. Another account is refused, and its sign-in is not saved."),
    ];
    let mut body = points
        .iter()
        .fold(col().w_full().px(16.0).gap(8.0), |body, point| {
            body.child(ui::paragraph(k, point))
        });
    if let Some(notice) = &s.notice {
        body = body.child(ui::error_text(k, "log-out-error", notice));
    }
    let mut actions = row().w_full().gap(8.0).pt(4.0).center_y().child(spacer());
    if busy {
        actions = actions.child(Spinner::new().build(k));
    }
    actions = actions
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(busy)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.account = Account::Closed
                })
                .build(k)
                .key("log-out-cancel"),
        )
        .child(
            Button::new("Log out")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Regular)
                .disabled(busy)
                .on_press(|s: &mut Shell| log_out(s.stream_mut()))
                .build(k)
                .key("log-out-confirm"),
        );
    Dialog::new("log-out", format!("Log out of @{login}?"))
        .open(true)
        .width(460.0)
        .fit()
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            if s.pending != Some(Pending::SigningOut) {
                s.account = Account::Closed;
            }
        })
        .child(body.child(actions.pb(16.0)))
        .build(k, layer);
}
