//! YouTube (docs/architecture-plan.md §5): the YouTube.js worker and its protocol, yt-dlp as the
//! player's source, the account and the channel and watch pages' details, YouTube's browse pages
//! (the grid, Shorts, a channel's header), and what it registers: its mode, guide, page, palette
//! commands and search, account, settings rows and the frame's catalog and sign-in systems.
//!
//! It depends on no other module (scripts/arch-check.ts rule 2). What it needs of the window
//! (navigation, the player, the Connect dialog, the shared search field, the theme) the app hands
//! it as a [`Window`] when it lists the module; the app holds YouTube's state ([`YouTube`]) among
//! the rest of its own until navigation and the player move into the shell's slots.

#![forbid(unsafe_code)]

pub mod js_runtime;
pub mod protocol;
pub mod resolve;
pub mod ui;
pub mod worker;

mod page;
mod state;

pub use page::{FeedView, Page};
pub use state::{Account, ChannelPage, Remote, WatchDetails, YouTube};

use ghost_images::Images;
use ghost_kernel::{
    AccountProvider, AccountStatus, Builder, CommandEntry, ControlFn, Lead, Listing, Module, ModeEntry, PageEntry, PaletteRow, PaletteSource, Profile,
    SettingRow, Shell, SidebarEntry, Slot, SystemFn, Trail, stage,
};
use ghost_ui::icons;
use media_ui::card::Cards;
use media_ui::grid::More;
use protocol::Section;
use rune::{Cx, El, Tx};
use rune_kit::Kit;
use std::process::Command;

pub const MODE: &str = "youtube";
pub use protocol::IMAGE_HOSTS;

