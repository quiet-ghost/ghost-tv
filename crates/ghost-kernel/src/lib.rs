//! ghost-tv's shell kernel (docs/architecture-plan.md §3).
//!
//! The window's root state is [`Shell`]: the resolved registries ([`Kernel`]), the modules'
//! tracked state ([`StateSlots`]) and the environment ([`Env`]). Modules never add fields to
//! it (scripts/arch-check.ts rule 5); each implements [`Module`] and registers what it brings
//! into a [`Builder`]: slots, per-frame systems, palette commands and sources, modes, sidebar
//! entries, pages, settings pages, sections and rows, account providers, overlays and key bands,
//! and intent handlers (typed requests between modules, [`Shell::emit`]).
//! [`Builder::build`] validates it all once (duplicate ids, unknown references, dependency
//! cycles, layer and band rules) and fails loudly at start-up rather than at the first use.
//!
//! Slots, the overlay dispatcher and the scheduler are opencode-rune's `opencode-kernel` (MIT,
//! `LICENSE.opencode-rune`); the registries and the concrete `Shell` are ghost-tv's.

#![forbid(unsafe_code)]

pub mod commands;
pub mod host;
mod intent;
pub mod overlay;
pub mod palette;
pub mod registry;
pub mod scheduler;
pub mod slots;
mod validate;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

pub use commands::{CommandEntry, Title};
pub use host::{Feedback, Host, Navigation, Overlays, Pending, SettingsStore, Tasks, Vault, VaultError, VaultKey};
pub use intent::IntentFn;
pub use overlay::{
    EscapeBand, EscapeLayer, KeyBand, OverlayDispatcher, OverlayEffect, OverlayEntry, OverlayEvent, OverlayKind, OverlayLayer,
    OverlayRegistration, OverlayStack,
};
pub use palette::{Lead, Listing, PaletteRow, PaletteSource, Trail};
pub use registry::{
    AccountProvider, AccountStatus, Control, ControlFn, ModeEntry, NoteFn, PageEntry, Profile, SectionBody, SettingRow, SettingsPageEntry,
    SettingsSection, SidebarEntry, TextFn, ViewFn,
};
pub use scheduler::{CloseFn, LifecycleScheduler, Phase, Scheduled, SetupFn, Stage, SystemFn, VisibilityFn};
pub use slots::{Slot, StateSlots};
pub use validate::KernelError;

/// The window's stages, in order: the shell declares them ([`Builder::stages`]) and every module
/// schedules into them.
pub mod stage {
    use crate::{Phase, Stage};

    /// External inputs: worker replies, threads' results, the player, timers.
    pub const INGEST: Stage = Stage::new(Phase::Ingest, "ingest");
    /// Follow-ups once inputs are in (timers that hide things).
    pub const REACT: Stage = Stage::new(Phase::React, "react");
    /// Writing what changed.
    pub const PERSIST: Stage = Stage::new(Phase::Persist, "persist");
}

/// The window's key bands, in dispatch order: the shell declares them ([`Builder::key_bands`]) and modules handle
/// keys in them.
pub mod band {
    use crate::KeyBand;

    /// Keys the shell answers from anywhere, even while typing (Ctrl+K, Ctrl+P).
    pub const GLOBAL: KeyBand = KeyBand::new("global");
    /// An open overlay's keys (Escape closes it).
    pub const OVERLAY: KeyBand = KeyBand::new("overlay");
    /// The page's keys: the settings page, the player, navigation.
    pub const PAGE: KeyBand = KeyBand::new("page");
    /// What nothing above took: a transitional module's own window keys (stream-legacy's).
    pub const LOW: KeyBand = KeyBand::new("low");
}

/// The window's root state (rune's `AppSpec<Shell>`).
pub struct Shell {
    /// The registries, resolved at build and read-only after.
    pub kernel: Kernel,
    /// Every module's state.
    pub slots: StateSlots,
    pub env: Env,
}

