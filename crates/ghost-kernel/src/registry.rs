//! The shell's registries (docs/architecture-plan.md §3, "How the shell composes modules"): the
//! mode switcher, the sidebar, the pages, the settings page's pages, sections and rows, and the
//! account menu's providers. Modules fill them through [`crate::Builder`]; the shell reads them.
//!
//! Everything here is data and plain `fn` pointers, so a registration is `Copy` and the
//! resolved registry is shared read-only.

use std::fmt;

use rune::{Cx, El, Icon};

use crate::Shell;

/// Draws a part of the window from the shell's state.
pub type ViewFn = fn(&Shell, &mut Cx<Shell>) -> El;
/// A settings row's control: `layer` takes what floats (a select's list).
pub type ControlFn = fn(&Shell, &mut Cx<Shell>, &mut Vec<El>) -> El;
/// Text read off the shell (a row's live description, a palette detail).
pub type TextFn = fn(&Shell) -> String;
/// A line a row shows only while there's something to say.
pub type NoteFn = fn(&Shell) -> Option<String>;

/// A top-level mode: the switch at the top of the sidebar (YouTube, Twitch, later Stream).
#[derive(Clone, Copy)]
pub struct ModeEntry {
    /// Unique (`youtube`).
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static Icon,
    pub order: u16,
    /// The [`PageEntry`] its browse area shows.
    pub page: &'static str,
    /// Whether the switch offers it now (Stream: only with streamer tools on); `None` is always.
    pub visible: Option<fn(&Shell) -> bool>,
}

impl ModeEntry {
    /// Whether the mode switch offers it now.
    pub fn shown(&self, s: &Shell) -> bool {
        self.visible.is_none_or(|visible| visible(s))
    }
}

/// A place in the sidebar for one mode. Entries of a mode show by `group`, then `order`; a group
/// after the first starts with a divider, under `heading` when it has one.
#[derive(Clone, Copy)]
pub struct SidebarEntry {
    /// Unique across modes.
    pub id: &'static str,
    pub mode: &'static str,
    pub group: u16,
    /// Every entry of a (mode, group) names the same heading.
    pub heading: Option<&'static str>,
    pub label: &'static str,
    pub icon: &'static Icon,
    pub order: u16,
    pub open: fn(&mut Shell),
    /// Whether the page on screen is this entry's.
    pub selected: fn(&Shell) -> bool,
}

/// A page the browse area can show.
#[derive(Clone, Copy)]
pub struct PageEntry {
    pub id: &'static str,
    pub view: ViewFn,
}

/// A page of the settings page's rail (General, Appearance, …).
#[derive(Clone, Copy, Debug)]
pub struct SettingsPageEntry {
    /// Unique; the rail's element is `settings-nav-<id>`.
    pub id: &'static str,
    pub title: &'static str,
    /// The rail's shorter name, when it has one.
    pub tab: &'static str,
    pub description: &'static str,
    pub icon: &'static Icon,
    /// The rail's group (a gap between groups), then the order in it.
    pub group: u16,
    pub order: u16,
}

/// What a section shows.
#[derive(Clone, Copy)]
pub enum SectionBody {
    /// Its [`SettingRow`]s in a card.
    Rows,
    /// Its own view (the theme gallery).
    Custom(ViewFn),
}

/// A group of rows on a settings page: one card, under its heading when it has one.
#[derive(Clone, Copy)]
pub struct SettingsSection {
    pub id: &'static str,
    pub page: &'static str,
    /// Ascending on its page.
    pub order: u16,
    /// What search knows it by.
    pub title: &'static str,
    pub heading: Option<&'static str>,
    /// Words that find every row in it.
    pub keywords: &'static str,
    pub body: SectionBody,
}

