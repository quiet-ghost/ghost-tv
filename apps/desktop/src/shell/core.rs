//! The shell's own registrations: the frame's stages and key bands; the settings page's pages and
//! sections with the shell's rows (the service, the look, crash reports, the shell's keys, About);
//! the shell's commands (search, the guide, themes, settings, accounts, back); the settings and
//! themes the palette finds; the app's setup, keys and close; and the intents the app answers
//! (browser reads, through the YouTube worker it runs) or falls back on (Twitch chat).

use crate::app::Overlay;
use crate::platform::Mode;
use crate::settings::Appearance;
use crate::shell::AppState;
use crate::shell::palette;
use crate::shell::settings::{self as page, COMMAND, THEMES};
use ghost_kernel::{
    Builder, CommandEntry, Listing, Module, OverlayRegistration, PaletteSource, SectionBody, SettingRow, SettingsPageEntry,
    SettingsSection, Shell,
};
use ghost_ui::{icons, theme};
use rune::{Key, KeyEvent, Tx};

pub use ghost_kernel::stage::{INGEST, PERSIST, REACT};

pub use ghost_kernel::band::{GLOBAL, LOW, OVERLAY, PAGE};

pub struct Core;

impl Module for Core {
    fn id(&self) -> &'static str {
        "shell"
    }

    fn register(&self, b: &mut Builder) {
        b.stages(&[INGEST, REACT, PERSIST]).key_bands(&[GLOBAL, OVERLAY, PAGE, LOW]);
        b.setup("app.setup", |s, waker| crate::app::setup(s.app_mut(), waker));
        b.close("app.close", |s| crate::app::on_close(s.app_mut()));
        keys(b);
        pages(b);
        rows(b);
        commands(b);
        b.palette_source(PaletteSource { id: "shell.settings", order: 20, listing: Listing::Query, limit: None, rows: palette::settings_rows, run: palette::run_setting });
        b.schedule(INGEST, "shell.connect", |s, _, tx| crate::app::poll_connect(s.app_mut(), tx)).after("twitch.sign-in");
        b.schedule(INGEST, "shell.vault", |s, _, _| poll_vault(s.app_mut())).after("shell.connect");
        // Browsers are read by the YouTube worker, which the app runs and routes (`app/twitch.rs`).
        b.on_intent(|s, read: &browser_signin::ReadSession, _| s.app_mut().read_session(read));
        // Twitch chat when no chat module takes it.
        b.intent_fallback(|s, chat: &media_core::OpenChat, _| {
            super::chat::open(s.app_mut(), &chat.login);
            true
        });
        b.schedule(REACT, "shell.toast", |s, _, tx| crate::app::expire_toast(s.app_mut(), tx)).after("watch.controls");
        b.schedule(REACT, "shell.settings", |s, _, tx| super::settings::tick(s.app_mut(), tx)).after("shell.toast");
        #[cfg(feature = "streamer-tools")]
        b.schedule(REACT, "shell.tray", super::tray::sync);
        b.schedule(PERSIST, "shell.smoke", |s, _, tx| crate::app::smoke(s.app_mut(), tx)).after("watch.save");
        super::update::register(b);
        super::tools::register(b);
    }
}

/// Sessions the credential store couldn't save or remove: each one reported, and a toast for the
/// first of its kind per session (`vault::Failure::toast`).
fn poll_vault(s: &mut crate::app::App) -> bool {
    let failed = super::vault::take_failures();
    let mut changed = false;
    for f in failed {
        let message = f.error.to_string();
        crate::telemetry::error("vault", "A session couldn't be saved to or removed from the credential store", Some(&message));
        if f.toast {
            s.show_toast(message);
            changed = true;
        }
    }
    changed
}

/// The palette and settings open from anywhere, even while typing; Escape closes an overlay
/// first; then the page's keys (`app::on_key`).
fn keys(b: &mut Builder) {
    b.overlay(OverlayRegistration::new("palette.toggle").with_key_in(GLOBAL, |s, e, _| {
        e.is_command('k') && {
            palette::toggle(s.app_mut());
            true
        }
    }));
    // Settings on Ctrl+P (Cmd+P on macOS), beside the palette's Ctrl+K, as opencode's.
    b.overlay(OverlayRegistration::new("settings.toggle").with_key_in(GLOBAL, |s, e, _| {
        e.is_command('p') && {
            palette::close(s.app_mut());
            page::toggle(s.app_mut());
            true
        }
    }));
    b.overlay(OverlayRegistration::new("settings.find").with_key_in(GLOBAL, |s, e, tx| {
        e.is_command('f') && s.app().settings_page.is_some() && {
            tx.focus("settings-search-input", true);
            true
        }
    }));
    b.overlay(OverlayRegistration::new("overlay.escape").with_key_in(OVERLAY, escape));
    b.overlay(OverlayRegistration::new("app.keys").with_key_in(PAGE, |s, e, tx| crate::app::on_key(s.app_mut(), e, tx)));
}

