//! Twitch's browse page (`twitch.browse`): Following once signed in, with its device sign-in (a code
//! to enter at twitch.tv/activate) until then; Twitch's other pages ([`grid`] for streams,
//! [`pages`] for categories, channels, search results and a channel's header); the guide's notes
//! and the top bar's account button; the perks' settings control.

mod grid;
mod pages;

pub use grid::CARD_AVATAR;

use crate::{Page, UNCONFIGURED, state, window};
use ghost_kernel::Shell;
use ghost_ui::theme::Ink;
use media_core::Paging;
use media_ui::grid::{message, skeleton};
use rune::tok::TextStyle;
use rune::{Cx, El, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};
use twitch_core::auth::Account;
use twitch_core::web::Web;

/// What the open Twitch guide says under its entries: the account's sign-in state, each note with
/// whether it's a problem. Nothing when all is well.
pub fn sidebar_notes(s: &Shell) -> Vec<(String, bool)> {
    let tw = state(s);
    let hint = match &tw.account {
        Account::Unconfigured => Some((UNCONFIGURED.to_owned(), true)),
        Account::SignedOut { notice: Some(n) } => Some((n.clone(), true)),
        Account::Authorizing { device, .. } => Some((format!("Enter {} at twitch.tv/activate to finish signing in.", device.user_code), false)),
        _ => None,
    };
    let web_hint = match &tw.web {
        Web::Off { notice: Some(n) } => Some((n.clone(), true)),
        Web::Window { .. } => Some((window_note(browser_signin::Finish::HOST).to_owned(), false)),
        Web::Importing { from, .. } => Some((format!("Reading your Twitch session from {from}…"), false)),
        Web::Checking { .. } => Some(("Checking your Twitch session with Twitch…".to_owned(), false)),
        _ => None,
    };
    [hint, web_hint].into_iter().flatten().collect()
}

/// The guide's note while the perks' sign-in window is open.
fn window_note(finish: browser_signin::Finish) -> &'static str {
    match finish {
        browser_signin::Finish::ClosesItself => "Finish signing in to Twitch in the browser window. It closes on its own once twitch.tv is signed in.",
        browser_signin::Finish::PersonCloses => "Sign in to Twitch in the browser window, then close the window to finish.",
    }
}

/// The top bar's account button in Twitch mode.
pub fn account(s: &Shell, k: &'static Kit) -> El {
    let tw = state(s);
    if let Some(user) = tw.account.user() {
        return row()
            .gap(10.0)
            .items_center()
            .child(text(user.login.clone()).font(k.ty.small_medium).color(k.c.text_base).truncate())
            .child(Button::new("Sign out").variant(ButtonVariant::Neutral).on_press(|s: &mut Shell| (window(s).sign_out)(s)).build(k));
    }
    match (&tw.account, &tw.web) {
        (Account::Starting { .. } | Account::Authorizing { .. }, _) | (_, Web::Importing { .. } | Web::Window { .. } | Web::Checking { .. }) => {
            Button::new("Cancel sign-in").variant(ButtonVariant::Outline).on_press(|s: &mut Shell| (window(s).cancel_sign_in)(s)).build(k)
        }
        (Account::Restoring | Account::Validating { .. } | Account::Refreshing { .. }, _) | (_, Web::Restoring) => {
            Button::new("Signing in…").variant(ButtonVariant::Loading).build(k)
        }
        (_, Web::On { .. }) | (Account::SignedIn { .. }, _) => el(),
        (Account::Unconfigured | Account::SignedOut { .. }, Web::Off { .. }) => sign_in_button(k).key("twitch-sign-in"),
    }
}

fn sign_in_button(k: &'static Kit) -> El {
    let accent = Ink::of(k).accent;
    Button::new("Sign in to Twitch")
        .icon(&ghost_ui::icons::USER)
        .variant(ButtonVariant::Outline)
        .label_with(move |font, _| text("Sign in to Twitch").font(font).color(accent))
        .on_press(|s: &mut Shell| (window(s).connect)(s))
        .build(ghost_ui::theme::accented(k))
}