/// What sits at a row's end.
#[derive(Clone, Copy)]
pub enum Control {
    None,
    /// A key the app answers to: its chords, any of which works. Read-only, and left out of the
    /// palette (its commands show their keys).
    Keys(&'static [&'static [&'static str]]),
    View(ControlFn),
}

/// One setting: data the page draws and search (the page's and the palette's) finds.
#[derive(Clone, Copy)]
pub struct SettingRow {
    /// Unique; its element is `setting-<id>`.
    pub id: &'static str,
    pub section: &'static str,
    /// Ascending in its section.
    pub order: u16,
    pub title: &'static str,
    pub description: &'static str,
    pub keywords: &'static str,
    /// Other names search finds it by fuzzily, as its title (its choices: "Light", "Dark").
    pub names: &'static [&'static str],
    pub control: Control,
    /// The description with what's true now ("Signed in as …"), instead of `description`.
    pub describe: Option<TextFn>,
    /// What the palette shows beside it (its value); `None` shows its page's title.
    pub detail: Option<TextFn>,
    /// Enter in the palette applies it (`query` names the choice); `None` opens its page.
    pub apply: Option<fn(&mut Shell, &str)>,
    /// More about it than fits the row: shown by an info icon beside the title, and searched.
    pub info: Option<&'static str>,
    /// A line under the description for what the person should know now; `None`, or none from it: no line.
    pub note: Option<NoteFn>,
}

impl SettingRow {
    /// A row with no control, live text or palette action yet.
    pub const fn new(id: &'static str, section: &'static str, order: u16, title: &'static str, description: &'static str, keywords: &'static str) -> Self {
        Self { id, section, order, title, description, keywords, names: &[], control: Control::None, describe: None, detail: None, apply: None, info: None, note: None }
    }

    pub const fn names(mut self, names: &'static [&'static str]) -> Self {
        self.names = names;
        self
    }

    pub const fn control(mut self, control: ControlFn) -> Self {
        self.control = Control::View(control);
        self
    }

    pub const fn keys(mut self, chords: &'static [&'static [&'static str]]) -> Self {
        self.control = Control::Keys(chords);
        self
    }

    pub const fn describe(mut self, describe: TextFn) -> Self {
        self.describe = Some(describe);
        self
    }

    pub const fn detail(mut self, detail: TextFn) -> Self {
        self.detail = Some(detail);
        self
    }

    pub const fn apply(mut self, apply: fn(&mut Shell, &str)) -> Self {
        self.apply = Some(apply);
        self
    }

    pub const fn info(mut self, info: &'static str) -> Self {
        self.info = Some(info);
        self
    }

    pub const fn note(mut self, note: NoteFn) -> Self {
        self.note = Some(note);
        self
    }

    pub fn is_shortcut(&self) -> bool {
        matches!(self.control, Control::Keys(_))
    }
}

/// Who an account is, as the account menu shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// Under the name: a handle, else the service's name.
    pub secondary: String,
    /// The picture's URL; `None` draws the initial.
    pub avatar: Option<String>,
}

/// Where a provider's account stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountStatus {
    SignedOut,
    /// Signing in or checking a saved sign-in; `cancellable` when it can be stopped.
    Busy { cancellable: bool },
    SignedIn(Profile),
}

/// One service's account, for the account menu and Settings › Accounts.
#[derive(Clone, Copy)]
pub struct AccountProvider {
    pub id: &'static str,
    /// The mode it signs in to (its row switches there).
    pub mode: &'static str,
    /// The service's name ("Sign in to YouTube").
    pub label: &'static str,
    pub order: u16,
    pub status: fn(&Shell) -> AccountStatus,
    pub sign_in: fn(&mut Shell),
    pub sign_out: fn(&mut Shell),
    /// Stops signing in (while `Busy { cancellable: true }`).
    pub cancel: fn(&mut Shell),
    /// The top bar's button for its mode while no account is signed in there (Sign in, or how
    /// signing in is going).
    pub button: ViewFn,
}

macro_rules! debug_id {
    ($($t:ty),*) => {$(
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t)).field("id", &self.id).finish_non_exhaustive()
            }
        }
    )*};
}
debug_id!(ModeEntry, SidebarEntry, PageEntry, SettingsSection, SettingRow, AccountProvider);
