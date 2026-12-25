//! Settings as a page (`Ctrl+P` / `Cmd+P`), modelled on opencode-rune's (`features/settings`):
//! a rail of pages beside the open page's rows. This is the model: what search finds and what
//! opening a row does. The pages, sections and rows are the kernel's registries, which each module
//! fills (`crate::modules`, `shell::core`); the page is drawn by `ui::settings`, and the command
//! palette (`shell::palette`) searches the same rows.
//!
//! Search works as opencode-rune's settings search (`features/settings/src/search`): a row shows
//! when any of the query's words finds it. A word finds a row fuzzily in its title or section
//! title ([`ghost_ui::fuzzy`]: "ctppcn" is Catppuccin), or as a plain substring of its description
//! or keywords (fuzzy letters in a paragraph would find almost anything); case and accents fold
//! as rune-kit's find does. Matches keep their section and rank best first within it.

use crate::app::{App, Overlay};
use crate::shell::AppState;
use ghost_kernel::{Kernel, SectionBody, SettingRow, SettingsSection, Shell};
use ghost_ui::fuzzy::Match;
use ghost_ui::info::InfoBy;
use ghost_ui::theme;
use rune::{TextEdit, Tx};
use rune_kit::search::Fold;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const COMMAND: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

/// The page settings open on.
pub const FIRST: &str = "general";
/// The theme gallery's section: search finds every theme in it.
pub const THEMES: &str = "theme";

/// One match search shows, in the page's order.
#[derive(Clone, Copy)]
pub enum Item {
    Row(SettingRow, SettingsSection),
    Theme(&'static theme::Theme, SettingsSection),
}

impl Item {
    /// Its element's key on the page.
    pub fn key(self) -> String {
        match self {
            Item::Row(r, _) => format!("setting-{}", r.id),
            Item::Theme(t, _) => format!("theme-{}", t.id),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Item::Row(r, _) => r.title,
            Item::Theme(t, _) => t.name.as_str(),
        }
    }

    /// Enter applies it in the command palette; the rest open their page.
    pub fn acts(self) -> bool {
        match self {
            Item::Row(r, _) => r.apply.is_some(),
            Item::Theme(..) => true,
        }
    }

    pub fn section(self) -> SettingsSection {
        match self {
            Item::Row(_, x) | Item::Theme(_, x) => x,
        }
    }

    /// The page it's on.
    pub fn page(self) -> &'static str {
        self.section().page
    }

    /// What it's called: a row's title (and its choices), a theme's name and id.
    fn names(self) -> Vec<&'static str> {
        match self {
            Item::Row(r, _) => std::iter::once(r.title).chain(r.names.iter().copied()).collect(),
            Item::Theme(t, _) => vec![t.name.as_str(), t.id.as_str()],
        }
    }

    /// What search looks in as plain text, not fuzzily: the description and keywords.
    fn prose(self) -> Vec<&'static str> {
        let mut prose = match self {
            Item::Row(r, _) => vec![r.description, r.keywords, r.info.unwrap_or_default()],
            Item::Theme(..) => Vec::new(),
        };
        prose.push(self.section().keywords);
        prose
    }

    /// How well `words` find it: (in its names, anywhere), summed over the words that do; `None`
    /// when none does.
    pub fn rank(self, words: &[&str]) -> Option<(i32, i32)> {
        let best = |word: &str, texts: &[&str]| texts.iter().filter_map(|t| Match::word(word, t)).map(|m| m.score).max();
        let mut found = None;
        for &word in words {
            let name = best(word, &self.names());
            let any = name
                .or_else(|| best(word, &[self.section().title]))
                // A substring of prose ranks below any name match: a point per letter.
                .or_else(|| self.prose().iter().any(|p| has(p, word)).then(|| word.chars().count() as i32));
            if let Some(any) = any {
                let (n, a) = found.unwrap_or((0, 0));
                found = Some((n + name.unwrap_or(0), a + any));
            }
        }
        found
    }
}

/// The query's words.
pub fn words(query: &str) -> Vec<&str> {
    query.split_whitespace().collect()
}

fn has(hay: &str, word: &str) -> bool {
    !Fold::default().find(hay, word).is_empty()
}

/// Every item, section by section in the pages' order: the theme gallery's themes, the rows.
fn all(k: &Kernel) -> Vec<Item> {
    let mut out = Vec::new();
    for section in k.sections() {
        if section.id == THEMES && matches!(section.body, SectionBody::Custom(_)) {
            out.extend(theme::all().iter().map(|t| Item::Theme(t, *section)));
        }
        out.extend(k.rows().iter().filter(|r| r.section == section.id).map(|r| Item::Row(*r, *section)));
    }
    out
}

