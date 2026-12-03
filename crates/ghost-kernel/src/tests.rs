//! The kernel's checks: what build refuses (duplicate ids, unknown references, dependency
//! cycles, layer and band rules), the order it resolves, and the shell running what modules
//! registered.

use super::*;
use rune::{Cx, El, Icon, KeyEvent, Tx};

static ICON: Icon = Icon { name: "test", view: 16.0, body: "" };

fn view(_: &Shell, _: &mut Cx<Shell>) -> El {
    rune::el()
}

fn nothing(_: &mut Shell) {}

fn nothing_tx(_: &mut Shell, _: &mut Tx) {}

fn never(_: &Shell) -> bool {
    false
}

fn not_selected(_: &Shell) -> bool {
    false
}

fn signed_out(_: &Shell) -> AccountStatus {
    AccountStatus::SignedOut
}

fn mode(id: &'static str, order: u16) -> ModeEntry {
    ModeEntry { id, label: id, icon: &ICON, order, page: "browse", visible: None }
}

fn entry(id: &'static str, mode: &'static str, group: u16, heading: Option<&'static str>, order: u16) -> SidebarEntry {
    SidebarEntry { id, mode, group, heading, label: id, icon: &ICON, order, open: nothing, selected: not_selected }
}

fn page(id: &'static str) -> SettingsPageEntry {
    SettingsPageEntry { id, title: id, tab: id, description: "", icon: &ICON, group: 0, order: 0 }
}

fn section(id: &'static str, page: &'static str, order: u16) -> SettingsSection {
    SettingsSection { id, page, order, title: id, heading: None, keywords: "", body: SectionBody::Rows }
}

fn account(id: &'static str, mode: &'static str) -> AccountProvider {
    AccountProvider { id, mode, label: id, order: 0, status: signed_out, sign_in: nothing, sign_out: nothing, cancel: nothing, button: view }
}

/// A builder with one mode, its page, one settings page and section: what most cases add to.
fn base() -> Builder {
    let mut b = Shell::builder();
    b.page(PageEntry { id: "browse", view }).mode(mode("youtube", 10)).settings_page(page("general")).settings_section(section("general", "general", 0));
    b
}

fn errors(b: &Builder) -> Vec<KernelError> {
    b.validate().err().unwrap_or_default()
}

fn headless() -> Env {
    Env { headless: true, waker: None }
}

// ── Duplicate ids ────────────────────────────────────────────────────────────────────────────

struct Named(&'static str);

impl Module for Named {
    fn id(&self) -> &'static str {
        self.0
    }
    fn register(&self, b: &mut Builder) {
        b.command(CommandEntry::new("search", "Search", 10, nothing_tx));
    }
}

#[test]
fn a_module_registered_twice_and_its_command_twice_are_both_reported() {
    let mut b = base();
    b.module(&Named("youtube")).module(&Named("youtube"));
    let found = errors(&b);
    assert!(found.contains(&KernelError::Duplicate { kind: "module", id: "youtube".into() }), "{found:?}");
    assert!(found.contains(&KernelError::Duplicate { kind: "command", id: "search".into() }), "{found:?}");
}

#[test]
fn every_registry_refuses_a_repeated_id_once() {
    let mut b = base();
    b.mode(mode("youtube", 20))
        .page(PageEntry { id: "browse", view })
        .sidebar(entry("home", "youtube", 0, None, 0))
        .sidebar(entry("home", "youtube", 0, None, 1))
        .settings_page(page("general"))
        .settings_section(section("general", "general", 1))
        .setting(SettingRow::new("theme", "general", 0, "Theme", "", ""))
        .setting(SettingRow::new("theme", "general", 1, "Theme", "", ""))
        .setting(SettingRow::new("theme", "general", 2, "Theme", "", ""))
        .account(account("youtube", "youtube"))
        .account(account("youtube", "youtube"));
    let fn_rows = |_: &Shell, _: &str| Vec::new();
    let fn_run = |_: &mut Shell, _: &PaletteRow, _: &str, _: &mut Tx| {};
    let source = PaletteSource { id: "recent", order: 0, listing: Listing::Always, limit: None, rows: fn_rows, run: fn_run };
    b.palette_source(source).palette_source(source);
    let kinds: Vec<&str> = errors(&b)
        .into_iter()
        .map(|e| match e {
            KernelError::Duplicate { kind, .. } => kind,
            other => panic!("only duplicates here: {other}"),
        })
        .collect();
    assert_eq!(
        kinds,
        ["mode", "sidebar entry", "page", "palette source", "settings page", "settings section", "setting", "account provider"],
        "each once, however many times it repeats"
    );
}

