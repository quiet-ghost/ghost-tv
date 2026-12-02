//! The top bar's account button and menu: a round avatar that opens a menu with the account on
//! screen, Settings, Theme and Appearance, each service's account with its sign-in or sign-out,
//! Connect accounts… and signing out of everything.
//!
//! The services are the kernel's account providers (`ghost_kernel::AccountProvider`); another
//! service plugs in there, not here. rune-kit's `Menu` does the behaviour; while it's open,
//! `Overlay::AccountMenu` keeps the app's shortcuts off (`app::on_key`).

use crate::app::{AccountSubmenu, App, Overlay};
use crate::settings::Appearance;
use crate::shell::AppState;
use ghost_kernel::{AccountProvider, AccountStatus, Profile, Shell};
use ghost_ui::icons;
use ghost_ui::theme::{self, Ink};
use rune::{Cx, El, el, row};
use rune_kit::{IconButton, IconButtonVariant, Kit, Menu, MenuEntry, MenuItem, Placement};

const TRIGGER: f32 = 32.0;
pub use ghost_ui::account::{HEAD_AVATAR, MENU_W};
const ROW_AVATAR: f32 = 22.0;
/// The Theme submenu's picks besides the current theme; "All themes…" opens the rest.
const THEMES: [&str; 6] = [theme::INITIAL, theme::DEFAULT, "tokyonight", "catppuccin", "nord", "gruvbox"];
const SETTINGS_KEYS: &str = if cfg!(target_os = "macos") { "⌘P" } else { "Ctrl+P" };

/// One service's account in the menu: its provider and where it stands now.
pub struct AccountMenuEntry {
    pub provider: AccountProvider,
    pub status: AccountStatus,
}

impl AccountMenuEntry {
    pub fn profile(&self) -> Option<&Profile> {
        match &self.status {
            AccountStatus::SignedIn(profile) => Some(profile),
            _ => None,
        }
    }

    fn id(&self) -> &'static str {
        self.provider.id
    }
}

/// The accounts the menu lists, in the providers' order.
pub fn entries(s: &Shell) -> Vec<AccountMenuEntry> {
    s.kernel.accounts().iter().map(|p| AccountMenuEntry { provider: *p, status: (p.status)(s) }).collect()
}

/// The top bar's right end after Queue and Refresh: the avatar and its menu once an account is
/// signed in, else the mode's sign-in button (or its progress) by a settings button.
pub fn top_bar(sh: &Shell, k: &'static Kit, cx: &mut Cx<Shell>, layer: &mut Vec<El>) -> El {
    let entries = entries(sh);
    let mode = sh.app().settings.mode.id();
    let current = entries.iter().find(|e| e.provider.mode == mode);
    // Signing in to the mode on screen keeps its button (Cancel sign-in, Signing in…) in view.
    let busy_here = current.is_some_and(|e| matches!(e.status, AccountStatus::Busy { .. }));
    let head = current.filter(|e| e.profile().is_some()).or_else(|| entries.iter().find(|e| e.profile().is_some()));
    if let Some(head) = head.filter(|_| !busy_here) {
        return menu(sh.app(), &entries, head, k, layer);
    }
    let sign_in = current.map_or_else(el, |e| (e.provider.button)(sh, cx));
    // Settings stays a click away without an account menu to hold it.
    row().gap(6.0).items_center().child(
        IconButton::new(&icons::SETTINGS)
            .variant(IconButtonVariant::Neutral)
            .label(format!("Settings ({SETTINGS_KEYS})"))
            .on_press(open_settings)
            .build(k)
            .key("settings-button"),
    )
    .child(sign_in)
}

fn submenu(s: &App) -> Option<AccountSubmenu> {
    match s.overlay {
        Overlay::AccountMenu(sub) => Some(sub),
        _ => None,
    }
}

/// Opens or closes one submenu, while the menu is open (the menu closes them as it closes).
fn set_submenu(s: &mut App, which: AccountSubmenu, open: bool) {
    if let Overlay::AccountMenu(sub) = &mut s.overlay {
        if open {
            *sub = which;
        } else if *sub == which {
            *sub = AccountSubmenu::None;
        }
    }
}

