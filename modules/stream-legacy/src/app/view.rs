//! The window: starting the service and owner sign-in, then the shell — a sidebar of pages the session may use,
//! and the selected page.

use crate::StreamState;
use ghost_kernel::Shell;
use rune::{Anim, Cursor, Cx, Drag, El, Phase, ScrollSpec, col, row, spacer, text};
use rune_kit::shell::{Sidebar, SidebarRow, SidebarSection, SplitView};
use rune_kit::{Button, Kit, Spinner};

use super::pages::chat::DockWidth;
use super::pages::{
    ante, calls, chat, giveaways, home, hunts, imports, members, picker, reports, wallet, widgets,
    workspaces,
};
use super::state::{Command, Connection, Page, State};
use super::{account, build, onboarding, settings, theme, ui};

const WIDTH: f32 = 560.0;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let _ = cx.system_dark();
    // Chat's emote previews stay still under reduced motion; the chat panel is built without the context.
    s.chat.emotes.reduced_motion.set(cx.is_reduced_motion());
    let k = theme::kit().clone();
    let mut layer = Vec::new();
    let body = match &s.connection {
        None | Some(Connection::Connecting) => centered(&k, starting(&k)),
        Some(Connection::Failed { message }) => centered(&k, failed(&k, message)),
        Some(Connection::Connected { .. }) if s.onboarding.is_some() => onboarding::view(s, &k),
        // The service answered but could not report its sign-in: say why instead of waiting forever.
        Some(Connection::Connected { .. }) if s.sign_in.is_none() && s.notice.is_some() => {
            centered(
                &k,
                sign_in_unavailable(&k, s.notice.as_deref().unwrap_or_default()),
            )
        }
        Some(Connection::Connected { .. }) if !s.signed_in() => centered(&k, starting(&k)),
        Some(Connection::Connected { .. }) => shell(s, cx, &k, &mut layer),
    };
    // Hover feedback is instant everywhere (as Hex does); motion is kept for meaningful changes.
    rune_kit::root(
        body.hover_motion_within(Anim::INSTANT, Anim::INSTANT),
        layer,
    )
}

fn centered(k: &Kit, content: El) -> El {
    col()
        .w_full()
        .h_full()
        .fill(k.c.page)
        .padding(24.0)
        .items_start()
        .child(col().w(WIDTH).gap(16.0).child(content))
}

fn starting(k: &Kit) -> El {
    col()
        .gap(12.0)
        .child(ui::heading(k, "Starting ghost-stream…"))
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(Spinner::new().build(k))
                .child(ui::paragraph(
                    k,
                    "Connecting to this device's ghost-stream service, or starting it.",
                )),
        )
}

fn sign_in_unavailable(k: &Kit, message: &str) -> El {
    col()
        .gap(12.0)
        .items_start()
        .child(ui::heading(k, "ghost-stream cannot sign you in yet"))
        .child(ui::error_text(k, "sign-in-unavailable", message))
        .child(
            Button::new("Try again")
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.notice = None;
                    s.send(Command::Reconnect, None)
                })
                .build(k)
                .key("retry"),
        )
}

fn failed(k: &Kit, message: &str) -> El {
    col()
        .gap(12.0)
        .items_start()
        .child(ui::heading(k, "ghost-stream could not reach its service"))
        .child(ui::error_text(k, "failure", message))
        .child(
            Button::new("Try again")
                .on_press(|s: &mut Shell| {
                    let s = s.stream_mut();
                    s.send(Command::Reconnect, None)
                })
                .build(k)
                .key("retry"),
        )
}