// ── Unknown references ───────────────────────────────────────────────────────────────────────

#[test]
fn references_must_name_something_registered() {
    let mut b = base();
    b.mode(ModeEntry { page: "nowhere", ..mode("twitch", 20) })
        .sidebar(entry("following", "kick", 0, None, 0))
        .account(account("kick", "kick"))
        .settings_section(section("chat", "streaming", 0))
        .setting(SettingRow::new("emotes", "emote-section", 0, "Emotes", "", ""));
    let found = errors(&b);
    let expect = [
        KernelError::Unknown { kind: "mode", id: "twitch", target: "page", missing: "nowhere" },
        KernelError::Unknown { kind: "sidebar entry", id: "following", target: "mode", missing: "kick" },
        KernelError::Unknown { kind: "account provider", id: "kick", target: "mode", missing: "kick" },
        KernelError::Unknown { kind: "settings section", id: "chat", target: "settings page", missing: "streaming" },
        KernelError::Unknown { kind: "setting", id: "emotes", target: "settings section", missing: "emote-section" },
    ];
    assert_eq!(found, expect);
    assert_eq!(
        found[0].to_string(),
        "mode 'twitch' names page 'nowhere', which no module registers",
        "the message says what's wrong and where"
    );
}

#[test]
fn a_sidebar_group_has_one_heading() {
    let mut b = base();
    b.sidebar(entry("history", "youtube", 1, Some("You"), 0)).sidebar(entry("liked", "youtube", 1, Some("Library"), 1)).sidebar(entry("home", "youtube", 0, None, 0));
    assert_eq!(errors(&b), [KernelError::Heading { mode: "youtube", group: 1, headings: (Some("You"), Some("Library")) }]);
}

#[test]
#[should_panic(expected = "ghost-kernel: 2 registration error(s)")]
fn build_refuses_a_bad_registry_listing_every_mistake() {
    let mut b = base();
    b.command(CommandEntry::new("search", "Search", 0, nothing_tx)).command(CommandEntry::new("search", "Find", 1, nothing_tx));
    b.sidebar(entry("home", "kick", 0, None, 0));
    b.build(headless());
}

#[test]
fn a_valid_registry_builds() {
    let mut b = base();
    b.sidebar(entry("home", "youtube", 0, None, 0)).account(account("youtube", "youtube"));
    assert_eq!(b.validate(), Ok(()));
    let s = b.build(headless());
    assert_eq!(s.kernel.accounts().len(), 1);
}

// ── Scheduler graph ──────────────────────────────────────────────────────────────────────────

const INGEST: Stage = Stage::new(Phase::Ingest, "ingest");
const REACT: Stage = Stage::new(Phase::React, "react");

fn tick(_: &mut Shell, _: f64, _: &mut Tx) -> bool {
    false
}

#[test]
#[should_panic(expected = "scheduler: dependency cycle in Ingest/ingest involving: a, b")]
fn systems_that_wait_on_each_other_are_a_cycle() {
    let mut b = base();
    b.stages(&[INGEST]);
    b.schedule(INGEST, "a", tick).after("b");
    b.schedule(INGEST, "b", tick).after("a");
    b.build(headless());
}

#[test]
#[should_panic(expected = "cannot run after 'late' in later stage")]
fn a_system_cannot_wait_on_a_later_stage() {
    let mut b = base();
    b.stages(&[INGEST, REACT]);
    b.schedule(REACT, "late", tick);
    b.schedule(INGEST, "early", tick).after("late");
    b.build(headless());
}