/// Where the module's errors go (the app's crash and error reports), for its threads too.
#[derive(Clone, Copy)]
pub struct Reports {
    /// Something failed that the person saw: `(area, summary, detail)`.
    pub error: fn(&'static str, &str, Option<&str>),
    /// Something went wrong that YouTube recovers from: `(area, message)`.
    pub breadcrumb: fn(&'static str, &str),
    /// Starts timing an operation (`name`, `op`); [`Trace::finish`] ends it.
    pub trace: fn(&str, &str) -> Trace,
    /// The command that runs the worker (with reporting on or off, as the app decided).
    pub command: fn(&worker::WorkerProgram) -> Command,
}

impl Reports {
    /// Reports nothing; the worker runs under plain `node`, or as it is when compiled (tests).
    pub const NONE: Reports = Reports {
        error: |_, _, _| {},
        breadcrumb: |_, _| {},
        trace: |_, _| Trace::none(),
        command: |program| match program {
            worker::WorkerProgram::Script(script) => {
                let mut cmd = Command::new("node");
                cmd.arg(script);
                cmd
            }
            worker::WorkerProgram::Compiled(exe) => Command::new(exe),
        },
    };
}

/// A timed operation; finish it with whether it went well.
pub struct Trace(Option<Box<dyn FnOnce(bool)>>);

impl Trace {
    pub fn new(finish: impl FnOnce(bool) + 'static) -> Self {
        Self(Some(Box::new(finish)))
    }

    pub fn none() -> Self {
        Self(None)
    }

    pub fn finish(mut self, ok: bool) {
        if let Some(f) = self.0.take() {
            f(ok);
        }
    }
}

/// What the module asks of the window it's in: where its state and the feed on screen are, the
/// theme and images, and the window's navigation, player, dialogs and settings. Plain functions,
/// so the module's registrations and views reach them from the shell alone.
#[derive(Clone, Copy)]
pub struct Window {
    pub state: fn(&Shell) -> &YouTube,
    /// The feed on screen, when it's a YouTube page.
    pub feed: fn(&Shell) -> Option<FeedView<'_>>,
    pub images: fn(&Shell) -> Option<&Images>,
    pub kit: fn(&Shell, &Cx<Shell>) -> &'static Kit,
    /// Opens a page, remembering the one on screen for Back.
    pub open: fn(&mut Shell, Page),
    /// Whether `page` is the page on screen (a guide entry is picked then).
    pub selected: fn(&Shell, &Page) -> bool,
    /// Searches for what's typed (the window's search field, in either mode).
    pub search: fn(&mut Shell, &str, &mut Tx),
    /// What a card does (play, queue, resolve ahead while rested on, open its channel).
    pub cards: Cards,
    /// The paging row under a feed's cards.
    pub more: More,
    /// The Connect dialog, on YouTube.
    pub connect: fn(&mut Shell),
    pub sign_out: fn(&mut Shell),
    pub cancel_sign_in: fn(&mut Shell),
    /// The worker's replies and the saved session; the sign-in window and search suggestions.
    /// The app routes the worker's replies, which also serve its search field and other services'
    /// browser reads (`browser_signin::ReadSession`, Twitch's perks), so these run there.
    pub catalog: SystemFn<Shell>,
    pub sign_in: SystemFn<Shell>,
    /// "Use my account if YouTube asks" (kept with the app's settings).
    pub bot_check: fn(&Shell) -> bool,
    pub toggle_bot_check: fn(&mut Shell),
    pub bot_check_control: ControlFn,
    /// An account row's description and button (the settings page's).
    pub identity: fn(&Shell, &str, &str) -> String,
    pub account_button: fn(&Shell, &str, &mut Cx<Shell>) -> El,
}

/// The window the module runs in (set when it registers).
pub static WINDOW: Slot<Window> = Slot::new();

/// The module's [`Window`].
pub fn window(s: &Shell) -> Window {
    *s.slots.get(&WINDOW)
}

/// YouTube's state.
pub fn state(s: &Shell) -> &YouTube {
    (window(s).state)(s)
}

/// The module, in the window the app hands it.
pub struct Youtube {
    pub window: Window,
}

fn here(s: &Shell) -> bool {
    s.host_ref().mode() == MODE
}

fn signed_in_here(s: &Shell) -> bool {
    here(s) && state(s).signed_in()
}

/// A guide entry that opens `$page` and is picked while it's on screen.
macro_rules! nav {
    ($id:literal, $group:literal, $heading:expr, $order:literal, $label:literal, $icon:expr, $page:expr) => {
        SidebarEntry {
            id: $id,
            mode: MODE,
            group: $group,
            heading: $heading,
            label: $label,
            icon: $icon,
            order: $order,
            open: |s| (window(s).open)(s, $page),
            selected: |s| (window(s).selected)(s, &$page),
        }
    };
}

/// A section's palette command: opens it, signed in, in YouTube mode.
fn section(id: &'static str, title: &'static str, order: u16, icon: &'static rune::Icon, open: fn(&mut Shell, &mut Tx)) -> CommandEntry {
    CommandEntry::new(id, title, order, open).keywords("go open page feed").icon(icon).when(signed_in_here)
}

impl Module for Youtube {
    fn id(&self) -> &'static str {
        "youtube"
    }

    fn register(&self, b: &mut Builder) {
        b.slot_with(&WINDOW, self.window);
        b.mode(ModeEntry { id: MODE, label: "YouTube", icon: &icons::YOUTUBE, order: 10, page: "youtube.browse", visible: None })
            .page(PageEntry { id: "youtube.browse", view: ui::page });
        b.sidebar(nav!("youtube.home", 0, None, 0, "Home", &icons::HOME, Page::Section(Section::Home)))
            .sidebar(nav!("youtube.shorts", 0, None, 10, "Shorts", &icons::SHORTS, Page::Section(Section::Shorts)))
            .sidebar(nav!("youtube.subscriptions", 0, None, 20, "Subscriptions", &icons::SUBSCRIPTIONS, Page::Section(Section::Subscriptions)))
            .sidebar(nav!("youtube.history", 1, Some("You"), 0, "History", &icons::HISTORY, Page::Section(Section::History)))
            .sidebar(nav!("youtube.watch-later", 1, Some("You"), 10, "Watch later", &icons::WATCH_LATER, Page::Section(Section::WatchLater)))
            .sidebar(nav!("youtube.liked", 1, Some("You"), 20, "Liked videos", &icons::LIKED, Page::Section(Section::Liked)));
        let not = |_: &Shell| false;
        b.command(section("section-home", "Home", 100, &icons::HOME, |s, _| (window(s).open)(s, Page::Section(Section::Home))))
            .command(section("section-subscriptions", "Subscriptions", 110, &icons::SUBSCRIPTIONS, |s, _| (window(s).open)(s, Page::Section(Section::Subscriptions))))
            .command(section("section-shorts", "Shorts", 120, &icons::SHORTS, |s, _| (window(s).open)(s, Page::Section(Section::Shorts))).featured(not))
            .command(section("section-history", "History", 130, &icons::HISTORY, |s, _| (window(s).open)(s, Page::Section(Section::History))).featured(not))
            .command(section("section-watchlater", "Watch later", 140, &icons::WATCH_LATER, |s, _| (window(s).open)(s, Page::Section(Section::WatchLater))).featured(not))
            .command(section("section-liked", "Liked videos", 150, &icons::LIKED, |s, _| (window(s).open)(s, Page::Section(Section::Liked))).featured(not))
            .command(
                CommandEntry::new("switchmode-youtube", "Switch to YouTube", 300, |s, _| s.host().set_mode(MODE))
                    .keywords("mode service youtube twitch")
                    .icon(&icons::YOUTUBE)
                    .when(|s| !here(s)),
            )
            .command(
                CommandEntry::new("signout-youtube", "Sign out of YouTube", 910, |s, _| (window(s).sign_out)(s))
                    .keywords("account login log")
                    .icon(&icons::SIGN_OUT)
                    .when(signed_in_here)
                    .featured(not),
            );
        b.palette_source(PaletteSource { id: "youtube.search", order: 90, listing: Listing::Last, limit: None, rows: search_row, run: search });
        b.account(AccountProvider {
            id: "youtube",
            mode: MODE,
            label: "YouTube",
            order: 10,
            status,
            sign_in: |s| (window(s).connect)(s),
            sign_out: |s| (window(s).sign_out)(s),
            cancel: |s| (window(s).cancel_sign_in)(s),
            button: |s, cx| ui::account_button(s, (window(s).kit)(s, cx)),
        });
        b.setting(
            SettingRow::new(
                "account-on-bot-check",
                "playback",
                30,
                "Use my account if YouTube asks",
                "When YouTube's \u{201c}confirm you're not a bot\u{201d} check blocks a video you clicked, retry it signed in. \
                 Only then, and never for background loading. yt-dlp warns that heavy signed-in use can get an account restricted.",
                "sign in signed cookie session bot check retry yt-dlp",
            )
            .detail(|s| on_off((window(s).bot_check)(s)))
            .apply(|s, _| (window(s).toggle_bot_check)(s))
            .control(self.window.bot_check_control),
        )
        .setting(
            SettingRow::new(
                "account-youtube",
                "accounts",
                0,
                "YouTube",
                "Home, Subscriptions and your library. Search works without it.",
                "google sign in sign out login import browser cookies",
            )
            .describe(|s| (window(s).identity)(s, MODE, "Home, Subscriptions and your library. Search works without it."))
            .control(|s, cx, _| (window(s).account_button)(s, MODE, cx)),
        );
        b.schedule(stage::INGEST, "youtube.catalog", self.window.catalog);
        b.schedule(stage::INGEST, "youtube.sign-in", self.window.sign_in).after("youtube.catalog");
    }
}

/// What the sign-in window says once it's been open too long.
pub fn timed_out(finish: browser_signin::Finish) -> &'static str {
    match finish {
        browser_signin::Finish::ClosesItself => "Signing in timed out. Try again.",
        browser_signin::Finish::PersonCloses => {
            "Signing in timed out: the sign-in is only read once the browser window is closed. Try again, and close the window once you're signed in."
        }
    }
}