/// What the window runs in.
#[derive(Clone, Default)]
pub struct Env {
    /// A headless run (`--snap`, tests): no threads, processes, files or keyring.
    pub headless: bool,
    /// Set by [`Shell::setup`].
    pub waker: Option<rune::Waker>,
}

impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Env").field("headless", &self.headless).field("waker", &self.waker.is_some()).finish()
    }
}

/// A product area: it registers what it brings, and nothing else names it.
pub trait Module: Sync {
    /// kebab-case, unique (later, the `modules/<id>` crate's suffix).
    fn id(&self) -> &'static str;
    fn register(&self, b: &mut Builder);
}

/// Where the app's [`Host`] lives in the shell.
#[derive(Clone, Copy)]
pub struct HostLens {
    pub get: fn(&Shell) -> &dyn Host,
    pub get_mut: fn(&mut Shell) -> &mut dyn Host,
}

/// Every registration, as built and validated. Shared (O(1) clones), so a registered callback can
/// get `&mut Shell` while its entry is borrowed from the registry.
#[derive(Default)]
struct Registry {
    modules: Vec<&'static str>,
    modes: Vec<ModeEntry>,
    sidebar: Vec<SidebarEntry>,
    pages: Vec<PageEntry>,
    commands: Vec<CommandEntry>,
    sources: Vec<PaletteSource>,
    settings_pages: Vec<SettingsPageEntry>,
    sections: Vec<SettingsSection>,
    rows: Vec<SettingRow>,
    accounts: Vec<AccountProvider>,
    key_bands: Vec<KeyBand>,
    scheduler: LifecycleScheduler<Shell>,
    dispatcher: OverlayDispatcher<Shell>,
    intents: intent::Intents,
    host: Option<HostLens>,
}

/// The resolved registries. Read-only; cloning shares them.
#[derive(Clone, Default)]
pub struct Kernel {
    reg: Arc<Registry>,
}

impl Kernel {
    /// Module ids, in registration order.
    pub fn modules(&self) -> &[&'static str] {
        &self.reg.modules
    }

    /// Modes by `order`.
    pub fn modes(&self) -> &[ModeEntry] {
        &self.reg.modes
    }

    pub fn mode(&self, id: &str) -> Option<&ModeEntry> {
        self.reg.modes.iter().find(|m| m.id == id)
    }

    /// `mode`'s sidebar entries by group, then order.
    pub fn sidebar(&self, mode: &str) -> impl Iterator<Item = &SidebarEntry> + '_ {
        let mode = mode.to_owned();
        self.reg.sidebar.iter().filter(move |e| e.mode == mode)
    }

    pub fn page(&self, id: &str) -> Option<&PageEntry> {
        self.reg.pages.iter().find(|p| p.id == id)
    }

    /// Commands by `order` (ties in registration order).
    pub fn commands(&self) -> &[CommandEntry] {
        &self.reg.commands
    }

    pub fn command(&self, id: &str) -> Option<&CommandEntry> {
        self.reg.commands.iter().find(|c| c.id == id)
    }

    /// Palette sources by `order`.
    pub fn palette_sources(&self) -> &[PaletteSource] {
        &self.reg.sources
    }

    pub fn palette_source(&self, id: &str) -> Option<&PaletteSource> {
        self.reg.sources.iter().find(|p| p.id == id)
    }

    /// The settings rail's pages, by group, then order.
    pub fn settings_pages(&self) -> &[SettingsPageEntry] {
        &self.reg.settings_pages
    }

    pub fn settings_page(&self, id: &str) -> Option<&SettingsPageEntry> {
        self.reg.settings_pages.iter().find(|p| p.id == id)
    }

    /// Every section, page by page in the rail's order, by `order` on each.
    pub fn sections(&self) -> &[SettingsSection] {
        &self.reg.sections
    }

    pub fn section(&self, id: &str) -> Option<&SettingsSection> {
        self.reg.sections.iter().find(|x| x.id == id)
    }

    /// Every row, section by section in [`Self::sections`]' order, by `order` in each.
    pub fn rows(&self) -> &[SettingRow] {
        &self.reg.rows
    }

    pub fn row(&self, id: &str) -> Option<&SettingRow> {
        self.reg.rows.iter().find(|r| r.id == id)
    }

    /// Account providers by `order`.
    pub fn accounts(&self) -> &[AccountProvider] {
        &self.reg.accounts
    }

    pub fn account(&self, id: &str) -> Option<&AccountProvider> {
        self.reg.accounts.iter().find(|a| a.id == id)
    }

    /// The key bands, in dispatch order.
    pub fn key_bands(&self) -> &[KeyBand] {
        &self.reg.key_bands
    }

    pub fn scheduler(&self) -> &LifecycleScheduler<Shell> {
        &self.reg.scheduler
    }

    pub fn overlays(&self) -> &OverlayDispatcher<Shell> {
        &self.reg.dispatcher
    }

    /// How many modules handle intent type `I` (its fallback not counted).
    pub fn intent_handlers<I: 'static>(&self) -> usize {
        self.reg.intents.handlers::<I>()
    }
}

