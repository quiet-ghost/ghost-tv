//! Home's Unban requests panel: pending requests in the owner's channel, a page at a time, each with what the user
//! wrote and Approve / Deny (with the optional resolution message) when Twitch permits them. The page is re-read every
//! ten seconds while the panel shows (`moderation::receive`).

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, TextInput};
use stream_contract::TwitchModerationSnapshotModeratorActionsItem as Action;
use stream_contract::TwitchModerationSnapshotModeratorReadableItem as Readable;
use stream_contract::TwitchUnbanPageRequestsItem as Request;

use super::moderation;
use super::panel_moderation::{self as shared};
use crate::app::state::State;
use crate::app::{icons, theme, ui};

/// The requests on the shown page, beside the title, and a refresh.
pub fn controls(s: &State, k: &Kit) -> El {
    let mut bar = row().gap(4.0).center_y();
    let Ok(owner) = shared::owner(s) else {
        return bar;
    };
    if !owner.readable.contains(&Readable::UnbanRequests) {
        return bar;
    }
    let page = s
        .moderation
        .unban
        .get(&owner.channel)
        .and_then(|view| view.page.as_ref());
    if let Some(page) = page.filter(|page| !page.requests.is_empty()) {
        let more = if page.cursor.is_some() { "+" } else { "" };
        bar = bar.child(
            ui::badge(
                k,
                format!("{}{more}", page.requests.len()),
                theme::rose().gold,
            )
            .key("unban-count"),
        );
    }
    let channel = owner.channel.clone();
    bar.child(
        IconButton::new(&icons::REFRESH)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .label("Refresh unban requests")
            .on_press(move |s: &mut Shell| {
                let s = s.stream_mut();
                moderation::refresh(s, &channel)
            })
            .build(k)
            .key("unban-refresh"),
    )
}

fn request_row(k: &Kit, request: &Request, channel: &str, permitted: bool) -> El {
    let decide = |label: &str, approve: bool, variant: ButtonVariant| {
        let (channel, id) = (channel.to_string(), request.id.to_string());
        Button::new(label)
            .variant(variant)
            .control_size(ControlSize::Small)
            .disabled(!permitted)
            .on_press(move |s: &mut Shell| {
                let s = s.stream_mut();
                moderation::decide_unban(s, &channel, &id, approve)
            })
            .build(k)
            .key(format!(
                "unban-{}-{}",
                if approve { "approve" } else { "deny" },
                request.id.as_str()
            ))
    };
    col()
        .w_full()
        .gap(4.0)
        .py(6.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(request.name.as_str())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(spacer())
                .child(ui::caption(k, ui::moment(&request.created_at))),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(request.text.as_str())
                        .wrap()
                        .max_lines(4)
                        .grow(1.0)
                        .min_w(0.0)
                        .font(k.ty.ui)
                        .color(k.c.text_muted),
                )
                .child(decide("Deny", false, ButtonVariant::Ghost))
                .child(decide("Approve", true, ButtonVariant::Outline)),
        )
}

fn pager(k: &Kit, channel: &str, on_first: bool, next: Option<String>) -> Option<El> {
    if on_first && next.is_none() {
        return None;
    }
    let (first, following) = (channel.to_string(), channel.to_string());
    let has_next = next.is_some();
    Some(
        row()
            .w_full()
            .gap(6.0)
            .justify_end()
            .child(
                Button::new("First page")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .disabled(on_first)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        moderation::page_unban(s, &first, None)
                    })
                    .build(k)
                    .key("unban-first"),
            )
            .child(
                Button::new("Next page")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .disabled(!has_next)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        moderation::page_unban(s, &following, next.clone())
                    })
                    .build(k)
                    .key("unban-next"),
            ),
    )
}

pub fn body(s: &State, k: &Kit) -> El {
    let owner = match shared::owner(s) {
        Ok(owner) => owner,
        Err(why) => return shared::unready(k, why),
    };
    let mut list = shared::list("home-unban");
    if !owner.readable.contains(&Readable::UnbanRequests) {
        return list.child(
            ui::caption(
                k,
                "Reading unban requests needs the moderator:read:unban_requests permission this Twitch sign-in lacks. Sign in again (Settings → Twitch account) to allow it.",
            )
            .wrap()
            .w_full(),
        );
    }
    list = list
        .child(
            TextInput::new(&s.moderation.resolution)
                .placeholder("Resolution message (optional)")
                .label("Unban resolution message")
                .width(None)
                .on_edit(|s: &mut Shell| {
                    let s = s.stream_mut();
                    &mut s.moderation.resolution
                })
                .build(k)
                .key("home-unban-resolution")
                .w_full(),
        )
        .children(shared::action_error(s, k, "home-unban-action-error"));
    let view = s.moderation.unban.get(&owner.channel);
    if let Some(error) = view.and_then(|view| view.error.as_ref()) {
        list = list.child(ui::error_text(k, "home-unban-error", error));
    }
    let on_first = view.is_none_or(|view| view.cursor.is_none());
    let page = view.and_then(|view| view.page.as_ref());
    match page {
        None => list = list.child(ui::caption(k, "Reading unban requests…")),
        Some(page) if page.requests.is_empty() => {
            list = list.child(ui::note(
                k,
                if on_first {
                    "No pending unban requests."
                } else {
                    "No pending requests on this page."
                },
            ));
        }
        Some(page) => {
            let permitted = owner.can(s, Action::UnbanRequest);
            for (index, request) in page.requests.iter().enumerate() {
                if index > 0 {
                    list = list.child(ui::divider(k));
                }
                list = list.child(request_row(k, request, &owner.channel, permitted));
            }
        }
    }
    let next = page
        .and_then(|page| page.cursor.as_ref())
        .map(|cursor| cursor.to_string());
    list.children(pager(k, &owner.channel, on_first, next))
}
