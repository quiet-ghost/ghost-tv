//! Crew pairings (`/api/members`): invite someone with chosen tools, see pending invites, change a member's tools, and
//! revoke a pairing (which ends their sessions at once). Changes name the member revision they were made against.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, col, row};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit};
use serde_json::{Value, json};
use stream_contract::{HostInvite, HostInviteCreated, HostMember, ToolGrant};

use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::ui;
use crate::service::client::{Method, ServiceError, parse as parsed};

/// Every grant, with the name shown for it.
pub const GRANTS: [(ToolGrant, &str); 7] = [
    (ToolGrant::Giveaways, "Giveaways"),
    (ToolGrant::Calls, "Game calls"),
    (ToolGrant::Hunts, "Bonus hunts"),
    (ToolGrant::Widgets, "Widgets"),
    (ToolGrant::HistoryRead, "History (read only)"),
    (ToolGrant::Imports, "Imports (includes history)"),
    (ToolGrant::PairingsManage, "Manage pairings"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Members,
    Invites,
    Invite,
    Change,
}

#[derive(Default)]
pub struct MembersPage {
    pub members: Vec<HostMember>,
    /// Grants being edited, per member user ID.
    pub edits: Vec<(String, Vec<ToolGrant>)>,
    pub invites: Vec<HostInvite>,
    pub invite_grants: Vec<ToolGrant>,
    pub created: Option<HostInviteCreated>,
    pub confirm_revoke: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
}

fn send(s: &mut State, purpose: Purpose, method: Method, rest: &str, body: Option<Value>) {
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Members(purpose),
        method,
        path: format!("/api/members{rest}"),
        body,
    }));
}

pub fn load(s: &mut State) {
    send(s, Purpose::Members, Method::Get, "", None);
    send(s, Purpose::Invites, Method::Get, "/invites", None);
}

fn toggle(grants: &mut Vec<ToolGrant>, grant: ToolGrant) {
    match grants.iter().position(|held| *held == grant) {
        Some(index) => {
            grants.remove(index);
        }
        None => grants.push(grant),
    }
}

fn invite(s: &mut State) {
    if s.members.invite_grants.is_empty() {
        s.members.error = Some("Choose at least one tool for the invite.".into());
        return;
    }
    s.members.busy = true;
    s.members.error = None;
    let grants = s.members.invite_grants.clone();
    send(
        s,
        Purpose::Invite,
        Method::Post,
        "/invites",
        Some(json!({ "grants": grants })),
    );
}

fn change(s: &mut State, method: Method, rest: String, body: Option<Value>) {
    s.members.busy = true;
    s.members.error = None;
    send(s, Purpose::Change, method, &rest, body);
}

fn edited(s: &State, user: &str) -> Option<Vec<ToolGrant>> {
    s.members
        .edits
        .iter()
        .find(|(id, _)| id == user)
        .map(|(_, grants)| grants.clone())
}

fn edit_grant(s: &mut State, user: &str, grant: ToolGrant) {
    let current = edited(s, user).or_else(|| {
        s.members
            .members
            .iter()
            .find(|member| member.user_id.to_string() == user)
            .map(|member| member.grants.clone())
    });
    let Some(mut grants) = current else { return };
    toggle(&mut grants, grant);
    s.members.edits.retain(|(id, _)| id != user);
    s.members.edits.push((user.to_string(), grants));
}

pub fn receive(s: &mut State, purpose: Purpose, result: Result<Value, ServiceError>) {
    match purpose {
        Purpose::Members => match parsed(result) {
            Ok(members) => s.members.members = members,
            Err(error) => s.members.error = Some(error.message()),
        },
        Purpose::Invites => match parsed(result) {
            Ok(invites) => s.members.invites = invites,
            Err(error) => s.members.error = Some(error.message()),
        },
        Purpose::Invite => {
            s.members.busy = false;
            match parsed(result) {
                Ok(created) => {
                    s.members.created = Some(created);
                    s.members.invite_grants.clear();
                    load(s);
                }
                Err(error) => s.members.error = Some(error.message()),
            }
        }
        Purpose::Change => {
            s.members.busy = false;
            s.members.confirm_revoke = None;
            match result {
                Ok(_) => {
                    s.members.edits.clear();
                    load(s);
                }
                Err(error) => s.members.error = Some(error.message()),
            }
        }
    }
}