/// The sidebar: the pages this session may use, grouped, then the account button at its foot. The account button says
/// who is signed in and where (this device, hosting or not, or a joined workspace); its menu holds Settings and the
/// workspace switcher, so neither needs a header or section of its own.
fn sidebar(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut bar = Sidebar::new().label("ghost-stream");
    for group in ["Stream", "Tools", "Ledger", "Crew"] {
        let pages: Vec<Page> = Page::ALL
            .into_iter()
            .filter(|page| page.group() == Some(group) && s.available(*page))
            .collect();
        if pages.is_empty() {
            continue;
        }
        let mut section = SidebarSection::new(group);
        for target in pages {
            section = section.row(
                SidebarRow::new(target.label())
                    .icon(target.icon())
                    .selected(s.page == target)
                    .on_select(move |s: &mut Shell, tx| {
                        let s = s.stream_mut();
                        // Pages swap at once rather than animating between each other.
                        tx.settle();
                        s.open(target)
                    })
                    .build(k)
                    .key(target.key()),
            );
        }
        bar = bar.section(section);
    }
    bar.footer(account::button(s, k, layer)).build(k)
}

/// The strip under the page: the build in its right corner, faint (`v0.1.0`, or `Dev build` while developing).
fn status_bar(k: &Kit) -> El {
    let development = build::development();
    row()
        .key("status-bar")
        .w_full()
        .h(22.0)
        .px(12.0)
        .center_y()
        .child(spacer())
        .child(
            text(build::label(development, build::VERSION))
                .key("build-label")
                .font(k.ty.small)
                .color(k.c.text_faint)
                .help(build::describe(development, build::VERSION)),
        )
}

/// The chat docked at the window's right edge, beside whichever page is open. Dragging its left edge resizes it at
/// once, within `DockWidth`'s range; Escape puts the width back.
fn chat_dock(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let handle = row()
        .key("chat-dock-resize")
        .w(5.0)
        .h_full()
        .justify_end()
        .cursor(Cursor::ResizeColumn)
        .hover(k.alpha(theme::rose().iris, 0.3))
        .label("Resize chat")
        .help(format!(
            "{} pt · drag to resize",
            s.chat.dock_width.points()
        ))
        .on_drag(|s: &mut Shell, drag: &mut Drag, _| {
            let s = s.stream_mut();
            match drag.phase {
                Phase::Down => drag.data = s.chat.dock_width.points(),
                Phase::Move => s.chat.dock_width = DockWidth::new(drag.data - drag.dx),
                Phase::Up if drag.cancelled() => s.chat.dock_width = DockWidth::new(drag.data),
                Phase::Up => {}
            }
        })
        .child(row().w(1.0).h_full().fill(k.c.border_weak));
    row()
        .key("chat-dock")
        .h_full()
        .min_h(0.0)
        .child(handle)
        .child(
            col()
                .key("chat-dock-body")
                .w(s.chat.dock_width.points())
                .h_full()
                .min_h(0.0)
                .fill(k.c.layer_01)
                .child(chat::panel(s, k, layer, true)),
        )
}