/// Escape closes the overlay that's open: the palette (putting a previewed theme back), the
/// Connect dialog (stopping what it started), any other.
fn escape(s: &mut Shell, e: &KeyEvent, _: &mut Tx) -> bool {
    let app = s.app_mut();
    if e.key == Key::Escape && app.settings_page.as_ref().is_some_and(|p| p.notices.is_some()) {
        crate::ui::notices::close(app);
        return true;
    }
    // An info icon's tooltip closes before the page it's on.
    if e.key == Key::Escape && app.overlay == Overlay::None && app.settings_page.as_mut().is_some_and(page::SettingsPage::close_info) {
        return true;
    }
    if e.key != Key::Escape || app.overlay == Overlay::None {
        return false;
    }
    match app.overlay {
        Overlay::Palette => palette::close(app),
        Overlay::Connect => app.connect_event(crate::connect::Event::Disposed),
        _ => app.overlay = Overlay::None,
    }
    true
}

fn pages(b: &mut Builder) {
    let page = |id, title, tab, description, icon, group, order| SettingsPageEntry { id, title, tab, description, icon, group, order };
    // The rail's groups: preferences, accounts, About.
    b.settings_page(page("general", "General", "General", "The service ghost-tv opens on, and what it remembers.", &icons::SLIDERS, 0, 0))
        .settings_page(page("appearance", "Appearance", "Appearance", "Color scheme and theme. Changes apply as you pick them.", &icons::THEME, 0, 1))
        .settings_page(page("playback", "Playback", "Playback", "How videos start and play.", &icons::PLAY, 0, 2))
        .settings_page(page("shortcuts", "Keyboard shortcuts", "Shortcuts", "The keys ghost-tv answers to. Player keys work on the watch page.", &icons::KEYBOARD, 0, 3))
        .settings_page(page("accounts", "Accounts", "Accounts", "The YouTube and Twitch accounts ghost-tv uses.", &icons::USER, 1, 0))
        .settings_page(page("about", "About", "About", "ghost-tv's version, who made it, and its licences.", &icons::INFO, 2, 0));
    let section = |id, page, order, title, heading, keywords| SettingsSection { id, page, order, title, heading, keywords, body: SectionBody::Rows };
    b.settings_section(section("general", "general", 0, "General", None, "startup launch"))
        .settings_section(section("appearance", "appearance", 0, "Appearance", None, "look"))
        .settings_section(SettingsSection {
            body: SectionBody::Custom(|s, cx| crate::ui::settings::themes(s.app(), crate::ui::kit(s, cx))),
            ..section(THEMES, "appearance", 10, "Theme", Some("Theme"), "themes colour color palette scheme")
        })
        .settings_section(section("playback", "playback", 0, "Playback", None, "player video"))
        .settings_section(section("accounts", "accounts", 0, "Accounts", None, "login"))
        .settings_section(section("shortcuts", "shortcuts", 0, "Keyboard shortcuts", Some("General"), "keys keybind hotkey"))
        .settings_section(section("player", "shortcuts", 10, "Player shortcuts", Some("Watch page"), "keys keybind hotkey watch video"))
        .settings_section(SettingsSection {
            body: SectionBody::Custom(crate::ui::about::view),
            ..section("about", "about", 0, "About", None, "version licence license credits notices")
        });
}

