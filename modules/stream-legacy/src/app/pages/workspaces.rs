//! Workspaces this device joined as a member (`/api/workspaces` on this device's service): join one from an invite
//! link (a Twitch sign-in proves who you are), switch to it, or leave it.

use crate::StreamState;
use ghost_kernel::Shell;
use std::time::Duration;

use rune::{El, TextEdit, col, row};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};
use serde_json::{Value, json};
use stream_contract::{HostJoinStatus, HostWorkspace};

use crate::app::state::{Call, Command, Purpose as AppPurpose, State, Target};
use crate::app::ui;
use crate::service::client::{Method, ServiceError, parse as parsed};

/// How often to ask whether Twitch has confirmed the code.
const JOIN_POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    List,
    Join,
    Leave,
}

#[derive(Default)]
pub struct WorkspacesPage {
    pub list: Vec<HostWorkspace>,
    pub invite: TextEdit,
    pub join: Option<HostJoinStatus>,
    pub confirm_leave: Option<String>,
    pub error: Option<String>,
}

fn call(purpose: Purpose, method: Method, path: String, body: Option<Value>) -> Call {
    Call {
        purpose: AppPurpose::Workspaces(purpose),
        method,
        path,
        body,
    }
}

pub fn load(s: &mut State) {
    s.commands.send(Command::Call(call(
        Purpose::List,
        Method::Get,
        "/api/workspaces".into(),
        None,
    )));
}

pub fn join(s: &mut State) {
    let invite = s.workspaces.invite.text.trim().to_string();
    if invite.is_empty() {
        s.workspaces.error = Some("Paste the invite link the host shared.".into());
        return;
    }
    s.workspaces.error = None;
    s.commands.send(Command::Call(call(
        Purpose::Join,
        Method::Post,
        "/api/workspaces/join".into(),
        Some(json!({ "inviteUrl": invite })),
    )));
}

fn leave(s: &mut State, id: String) {
    s.workspaces.confirm_leave = None;
    s.commands.send(Command::Call(call(
        Purpose::Leave,
        Method::Delete,
        format!("/api/workspaces/{id}"),
        None,
    )));
}

/// The workspace on screen when it is a joined one.
pub fn current(s: &State) -> Option<&HostWorkspace> {
    match &s.target {
        Target::Remote(id) => s
            .workspaces
            .list
            .iter()
            .find(|workspace| workspace.id.to_string() == *id),
        Target::Local => None,
    }
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::List => match parsed(result) {
            Ok(list) => s.workspaces.list = list,
            Err(error) => s.workspaces.error = Some(error.message()),
        },
        Purpose::Join => match parsed::<HostJoinStatus>(result) {
            Ok(status) => {
                let waiting = matches!(status, HostJoinStatus::Waiting { .. });
                let joined = matches!(status, HostJoinStatus::Joined { .. });
                s.workspaces.join = Some(status);
                if waiting {
                    // Twitch is polled only when asked; ask again shortly.
                    s.commands.send(Command::Later {
                        after: JOIN_POLL,
                        call: call(
                            Purpose::Join,
                            Method::Get,
                            "/api/workspaces/join".into(),
                            None,
                        ),
                    });
                }
                if joined {
                    s.workspaces.invite = TextEdit::default();
                    load(s);
                }
            }
            Err(error) => s.workspaces.error = Some(error.message()),
        },
        Purpose::Leave => match result {
            Ok(_) => load(s),
            Err(error) => s.workspaces.error = Some(error.message()),
        },
    }
}

fn join_status(s: &State, k: &Kit) -> Option<El> {
    match s.workspaces.join.as_ref()? {
        HostJoinStatus::Idle => None,
        HostJoinStatus::Waiting {
            user_code,
            verification_uri,
            origin,
            ..
        } => {
            let (code, uri) = (user_code.clone(), verification_uri.clone());
            Some(
                col()
                    .gap(8.0)
                    .child(ui::paragraph(
                        k,
                        &format!("To join {origin}, confirm this code on Twitch:"),
                    ))
                    .child(
                        rune::text(user_code.clone())
                            .key("join-code")
                            .selectable(true)
                            .font(k.ty.mono)
                            .color(k.c.text_base),
                    )
                    .child(
                        row()
                            .gap(8.0)
                            .child(
                                Button::new("Open Twitch")
                                    .variant(ButtonVariant::Contrast)
                                    .on_press_tx(move |s: &mut Shell, tx| {
                                        let s = s.stream_mut();
                                        if tx.open_url(&uri).is_err() {
                                            s.workspaces.error = Some(format!(
                                                "Could not open the browser. Visit {uri}."
                                            ));
                                        }
                                    })
                                    .build(k),
                            )
                            .child(
                                Button::new("Copy code")
                                    .variant(ButtonVariant::Outline)
                                    .on_press_tx(move |_: &mut Shell, tx| tx.copy(code.clone()))
                                    .build(k),
                            ),
                    ),
            )
        }
        HostJoinStatus::Joined { workspace } => Some(ui::line(
            k,
            "joined",
            format!(
                "Joined @{}'s workspace. Open it from the sidebar.",
                workspace.host.login
            ),
        )),
        HostJoinStatus::Failed { message } => Some(ui::error_text(k, "join-failed", message)),
    }
}