fn shell(s: &State, cx: &mut Cx<State>, k: &Kit, layer: &mut Vec<El>) -> El {
    let main = if s.page == Page::Chat {
        // Chat fills the window as a page; it scrolls its own messages.
        col()
            .key("page")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .pt(20.0)
                    .px(20.0)
                    .gap(16.0)
                    .child(ui::page_header(
                        k,
                        s.page.icon(),
                        s.page.label(),
                        s.page.description(),
                    ))
                    .child(
                        col()
                            .w_full()
                            .grow(1.0)
                            .min_h(0.0)
                            .radius(k.radius.lg)
                            .fill(k.c.layer_01)
                            .border(1.0, k.c.border_weak)
                            .child(chat::panel(s, k, layer, false)),
                    ),
            )
            .child(status_bar(k))
    } else {
        let page = match s.page {
            Page::Home => home::view(s, k, layer),
            Page::Chat => col(),
            Page::Reports => reports::view(s, k, layer),
            Page::Imports => imports::view(s, k),
            Page::Wallet => wallet::view(s, k, layer),
            Page::Giveaways => giveaways::view(s, k),
            Page::Calls => calls::view(s, k, cx.is_reduced_motion()),
            Page::Hunts => hunts::view(s, k, layer),
            Page::Picker => picker::view(s, k, cx.is_reduced_motion()),
            Page::Ante => ante::view(s, k, layer),
            Page::Widgets => widgets::view(s, k),
            Page::Members => members::view(s, k),
            Page::Workspaces => workspaces::view(s, k),
        };
        // Home uses the whole window; other pages keep a readable width, centred rather than left-aligned.
        let width = if s.page == Page::Home { 2400.0 } else { 1280.0 };
        let mut content = col().w_full().max_w(width).gap(20.0);
        // On this device's Home the stream hero is the header.
        if s.page != Page::Home || workspaces::current(s).is_some() {
            content = content.child(ui::page_header(
                k,
                s.page.icon(),
                s.page.label(),
                s.page.description(),
            ));
        }
        let mut content = content.child(page);
        if let Some(notice) = &s.notice {
            content = content.child(ui::error_text(k, "notice", notice));
        }
        let scroller = col()
            .key("page")
            .grow(1.0)
            .h_full()
            .min_h(0.0)
            // Home's Chat panel stays within the window's height.
            .on_layout(|s: &mut Shell, [_, _, _, height]| {
                let s = s.stream_mut();
                if s.home
                    .viewport
                    .is_none_or(|known| (known - height).abs() > 1.0)
                {
                    s.home.viewport = Some(height);
                }
            })
            .pt(28.0)
            .px(28.0)
            .pb(8.0)
            .items_center()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(content);
        // The build sits under the page only, clear of the docked chat's composer.
        let page = col()
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .min_h(0.0)
            .child(scroller)
            .child(status_bar(k));
        if s.chat.docked {
            row()
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(page)
                .child(chat_dock(s, k, layer))
        } else {
            row().w_full().h_full().min_h(0.0).child(page)
        }
    };
    chat::modals(s, k, layer);
    settings::view(s, k, layer);
    account::dialog(s, k, layer);
    let bar = sidebar(s, k, layer);
    SplitView::new(main)
        .sidebar(
            &s.sidebar,
            |s: &mut Shell| {
                let s = s.stream_mut();
                &mut s.sidebar
            },
            bar,
        )
        .titlebar_inset(cx.titlebar_inset())
        .build(k)
}

#[cfg(test)]
mod tests {
    use super::super::account::Account;
    use super::super::scenes::SCENES;
    use super::super::state::{Command, Page, Pending, State, Target};
    use super::view;
    use crate::StreamState;
    use ghost_kernel::Shell;

    const SIGN_OUT: &str =
        include_str!("../../../../crates/stream-contract/tests/fixtures/sign-out.json");
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    fn scene(name: &str) -> Runtime<Shell> {
        let mut state = State::default();
        let (_, setup) = SCENES
            .iter()
            .find(|(scene, _)| *scene == name)
            .expect("scene");
        setup(&mut state);
        let mut rt = Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(view),
            (900.0, 700.0),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        rt
    }