fn label(grant: &ToolGrant) -> &'static str {
    GRANTS
        .iter()
        .find(|(held, _)| held == grant)
        .map_or("Unknown tool", |(_, name)| name)
}

fn grant_list(grants: &[ToolGrant]) -> String {
    grants.iter().map(label).collect::<Vec<_>>().join(", ")
}

fn invite_panel(s: &State, k: &Kit) -> El {
    let mut panel = ui::panel(k)
        .key("invite")
        .child(ui::section(k, "Invite crew"))
        .child(ui::paragraph(
            k,
            "Choose what they may do. The invite works once, for 15 minutes; they open it in their ghost-stream app and sign in with Twitch to prove who they are. Moderation always follows their own Twitch role.",
        ));
    let mut grants = col().gap(4.0);
    for (grant, name) in GRANTS {
        let on = s.members.invite_grants.contains(&grant);
        grants = grants.child(
            Checkbox::new(on)
                .label(name)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    toggle(&mut s.members.invite_grants, grant)
                })
                .build(k),
        );
    }
    panel = panel.child(grants).child(
        Button::new("Create invite")
            .variant(ButtonVariant::Contrast)
            .disabled(s.members.busy)
            .on_press(|s: &mut Shell| invite(s.stream_mut()))
            .build(k)
            .key("create-invite"),
    );
    if let Some(created) = &s.members.created {
        let share = created.url.clone().unwrap_or_else(|| created.code.clone());
        let copy = share.clone();
        panel = panel
            .child(ui::caption(
                k,
                format!(
                    "For: {} · expires {}",
                    grant_list(&created.grants),
                    ui::clock(&created.expires_at)
                ),
            ))
            .child(
                rune::text(share)
                    .key("invite-link")
                    .selectable(true)
                    .wrap()
                    .w_full()
                    .font(k.ty.mono)
                    .color(k.c.text_base),
            )
            .child(
                Button::new("Copy")
                    .variant(ButtonVariant::Outline)
                    .on_press_tx(move |_: &mut Shell, tx| tx.copy(copy.clone()))
                    .build(k),
            );
        if created.url.is_none() {
            panel = panel.child(ui::error_text(
                k,
                "invite-offline",
                "This install is not hosting, so there is no link yet. Start hosting on Home before sharing the invite.",
            ));
        }
    }
    panel
}

fn pending(s: &State, k: &Kit) -> El {
    let mut panel = ui::panel(k).key("invites").child(ui::section(
        k,
        &format!("Pending invites ({})", s.members.invites.len()),
    ));
    for invite in &s.members.invites {
        let id = invite.id.to_string();
        panel = panel.child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(ui::line(
                    k,
                    "invite-row",
                    format!(
                        "{} · expires {}",
                        grant_list(&invite.grants),
                        ui::clock(&invite.expires_at)
                    ),
                ))
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .disabled(s.members.busy)
                        .on_press(move |s: &mut Shell| {
                            let s = s.stream_mut();
                            change(s, Method::Delete, format!("/invites/{id}"), None)
                        })
                        .build(k),
                ),
        );
    }
    panel
}