#[test]
#[should_panic(expected = "scheduler: system 'poll' targets undeclared stage 'react'")]
fn a_system_needs_a_declared_stage() {
    let mut b = base();
    b.stages(&[INGEST]);
    b.schedule(REACT, "poll", tick);
    b.build(headless());
}

#[test]
#[should_panic(expected = "scheduler: duplicate system name 'poll'")]
fn system_names_are_unique() {
    let mut b = base();
    b.stages(&[INGEST]);
    b.schedule(INGEST, "poll", tick);
    b.schedule(INGEST, "poll", tick);
    b.build(headless());
}

// ── Overlay layers and key bands ─────────────────────────────────────────────────────────────

const GLOBAL: KeyBand = KeyBand::new("global");
const PAGE: KeyBand = KeyBand::new("page");
const MENUS: OverlayLayer = OverlayLayer::new("menus", GLOBAL);
const DIALOGS: OverlayLayer = OverlayLayer::new("dialogs", GLOBAL);

fn render(_: &Shell, _: &mut Cx<Shell>) -> Vec<El> {
    Vec::new()
}

fn key_no(_: &mut Shell, _: &KeyEvent, _: &mut Tx) -> bool {
    false
}

#[test]
#[should_panic(expected = "overlay dispatcher: duplicate overlay id 'palette'")]
fn overlay_ids_are_unique() {
    let mut b = base();
    b.key_bands(&[GLOBAL]).overlay_layers(&[DIALOGS]);
    b.overlay(OverlayRegistration::new("palette").with_render(DIALOGS, render));
    b.overlay(OverlayRegistration::new("palette").with_render(DIALOGS, render));
    b.build(headless());
}

#[test]
#[should_panic(expected = "overlay dispatcher: overlay 'palette' targets undeclared layer 'dialogs'")]
fn an_overlay_needs_a_declared_layer() {
    let mut b = base();
    b.key_bands(&[GLOBAL]).overlay_layers(&[MENUS]);
    b.overlay(OverlayRegistration::new("palette").with_render(DIALOGS, render));
    b.build(headless());
}

#[test]
#[should_panic(expected = "overlay dispatcher: overlay 'keys' targets undeclared key band 'page'")]
fn a_key_handler_needs_a_declared_band() {
    let mut b = base();
    b.key_bands(&[GLOBAL]);
    b.overlay(OverlayRegistration::new("keys").with_key_in(PAGE, key_no));
    b.build(headless());
}

#[test]
#[should_panic(expected = "overlay dispatcher: layer 'menus' default_key_band 'global' is not declared")]
fn a_layer_s_key_band_must_be_declared() {
    let mut b = base();
    b.overlay_layers(&[MENUS]);
    b.build(headless());
}

#[test]
#[should_panic(expected = "overlay dispatcher: render cycle in layer 'dialogs' involving: connect, palette")]
fn overlays_drawn_above_each_other_are_a_cycle() {
    let mut b = base();
    b.key_bands(&[GLOBAL]).overlay_layers(&[DIALOGS]);
    b.overlay(OverlayRegistration::new("palette").with_render(DIALOGS, render).above("connect"));
    b.overlay(OverlayRegistration::new("connect").with_render(DIALOGS, render).above("palette"));
    b.build(headless());
}

#[test]
#[should_panic(expected = "cannot draw above 'connect' in later layer")]
fn an_overlay_cannot_draw_above_a_later_layer() {
    let mut b = base();
    b.key_bands(&[GLOBAL]).overlay_layers(&[MENUS, DIALOGS]);
    b.overlay(OverlayRegistration::new("connect").with_render(DIALOGS, render));
    b.overlay(OverlayRegistration::new("menu").with_render(MENUS, render).above("connect"));
    b.build(headless());
}

#[test]
#[should_panic(expected = "cannot run key after 'settings' in later band")]
fn a_key_handler_cannot_wait_on_a_later_band() {
    let mut b = base();
    b.key_bands(&[GLOBAL, PAGE]);
    b.overlay(OverlayRegistration::new("settings").with_key_in(PAGE, key_no));
    b.overlay(OverlayRegistration::new("palette").with_key_in(GLOBAL, key_no).after_key("settings"));
    b.build(headless());
}

