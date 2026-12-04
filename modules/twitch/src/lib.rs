//! Twitch (docs/architecture-plan.md §5): live streams relayed by Streamlink ([`relay`]), the
//! account's device sign-in and Helix through `twitch_core`, the web session that gives Streamlink
//! the account's perks, Twitch's browse pages, and its mode, guide, page, palette commands, search,
//! account and settings rows.
//!
//! It depends on no other module (scripts/arch-check.ts rule 2): it reads a browser's session by
//! emitting `browser_signin::ReadSession` and opens chat with `media_core::OpenChat`. What it needs
//! of the window the app hands it as a [`Window`]; the app holds its state ([`Twitch`]).

#![forbid(unsafe_code)]

pub mod lang;
pub mod relay;
pub mod ui;

mod avatars;
mod page;
mod state;

pub use page::{FeedView, Page};
pub use state::{Batch, IMAGE_HOSTS, Listing, Matches, Secrets, Twitch, UNCONFIGURED, Update};
pub use twitch_core::{auth, channel_in, channel_video, helix, web};

use browser_signin::{ReadFrom, ReadSession, SessionRead, Site};
use ghost_images::Images;
use ghost_kernel::{
    AccountProvider, AccountStatus, Builder, CommandEntry, Lead, Listing as PaletteListing, Module, ModeEntry, PageEntry, PaletteRow, PaletteSource,
    Profile, SettingRow, Shell, SidebarEntry, Slot, SystemFn, Trail, stage,
};
use ghost_ui::icons;
use media_core::OpenChat;
use media_ui::card::Cards;
use media_ui::grid::More;
use rune::{Cx, El, Tx};
use rune_kit::Kit;
use std::time::Duration;
use twitch_core::web::Web;

pub const MODE: &str = "twitch";

const PERKS: &str = "Off: streams play signed out of Twitch (ghost-tv still filters ads). Import your twitch.tv session from a browser \
                     so Streamlink plays as you: Turbo and subscriptions skip ads, subscriber-only streams open.";

/// What the module asks of the window it's in: where its state and the feed on screen are, the
/// theme and images, and the window's navigation, player, dialogs and settings. Plain functions,
/// so the module's registrations and views reach them from the shell alone.
#[derive(Clone, Copy)]
pub struct Window {
    pub state: fn(&Shell) -> &Twitch,
    pub state_mut: fn(&mut Shell) -> &mut Twitch,
    /// The feed on screen, when it's a Twitch page.
    pub feed: fn(&Shell) -> Option<FeedView<'_>>,
    pub images: fn(&Shell) -> Option<&Images>,
    pub kit: fn(&Shell, &Cx<Shell>) -> &'static Kit,
    /// Opens a page, remembering the one on screen for Back.
    pub open: fn(&mut Shell, Page),
    /// Whether `page` is the page on screen (a guide entry is picked then).
    pub selected: fn(&Shell, &Page) -> bool,
    /// Searches for what's typed (the window's search field, in either mode).
    pub search: fn(&mut Shell, &str, &mut Tx),
    /// What a card does (play, queue, open its channel).
    pub cards: Cards,
    /// The paging row under a feed's cards.
    pub more: More,
    /// The Twitch channel whose page or stream is on screen.
    pub on_screen: fn(&Shell) -> Option<String>,
    /// The Twitch channel whose stream the watch page plays (its chat opens).
    pub watching: fn(&Shell) -> Option<String>,
    /// The Connect dialog on Twitch, and on its perks.
    pub connect: fn(&mut Shell),
    pub perks: fn(&mut Shell),
    /// Signs out (both sign-ins) and reloads the Twitch page on screen.
    pub sign_out: fn(&mut Shell),
    /// Stops whichever sign-in runs (the code, the window, an import), or only the perks'.
    pub cancel_sign_in: fn(&mut Shell),
    pub cancel_perks: fn(&mut Shell),
    /// The account and feed pages, and the watched stream's Streamlink run (the app holds the
    /// feed, the search field and the player, so this runs there).
    pub poll: SystemFn<Shell>,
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

/// Twitch's state.
pub fn state(s: &Shell) -> &Twitch {
    (window(s).state)(s)
}

pub fn state_mut(s: &mut Shell) -> &mut Twitch {
    (window(s).state_mut)(s)
}

/// The module, in the window the app hands it.
pub struct TwitchModule {
    pub window: Window,
}

fn here(s: &Shell) -> bool {
    s.host_ref().mode() == MODE
}

/// A guide entry that opens `$page` and is picked while it's on screen.
macro_rules! nav {
    ($id:literal, $order:literal, $label:literal, $icon:expr, $page:expr) => {
        SidebarEntry {
            id: $id,
            mode: MODE,
            group: 0,
            heading: None,
            label: $label,
            icon: $icon,
            order: $order,
            open: |s| (window(s).open)(s, $page),
            selected: |s| (window(s).selected)(s, &$page),
        }
    };
}

impl Module for TwitchModule {
    fn id(&self) -> &'static str {
        "twitch"
    }