fn on_off(on: bool) -> String {
    if on { "On" } else { "Off" }.into()
}

fn status(s: &Shell) -> AccountStatus {
    status_of(state(s))
}

/// Where the YouTube account stands (the Connect dialog reads it too).
pub fn status_of(yt: &YouTube) -> AccountStatus {
    match &yt.account {
        Account::SignedIn { name, handle, avatar, .. } => AccountStatus::SignedIn(Profile {
            name: name.clone(),
            secondary: if handle.is_empty() { "YouTube".to_owned() } else { handle.clone() },
            avatar: avatar.clone(),
        }),
        Account::SignedOut { .. } => AccountStatus::SignedOut,
        Account::SigningIn { .. } | Account::Importing { .. } => AccountStatus::Busy { cancellable: true },
        Account::Connecting { .. } | Account::Restoring { .. } => AccountStatus::Busy { cancellable: false },
    }
}

/// The palette's last row in YouTube mode: search YouTube for what's typed.
fn search_row(s: &Shell, query: &str) -> Vec<PaletteRow> {
    if !here(s) {
        return Vec::new();
    }
    let title = format!("Search YouTube for \u{201c}{query}\u{201d}");
    let mut row = PaletteRow::new("search-for".into(), "Search", title, String::new(), Lead::Icon(&icons::SEARCH), Trail::None);
    row.score = i32::MIN;
    vec![row]
}

/// Searches for `query` (the window's search, in either mode).
fn search(s: &mut Shell, _: &PaletteRow, query: &str, tx: &mut Tx) {
    (window(s).search)(s, query.trim(), tx);
}

#[cfg(test)]
mod tests {
    use browser_signin::Finish;

    #[test]
    fn a_timed_out_window_reminds_to_close_it_where_it_does_not_close_itself() {
        assert_eq!(super::timed_out(Finish::ClosesItself), "Signing in timed out. Try again.");
        assert!(super::timed_out(Finish::PersonCloses).contains("close the window once you're signed in"));
    }
}
