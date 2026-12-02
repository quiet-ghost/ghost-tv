//! Home's layout switcher: a compact control beside Customize naming the shown layout, whose menu switches between
//! the saved layouts (saved at once), saves the arrangement as a new one, and in Customize mode renames or deletes the
//! shown one.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{El, TextEdit, col, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, Kit, Menu, MenuItem, Placement, TextInput,
};

use super::home_dashboard::{self, HomeDialog, HomeMenu, Naming};
use super::home_layout::{MAX_LAYOUTS, MAX_NAME, NameError};
use super::panel_preview;
use crate::app::state::State;
use crate::app::{icons, ui};

/// Shows saved layout `index` and saves the choice.
pub fn switch(s: &mut State, index: usize) {
    s.home.menu = None;
    if s.home.layouts.switch(index) {
        home_dashboard::save_layout(s);
        // A preview panel the new layout shows fetches its frame now.
        panel_preview::refresh(s);
    }
}

/// Opens the name dialog: empty for a new layout, the shown layout's name to rename it.
pub fn open_naming(s: &mut State, naming: Naming) {
    s.home.menu = None;
    s.home.name_error = None;
    s.home.layout_name = match naming {
        Naming::New => TextEdit::default(),
        Naming::Rename => TextEdit::new(s.home.layouts.current().name.clone()),
    };
    s.home.dialog = Some(HomeDialog::NameLayout(naming));
}

/// Saves the typed name: a new layout copying the arrangement on screen, or the shown one renamed.
pub fn submit_name(s: &mut State, naming: Naming) {
    let typed = s.home.layout_name.text.clone();
    let active = s.home.layouts.active();
    let named = match naming {
        Naming::New => s.home.layouts.save_as(&typed),
        Naming::Rename => s.home.layouts.rename(active, &typed),
    };
    match named {
        Ok(()) => {
            s.home.dialog = None;
            s.home.name_error = None;
            home_dashboard::save_layout(s);
        }
        Err(error) => s.home.name_error = Some(error.message()),
    }
}

/// Deletes the shown layout, unless it is the only one; its neighbour shows.
pub fn delete(s: &mut State) {
    s.home.dialog = None;
    let active = s.home.layouts.active();
    if s.home.layouts.remove(active) {
        home_dashboard::save_layout(s);
        panel_preview::refresh(s);
    }
}

pub fn switcher(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let layouts = &s.home.layouts;
    let open = s.home.menu == Some(HomeMenu::Layouts);
    let name = layouts.current().name.clone();
    let trigger = Button::new(name.clone())
        .icon(&icons::LAYOUT)
        .label_with(move |style, color| {
            row()
                .gap(4.0)
                .center_y()
                .child(text(name).font(style).color(color))
                .child(icon(&rune_kit::glyphs::CHEVRON_DOWN, 14.0).color(color))
        })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .expanded(open)
        .help("Switch layout")
        .on_press(|s: &mut Shell| {
            let s = s.stream_mut();
            home_dashboard::toggle_menu(s, HomeMenu::Layouts)
        })
        .build(k)
        .key("layout-switcher");
    let mut menu = Menu::new("layouts")
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomEnd)
        .min_width(240.0)
        .on_close(|s: &mut Shell| {
            let s = s.stream_mut();
            s.home.menu = None
        })
        .group_label("Layouts");
    for (index, layout) in layouts.list().iter().enumerate() {
        menu = menu.item(
            MenuItem::new(layout.name.clone())
                .checked(index == layouts.active())
                .on_select(move |s: &mut Shell| {
                    let s = s.stream_mut();
                    switch(s, index)
                }),
        );
    }
    let full = layouts.full();
    let mut save_as = MenuItem::new("Save as new layout…")
        .icon(&icons::PLUS)
        .disabled(full)
        .on_select(|s: &mut Shell| {
            let s = s.stream_mut();
            open_naming(s, Naming::New)
        });
    if full {
        save_as = save_as.description(NameError::Full.message());
    }
    menu = menu.separator().item(save_as);
    if s.home.customizing {
        let current = layouts.current().name.clone();
        let only = layouts.list().len() == 1;
        let mut delete_item = MenuItem::new(format!("Delete “{current}”…"))
            .icon(&icons::TRASH)
            .danger(true)
            .disabled(only)
            .on_select(|s: &mut Shell| {
                let s = s.stream_mut();
                s.home.menu = None;
                s.home.dialog = Some(HomeDialog::DeleteLayout);
            });
        if only {
            delete_item = delete_item.description("Your only layout always stays.");
        }
        menu = menu
            .item(
                MenuItem::new(format!("Rename “{current}”…"))
                    .icon(&icons::PENCIL)
                    .on_select(|s: &mut Shell| {
                        let s = s.stream_mut();
                        open_naming(s, Naming::Rename)
                    }),
            )
            .item(delete_item);
    }
    menu.build(k, layer)
}

fn buttons(k: &Kit, confirm: El) -> El {
    row()
        .w_full()
        .gap(8.0)
        .child(spacer())
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.home.dialog = None
                })
                .build(k)
                .key("layout-dialog-cancel"),
        )
        .child(confirm)
}