    fn register(&self, b: &mut Builder) {
        b.slot_with(&WINDOW, self.window);
        b.mode(ModeEntry { id: MODE, label: "Twitch", icon: &icons::TWITCH, order: 20, page: "twitch.browse", visible: None })
            .page(PageEntry { id: "twitch.browse", view: ui::page });
        b.sidebar(nav!("twitch.following", 0, "Following", &icons::SUBSCRIPTIONS, Page::Following))
            .sidebar(nav!("twitch.browse", 10, "Browse", &icons::BROWSE, Page::Browse))
            .sidebar(nav!("twitch.streams", 20, "Streams", &icons::BROADCAST, Page::Streams { language: None }))
            .sidebar(nav!("twitch.channels", 30, "Channels", &icons::CHANNELS, Page::Channels));
        commands(b);
        b.palette_source(PaletteSource { id: "twitch.search", order: 91, listing: PaletteListing::Last, limit: None, rows: search_row, run: search });
        b.account(AccountProvider {
            id: "twitch",
            mode: MODE,
            label: "Twitch",
            order: 20,
            status,
            sign_in: |s| (window(s).connect)(s),
            sign_out: |s| (window(s).sign_out)(s),
            cancel: |s| (window(s).cancel_sign_in)(s),
            button: |s, cx| ui::account(s, (window(s).kit)(s, cx)),
        });
        b.setting(
            SettingRow::new("account-twitch", "accounts", 10, "Twitch", "Following: the channels you follow that are live.", "sign in sign out login import browser")
                .describe(describe_account)
                .control(|s, cx, _| (window(s).account_button)(s, MODE, cx)),
        )
        .setting(
            SettingRow::new(
                "twitch-perks",
                "accounts",
                20,
                "Twitch perks",
                PERKS,
                "turbo subscription sub ad-free ads auth-token streamlink web session import browser cookies",
            )
            .describe(describe_perks)
            .control(ui::perks_control),
        );
        b.schedule(stage::INGEST, "twitch.poll", self.window.poll).after("watch.streams");
        b.schedule(stage::INGEST, "twitch.sign-in", poll_window).after("twitch.poll");
        b.on_intent(|s, read: &SessionRead, _| state_mut(s).session_read(read));
    }
}