pub fn view(s: &State, k: &Kit) -> El {
    let mut join_panel = ui::panel(k)
        .key("join")
        .child(ui::section(k, "Join a workspace"))
        .child(ui::paragraph(
            k,
            "Paste the invite link a streamer shared with you. You sign in with Twitch to prove who you are; the sign-in asks for no permissions and is discarded afterwards.",
        ))
        .child(
            TextInput::new(&s.workspaces.invite)
                .placeholder("https://….opentunnel.xyz/invite/…")
                .on_edit(|s: &mut Shell| { let s = s.stream_mut(); &mut s.workspaces.invite })
                .on_submit(|s: &mut Shell, _| { let s = s.stream_mut(); join(s) })
                .build(k)
                .key("invite-url"),
        )
        .child(Button::new("Join").variant(ButtonVariant::Contrast).on_press(|s: &mut Shell| join(s.stream_mut())).build(k).key("join-button"));
    if let Some(status) = join_status(s, k) {
        join_panel = join_panel.child(status);
    }
    let mut list = ui::panel(k).key("workspaces").child(ui::section(
        k,
        &format!("Joined workspaces ({})", s.workspaces.list.len()),
    ));
    if s.workspaces.list.is_empty() {
        list = list.child(ui::paragraph(
            k,
            "You have not joined anyone's workspace yet.",
        ));
    }
    for workspace in &s.workspaces.list {
        let id = workspace.id.to_string();
        let open = id.clone();
        let mut line = row()
            .w_full()
            .justify_between()
            .center_y()
            .child(
                col()
                    .gap(2.0)
                    .child(ui::line(
                        k,
                        "workspace",
                        format!("@{}", workspace.host.login),
                    ))
                    .child(ui::caption(
                        k,
                        format!("as @{} · {}", workspace.member.login, workspace.origin),
                    )),
            )
            .child(
                Button::new("Open")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        s.switch(Target::Remote(open.clone()))
                    })
                    .build(k),
            );
        line = if s.workspaces.confirm_leave.as_deref() == Some(id.as_str()) {
            let leaving = id.clone();
            line.child(
                Button::new("Leave now")
                    .variant(ButtonVariant::Danger)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        leave(s, leaving.clone())
                    })
                    .build(k),
            )
        } else {
            line.child(
                Button::new("Leave")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        s.workspaces.confirm_leave = Some(id.clone())
                    })
                    .build(k),
            )
        };
        list = list.child(line);
    }
    let mut page = col().w_full().gap(16.0).child(join_panel).child(list);
    if let Some(error) = &s.workspaces.error {
        page = page.child(ui::error_text(k, "workspaces-error", error));
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_posts_the_invite_and_keeps_asking_while_twitch_waits() {
        let mut s = State::default();
        join(&mut s);
        assert!(s.workspaces.error.is_some());
        s.workspaces.invite =
            TextEdit::new(" https://a.b.opentunnel.xyz/invite/0123456789abcdef0123456789abcdef ");
        join(&mut s);
        let Some(Command::Call(sent)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(sent.path, "/api/workspaces/join");
        let waiting = json!({
            "kind": "waiting", "origin": "https://a.b.opentunnel.xyz", "userCode": "WXYZ1234",
            "verificationUri": "https://www.twitch.tv/activate", "expiresAt": "2026-11-10T12:30:00.000Z"
        });
        receive(&mut s, Purpose::Join, Ok(waiting));
        assert!(
            matches!(s.commands.sent.last(), Some(Command::Later { after, .. }) if *after == JOIN_POLL)
        );
    }
}