impl fmt::Debug for Kernel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kernel")
            .field("modules", &self.reg.modules)
            .field("commands", &self.reg.commands.len())
            .field("settings_rows", &self.reg.rows.len())
            .field("scheduler", &self.reg.scheduler)
            .field("overlays", &self.reg.dispatcher)
            .finish_non_exhaustive()
    }
}

impl Shell {
    pub fn builder() -> Builder {
        Builder::default()
    }

    /// The app's services. Panics if the app registered none (a start-up mistake).
    pub fn host(&mut self) -> &mut dyn Host {
        match self.kernel.reg.host {
            Some(lens) => (lens.get_mut)(self),
            None => no_host(),
        }
    }

    pub fn host_ref(&self) -> &dyn Host {
        match self.kernel.reg.host {
            Some(lens) => (lens.get)(self),
            None => no_host(),
        }
    }

    /// The window is up: keeps its waker and runs every setup hook, in registration order.
    pub fn setup(&mut self, waker: rune::Waker) {
        self.env.waker = Some(waker.clone());
        let kernel = self.kernel.clone();
        kernel.reg.scheduler.run_setup(self, waker);
    }

    /// One frame's systems, phase by phase. True when any reported a change.
    pub fn poll(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        let kernel = self.kernel.clone();
        kernel.reg.scheduler.run_all(self, now, tx)
    }

    pub fn visibility(&mut self, shown: bool, tx: &mut rune::Tx) {
        let kernel = self.kernel.clone();
        kernel.reg.scheduler.run_visibility(self, shown, tx);
    }

    /// The window is closing: every close hook, in registration order.
    pub fn close(&mut self) {
        let kernel = self.kernel.clone();
        kernel.reg.scheduler.run_close(self);
    }

    /// A key, offered to each key band in order until a handler takes it.
    pub fn key(&mut self, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
        let kernel = self.kernel.clone();
        kernel.reg.key_bands.iter().any(|band| kernel.reg.dispatcher.handle_key_band(*band, self, ev, tx))
    }

    /// Every registered overlay's elements in `layer`, bottom to top.
    pub fn render_layer(&self, layer: OverlayLayer, cx: &mut rune::Cx<Shell>) -> Vec<rune::El> {
        self.kernel.reg.dispatcher.render_layer(layer, self, cx)
    }

    /// Offers `intent` to its type's handlers in registration order, then its fallback, until one
    /// takes it. False when nobody did: the caller falls back (or says it can't).
    pub fn emit<I: 'static>(&mut self, intent: &I, tx: &mut rune::Tx) -> bool {
        let kernel = self.kernel.clone();
        kernel.reg.intents.chain::<I>().any(|handle| handle(self, intent, tx))
    }

    /// Runs command `id` if it is registered and available now.
    pub fn run_command(&mut self, id: &str, tx: &mut rune::Tx) -> bool {
        let kernel = self.kernel.clone();
        match kernel.command(id) {
            Some(c) if c.available(self) => {
                (c.run)(self, tx);
                true
            }
            _ => false,
        }
    }
}