/// The name prompt or the delete confirmation, into the window's overlay layer.
pub fn dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
    match s.home.dialog {
        Some(HomeDialog::NameLayout(naming)) => {
            let (title, description, submit) = match naming {
                Naming::New => (
                    "Save as new layout",
                    format!(
                        "Copies the panels, columns and filters on screen. An install keeps up to {MAX_LAYOUTS} layouts."
                    ),
                    "Save layout",
                ),
                Naming::Rename => (
                    "Rename layout",
                    "Only the name changes.".to_string(),
                    "Rename",
                ),
            };
            let mut body = col().w_full().px(16.0).pb(16.0).gap(12.0).child(
                TextInput::new(&s.home.layout_name)
                    .width(None)
                    .placeholder("Just chatting")
                    .label("Layout name")
                    .invalid(s.home.name_error.is_some())
                    .on_edit(|s: &mut Shell| {
                        let s = s.stream_mut();
                        &mut s.home.layout_name
                    })
                    .on_submit(move |s: &mut Shell, _| {
                        let s = s.stream_mut();
                        submit_name(s, naming)
                    })
                    .build(k)
                    .key("layout-name"),
            );
            body = match &s.home.name_error {
                Some(error) => body.child(ui::error_text(k, "layout-name-error", error)),
                None => body.child(ui::caption(
                    k,
                    format!(
                        "{} of {MAX_NAME} characters.",
                        s.home.layout_name.text.trim().chars().count()
                    ),
                )),
            };
            body = body.child(buttons(
                k,
                Button::new(submit)
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut Shell| {
                        let s = s.stream_mut();
                        submit_name(s, naming)
                    })
                    .build(k)
                    .key("layout-name-save"),
            ));
            Dialog::new("layout-name-dialog", title)
                .description(description)
                .open(true)
                .width(420.0)
                .fit()
                .on_close(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.home.dialog = None
                })
                .child(body)
                .build(k, layer);
        }
        Some(HomeDialog::DeleteLayout) => {
            let name = s.home.layouts.current().name.clone();
            let body = col().w_full().px(16.0).pb(16.0).gap(12.0).child(buttons(
                k,
                Button::new("Delete layout")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut Shell| delete(s.stream_mut()))
                    .build(k)
                    .key("layout-delete-confirm"),
            ));
            Dialog::new("layout-delete-dialog", format!("Delete “{name}”?"))
                .description("Its arrangement is removed; your other layouts stay as they are.")
                .open(true)
                .width(420.0)
                .fit()
                .on_close(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.home.dialog = None
                })
                .child(body)
                .build(k, layer);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::Command;

    fn loaded() -> State {
        let mut s = State::default();
        let preferences = serde_json::json!({
            "revision": 4, "enabledTools": [], "quickActions": [],
            "homeLayouts": { "active": 0, "layouts": [
                { "name": "Default", "split": 0.72, "panels": [] },
                { "name": "Raids", "split": 0.6, "panels": [] },
            ]},
        });
        s.settings.preferences = serde_json::from_value(preferences).ok();
        home_dashboard::adopt(&mut s);
        s
    }

    /// The layouts last saved: waiting behind the save in flight, else sent.
    fn saved(s: &State) -> serde_json::Value {
        if let Some(layouts) = s
            .settings
            .queued
            .as_ref()
            .and_then(|queued| queued.layouts.clone())
        {
            return layouts;
        }
        match s.commands.sent.last() {
            Some(Command::Call(call)) => call
                .body
                .as_ref()
                .map_or(serde_json::Value::Null, |body| body["homeLayouts"].clone()),
            other => panic!("no save: {other:?}"),
        }
    }

    #[test]
    fn switching_shows_and_saves_the_chosen_layout() {
        let mut s = loaded();
        assert_eq!(s.home.layouts.current().name, "Default");
        s.home.menu = Some(HomeMenu::Layouts);
        switch(&mut s, 1);
        assert_eq!(s.home.layouts.current().name, "Raids");
        assert_eq!(s.home.menu, None);
        assert_eq!(saved(&s)["active"], 1);
        switch(&mut s, 1);
        assert!(
            s.settings.queued.is_none(),
            "the shown one is not saved again"
        );
    }

    #[test]
    fn saving_as_new_names_a_copy_and_refuses_a_taken_name_until_fixed() {
        let mut s = loaded();
        open_naming(&mut s, Naming::New);
        s.home.layout_name = TextEdit::new("raids");
        submit_name(&mut s, Naming::New);
        assert_eq!(s.home.name_error, Some(NameError::Taken.message()));
        assert_eq!(s.home.dialog, Some(HomeDialog::NameLayout(Naming::New)));
        assert!(s.commands.sent.is_empty());
        s.home.layout_name = TextEdit::new("Late night");
        submit_name(&mut s, Naming::New);
        assert_eq!(s.home.dialog, None);
        let layouts = saved(&s);
        assert_eq!(layouts["active"], 2);
        assert_eq!(layouts["layouts"][2]["name"], "Late night");
    }

    #[test]
    fn renaming_and_deleting_act_on_the_shown_layout_and_the_last_one_stays() {
        let mut s = loaded();
        switch(&mut s, 1);
        open_naming(&mut s, Naming::Rename);
        assert_eq!(s.home.layout_name.text, "Raids");
        s.home.layout_name = TextEdit::new("Raid night");
        submit_name(&mut s, Naming::Rename);
        assert_eq!(saved(&s)["layouts"][1]["name"], "Raid night");
        delete(&mut s);
        assert_eq!(s.home.layouts.list().len(), 1);
        assert_eq!(s.home.layouts.current().name, "Default");
        assert_eq!(saved(&s)["active"], 0);
        let before = s.settings.queued.clone();
        delete(&mut s);
        assert_eq!(s.home.layouts.list().len(), 1, "the last layout stays");
        assert_eq!(s.settings.queued, before, "nothing more to save");
    }
}