    fn press(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// The menu item labelled `label`, if shown.
    fn item(rt: &Runtime<Shell>, label: &str) -> Option<(f32, f32)> {
        rt.elements()
            .into_iter()
            .find(|element| {
                element.role.starts_with("menuitem")
                    && !element.exiting
                    && element.label.as_deref() == Some(label)
            })
            .map(|element| {
                let [x, y, w, h] = element.rect;
                (x + w / 2.0, y + h / 2.0)
            })
    }

    fn press_item(rt: &mut Runtime<Shell>, label: &str) {
        let (x, y) = item(rt, label).unwrap_or_else(|| panic!("no menu item {label}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn text_of(rt: &Runtime<Shell>, key: &str) -> String {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .and_then(|element| element.text)
            .unwrap_or_default()
    }

    #[test]
    fn every_scene_renders() {
        for (name, _) in SCENES {
            let rt = scene(name);
            assert!(rt.find("heading").is_some(), "{name} has no heading");
        }
    }

    #[test]
    fn signing_in_asks_the_service_once_and_shows_the_twitch_code() {
        let mut rt = scene("sign-in");
        press(&mut rt, "sign-in");
        assert_eq!(rt.state.stream().commands.sent, vec![Command::StartSignIn]);
        assert_eq!(rt.state.stream().pending, Some(Pending::SignIn));

        let mut rt = scene("waiting");
        assert_eq!(text_of(&rt, "user-code"), "ABCDEFGH");
        press(&mut rt, "open-twitch");
        assert_eq!(
            rt.take_url_requests(),
            vec!["https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH".to_string()]
        );
    }

    #[test]
    fn home_shows_the_stream_and_opens_twitch_chat_in_the_browser() {
        let mut rt = scene("home");
        assert_eq!(text_of(&rt, "stream-title"), "Saturday bonus hunt");
        press(&mut rt, "open-chat");
        assert_eq!(
            rt.take_url_requests(),
            vec!["https://www.twitch.tv/popout/sampleviewer/chat?popout=".to_string()]
        );
        press(&mut rt, "refresh-overview");
        let Some(Command::Call(call)) = rt.state.stream().commands.sent.last() else {
            panic!("no call")
        };
        assert_eq!(call.path, "/api/overview/1001");
        // Read with this person's own sign-in, on their own service, even inside a joined workspace.
        assert!(call.purpose.local());
    }

    #[test]
    fn chat_reveals_a_messages_actions_on_click_and_docks_beside_pages() {
        let mut rt = scene("chat");
        assert!(rt.find("chat-panel").is_some());
        let before = rt.elements().len();
        let (x, y) = rt.find("chat-row-b").expect("a message");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.stream().chat.main.picked.is_some(),
            "clicking a message picks it"
        );
        assert!(rt.elements().len() > before, "its actions appear");
        press(&mut rt, "chat-pin");
        assert!(rt.state.stream().chat.docked);
        press(&mut rt, "nav-home");
        assert!(
            rt.find("chat-dock").is_some(),
            "chat stays beside other pages"
        );
    }

    fn width_of(rt: &Runtime<Shell>, key: &str) -> f32 {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .map(|element| element.rect[2])
            .unwrap_or_default()
    }

    #[test]
    fn dragging_the_docks_edge_resizes_it_within_its_range_and_escape_restores_it() {
        let mut rt = scene("docked");
        assert_eq!(width_of(&rt, "chat-dock-body"), 360.0);
        let (x, y) = rt.find("chat-dock-resize").expect("handle");
        rt.pointer_down(x, y);
        rt.pointer_move(x - 80.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().chat.dock_width.points(), 440.0);
        assert_eq!(width_of(&rt, "chat-dock-body"), 440.0, "resizes at once");
        // Far past either end, the width holds at the range's edge.
        rt.pointer_move(x - 900.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().chat.dock_width.points(), 560.0);
        rt.pointer_move(x + 900.0, y);
        rt.pointer_up(x + 900.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().chat.dock_width.points(), 300.0);
        // The width stays for the session, across pages.
        press(&mut rt, "nav-giveaways");
        assert_eq!(width_of(&rt, "chat-dock-body"), 300.0);

        // Escape during a drag puts the width back.
        let (x, y) = rt.find("chat-dock-resize").expect("handle");
        rt.pointer_down(x, y);
        rt.pointer_move(x - 100.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().chat.dock_width.points(), 400.0);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x - 100.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().chat.dock_width.points(), 300.0);
    }

    #[test]
    fn a_sign_in_the_service_cannot_report_shows_why_instead_of_loading() {
        let mut state = State::default();
        state.connection = Some(crate::app::state::Connection::Connected {
            origin: "http://127.0.0.1:3090".into(),
        });
        state.notice = Some("Twitch sign-in is not configured for this service.".into());
        let mut rt = Runtime::new(
            crate::testing::shell(state),
            crate::testing::shelled!(view),
            (900.0, 700.0),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert!(rt.find("sign-in-unavailable").is_some());
        press(&mut rt, "retry");
        assert!(rt.state.stream().notice.is_none());
        assert!(
            rt.state
                .stream()
                .commands
                .sent
                .contains(&Command::Reconnect)
        );
    }

    #[test]
    fn hosting_controls_and_quit_send_their_commands() {
        let mut rt = scene("home");
        // Workspace first, so its hosting control is on screen in the small test window.
        rt.update(|s, _| {
            let s = s.stream_mut();
            s.home.layouts.current_mut().slots = vec![crate::app::pages::home_dashboard::Slot {
                panel: crate::app::pages::home_dashboard::PanelId::Workspace,
                column: crate::app::pages::home_dashboard::Column::Main,
                visible: true,
            }]
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "hosting-status"), "Off");
        assert!(text_of(&rt, "hunt").starts_with("Saturday collection"));
        // Hosting was never accepted here: the first start shows what it exposes, in Settings.
        press(&mut rt, "start-hosting");
        assert!(rt.state.stream().settings.open);
        assert_eq!(
            rt.state.stream().settings.section,
            crate::app::settings::Section::Hosting
        );
        assert!(
            !rt.state
                .stream()
                .commands
                .sent
                .contains(&Command::StartHosting)
        );

        let mut rt = scene("hosting");
        rt.update(|s, _| {
            let s = s.stream_mut();
            s.home.layouts.current_mut().slots = vec![crate::app::pages::home_dashboard::Slot {
                panel: crate::app::pages::home_dashboard::PanelId::Workspace,
                column: crate::app::pages::home_dashboard::Column::Main,
                visible: true,
            }]
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "hosting-status"), "Online");
        press(&mut rt, "stop-hosting");
        press(&mut rt, "account");
        press_item(&mut rt, "Quit ghost-stream");
        assert_eq!(
            rt.state.stream().commands.sent,
            vec![Command::StopHosting, Command::Quit]
        );
    }

    #[test]
    fn the_sidebar_opens_the_giveaways_page() {
        let mut rt = scene("home");
        press(&mut rt, "nav-giveaways");
        assert_eq!(rt.state.stream().page, Page::Giveaways);
        assert!(rt.find("giveaway-setup").is_some());
        assert!(rt.find("giveaway-entries").is_some());
    }

    #[test]
    fn the_sidebar_opens_the_catalogue_tools_and_loads_them() {
        let mut rt = scene("home");
        press(&mut rt, "nav-picker");
        assert_eq!(rt.state.stream().page, Page::Picker);
        assert!(rt.find("picker-board").is_some());
        assert!(rt.state.stream().commands.sent.iter().any(
            |command| matches!(command, Command::Call(call) if call.path == "/api/game-picker")
        ));
        press(&mut rt, "nav-ante");
        assert_eq!(rt.state.stream().page, Page::Ante);
        assert!(
            rt.state
                .stream()
                .commands
                .sent
                .iter()
                .any(|command| matches!(
                    command,
                    Command::Call(call) if call.path.starts_with("/api/ante-prices/view?")
                ))
        );
    }

    #[test]
    fn spinning_from_the_picker_asks_the_service_and_a_game_title_opens_rainbet() {
        let mut rt = scene("picker");
        press(&mut rt, "picker-spin");
        assert!(rt.state.stream().commands.sent.iter().any(
            |command| matches!(command, Command::Call(call) if call.path == "/api/game-picker/spin")
        ));
        assert_eq!(text_of(&rt, "picker-status"), "Preparing");

        let mut rt = scene("ante");
        press(&mut rt, "ante-game-studio-one-golden-reels");
        assert_eq!(
            rt.take_url_requests(),
            vec!["https://rainbet.com/casino/slots/studio-one-golden-reels".to_string()]
        );
    }

    fn press_key(rt: &mut Runtime<Shell>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn the_account_menu_opens_settings_and_escape_or_close_dismisses_it() {
        let mut rt = scene("home");
        assert!(rt.find("settings-dialog").is_none());
        press(&mut rt, "account");
        press_item(&mut rt, "Settings");
        assert_eq!(
            rt.state.stream().account,
            Account::Closed,
            "the menu closes"
        );
        assert!(rt.state.stream().settings.open);
        assert!(rt.find("settings-dialog").is_some());
        press_key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.stream().settings.open, "Escape closes it");
        press(&mut rt, "account");
        press_item(&mut rt, "Settings");
        press(&mut rt, "close");
        assert!(
            !rt.state.stream().settings.open,
            "the Close button closes it"
        );
    }

    #[test]
    fn the_account_button_shows_the_owner_and_its_menu_switches_workspaces_and_opens_the_channel() {
        let mut rt = scene("account-menu");
        assert_eq!(text_of(&rt, "account-login"), "sampleviewer");
        assert_eq!(text_of(&rt, "account-status"), "This device · hosting");
        for label in [
            "Settings",
            "Open my channel on Twitch",
            "This device",
            "@crewhost",
            "Join a workspace…",
            "Log out…",
            "Quit ghost-stream",
        ] {
            assert!(item(&rt, label).is_some(), "{label} is listed");
        }
        press_item(&mut rt, "Open my channel on Twitch");
        assert_eq!(
            rt.take_url_requests(),
            vec!["https://www.twitch.tv/sampleviewer".to_string()]
        );
        assert_eq!(rt.state.stream().account, Account::Closed);

        press(&mut rt, "account");
        press_item(&mut rt, "@crewhost");
        assert_eq!(
            rt.state.stream().target,
            Target::Remote("5b0c6f1e-2a7d-4c3b-9e8f-1a2b3c4d5e6f".into())
        );
        assert!(matches!(
            rt.state.stream().commands.sent.last(),
            Some(Command::Switch(Target::Remote(_)))
        ));
        assert_eq!(text_of(&rt, "account-status"), "In @crewhost's workspace");

        press(&mut rt, "account");
        press_item(&mut rt, "Join a workspace…");
        assert_eq!(rt.state.stream().page, Page::Workspaces);
    }

    #[test]
    fn the_account_menu_is_reached_and_closed_from_the_keyboard() {
        let mut rt = scene("home");
        // Tab moves to the account button at the sidebar's foot.
        for _ in 0..12 {
            let focused = rt
                .elements()
                .into_iter()
                .any(|element| element.key.as_deref() == Some("account") && element.focused);
            if focused {
                break;
            }
            press_key(&mut rt, Key::Tab, Mods::default());
        }
        press_key(&mut rt, Key::Text(" ".into()), Mods::default());
        assert_eq!(rt.state.stream().account, Account::Menu, "Space opens it");
        assert!(item(&rt, "Log out…").is_some());
        press_key(&mut rt, Key::Escape, Mods::default());
        assert_eq!(
            rt.state.stream().account,
            Account::Closed,
            "Escape closes it"
        );
    }

    #[test]
    fn logging_out_asks_first_then_asks_the_service_and_shows_the_sign_in_again() {
        let mut rt = scene("home");
        press(&mut rt, "account");
        press_item(&mut rt, "Log out…");
        assert_eq!(rt.state.stream().account, Account::ConfirmLogOut);
        assert!(rt.find("log-out-dialog").is_some());
        assert!(
            rt.state.stream().commands.sent.is_empty(),
            "nothing is sent before confirming"
        );
        press(&mut rt, "log-out-cancel");
        assert_eq!(rt.state.stream().account, Account::Closed);
        assert!(rt.state.stream().commands.sent.is_empty());

        press(&mut rt, "account");
        press_item(&mut rt, "Log out…");
        press(&mut rt, "log-out-confirm");
        assert_eq!(rt.state.stream().commands.sent, vec![Command::SignOut]);
        assert_eq!(rt.state.stream().pending, Some(Pending::SigningOut));
        assert!(rt.find("log-out-dialog").is_some(), "it stays up, busy");

        // The service's answer (the fixture), with a revocation Twitch did not confirm.
        let result: stream_contract::HostSignOut = serde_json::from_str(SIGN_OUT).expect("fixture");
        rt.update(|s, _| {
            let s = s.stream_mut();
            crate::app::account::signed_out(s, result)
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("log-out-dialog").is_none());
        assert!(!rt.state.stream().signed_in());
        assert!(rt.find("onboarding").is_some(), "the sign-in screen shows");
        assert!(rt.find("sign-in").is_some());
        assert!(
            rt.state
                .stream()
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("did not confirm revoking")),
            "the unconfirmed revocation is said"
        );
    }

    #[test]
    fn logging_out_inside_a_joined_workspace_returns_to_this_device() {
        let mut rt = scene("account-menu");
        rt.update(|s, _| {
            s.stream_mut().switch(Target::Remote(
                "5b0c6f1e-2a7d-4c3b-9e8f-1a2b3c4d5e6f".into(),
            ))
        });
        let result: stream_contract::HostSignOut = serde_json::from_str(SIGN_OUT).expect("fixture");
        rt.update(|s, _| {
            let s = s.stream_mut();
            crate::app::account::signed_out(s, result)
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.stream().target, Target::Local);
        assert_eq!(
            rt.state.stream().commands.sent.last(),
            Some(&Command::Switch(Target::Local))
        );
        assert!(rt.find("onboarding").is_some());
    }

    #[test]
    fn the_build_label_sits_in_the_corner() {
        let rt = scene("home");
        assert_eq!(
            text_of(&rt, "build-label"),
            crate::app::build::label(cfg!(debug_assertions), env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn ctrl_p_opens_and_closes_settings() {
        let mut rt = scene("home");
        rt.on_key = Some(|s, event, tx| crate::app::settings::on_key(s.stream_mut(), event, tx));
        let mods = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        press_key(&mut rt, Key::Command(','), mods);
        assert!(
            !rt.state.stream().settings.open,
            "Ctrl+, no longer opens it"
        );
        press_key(&mut rt, Key::Command('p'), mods);
        assert!(rt.state.stream().settings.open);
        assert!(rt.find("settings-dialog").is_some());
        press_key(&mut rt, Key::Command('p'), mods);
        assert!(!rt.state.stream().settings.open);
    }

    #[test]
    fn ctrl_k_opens_the_channel_switcher_and_enter_shows_the_highlighted_channel() {
        let mut rt = scene("chat");
        rt.on_key = Some(|s, event, tx| crate::app::settings::shortcuts(s.stream_mut(), event, tx));
        let ctrl = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        press_key(&mut rt, Key::Command('k'), ctrl);
        assert!(rt.find("chat-channels-search").is_some());
        assert!(rt.find("chat-switch-4004").is_some());
        press_key(&mut rt, Key::Down, Mods::default());
        press_key(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.stream().chat.selected.as_deref(), Some("4004"));
        // Typing filters, and the highlight starts over at the first match.
        press_key(&mut rt, Key::Command('k'), ctrl);
        press_key(&mut rt, Key::Text("sample".into()), Mods::default());
        assert!(rt.find("chat-switch-4004").is_none());
        press_key(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.stream().chat.selected.as_deref(), Some("1001"));
        assert!(
            rt.find("chat-channels-search").is_none(),
            "picking closes it"
        );
        // From another page it brings chat up first.
        rt.state.stream_mut().open(Page::Home);
        press_key(&mut rt, Key::Command('k'), ctrl);
        assert_eq!(rt.state.stream().page, Page::Chat);
        assert!(rt.find("chat-channels-search").is_some());
        press_key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.find("chat-channels-search").is_none());
    }

    #[test]
    fn tools_turned_off_leave_the_sidebar_and_cannot_be_opened() {
        let mut rt = scene("settings");
        // The scene's owner turned off game calls, hunts, the game picker and ante prices.
        assert!(rt.find("nav-calls").is_none());
        assert!(
            rt.find("settings-tool-calls").is_some(),
            "game calls has a switch"
        );
        assert!(rt.find("nav-hunts").is_none());
        assert!(rt.find("nav-picker").is_none());
        assert!(rt.find("nav-reports").is_some());
        assert!(rt.find("nav-giveaways").is_some(), "stream tools stay");
        rt.state.stream_mut().open(Page::Hunts);
        assert_eq!(rt.state.stream().page, Page::Home);

        press(&mut rt, "settings-tool-reports");
        let Some(Command::Call(call)) = rt.state.stream().commands.sent.last() else {
            panic!("no save")
        };
        assert_eq!(call.path, "/api/host/preferences");
        assert_eq!(
            call.body,
            Some(
                serde_json::json!({ "expectedRevision": 3, "enabledTools": ["imports", "account"] })
            )
        );
        assert!(rt.find("nav-reports").is_none(), "hidden at once");

        press(&mut rt, "settings-tool-hunts");
        assert!(
            rt.find("nav-hunts").is_none(),
            "switches wait for the save in progress"
        );
    }

    #[test]
    fn game_calls_turned_off_leaves_the_home_workspace_panel() {
        let mut rt = scene("home");
        assert!(rt.find("open-calls").is_some(), "shown while on");
        rt.update(|s, _| { let s = s.stream_mut();
            crate::app::settings::receive(
                s,
                crate::app::settings::Purpose::Load,
                Ok(serde_json::json!({
                    "revision": 1, "enabledTools": ["hunts"],
                    "homeLayouts": { "active": 0, "layouts": [{ "name": "Default", "split": 0.72, "panels": [] }] },
                    "quickActions": [], "recentEmotes": []
                })),
            );
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("open-calls").is_none());
        assert!(rt.find("nav-calls").is_none());
        rt.state.stream_mut().open(Page::Calls);
        assert_eq!(rt.state.stream().page, Page::Home, "cannot be opened");
    }

    #[test]
    fn a_joined_workspace_shows_the_hosts_tools_whatever_this_install_prefers() {
        let mut rt = scene("settings");
        rt.update(|s, _| {
            let s = s.stream_mut();
            s.target = crate::app::state::Target::Remote("workspace".into())
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("nav-hunts").is_some());
        rt.state.stream_mut().open(Page::Hunts);
        assert_eq!(rt.state.stream().page, Page::Hunts);
    }

    #[test]
    fn settings_switches_panes_and_signs_in_again_from_the_account_pane() {
        let mut rt = scene("settings");
        press(&mut rt, "settings-hosting-section");
        assert_eq!(text_of(&rt, "settings-pane-title"), "Hosting");
        press(&mut rt, "settings-hosting");
        assert_eq!(
            rt.state.stream().commands.sent.last(),
            Some(&Command::StartHosting)
        );
        press(&mut rt, "settings-account");
        press(&mut rt, "settings-renew");
        assert_eq!(
            rt.state.stream().commands.sent.last(),
            Some(&Command::StartSignIn)
        );
        assert_eq!(rt.state.stream().pending, Some(Pending::SignIn));

        let mut rt = scene("settings-account");
        assert_eq!(text_of(&rt, "settings-user-code"), "ABCDEFGH");
        press(&mut rt, "settings-open-twitch");
        assert_eq!(rt.take_url_requests().len(), 1);
    }

    #[test]
    fn the_first_run_asks_about_gambling_and_saves_the_answer() {
        let mut rt = scene("onboarding-gambling");
        press(&mut rt, "onboarding-gambling");
        let Some(Command::Call(call)) = rt.state.stream().commands.sent.last() else {
            panic!("no save")
        };
        assert_eq!(
            call.body,
            Some(serde_json::json!({ "expectedRevision": 0, "enabledTools": [] }))
        );
        press(&mut rt, "onboarding-continue");
        assert_eq!(
            rt.state.stream().onboarding.map(|o| o.step),
            Some(crate::app::onboarding::Step::Ready),
            "no history step without gambling tools"
        );
    }

    #[test]
    fn a_failed_start_offers_a_retry() {
        let mut rt = scene("failed");
        assert!(text_of(&rt, "failure").contains("service.log"));
        press(&mut rt, "retry");
        assert_eq!(rt.state.stream().commands.sent, vec![Command::Reconnect]);
    }
}