#[test]
#[should_panic(expected = "overlay dispatcher: escape cycle in band 'pages' involving: a, b")]
fn escape_layers_that_wait_on_each_other_are_a_cycle() {
    let open = |_: &Shell| true;
    let close = |_: &mut Shell, _: &KeyEvent, _: &mut Tx| {};
    let band = EscapeBand::new("pages");
    let mut b = base();
    b.escape_bands(&[band]);
    b.escape_layer(EscapeLayer::new("a", band, open, close).after("b"));
    b.escape_layer(EscapeLayer::new("b", band, open, close).after("a"));
    b.build(headless());
}

// ── What build resolves, and the shell running it ────────────────────────────────────────────

#[test]
fn build_orders_modes_sidebar_sections_and_rows_keeping_ties_in_registration_order() {
    let mut b = Shell::builder();
    b.page(PageEntry { id: "browse", view })
        .mode(mode("twitch", 20))
        .mode(mode("youtube", 10))
        .sidebar(entry("following", "twitch", 0, None, 0))
        .sidebar(entry("liked", "youtube", 1, Some("You"), 2))
        .sidebar(entry("history", "youtube", 1, Some("You"), 0))
        .sidebar(entry("home", "youtube", 0, None, 0))
        .settings_page(SettingsPageEntry { group: 1, ..page("about") })
        .settings_page(page("general"))
        .settings_section(section("version", "about", 0))
        .settings_section(section("playback", "general", 2))
        .settings_section(section("startup", "general", 1))
        .setting(SettingRow::new("files", "version", 1, "Files", "", ""))
        .setting(SettingRow::new("theater", "playback", 0, "Theater", "", ""))
        .setting(SettingRow::new("mode", "startup", 0, "Service", "", ""))
        .command(CommandEntry::new("settings", "Settings", 90, nothing_tx))
        .command(CommandEntry::new("search", "Search", 10, nothing_tx))
        .command(CommandEntry::new("themes", "Change theme", 90, nothing_tx));
    let s = b.build(headless());
    let k = &s.kernel;
    assert_eq!(k.modes().iter().map(|m| m.id).collect::<Vec<_>>(), ["youtube", "twitch"]);
    assert_eq!(k.sidebar("youtube").map(|e| e.id).collect::<Vec<_>>(), ["home", "history", "liked"]);
    assert_eq!(k.settings_pages().iter().map(|p| p.id).collect::<Vec<_>>(), ["general", "about"]);
    assert_eq!(k.sections().iter().map(|x| x.id).collect::<Vec<_>>(), ["startup", "playback", "version"]);
    assert_eq!(k.rows().iter().map(|r| r.id).collect::<Vec<_>>(), ["mode", "theater", "files"]);
    assert_eq!(k.commands().iter().map(|c| c.id).collect::<Vec<_>>(), ["search", "settings", "themes"], "ties keep registration order");
}

/// What the systems and hooks below write to, as a module's slot.
#[derive(Default)]
struct Log(Vec<&'static str>);

static LOG: Slot<Log> = Slot::new();

struct Logger;

impl Module for Logger {
    fn id(&self) -> &'static str {
        "logger"
    }
    fn register(&self, b: &mut Builder) {
        b.slot(&LOG).stages(&[INGEST, REACT]);
        b.schedule(REACT, "react", |s, _, _| {
            s.slots.get_mut(&LOG).0.push("react");
            false
        });
        b.schedule(INGEST, "second", |s, _, _| {
            s.slots.get_mut(&LOG).0.push("second");
            true
        })
        .after("first");
        b.schedule(INGEST, "first", |s, _, _| {
            s.slots.get_mut(&LOG).0.push("first");
            false
        });
        b.setup("logger.setup", |s, _| s.slots.get_mut(&LOG).0.push("setup"));
        b.close("logger.close", |s| s.slots.get_mut(&LOG).0.push("close"));
        b.key_bands(&[GLOBAL, PAGE]);
        b.overlay(OverlayRegistration::new("page-keys").with_key_in(PAGE, |s, _, _| {
            s.slots.get_mut(&LOG).0.push("page");
            true
        }));
        b.overlay(OverlayRegistration::new("global-keys").with_key_in(GLOBAL, |s, ev, _| {
            s.slots.get_mut(&LOG).0.push("global");
            ev.key == rune::Key::Escape
        }));
        b.command(CommandEntry::new("hidden", "Hidden", 0, |s, _| s.slots.get_mut(&LOG).0.push("hidden")).when(never));
        b.command(CommandEntry::new("shown", "Shown", 0, |s, _| s.slots.get_mut(&LOG).0.push("shown")));
    }
}