fn commands(b: &mut Builder) {
    let not = |_: &Shell| false;
    b.command(
        CommandEntry::new("following", "Following", 200, |s, _| (window(s).open)(s, Page::Following))
            .keywords("go open page feed")
            .icon(&icons::SUBSCRIPTIONS)
            .when(here),
    )
    .command(
        CommandEntry::new("twitchbrowse", "Browse categories", 210, |s, _| (window(s).open)(s, Page::Browse))
            .keywords("twitch games categories directory go open page")
            .icon(&icons::BROWSE)
            .when(here),
    )
    .command(
        CommandEntry::new("twitchstreams", "Live streams", 220, |s, _| open_streams(s))
            .keywords("twitch top live streams popular go open page")
            .icon(&icons::BROADCAST)
            .when(here),
    )
    .command(
        CommandEntry::new("twitchchannels", "Channels you follow", 230, |s, _| (window(s).open)(s, Page::Channels))
            .keywords("twitch followed following offline go open page")
            .icon(&icons::CHANNELS)
            .when(here),
    )
    .command(
        CommandEntry::new("openontwitch", "Open on twitch.tv", 240, |s, _| {
            if let Some(login) = (window(s).on_screen)(s) {
                open_url(&format!("https://www.twitch.tv/{login}"));
            }
        })
        .keywords("twitch browser follow subscribe sub gift website")
        .icon(&icons::EXTERNAL)
        .when(|s| here(s) && (window(s).on_screen)(s).is_some()),
    )
    .command(
        CommandEntry::new("switchmode-twitch", "Switch to Twitch", 301, |s, _| s.host().set_mode(MODE))
            .keywords("mode service youtube twitch")
            .icon(&icons::TWITCH)
            .when(|s| !here(s)),
    )
    .command(
        CommandEntry::new("openchat", "Open chat", 430, |s, tx| {
            if let Some(login) = (window(s).watching)(s) {
                open_chat(s, login, tx);
            }
        })
        .keywords("twitch chat chatterino popout browser")
        .icon(&icons::CHAT)
        .when(|s| (window(s).watching)(s).is_some())
        .featured(not),
    )
    .command(
        CommandEntry::new("signout-twitch", "Sign out of Twitch", 911, |s, _| (window(s).sign_out)(s))
            .keywords("account login log")
            .icon(&icons::SIGN_OUT)
            .when(|s| here(s) && (state(s).account.user().is_some() || state(s).web.login().is_some()))
            .featured(not),
    );
}

/// Opens `login`'s chat: whoever takes `OpenChat` (the shell's fallback: Chatterino, else the
/// popout in the browser).
pub fn open_chat(s: &mut Shell, login: String, tx: &mut Tx) {
    s.emit(&OpenChat { login }, tx);
}

/// Twitch's top live streams, in the language last picked.
pub fn open_streams(s: &mut Shell) {
    let language = state(s).language.clone();
    (window(s).open)(s, Page::Streams { language });
}

/// A category's live streams, in the language last picked.
pub fn open_category(s: &mut Shell, id: &str, name: &str) {
    let language = state(s).language.clone();
    (window(s).open)(s, Page::Category { id: id.to_owned(), name: name.to_owned(), language });
}

/// A channel's page.
pub fn open_channel(s: &mut Shell, login: &str) {
    (window(s).open)(s, Page::Channel { login: login.to_ascii_lowercase() });
}

/// The page on screen (Streams, a category) in `language` (`None`: all), kept for the next.
pub fn set_language(s: &mut Shell, language: Option<String>) {
    let Some(page) = (window(s).feed)(s).map(|f| f.page.clone()).filter(|p| p.language().is_some()) else { return };
    state_mut(s).language.clone_from(&language);
    (window(s).open)(s, page.in_language(language));
}

/// Opens a page in the person's default browser.
pub fn open_url(url: &str) {
    if let Err(e) = ghost_sys::open_url(url) {
        eprintln!("ghost-tv: couldn't open the browser ({e}); go to {url} yourself.");
    }
}

/// The perks' sign-in window: while it's open, asks whoever reads browsers whether its profile
/// has signed in to twitch.tv yet. True when the web session changed.
fn poll_window(s: &mut Shell, _: f64, tx: &mut Tx) -> bool {
    let Web::Window { browser, check } = &mut state_mut(s).web else { return false };
    tx.wake_after(Duration::from_millis(500));
    match browser.due(check) {
        browser_signin::Due::Wait => false,
        browser_signin::Due::TimedOut => {
            state_mut(s).web.fail(window_timed_out(browser_signin::Finish::HOST).into());
            true
        }
        browser_signin::Due::Ask { profile, last, cookie_key } => {
            let ticket = browser_signin::ticket();
            let read = ReadSession { ticket, site: Site::Twitch, from: ReadFrom::Window { profile_dir: profile, cookie_key } };
            if s.emit(&read, tx) {
                if let Web::Window { check, .. } = &mut state_mut(s).web {
                    *check = browser_signin::Check::Asking { request: ticket, last };
                }
                false
            } else {
                state_mut(s).web.fail("The YouTube worker isn't running, so the sign-in window can't be read.".into());
                true
            }
        }
    }
}

