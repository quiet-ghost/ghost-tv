//! Palette commands: what Ctrl+K lists and runs. Shaped as opencode-kernel's `CommandEntry`
//! (id, title, explicit order, `.when`), with ghost-tv's own parts: the words that find it, the
//! keys its row shows, its icon, and whether it's listed before anything is typed.

use std::fmt;

use rune::{Icon, Tx};

use crate::Shell;

/// A command's title: fixed, or read off the shell ("Theater mode" / "Default view").
#[derive(Clone, Copy)]
pub enum Title {
    Static(&'static str),
    Dynamic(fn(&Shell) -> String),
}

/// One command a module registers.
#[derive(Clone, Copy)]
pub struct CommandEntry {
    /// Unique, kebab-case; the palette row's key is `cmd-<id>`.
    pub id: &'static str,
    pub title: Title,
    /// Other words that find it (matched as written, not fuzzily).
    pub keywords: &'static str,
    /// The keys its row shows (`["Ctrl", "B"]`). Display only: the shell's key bands run keys.
    pub keys: &'static [&'static str],
    /// The icon in its row's well; `None` takes the shell's generic mark.
    pub icon: Option<&'static Icon>,
    /// Ascending palette order (ties keep registration order).
    pub order: u16,
    /// Listed and runnable only while this holds.
    pub when: fn(&Shell) -> bool,
    /// Listed before anything is typed (otherwise only a query finds it).
    pub featured: fn(&Shell) -> bool,
    pub run: fn(&mut Shell, &mut Tx),
}

fn always(_: &Shell) -> bool {
    true
}

impl CommandEntry {
    /// A command titled `title` at palette position `order`, always available and featured.
    pub const fn new(id: &'static str, title: &'static str, order: u16, run: fn(&mut Shell, &mut Tx)) -> Self {
        Self { id, title: Title::Static(title), keywords: "", keys: &[], icon: None, order, when: always, featured: always, run }
    }

    /// Its title read off the shell, instead of the fixed one.
    pub const fn titled(mut self, title: fn(&Shell) -> String) -> Self {
        self.title = Title::Dynamic(title);
        self
    }

    pub const fn keywords(mut self, words: &'static str) -> Self {
        self.keywords = words;
        self
    }

    pub const fn keys(mut self, keys: &'static [&'static str]) -> Self {
        self.keys = keys;
        self
    }

    pub const fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub const fn when(mut self, when: fn(&Shell) -> bool) -> Self {
        self.when = when;
        self
    }

    /// Listed before anything is typed only while `featured` holds (`|_| false`: only a query
    /// finds it).
    pub const fn featured(mut self, featured: fn(&Shell) -> bool) -> Self {
        self.featured = featured;
        self
    }

    pub fn title_for(&self, s: &Shell) -> String {
        match self.title {
            Title::Static(t) => t.to_owned(),
            Title::Dynamic(f) => f(s),
        }
    }

    pub fn available(&self, s: &Shell) -> bool {
        (self.when)(s)
    }

    pub fn is_featured(&self, s: &Shell) -> bool {
        (self.featured)(s)
    }
}

impl fmt::Debug for CommandEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandEntry").field("id", &self.id).field("order", &self.order).finish_non_exhaustive()
    }
}