#[cold]
fn no_host() -> ! {
    panic!("ghost-kernel: no Host registered; the app calls Builder::host once with where its services live")
}

impl fmt::Debug for Shell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shell").field("kernel", &self.kernel).field("slots", &self.slots).field("env", &self.env).finish()
    }
}

/// Collects every module's registrations, then validates and resolves them into a [`Shell`].
#[derive(Default)]
pub struct Builder {
    reg: Registry,
    slots: StateSlots,
    stages: Vec<Stage>,
}

impl Builder {
    /// Registers `module` (its id once: a second module with the same id is an error at build).
    pub fn module(&mut self, module: &dyn Module) -> &mut Self {
        self.reg.modules.push(module.id());
        module.register(self);
        self
    }

    /// A tracked slot seeded with `T::default()`.
    pub fn slot<T: Default + 'static>(&mut self, slot: &'static Slot<T>) -> &mut Self {
        self.slots.insert(slot, T::default());
        self
    }

    /// A tracked slot seeded with `value`.
    pub fn slot_with<T: 'static>(&mut self, slot: &'static Slot<T>, value: T) -> &mut Self {
        self.slots.insert(slot, value);
        self
    }

    /// Declares stages in execution order (within their phase).
    pub fn stages(&mut self, stages: &[Stage]) -> &mut Self {
        self.stages.extend_from_slice(stages);
        self.reg.scheduler.add_stages(stages);
        self
    }

    /// A per-frame system in a declared `stage`; chain `.after(…)` for order inside it.
    pub fn schedule(&mut self, stage: Stage, name: &'static str, run: SystemFn<Shell>) -> Scheduled<'_, Shell> {
        self.reg.scheduler.schedule(stage, name, run)
    }

    /// Runs once the window is up, with its waker.
    pub fn setup(&mut self, name: &'static str, f: SetupFn<Shell>) -> &mut Self {
        self.reg.scheduler.add_setup(name, f);
        self
    }

    pub fn visibility(&mut self, name: &'static str, f: VisibilityFn<Shell>) -> &mut Self {
        self.reg.scheduler.add_visibility(name, f);
        self
    }

    /// Runs as the window closes.
    pub fn close(&mut self, name: &'static str, f: CloseFn<Shell>) -> &mut Self {
        self.reg.scheduler.add_close(name, f);
        self
    }

    /// Visual layers, bottom to top.
    pub fn overlay_layers(&mut self, layers: &[OverlayLayer]) -> &mut Self {
        self.reg.dispatcher.add_layers(layers);
        self
    }

    /// Key bands, in dispatch order: [`Shell::key`] offers a key to each in turn.
    pub fn key_bands(&mut self, bands: &[KeyBand]) -> &mut Self {
        self.reg.key_bands.extend_from_slice(bands);
        self.reg.dispatcher.add_key_bands(bands);
        self
    }

    pub fn escape_bands(&mut self, bands: &[EscapeBand]) -> &mut Self {
        self.reg.dispatcher.add_escape_bands(bands);
        self
    }

    /// An overlay (render, keys, dismiss) or a key handler in a band.
    pub fn overlay(&mut self, reg: OverlayRegistration<Shell>) -> &mut Self {
        self.reg.dispatcher.register_overlay(reg);
        self
    }

    pub fn escape_layer(&mut self, layer: EscapeLayer<Shell>) -> &mut Self {
        self.reg.dispatcher.register_escape_layer(layer);
        self
    }

    pub fn command(&mut self, entry: CommandEntry) -> &mut Self {
        self.reg.commands.push(entry);
        self
    }

    pub fn palette_source(&mut self, source: PaletteSource) -> &mut Self {
        self.reg.sources.push(source);
        self
    }

    pub fn mode(&mut self, mode: ModeEntry) -> &mut Self {
        self.reg.modes.push(mode);
        self
    }

    pub fn sidebar(&mut self, entry: SidebarEntry) -> &mut Self {
        self.reg.sidebar.push(entry);
        self
    }

    pub fn page(&mut self, page: PageEntry) -> &mut Self {
        self.reg.pages.push(page);
        self
    }

    pub fn settings_page(&mut self, page: SettingsPageEntry) -> &mut Self {
        self.reg.settings_pages.push(page);
        self
    }

    pub fn settings_section(&mut self, section: SettingsSection) -> &mut Self {
        self.reg.sections.push(section);
        self
    }

    pub fn setting(&mut self, row: SettingRow) -> &mut Self {
        self.reg.rows.push(row);
        self
    }

    pub fn account(&mut self, provider: AccountProvider) -> &mut Self {
        self.reg.accounts.push(provider);
        self
    }

    /// A handler for intent type `I` ([`Shell::emit`]): offered each one after the handlers
    /// registered before it.
    pub fn on_intent<I: 'static>(&mut self, handler: IntentFn<I>) -> &mut Self {
        self.reg.intents.on(handler);
        self
    }

    /// What `I` does when no handler takes it (one per type, usually the shell's: a second is an
    /// error at build).
    pub fn intent_fallback<I: 'static>(&mut self, fallback: IntentFn<I>) -> &mut Self {
        self.reg.intents.fallback(fallback);
        self
    }

    /// Where the app's [`Host`] lives (once).
    pub fn host(&mut self, get: fn(&Shell) -> &dyn Host, get_mut: fn(&mut Shell) -> &mut dyn Host) -> &mut Self {
        self.reg.host = Some(HostLens { get, get_mut });
        self
    }

    /// Every registration mistake that ids and references show (the scheduler and overlay
    /// dispatcher check their own graphs in [`Self::build`]).
    pub fn validate(&self) -> Result<(), Vec<KernelError>> {
        validate::registry(&self.reg)
    }

    /// Validates, orders and resolves everything into the window's [`Shell`].
    ///
    /// Panics on any registration mistake, listing them all: a duplicate id, an unknown mode,
    /// page, section or band, a dependency cycle between systems or overlays, an edge into a
    /// later stage, layer or band. These are start-up programming errors; nothing is half-built.
    pub fn build(mut self, env: Env) -> Shell {
        if let Err(errors) = self.validate() {
            let list: Vec<String> = errors.iter().map(|e| format!("  - {e}")).collect();
            panic!("ghost-kernel: {} registration error(s):\n{}", errors.len(), list.join("\n"));
        }
        let reg = &mut self.reg;
        reg.modes.sort_by_key(|m| m.order);
        reg.commands.sort_by_key(|c| c.order);
        reg.sources.sort_by_key(|p| p.order);
        reg.accounts.sort_by_key(|a| a.order);
        reg.settings_pages.sort_by_key(|p| (p.group, p.order));
        let mode_rank = |id: &str| reg.modes.iter().position(|m| m.id == id).unwrap_or(usize::MAX);
        let mut sidebar = std::mem::take(&mut reg.sidebar);
        sidebar.sort_by_key(|e| (mode_rank(e.mode), e.group, e.order));
        reg.sidebar = sidebar;
        let page_rank = |id: &str| reg.settings_pages.iter().position(|p| p.id == id).unwrap_or(usize::MAX);
        let mut sections = std::mem::take(&mut reg.sections);
        sections.sort_by_key(|x| (page_rank(x.page), x.order));
        reg.sections = sections;
        let section_rank = |id: &str| reg.sections.iter().position(|x| x.id == id).unwrap_or(usize::MAX);
        let mut rows = std::mem::take(&mut reg.rows);
        rows.sort_by_key(|r| (section_rank(r.section), r.order));
        reg.rows = rows;
        reg.scheduler.resolve();
        reg.dispatcher.resolve();
        Shell { kernel: Kernel { reg: Arc::new(self.reg) }, slots: self.slots, env }
    }
}

/// Ids `items` repeats, each once.
fn repeated<'a>(items: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in items {
        if !seen.insert(id) && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

#[cfg(test)]
mod tests;