/// What the perks' sign-in window says once it's been open too long.
fn window_timed_out(finish: browser_signin::Finish) -> &'static str {
    match finish {
        browser_signin::Finish::ClosesItself => "Signing in to Twitch timed out. Try again.",
        browser_signin::Finish::PersonCloses => {
            "Signing in to Twitch timed out: the sign-in is only read once the browser window is closed. Try again, and close the window once you're signed in."
        }
    }
}

/// Twitch's account: signed in through the device sign-in (Following) or a web session from a
/// browser (Streamlink's perks), either. With an invalid `TWITCH_CLIENT_ID` only the web session can be.
fn status(s: &Shell) -> AccountStatus {
    let scale = (window(s).images)(s).map_or(2.0, Images::scale);
    status_of(state(s), ghost_ui::account::HEAD_AVATAR * scale)
}

/// Where the Twitch account stands (the Connect dialog reads it too); the avatar's URL asks for
/// `avatar_px` pixels across.
pub fn status_of(tw: &Twitch, avatar_px: f32) -> AccountStatus {
    use twitch_core::auth::Account;
    let (account, web) = (&tw.account, &tw.web);
    let name = account.user().map(|u| u.login.clone()).or_else(|| web.login().map(str::to_owned));
    if let Some(name) = name {
        // The picture Helix's `users` gave for the login (asked once signed in), at the size
        // Twitch serves closest above the menu head's.
        let avatar = tw.avatar(&name).map(|url| helix::avatar_sized(url, avatar_px));
        AccountStatus::SignedIn(Profile { name, secondary: "Twitch".to_owned(), avatar })
    } else if matches!(account, Account::Starting { .. } | Account::Authorizing { .. })
        || matches!(web, Web::Importing { .. } | Web::Window { .. } | Web::Checking { .. })
    {
        AccountStatus::Busy { cancellable: true }
    } else if account.busy() || web.busy() {
        AccountStatus::Busy { cancellable: false }
    } else {
        AccountStatus::SignedOut
    }
}

/// Who's signed in, then the perks and what Following needs.
fn describe_account(s: &Shell) -> String {
    let identity = (window(s).identity)(s, MODE, "Following: the channels you follow that are live.");
    let tw = state(s);
    let perks = if tw.web.login().is_some() { "Twitch perks: on (web session)" } else { "Twitch perks: off" };
    let following = if tw.configured() { "" } else { " Following is off: TWITCH_CLIENT_ID isn't a Twitch client id." };
    format!("{} \u{00b7} {perks}.{following}", identity.trim_end_matches('.'))
}

fn describe_perks(s: &Shell) -> String {
    match &state(s).web {
        Web::On { session, .. } => format!(
            "On: Streamlink plays as {} with the twitch.tv web session, so Turbo and subscriptions skip ads and subscriber-only streams open.",
            session.login
        ),
        Web::Off { notice: Some(n) } => format!("Off. {n}"),
        w if w.busy() => "Setting up\u{2026}".into(),
        _ => PERKS.into(),
    }
}

/// The palette's last row in Twitch mode: signed in, Twitch's search; signed out, a channel's name
/// plays it (the app's `App::submit_search`).
fn search_row(s: &Shell, query: &str) -> Vec<PaletteRow> {
    if !here(s) {
        return Vec::new();
    }
    let title = if state(s).account.access().is_some() {
        format!("Search Twitch for \u{201c}{query}\u{201d}")
    } else {
        format!("Watch \u{201c}{query}\u{201d} on Twitch")
    };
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
        assert_eq!(super::window_timed_out(Finish::ClosesItself), "Signing in to Twitch timed out. Try again.");
        assert!(super::window_timed_out(Finish::PersonCloses).contains("close the window once you're signed in"));
    }
}