/// What `query` finds (any of its words), section by section, best first within each;
/// everything, in order, for no query.
pub fn shown(k: &Kernel, query: &str) -> Vec<Item> {
    let words = words(query);
    let rank = |i: Item| k.sections().iter().position(|x| x.id == i.section().id).unwrap_or(usize::MAX);
    if words.is_empty() {
        return all(k);
    }
    let mut found: Vec<(usize, (i32, i32), Item)> = all(k).into_iter().filter_map(|i| Some((rank(i), i.rank(&words)?, i))).collect();
    // Stable: equals keep their order.
    found.sort_by_key(|&(at, rank, _)| (at, std::cmp::Reverse(rank)));
    found.into_iter().map(|(_, _, i)| i).collect()
}

/// Applies a match that acts: a theme, or the row's own (the switch, the service, the colour
/// scheme: the choice the query names, "dark", or the next).
pub fn apply(s: &mut Shell, item: Item, query: &str) {
    match item {
        Item::Theme(t, _) => s.app_mut().set_theme(&t.id),
        Item::Row(r, _) => {
            if let Some(apply) = r.apply {
                apply(s, query);
            }
        }
    }
}

/// The page's search: what's typed, and which result the arrows moved to.
#[derive(Default)]
pub struct Find {
    pub query: TextEdit,
    pub pick: Option<usize>,
}

impl Find {
    /// Empties the query; the field keeps focus.
    pub fn clear(&mut self) {
        let focused = self.query.focused;
        *self = Self::default();
        self.query.focused = focused;
    }
}

pub const MARK_FOR: Duration = Duration::from_millis(1800);
pub const COPIED_FOR: Duration = Duration::from_millis(1500);

/// The settings page while it's open.
pub struct SettingsPage {
    /// The open page's id (a registered `SettingsPageEntry`).
    pub page: &'static str,
    pub find: Find,
    /// Marked for good when `marked_at` is unset (scenes).
    pub reveal: Option<String>,
    pub marked_at: Option<Instant>,
    /// The quality select's list is open.
    pub quality_open: bool,
    pub menu_open: bool,
    pub copied_at: Option<Instant>,
    pub notices: Option<Notices>,
    /// The rows whose info icon the pointer rests on, and the keyboard is on.
    pub info: [Option<&'static str>; 2],
}

/// `sample`: scenes' notices, instead of the release's file.
#[derive(Default)]
pub struct Notices {
    pub expanded: BTreeSet<usize>,
    pub sample: Option<Arc<Vec<ghost_ui::notices::Section>>>,
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self::on(FIRST)
    }
}

impl SettingsPage {
    pub fn on(page: &'static str) -> Self {
        Self { page, find: Find::default(), reveal: None, marked_at: None, quality_open: false, menu_open: false, copied_at: None, notices: None, info: [None; 2] }
    }

    /// The tooltip of `row`'s info icon shows.
    pub fn info_open(&self, row: &str) -> bool {
        self.info.contains(&Some(row))
    }

    /// The pointer or the keyboard reached `row`'s info icon, or left it.
    pub fn reach_info(&mut self, row: &'static str, by: InfoBy, on: bool) {
        let at = &mut self.info[by as usize];
        if on {
            *at = Some(row);
        } else if *at == Some(row) {
            *at = None;
        }
    }

    /// Escape: closes the tooltip that's open, if one is.
    pub fn close_info(&mut self) -> bool {
        std::mem::take(&mut self.info) != [None; 2]
    }

    pub fn mark(&mut self, key: String) {
        self.reveal = Some(key);
        self.marked_at = Some(Instant::now());
    }
}

pub fn tick(s: &mut App, tx: &mut Tx) -> bool {
    let Some(p) = &mut s.settings_page else { return false };
    let now = Instant::now();
    let mut due = |at: &mut Option<Instant>, after: Duration| {
        let Some(since) = *at else { return false };
        let age = now.saturating_duration_since(since);
        if age >= after {
            *at = None;
            return true;
        }
        tx.wake_after(after - age);
        false
    };
    let unmarked = due(&mut p.marked_at, MARK_FOR);
    if unmarked {
        p.reveal = None;
    }
    unmarked | due(&mut p.copied_at, COPIED_FOR)
}

/// Opens settings where they were left (or on the first page), closing any overlay.
pub fn open(s: &mut App) {
    s.overlay = Overlay::None;
    let page = s.settings_page.as_ref().map_or(FIRST, |p| p.page);
    s.settings_page = Some(SettingsPage::on(page));
}

/// Opens settings on the page of the item keyed `key` (`setting-<id>`, `theme-<id>`), marking it.
pub fn reveal(s: &mut Shell, key: &str) {
    let page = page_of(&s.kernel, key);
    open(s.app_mut());
    if let Some(p) = &mut s.app_mut().settings_page {
        p.page = page.unwrap_or(p.page);
        p.mark(key.to_owned());
    }
}