/// Closes the menu, then does what the picked row says.
fn pick(f: impl Fn(&mut Shell) + 'static) -> impl Fn(&mut Shell) + 'static {
    move |s: &mut Shell| {
        s.app_mut().overlay = Overlay::None;
        f(s);
    }
}

fn menu(s: &App, entries: &[AccountMenuEntry], head: &AccountMenuEntry, k: &'static Kit, layer: &mut Vec<El>) -> El {
    let sub = submenu(s);
    let tint = Ink::of(k);
    let profile = head.profile().cloned().unwrap_or_else(|| Profile { name: String::new(), secondary: String::new(), avatar: None });
    let trigger = el()
        .key("account-avatar")
        .size(TRIGGER + 4.0, TRIGGER + 4.0)
        .radius((TRIGGER + 4.0) / 2.0)
        .padding(2.0)
        .role("button")
        .label(format!("Account: {}", profile.name))
        .help("Account")
        .focusable(true)
        .cursor(rune::Cursor::Pointer)
        .fill(if sub.is_some() { tint.selected } else { rune::Color::TRANSPARENT })
        .hover(k.c.surface_hover)
        .on_press(|s: &mut Shell| {
            let s = s.app_mut();
            s.overlay = if matches!(s.overlay, Overlay::AccountMenu(_)) { Overlay::None } else { Overlay::AccountMenu(AccountSubmenu::None) };
        })
        .child(avatar(s, &profile, TRIGGER, k));
    let mut menu = Menu::new("account")
        .label("Account")
        .placement(Placement::BottomEnd)
        .min_width(MENU_W)
        .surface_fill(k.c.surface_raised)
        .trigger(trigger)
        .item(ghost_ui::account::head(&profile.name, &profile.secondary, avatar(s, &profile, HEAD_AVATAR, k), k))
        .separator()
        .item(MenuItem::new("Settings").key("account-settings").icon(&icons::SETTINGS).shortcut(SETTINGS_KEYS).on_select(pick(open_settings)))
        .item(themes(s, sub == Some(AccountSubmenu::Theme)))
        .item(appearance(s, sub == Some(AccountSubmenu::Appearance)))
        .separator();
    for e in entries {
        if let Some(p) = e.profile()
            && e.provider.mode != head.provider.mode
        {
            // Another service's account: its row switches to that service.
            let mode = e.provider.mode;
            menu = menu.item(
                MenuItem::new(p.name.clone())
                    .key(format!("account-{}", e.id()))
                    .lead(avatar(s, p, ROW_AVATAR, k))
                    .description(e.provider.label)
                    .on_select(pick(move |s: &mut Shell| s.host().set_mode(mode))),
            );
        }
        menu = menu.item(action(e));
    }
    menu = menu.item(MenuItem::new("Connect accounts\u{2026}").key("account-connect").icon(&icons::USER).on_select(pick(|s: &mut Shell| { let s = s.app_mut(); s.open_connect(None) })));
    if entries.iter().filter(|e| e.profile().is_some()).count() > 1 {
        menu = menu
            .separator()
            .item(MenuItem::new("Sign out of all accounts").key("account-sign-out-all").icon(&icons::SIGN_OUT).on_select(pick(sign_out_all)));
    }
    let open = sub.is_some();
    // The checks by the current theme and appearance, and the lit row, take the accent.
    menu.open(open).on_close(|s: &mut Shell| { let s = s.app_mut(); s.overlay = Overlay::None }).build(theme::accented(k), layer)
}

/// Signs out of every service signed in.
fn sign_out_all(s: &mut Shell) {
    for e in entries(s) {
        if matches!(e.status, AccountStatus::SignedIn(_)) {
            (e.provider.sign_out)(s);
        }
    }
}

/// A service's sign-in, sign-out or sign-in progress.
fn action(e: &AccountMenuEntry) -> MenuItem {
    let p = e.provider;
    let service = p.label;
    let key = format!("account-{}-action", e.id());
    match &e.status {
        AccountStatus::SignedIn(_) => MenuItem::new(format!("Sign out of {service}")).key(key).icon(&icons::SIGN_OUT).on_select(pick(p.sign_out)),
        AccountStatus::SignedOut => MenuItem::new(format!("Sign in to {service}")).key(key).icon(&icons::USER).on_select(pick(p.sign_in)),
        AccountStatus::Busy { cancellable: true } => MenuItem::new(format!("Cancel {service} sign-in")).key(key).on_select(pick(p.cancel)),
        AccountStatus::Busy { cancellable: false } => MenuItem::new(format!("Signing in to {service}…")).key(key).disabled(true),
    }
}

/// Theme ▸ the current theme and a few others, and "All themes…" (the palette's theme list).
fn themes(s: &App, open: bool) -> MenuItem {
    let current = s.settings.theme.as_str();
    let ids = std::iter::once(current).chain(THEMES.into_iter().filter(|id| *id != current));
    let mut picks: Vec<MenuEntry> = ids
        .filter_map(theme::find)
        .map(|t| {
            let id = t.id.clone();
            MenuEntry::item(MenuItem::new(t.name.clone()).key(format!("account-theme-{}", t.id)).checked(t.id == current).on_select(move |s: &mut Shell| { let s = s.app_mut(); s.set_theme(&id) }))
        })
        .collect();
    picks.push(MenuEntry::Separator);
    picks.push(MenuEntry::item(MenuItem::new("All themes…").key("account-all-themes").on_select(pick(open_themes))));
    MenuItem::new("Theme")
        .key("account-theme")
        .icon(&icons::THEME)
        .submenu(picks, open)
        // The menu sits at the window's right edge: its submenus open to the left.
        .submenu_placement(Placement::LeftStart)
        .submenu_min_width(200.0)
        .on_submenu(|s: &mut Shell, open| { let s = s.app_mut(); set_submenu(s, AccountSubmenu::Theme, open) })
        // A click opens or closes it too (the kit opens it on a resting pointer and on keys).
        .on_select(move |s: &mut Shell| { let s = s.app_mut(); set_submenu(s, AccountSubmenu::Theme, !open) })
}

/// The palette's theme list, previewing as the arrows move.
fn open_themes(s: &mut Shell) {
    crate::shell::palette::open_themes(s.app_mut());
}

/// The settings page.
fn open_settings(s: &mut Shell) {
    crate::shell::settings::open(s.app_mut());
}

/// Appearance ▸ System, Light, Dark.
fn appearance(s: &App, open: bool) -> MenuItem {
    let picks = Appearance::ALL
        .into_iter()
        .map(|a| {
            MenuEntry::item(
                MenuItem::new(a.label())
                    .key(format!("account-appearance-{}", a.label().to_ascii_lowercase()))
                    .checked(a == s.settings.appearance)
                    .on_select(move |s: &mut Shell| { let s = s.app_mut(); s.set_appearance(a) }),
            )
        })
        .collect();
    MenuItem::new("Appearance")
        .key("account-appearance")
        .icon(&icons::APPEARANCE)
        .submenu(picks, open)
        .submenu_placement(Placement::LeftStart)
        .on_submenu(|s: &mut Shell, open| { let s = s.app_mut(); set_submenu(s, AccountSubmenu::Appearance, open) })
        .on_select(move |s: &mut Shell| { let s = s.app_mut(); set_submenu(s, AccountSubmenu::Appearance, !open) })
}

/// A round avatar `size` points across: the photo once fetched, else the name's initial.
fn avatar(s: &App, p: &Profile, size: f32, k: &Kit) -> El {
    super::avatar::round(s, p.avatar.as_deref(), &p.name, size, k)
}

#[cfg(test)]
mod tests {
    use crate::shell::AppState;
    use ghost_kernel::Shell;
    use crate::app::{AccountSubmenu, App, Overlay, scene_account_menu, scene_grid};
    use crate::platform::Mode;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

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
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<Shell>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn press(rt: &mut Runtime<Shell>, key: Key) {
        rt.key(KeyEvent { key, mods: Mods::default() });
        settle(rt);
    }

    fn menu_open(rt: &Runtime<Shell>) -> bool {
        matches!(rt.state.app().overlay, Overlay::AccountMenu(_))
    }

    #[test]
    fn the_avatar_opens_the_menu_escape_closes_it_and_settings_opens_from_it() {
        let mut rt = runtime(scene_grid);
        assert!(rt.find("account-menu").is_none());
        click(&mut rt, "account-avatar");
        assert!(menu_open(&rt));
        assert!(rt.find("account-header").is_some() && rt.find("account-youtube-action").is_some());
        press(&mut rt, Key::Escape);
        assert_eq!(rt.state.app().overlay, Overlay::None, "Escape closes it");
        click(&mut rt, "account-avatar");
        click(&mut rt, "account-settings");
        assert!(rt.state.app().settings_page.is_some(), "Settings opens the settings page");
        assert_eq!(rt.state.app().overlay, Overlay::None);
    }

    #[test]
    fn app_shortcuts_wait_while_the_menu_is_open() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "account-avatar");
        press(&mut rt, Key::Text("/".into()));
        assert_ne!(rt.presented_focus_key(), Some("input"), "/ doesn't reach search under the menu");
        assert!(menu_open(&rt));
    }

    #[test]
    fn arrows_and_enter_pick_a_row() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "account-avatar");
        // The head, then Settings.
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Enter);
        assert!(rt.state.app().settings_page.is_some());
    }

    /// Ctrl+P (Cmd+P) is the settings shortcut the menu's Settings row shows: with the menu
    /// open, a row lit or a submenu open, it opens settings rather than stepping up a row.
    #[test]
    fn ctrl_p_opens_settings_from_the_open_menu_instead_of_moving_up() {
        let ctrl_p = KeyEvent { key: Key::Command('p'), mods: Mods { cmd: true, ctrl: !cfg!(target_os = "macos"), ..Mods::default() } };
        type Setup = fn(&mut Runtime<Shell>);
        let setups: [(&str, Setup); 4] = [
            ("opened by click", |rt| click(rt, "account-avatar")),
            ("a row lit by the arrows", |rt| {
                click(rt, "account-avatar");
                press(rt, Key::Down);
                press(rt, Key::Down);
                press(rt, Key::Down);
            }),
            ("the theme submenu open", |rt| {
                click(rt, "account-avatar");
                click(rt, "account-theme");
            }),
            ("into the theme submenu by keys", |rt| {
                click(rt, "account-avatar");
                press(rt, Key::Down);
                press(rt, Key::Down);
                press(rt, Key::Down);
                // Right opens the submenu (in reading order, though it shows to the left).
                press(rt, Key::Right);
                press(rt, Key::Down);
                assert!(rt.presented_focus_key().is_some_and(|k| k.starts_with("account-theme-")), "in the submenu");
            }),
        ];
        for (how, setup) in setups {
            let mut rt = runtime(scene_grid);
            setup(&mut rt);
            assert!(menu_open(&rt), "{how}: the menu is open");
            rt.key(ctrl_p.clone());
            settle(&mut rt);
            assert!(rt.state.app().settings_page.is_some(), "{how}: Ctrl+P opens settings");
            assert_eq!(rt.state.app().overlay, Overlay::None, "{how}: the menu closed");
            assert!(rt.find("account-settings").is_none(), "{how}: the menu is gone from the screen");
        }
    }

    #[test]
    fn the_theme_submenu_applies_a_theme_and_opens_all_themes() {
        let mut rt = runtime(scene_grid);
        click(&mut rt, "account-avatar");
        click(&mut rt, "account-theme");
        assert_eq!(rt.state.app().overlay, Overlay::AccountMenu(AccountSubmenu::Theme));
        click(&mut rt, "account-theme-nord");
        assert_eq!(rt.state.app().settings.theme, "nord");
        assert!(menu_open(&rt), "the menu stays open to try another");
        click(&mut rt, "account-all-themes");
        assert_eq!(rt.state.app().overlay, Overlay::Palette, "All themes opens the palette's theme list");
        assert!(matches!(rt.state.app().palette.view, crate::shell::palette::View::Themes { .. }));
    }

    #[test]
    fn the_top_bar_shows_the_mode_s_account_with_its_picture() {
        let mut app = App::new();
        scene_account_menu(&mut app);
        let mut s = crate::shell::build(app, true);
        let profile = |s: &Shell, id: &str| super::entries(s).into_iter().find(|e| e.provider.id == id).and_then(|e| e.profile().cloned());
        let twitch = |s: &Shell| profile(s, "twitch");
        assert_eq!(twitch(&s).and_then(|p| p.avatar), None, "before Helix answers: the initial");
        s.app_mut().twitch.set_avatar("sampleviewer", "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-300x300.png");
        // No thumbnail cache in tests: a 2x display, so the 40 pt head asks for Twitch's 150x150.
        assert_eq!(
            twitch(&s).and_then(|p| p.avatar).as_deref(),
            Some("https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-150x150.png")
        );
        s.app_mut().youtube.account = ghost_module_youtube::Account::SignedIn { name: "A".into(), handle: String::new(), avatar: Some("https://yt3.ggpht.com/a=s120".into()), cookie: String::new() };
        let youtube = profile(&s, "youtube");
        assert_eq!(youtube.and_then(|p| p.avatar).as_deref(), Some("https://yt3.ggpht.com/a=s120"), "the worker's account photo");
    }

    #[test]
    fn with_both_accounts_the_other_one_switches_service_and_each_signs_out() {
        let mut rt = runtime(scene_account_menu);
        assert!(rt.find("account-twitch").is_some() && rt.find("account-sign-out-all").is_some());
        click(&mut rt, "account-twitch");
        assert_eq!(rt.state.app().settings.mode, Mode::Twitch);
        assert_eq!(rt.state.app().overlay, Overlay::None);
        click(&mut rt, "account-avatar");
        click(&mut rt, "account-sign-out-all");
        assert!(!rt.state.app().signed_in() && rt.state.app().twitch.account.user().is_none());
        assert!(rt.find("account-avatar").is_none(), "signed out, the avatar gives way to a sign-in button");
        assert!(rt.find("settings-button").is_some());
    }

    #[test]
    fn signed_out_shows_sign_in() {
        let mut rt = runtime(scene_grid);
        rt.update(|s, _| { let s = s.app_mut(); s.youtube.account = ghost_module_youtube::Account::SignedOut { notice: None } });
        settle(&mut rt);
        assert!(rt.find("sign-in").is_some() && rt.find("account-avatar").is_none());
    }
}

