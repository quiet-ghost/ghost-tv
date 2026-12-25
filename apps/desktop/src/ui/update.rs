//! The update notice in the window's corner, and the settings rows' controls.

use crate::shell::AppState;
use crate::shell::update;
use ghost_kernel::Shell;
use ghost_ui::{style, surface};
use ghost_update::Notice;
use rune::{Cx, El, col, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Switch};

enum Action {
    Update,
    Download,
    Restart,
}

/// A notice's title, text and button. `running`: this build's version, as people say it.
fn words(notice: &Notice, running: &str) -> Option<(String, String, Option<Action>)> {
    Some(match notice {
        Notice::None => return None,
        Notice::Available { version, link: None } => {
            (format!("ghost-tv {} is available", version.short()), "Update now: it downloads, checks and replaces this version, then asks to restart.".to_owned(), Some(Action::Update))
        }
        Notice::Available { version, link: Some(_) } => {
            (format!("ghost-tv {} is available", version.short()), "This copy can't update itself. Download the new version from the releases page.".to_owned(), Some(Action::Download))
        }
        Notice::Downloading { version, percent } => (format!("Updating to ghost-tv {}", version.short()), format!("Downloading and checking it\u{2026} {percent}%"), None),
        Notice::Ready { version } => (format!("ghost-tv {} is ready", version.short()), "Restart to use it now. Otherwise it starts the next time ghost-tv does.".to_owned(), Some(Action::Restart)),
        Notice::Failed { message } => ("Update failed".to_owned(), message.clone(), None),
        Notice::RolledBack { bad } => {
            let bad = bad.short();
            (
                format!("Back to ghost-tv {running}"),
                format!("ghost-tv {bad} didn't start properly, so ghost-tv put {running} back. It won't install {bad} by itself again."),
                None,
            )
        }
    })
}

pub fn notice(sh: &Shell, k: &'static Kit) -> Option<El> {
    let shown = update::status(sh).shown()?;
    let running = update::running_version(sh);
    let (title, body, action) = words(shown, &running)?;
    let controls = style::controls(k);
    let close = IconButton::new(k.glyph.close)
        .variant(IconButtonVariant::Ghost)
        .label("Close this notice")
        .on_press(update::dismiss)
        .build(k)
        .key("update-notice-close");
    let mut card = col()
        .w(340.0)
        .px(14.0)
        .py(14.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(text(title).font(style::ty::heading(k)).color(k.c.text_strong).wrap().grow(1.0).min_w(0.0))
                .child(close),
        )
        .child(text(body).font(style::ty::detail(k)).color(k.c.text_weak).wrap().w_full());
    if let Some(action) = action {
        let button = match action {
            Action::Update => Button::new("Update").variant(ButtonVariant::Submit).on_press(update::install).build(controls).key("update-notice-update"),
            Action::Download => Button::new("Download").variant(ButtonVariant::Submit).on_press(update::install).build(controls).key("update-notice-download"),
            Action::Restart => Button::new("Restart").variant(ButtonVariant::Submit).on_press_tx(update::restart).build(controls).key("update-notice-restart"),
        };
        card = card.child(row().w_full().pt(4.0).justify_end().child(button));
    }
    let card = surface::popover(card.radius(style::radius::CARD), k);
    Some(row().key("update-notice").pin(Some(16.0), None, None, Some(32.0)).child(card))
}

fn switch(on: bool, title: &'static str) -> Switch {
    Switch::new(on).label(title).hide_label()
}

pub fn check_switch(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
    let k = style::controls(super::kit(sh, cx));
    switch(sh.app().settings.check_updates, "Check for updates").on_toggle(update::toggle_check).build(k).key("switch-check-updates")
}

pub fn auto_switch(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
    let k = style::controls(super::kit(sh, cx));
    switch(update::auto_on(sh), "Update ghost-tv automatically").on_toggle(update::toggle_auto).build(k).key("switch-auto-update")
}

pub fn tools_switch(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
    let k = style::controls(super::kit(sh, cx));
    switch(sh.app().settings.update_tools, "Update yt-dlp and Streamlink automatically").on_toggle(crate::shell::tools::toggle).build(k).key("switch-update-tools")
}

/// Restart once an update is ready, Update while one is offered, else Check now.
pub fn status_button(sh: &Shell, cx: &mut Cx<Shell>, _: &mut Vec<El>) -> El {
    let k = style::controls(super::kit(sh, cx));
    if update::ready(sh) {
        return Button::new("Restart").variant(ButtonVariant::Neutral).on_press_tx(update::restart).build(k).key("updates-restart");
    }
    if let Notice::Available { link, .. } = &update::status(sh).notice {
        let label = if link.is_some() { "Download" } else { "Update" };
        return Button::new(label).variant(ButtonVariant::Neutral).disabled(!update::active(sh)).on_press(update::install).build(k).key("updates-update");
    }
    let busy = update::status(sh).checking;
    Button::new(if busy { "Checking\u{2026}" } else { "Check now" })
        .variant(ButtonVariant::Neutral)
        .disabled(busy || !update::active(sh))
        .on_press(update::check_now)
        .build(k)
        .key("updates-check")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghost_update::Version;

    #[test]
    fn a_dev_builds_notices_use_its_short_name() {
        let ready = words(&Notice::Ready { version: Version::dev(34) }, "dev-33").map(|(title, body, _)| (title, body));
        assert_eq!(ready, Some(("ghost-tv dev-34 is ready".into(), "Restart to use it now. Otherwise it starts the next time ghost-tv does.".into())));
        let back = words(&Notice::RolledBack { bad: Version::dev(34) }, "dev-33").map(|(title, body, _)| (title, body));
        let Some((title, body)) = back else { panic!("a roll-back says so") };
        assert_eq!(title, "Back to ghost-tv dev-33");
        assert!(body.starts_with("ghost-tv dev-34 didn't start properly") && !body.contains("0.0.0"), "{body}");
    }
}