/// Settings › Accounts' Twitch perks button: turn off, cancel, or set up.
pub fn perks_control(s: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
    let k = ghost_ui::style::controls((window(s).kit)(s, cx));
    match &state(s).web {
        Web::On { .. } => Button::new("Turn off")
            .variant(ButtonVariant::Neutral)
            .on_press(|s: &mut Shell| crate::state_mut(s).perks_off())
            .build(k)
            .key("settings-twitch-perks"),
        Web::Importing { .. } | Web::Window { .. } | Web::Checking { .. } => Button::new("Cancel")
            .variant(ButtonVariant::Outline)
            .on_press(|s: &mut Shell| (window(s).cancel_perks)(s))
            .build(k)
            .key("settings-twitch-perks"),
        Web::Restoring => Button::new("Checking\u{2026}").variant(ButtonVariant::Loading).build(k).key("settings-twitch-perks"),
        Web::Off { .. } => Button::new("Set up")
            .variant(ButtonVariant::Neutral)
            .on_press(|s: &mut Shell| (window(s).perks)(s))
            .build(k)
            .key("settings-twitch-perks"),
    }
}

/// Twitch's browse page: Following once signed in; until then, how to sign in.
pub fn page(s: &Shell, cx: &mut Cx<Shell>) -> El {
    let k = (window(s).kit)(s, cx);
    let feed = (window(s).feed)(s);
    let tw = state(s);
    let following = feed.filter(|f| *f.page == Page::Following);
    match &tw.account {
        Account::Unconfigured => return message("Twitch sign-in is off", UNCONFIGURED, k),
        Account::SignedOut { notice } if following.is_some() => return signed_out(notice.as_deref(), k),
        Account::Starting { .. } => return message("Signing in to Twitch", "Asking Twitch for a sign-in code…", k),
        // The code itself is in the Connect dialog, over this page.
        Account::Authorizing { device, .. } => {
            return message("Signing in to Twitch", &format!("Enter {} at twitch.tv/activate to finish signing in.", device.user_code), k).key("twitch-code");
        }
        _ => {}
    }
    // Before any Twitch page (it opens on Following at once): its loading cards.
    let Some(feed) = feed else { return skeleton(cx, k) };
    let ready = matches!(feed.paging, Paging::Ready { .. });
    match feed.page {
        _ if matches!(feed.paging, Paging::Failed(_)) && tw.account.busy() => message(&feed.page.title(), "Signing in to Twitch…", k),
        Page::Following if ready && feed.is_empty() => message("Following", "None of the channels you follow are live right now.", k),
        Page::Channels if ready && feed.is_empty() => message("Channels you follow", "You don't follow any channels yet. Follow some on twitch.tv and they show here.", k),
        Page::Search(q) if ready && feed.is_empty() => {
            message(&feed.page.title(), &format!("No Twitch channels or categories match “{q}”. Check the spelling, or try fewer words."), k)
        }
        Page::Browse | Page::Channels | Page::Search(_) if !feed.is_empty() => pages::listing(feed, cx, k),
        _ => grid::page(s, feed, cx, k),
    }
}

fn signed_out(notice: Option<&str>, k: &'static Kit) -> El {
    let mut panel = col()
        .key("twitch-signed-out")
        .w_full()
        .pt(96.0)
        .gap(12.0)
        .items_center()
        .child(text("See who you follow is live").font(TextStyle { size: 18.0, weight: 600.0, ..k.ty.body }).color(k.c.text_strong))
        .child(
            text("Connect your Twitch account: the live channels you follow appear here. Then turn on Twitch perks so Streamlink plays as you (Turbo, subscriber ad-free).")
                .font(k.ty.body)
                .color(k.c.text_weak)
                .wrap()
                .max_w(520.0),
        )
        .child(el().h(4.0))
        .child(sign_in_button(k).key("twitch-sign-in-page"));
    if let Some(n) = notice {
        panel = panel.child(text(n.to_owned()).font(k.ty.small).color(k.c.danger.fg).wrap().max_w(520.0));
    }
    panel
}

/// The avatar URL for `login`'s channel, drawn `pt` points across: Helix's picture at the size
/// Twitch serves closest above it (once Helix gave one).
pub fn avatar_url(s: &Shell, login: &str, pt: f32) -> Option<String> {
    let scale = (window(s).images)(s).map_or(2.0, ghost_images::Images::scale);
    state(s).avatar(login).map(|url| twitch_core::helix::avatar_sized(url, pt * scale))
}

#[cfg(test)]
mod tests {
    use browser_signin::Finish;

    #[test]
    fn the_window_note_says_to_close_the_window_where_it_does_not_close_itself() {
        assert_eq!(
            super::window_note(Finish::ClosesItself),
            "Finish signing in to Twitch in the browser window. It closes on its own once twitch.tv is signed in."
        );
        assert_eq!(super::window_note(Finish::PersonCloses), "Sign in to Twitch in the browser window, then close the window to finish.");
    }
}