/// `Ctrl+P`: opens settings, or closes them.
pub fn toggle(s: &mut App) {
    if s.settings_page.is_some() {
        s.settings_page = None;
    } else {
        open(s);
    }
}

/// Shows `page`, leaving the search.
pub fn show(s: &mut App, page: &'static str) {
    if let Some(p) = &mut s.settings_page {
        *p = SettingsPage::on(page);
    }
}

/// The page an item's key (`setting-<id>`, `theme-<id>`) is on.
pub fn page_of(k: &Kernel, key: &str) -> Option<&'static str> {
    if key.starts_with("theme-") {
        return k.section(THEMES).map(|x| x.page);
    }
    let row = k.row(key.strip_prefix("setting-")?)?;
    k.section(row.section).map(|x| x.page)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel() -> Kernel {
        crate::shell::build(App::new(), true).kernel
    }

    fn titles(query: &str) -> Vec<String> {
        shown(&kernel(), query).into_iter().map(|i| i.title().to_owned()).collect()
    }

    #[test]
    fn an_empty_query_shows_everything() {
        let k = kernel();
        assert_eq!(shown(&k, "  ").len(), k.rows().len() + theme::all().len());
    }

    #[test]
    fn a_query_finds_rows_by_title_description_keyword_and_section() {
        assert!(titles("DARK").contains(&"Color scheme".to_owned()), "keywords, any case");
        // The tools row's title matches "dark" fuzzily and comes first, under General; within
        // Appearance, Color scheme still leads.
        let k = kernel();
        let appearance: Vec<String> = shown(&k, "catppuccin dark").into_iter().filter(|i| i.section().id == "appearance").map(|i| i.title().to_owned()).collect();
        assert_eq!(appearance.first().map(String::as_str), Some("Color scheme"), "{appearance:?}");
        assert_eq!(titles("appearance"), ["Color scheme", "Accent colour"], "section");
        assert_eq!(titles("accent"), ["Accent colour"]);
        assert_eq!(titles("bot"), ["Use my account if YouTube asks"], "description");
        assert!(titles("playback").contains(&"Use my account if YouTube asks".to_owned()), "section");
        assert!(titles("shortcuts").contains(&"Mute".to_owned()));
        assert!(titles("nothing-like-this").is_empty());
    }

    #[test]
    fn theme_names_narrow_the_themes_and_any_word_matches() {
        let nord = titles("nord");
        assert!(nord.iter().any(|t| t == "Nord") && nord.len() < 4, "{nord:?}");
        let cat = titles("catppuccin");
        assert!(cat.len() >= 2 && cat.iter().all(|t| t.starts_with("Catppuccin")), "{cat:?}");
        let both = titles("nord mute");
        assert!(both.contains(&"Nord".to_owned()) && both.contains(&"Mute".to_owned()));
    }

    #[test]
    fn names_match_fuzzily_and_rank_best_first_in_their_section() {
        let cat = titles("ctppcn");
        assert!(cat.len() >= 2 && cat.iter().all(|t| t.starts_with("Catppuccin")), "{cat:?}");
        assert_eq!(titles("tkyngt").first().map(String::as_str), Some("Tokyonight"));
        let themes: Vec<String> = titles("nord");
        assert_eq!(themes.first().map(String::as_str), Some("Nord"), "the exact name first: {themes:?}");
        assert_eq!(titles("rfrsh"), ["Refresh this page"]);
        assert!(titles("ccount").contains(&"Use my account if YouTube asks".to_owned()), "a substring mid-word");
    }

    #[test]
    fn prose_matches_only_as_written() {
        // "rtry" is in no title; the description's "retry" isn't searched fuzzily.
        assert!(titles("rtry").is_empty(), "{:?}", titles("rtry"));
        assert!(titles("retry").contains(&"Use my account if YouTube asks".to_owned()));
    }

    #[test]
    fn every_row_is_on_a_registered_page_and_its_key_finds_it() {
        let k = kernel();
        for r in k.rows() {
            let page = k.section(r.section).map(|x| x.page);
            assert_eq!(page_of(&k, &format!("setting-{}", r.id)), page, "{}", r.id);
            assert!(page.is_some_and(|p| k.settings_page(p).is_some()), "{}", r.id);
        }
        assert_eq!(page_of(&k, "theme-nord"), Some("appearance"));
        assert_eq!(k.settings_pages().iter().map(|p| p.id).collect::<Vec<_>>(), ["general", "appearance", "playback", "shortcuts", "accounts", "about"]);
    }
}