fn log(s: &Shell) -> Vec<&'static str> {
    s.slots.get(&LOG).0.clone()
}

#[test]
fn the_shell_runs_systems_in_resolved_order_hooks_once_and_keys_band_by_band() {
    let mut b = base();
    b.module(&Logger);
    let mut rt = rune::Runtime::new(b.build(headless()), view, (400.0, 300.0), rune::Env::new(true, 1.0));
    rt.update(|s, tx| {
        s.setup(std::sync::Arc::new(|| {}));
        assert!(s.poll(0.0, tx), "a system reported a change");
        assert!(s.key(&KeyEvent { key: rune::Key::Enter, mods: Default::default() }, tx), "the page band takes what the global band leaves");
        assert!(s.key(&KeyEvent { key: rune::Key::Escape, mods: Default::default() }, tx));
        assert!(!s.run_command("hidden", tx), "unavailable now");
        assert!(s.run_command("shown", tx));
        assert!(!s.run_command("missing", tx));
        s.close();
    });
    assert_eq!(log(&rt.state), ["setup", "first", "second", "react", "global", "page", "global", "shown", "close"]);
    assert!(rt.state.env.waker.is_some(), "setup keeps the waker");
}

// ── Intents ──────────────────────────────────────────────────────────────────────────────────

/// An intent declared outside any module (as `media_core::OpenChat` is).
struct Ping(&'static str);
struct Unhandled;

static PINGS: Slot<Log> = Slot::new();

struct Chat;

impl Module for Chat {
    fn id(&self) -> &'static str {
        "chat"
    }
    fn register(&self, b: &mut Builder) {
        b.slot(&PINGS);
        // Takes only what's addressed to it; the next handler sees the rest.
        b.on_intent(|s, p: &Ping, _| {
            s.slots.get_mut(&PINGS).0.push("chat");
            p.0 == "chat"
        });
    }
}

struct Popout;

impl Module for Popout {
    fn id(&self) -> &'static str {
        "popout"
    }
    fn register(&self, b: &mut Builder) {
        b.on_intent(|s, p: &Ping, _| {
            s.slots.get_mut(&PINGS).0.push("popout");
            p.0 == "popout"
        });
        b.intent_fallback(|s, _: &Ping, _| {
            s.slots.get_mut(&PINGS).0.push("fallback");
            true
        });
    }
}

#[test]
fn an_intent_goes_to_its_handlers_in_order_until_one_takes_it_then_the_fallback() {
    let mut b = base();
    b.module(&Chat).module(&Popout);
    let mut rt = rune::Runtime::new(b.build(headless()), view, (400.0, 300.0), rune::Env::new(true, 1.0));
    assert_eq!(rt.state.kernel.intent_handlers::<Ping>(), 2);
    assert_eq!(rt.state.kernel.intent_handlers::<Unhandled>(), 0);
    rt.update(|s, tx| {
        assert!(s.emit(&Ping("chat"), tx));
        assert!(s.emit(&Ping("popout"), tx));
        assert!(s.emit(&Ping("nobody"), tx), "the fallback takes what no handler did");
        assert!(!s.emit(&Unhandled, tx), "no handler and no fallback: the caller falls back");
    });
    assert_eq!(pings(&rt.state), ["chat", "chat", "popout", "chat", "popout", "fallback"]);
}

fn pings(s: &Shell) -> Vec<&'static str> {
    s.slots.get(&PINGS).0.clone()
}

#[test]
fn a_second_fallback_for_an_intent_is_refused() {
    let mut b = base();
    b.intent_fallback(|_, _: &Ping, _| true).intent_fallback(|_, _: &Ping, _| false);
    let errors = b.validate().expect_err("two fallbacks");
    assert!(errors.iter().any(|e| matches!(e, KernelError::Duplicate { kind: "intent fallback", id } if id.ends_with("Ping"))), "{errors:?}");
}