fn rows(b: &mut Builder) {
    use crate::ui::settings::{controls, on_off};
    b.setting(
        SettingRow::new("mode", "general", 0, "Service", "What the window browses. The guide's switch changes it too.", "youtube twitch mode")
            .detail(|s| s.app().settings.mode.label().to_owned())
            .apply(|s, query| {
                let words = page::words(query);
                let named = Mode::ALL.into_iter().find(|m| words.iter().any(|w| m.label().eq_ignore_ascii_case(w)));
                let next = if s.app().settings.mode == Mode::YouTube { Mode::Twitch } else { Mode::YouTube };
                s.host().set_mode(named.unwrap_or(next).id());
            })
            .control(controls::mode),
    )
    .setting(
        SettingRow::new(
            "error-reports",
            "general",
            30,
            "Send crash and error reports",
            "Crashes and playback errors go to ghost-tv's developers through Sentry, without cookies, tokens, \
             stream links, account names or your home folder's path.",
            "sentry telemetry diagnostics privacy bug crash report",
        )
        .describe(|_| {
            let about = "Crashes and playback errors go to ghost-tv's developers through Sentry, without cookies, tokens, \
                         stream links, account names or your home folder's path.";
            if crate::telemetry::dev() { format!("{about} Always on in development builds.") } else { about.to_owned() }
        })
        .detail(|s| on_off(s.app().settings.error_reports || crate::telemetry::dev()))
        .apply(|s, _| {
            if !crate::telemetry::dev() {
                s.app_mut().toggle_error_reports();
            }
        })
        .control(controls::error_reports),
    );
    // A build without the streamer tools has no row: a switch that does nothing would confuse.
    #[cfg(feature = "streamer-tools")]
    b.setting(
        // Worded without "the" or "dark": the settings and palette scenes search for those.
        SettingRow::new(
            "streamer-tools",
            "general",
            40,
            "Streamer tools",
            "Adds a Stream mode with Home, chat, giveaways, hunts and more for streaming, run by a service on this computer. \
             Hosting, OBS and each network feature stay off until you turn it on.",
            "streaming streamer stream giveaways hunts chat obs hosting",
        )
        .detail(|s| on_off(s.app().settings.streamer_tools))
        .apply(|s, _| s.app_mut().toggle_streamer_tools())
        .control(controls::streamer_tools),
    );
    b.setting(
        SettingRow::new("appearance", "appearance", 0, "Color scheme", "Follow the system, or stay light or dark.", "colour dark mode light mode system night")
            .names(&["System", "Light", "Dark"])
            .detail(|s| s.app().settings.appearance.label().to_owned())
            .apply(|s, query| {
                let words = page::words(query);
                let named = Appearance::ALL.into_iter().find(|a| words.iter().any(|w| a.label().eq_ignore_ascii_case(w)));
                let at = Appearance::ALL.iter().position(|a| *a == s.app().settings.appearance).unwrap_or(0);
                s.app_mut().set_appearance(named.unwrap_or(Appearance::ALL[(at + 1) % Appearance::ALL.len()]));
            })
            .control(controls::appearance),
    )
    .setting(
        SettingRow::new(
            "accent",
            "appearance",
            10,
            "Accent colour",
            "The theme's own, or another colour from its palette.",
            "accent color highlight tint default red orange yellow green teal cyan blue purple pink",
        )
        .detail(|s| theme::accent_choice(&s.app().settings).map_or("Theme default", theme::Hue::label).to_owned())
        .apply(|s, query| {
            // The hue the query names ("accent purple"), "default", or the next on offer.
            let settings = &s.app().settings;
            let dark = settings.appearance.dark(true);
            let choices = theme::find(theme::chosen(settings)).map(|t| theme::accent_choices(t, dark)).unwrap_or_default();
            let offered: Vec<Option<theme::Hue>> = std::iter::once(None).chain(choices.into_iter().map(|(h, _)| Some(h))).collect();
            let words = page::words(query);
            let said = |name: &str| words.iter().any(|w| w.eq_ignore_ascii_case(name));
            let named = offered.iter().copied().find(|h| h.map_or(said("default"), |h| said(h.label())));
            let at = offered.iter().position(|h| *h == theme::accent_choice(settings)).unwrap_or(0);
            let hue = named.unwrap_or(offered[(at + 1) % offered.len()]);
            s.app_mut().set_accent(hue);
        })
        .control(controls::accent),
    );
    const KEYS: [SettingRow; 7] = [
        SettingRow::new("palette", "shortcuts", 0, "Command palette", "", "commands search themes").keys(&[&[COMMAND, "K"]]),
        SettingRow::new("settings", "shortcuts", 10, "Open settings", "", "preferences").keys(&[&[COMMAND, "P"]]),
        SettingRow::new("search", "shortcuts", 20, "Search YouTube", "", "find").keys(&[&["/"]]),
        SettingRow::new("sidebar", "shortcuts", 30, "Toggle sidebar", "Shows or hides the guide beside the page. The menu button expands it or folds it to a rail of icons; in a narrow window it opens the guide over the video.", "guide menu panel show hide collapse expand rail").keys(&[&[COMMAND, "B"]]),
        SettingRow::new("back", "shortcuts", 40, "Go back", "", "previous page history").keys(&[&["Alt", "←"]]),
        SettingRow::new("refresh", "shortcuts", 50, "Refresh this page", "On pages of videos, not the watch page.", "reload update").keys(&[&["F5"], &[COMMAND, "R"]]),
        SettingRow::new("escape", "shortcuts", 60, "Close", "A menu first, then full screen, then the video.", "escape exit leave").keys(&[&["Esc"]]),
    ];
    for row in KEYS {
        b.setting(row);
    }
    // About draws its own column; these rows let search and the palette find its parts.
    b.setting(SettingRow::new("version", "about", 0, "Version", "Press it to copy it.", "release build about"))
        .setting(
            SettingRow::new("notices", "about", 10, "Third-party notices", "The open-source code and fonts ghost-tv includes, and their licences.", "licences licenses open source credits third party")
                .apply(|s, _| {
                    super::settings::reveal(s, "setting-notices");
                    crate::ui::notices::open(s.app_mut());
                }),
        )
        .setting(SettingRow::new("files", "general", 35, "Files", "Settings, the queue and recent searches, as small JSON files.", "config folder path json").describe(|_| {
            let (config, state) = crate::settings::folders();
            format!("Settings in {}; the queue and recent lists in {}.", config.display(), state.display())
        }));
}