fn member_row(s: &State, member: &HostMember, k: &Kit) -> El {
    let user = member.user_id.to_string();
    let grants = edited(s, &user).unwrap_or_else(|| member.grants.clone());
    let changed = grants != member.grants;
    let mut boxes = col().gap(4.0);
    for (grant, name) in GRANTS {
        let on = grants.contains(&grant);
        let user = user.clone();
        boxes = boxes.child(
            Checkbox::new(on)
                .label(name)
                .on_toggle(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    edit_grant(s, &user, grant)
                })
                .build(k),
        );
    }
    let revision = member.revision;
    let (save_user, save_grants) = (user.clone(), grants.clone());
    let mut actions = row().gap(8.0).child(
        Button::new("Save tools")
            .variant(ButtonVariant::Contrast)
            .disabled(s.members.busy || !changed)
            .on_press(move |s: &mut Shell| {
                let s = s.stream_mut();
                change(
                    s,
                    Method::Put,
                    format!("/{save_user}"),
                    Some(json!({ "revision": revision, "grants": save_grants })),
                )
            })
            .build(k),
    );
    actions = if s.members.confirm_revoke.as_deref() == Some(user.as_str()) {
        let revoke = user.clone();
        actions
            .child(
                Button::new("Revoke now")
                    .variant(ButtonVariant::Danger)
                    .disabled(s.members.busy)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        change(
                            s,
                            Method::Delete,
                            format!("/{revoke}"),
                            Some(json!({ "revision": revision })),
                        )
                    })
                    .build(k)
                    .key("confirm-revoke"),
            )
            .child(
                Button::new("Keep")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut Shell| {
                        let s = s.stream_mut();
                        s.members.confirm_revoke = None
                    })
                    .build(k),
            )
    } else {
        let ask = user.clone();
        actions.child(
            Button::new("Revoke pairing")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    s.members.confirm_revoke = Some(ask.clone())
                })
                .build(k)
                .key("revoke"),
        )
    };
    col()
        .w_full()
        .gap(8.0)
        .child(ui::section(k, &format!("@{}", member.login.as_str())))
        .child(ui::caption(
            k,
            format!("Paired {}", member.paired_at.as_str()),
        ))
        .child(boxes)
        .child(actions)
}

pub fn view(s: &State, k: &Kit) -> El {
    let mut page = col()
        .w_full()
        .gap(16.0)
        .child(invite_panel(s, k))
        .child(pending(s, k));
    let mut members = ui::panel(k).key("members").child(ui::section(
        k,
        &format!("Paired crew ({})", s.members.members.len()),
    ));
    if s.members.members.is_empty() {
        members = members.child(ui::paragraph(k, "Nobody is paired yet."));
    }
    for member in &s.members.members {
        members = members.child(member_row(s, member, k));
    }
    page = page.child(members);
    if let Some(error) = &s.members.error {
        page = page.child(ui::error_text(k, "members-error", error));
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member() -> HostMember {
        serde_json::from_value(json!({
            "userId": "2002", "login": "crew", "grants": ["calls"], "revision": 4, "pairedAt": "2026-11-10T12:00:00.000Z"
        }))
        .expect("member")
    }

    #[test]
    fn invites_need_a_tool_and_send_the_chosen_grants() {
        let mut s = State::default();
        invite(&mut s);
        assert!(s.members.error.is_some());
        toggle(&mut s.members.invite_grants, ToolGrant::Hunts);
        invite(&mut s);
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(call.path, "/api/members/invites");
        assert_eq!(call.body, Some(json!({ "grants": ["hunts"] })));
    }

    #[test]
    fn grant_changes_carry_the_member_revision() {
        let mut s = State::default();
        s.members.members = vec![member()];
        edit_grant(&mut s, "2002", ToolGrant::Widgets);
        assert_eq!(
            edited(&s, "2002"),
            Some(vec![ToolGrant::Calls, ToolGrant::Widgets])
        );
        let grants = edited(&s, "2002").expect("edit");
        change(
            &mut s,
            Method::Put,
            "/2002".into(),
            Some(json!({ "revision": 4, "grants": grants })),
        );
        let Some(Command::Call(call)) = s.commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(
            (call.method, call.path.as_str()),
            (Method::Put, "/api/members/2002")
        );
        assert_eq!(
            call.body,
            Some(json!({ "revision": 4, "grants": ["calls", "widgets"] }))
        );
    }
}