// ── Host ─────────────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Services {
    mode: &'static str,
    toasts: Vec<String>,
    saved: usize,
}

struct NoVault;

impl Vault for NoVault {
    fn load(&self, _: VaultKey, _: rune::Waker) -> Pending<Result<Option<String>, VaultError>> {
        Pending::ready(Ok(None))
    }
    fn save(&self, _: VaultKey, _: String) {}
    fn clear(&self, _: VaultKey) {}
}

impl Navigation for Services {
    fn mode(&self) -> &'static str {
        self.mode
    }
    fn set_mode(&mut self, id: &str) {
        if id == "twitch" {
            self.mode = "twitch";
        }
    }
    fn go_back(&mut self) -> bool {
        false
    }
}

impl Overlays for Services {
    fn overlay_open(&self) -> bool {
        false
    }
    fn close_overlays(&mut self) {}
}

impl Feedback for Services {
    fn toast(&mut self, message: String) {
        self.toasts.push(message);
    }
}

impl Tasks for Services {
    fn waker(&self) -> Option<rune::Waker> {
        None
    }
}

impl SettingsStore for Services {
    fn changed(&mut self) {
        self.saved += 1;
    }
    fn flush(&mut self) {}
}

impl Host for Services {
    fn vault(&self) -> &dyn Vault {
        &NoVault
    }
    fn settings(&mut self) -> &mut dyn SettingsStore {
        self
    }
}

static SERVICES: Slot<Services> = Slot::new();

#[test]
fn modules_reach_the_app_s_services_through_the_host() {
    let mut b = base();
    b.slot(&SERVICES).host(|s| s.slots.get(&SERVICES), |s| s.slots.get_mut(&SERVICES));
    let mut s = b.build(headless());
    s.host().set_mode("twitch");
    s.host().toast("Added to queue".into());
    s.host().settings().changed();
    assert_eq!(s.host_ref().mode(), "twitch");
    let services = s.slots.get(&SERVICES);
    assert_eq!((services.toasts.as_slice(), services.saved), (["Added to queue".to_owned()].as_slice(), 1));
    let read = s.host_ref().vault().load(VaultKey { service: "s", account: "a", what: "sign-in" }, std::sync::Arc::new(|| {}));
    assert_eq!(read.take(), Some(Ok(None)));
    assert_eq!(read.take(), None, "taken once");
}

#[test]
#[should_panic(expected = "no Host registered")]
fn asking_for_a_host_none_registered_says_so() {
    base().build(headless()).host().toast(String::new());
}

#[test]
fn pending_work_arrives_and_wakes() {
    let woke = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = woke.clone();
    let work = Pending::spawn(std::sync::Arc::new(move || flag.store(true, std::sync::atomic::Ordering::SeqCst)), || 6 * 7);
    let mut got = None;
    for _ in 0..1000 {
        got = work.take();
        if got.is_some() {
            break;
        }
        std::thread::yield_now();
    }
    assert_eq!(got, Some(42));
    while !woke.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::yield_now();
    }
    let error = VaultError { what: "Twitch sign-in", detail: "NoEntry".into() };
    assert_eq!(
        error.to_string(),
        format!("The saved Twitch sign-in couldn't be read from {} (NoEntry). Sign in again.", crate::host::VAULT_STORE)
    );
    #[cfg(not(windows))]
    assert_eq!(error.to_string(), "The saved Twitch sign-in couldn't be read from the keyring (NoEntry). Sign in again.");
}

#[test]
fn only_a_debug_build_keeps_secrets_in_memory_and_only_when_asked() {
    use crate::host::in_memory;
    assert!(in_memory(Some("memory"), true));
    assert!(!in_memory(Some("memory"), false), "a release build always uses the OS keyring");
    assert!(!in_memory(None, true));
    assert!(!in_memory(Some("system"), true));
    assert!(!in_memory(Some("MEMORY"), true), "exactly \"memory\"");
}