fn commands(b: &mut Builder) {
    let not = |_: &Shell| false;
    let no_page = |s: &Shell| !s.app().fullscreen && s.app().settings_page.is_none();
    b.command(
        CommandEntry::new("search", "Search", 10, |s, tx| {
            s.app_mut().settings_page = None;
            tx.focus("search", true);
        })
        .keywords("find query")
        .keys(&["/"])
        .icon(&icons::SEARCH),
    )
    .command(
        CommandEntry::new("foldsidebar", "Expand sidebar", 600, |s, tx| s.app_mut().fold_guide(tx))
            .titled(|s| {
                let settings = &s.app().settings;
                if settings.sidebar_open && !settings.sidebar_rail { "Collapse sidebar" } else { "Expand sidebar" }.into()
            })
            .keywords("guide menu rail icons labels expand collapse fold")
            .icon(&icons::MENU)
            .when(no_page),
    )
    .command(
        CommandEntry::new("togglesidebar", "Toggle sidebar", 610, |s, tx| s.app_mut().toggle_guide(tx))
            .keywords("guide panel show hide")
            .keys(&[COMMAND, "B"])
            .icon(&icons::SIDEBAR)
            .when(no_page),
    )
    .command(
        CommandEntry::new("back", "Go back", 710, |s, _| {
            s.host().go_back();
        })
        .keywords("previous history")
        .keys(&["Alt", "←"])
        .icon(&icons::ARROW_LEFT)
        .when(|s| crate::modules::watching(s) || !s.app().back.is_empty())
        .featured(not),
    )
    .command(
        CommandEntry::new("changetheme", "Change theme\u{2026}", 800, |s, _| palette::open_themes(s.app_mut()))
            .keywords("colour color themes palette")
            .icon(&icons::THEME),
    )
    .command(
        CommandEntry::new("toggleappearance", "Toggle light/dark", 810, |s, _| {
            let app = s.app_mut();
            app.set_appearance(if app.palette.dark.get() { Appearance::Light } else { Appearance::Dark });
        })
        .keywords("appearance colour color scheme mode night")
        .icon(&icons::APPEARANCE),
    )
    .command(
        CommandEntry::new("settings", "Settings", 820, |s, tx| palette::open_settings(s, None, tx))
            .keywords("preferences options config")
            .keys(&[COMMAND, "P"])
            .icon(&icons::SETTINGS),
    )
    .command(
        CommandEntry::new("connect", "Connect account\u{2026}", 900, |s, _| s.app_mut().open_connect(None))
            .keywords("account accounts sign in login log youtube twitch perks")
            .icon(&icons::LINK)
            // Listed before anything's typed while the mode's service is signed out.
            .featured(|s| {
                let app = s.app();
                let snap = crate::connect::Snapshot::of(app);
                let service = crate::connect::Service::of(app.settings.mode);
                matches!(snap.status(service, crate::connect::Goal::Account), crate::connect::Status::SignedOut { .. }) && !snap.connected(service)
            }),
    );
}
