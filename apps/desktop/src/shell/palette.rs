//! The command palette (`Ctrl+K` / `Cmd+K`): one search field over grouped rows. Empty, it lists
//! the commands that work here and each source's recent items; typing filters them fuzzily
//! ([`ghost_ui::fuzzy`]) and adds what the other sources find and a row that searches for the text.
//! "Change theme…" lists the themes and previews the highlighted one live; Escape restores the old.
//!
//! The commands and sources are the kernel's registries; this ranks, groups and runs them. The
//! view is `ui::palette`.

use crate::app::{App, Overlay};
use crate::shell::AppState;
use crate::shell::settings::{self, Item};
use ghost_kernel::{Lead, Listing, PaletteRow, Shell, Trail};
use ghost_ui::fuzzy::Match;
use rune::{Key, KeyEvent, TextEdit, Tx};
use rune_kit::search::Fold;
use std::cell::Cell;
use std::ops::Range;

/// Settings and themes shown at most for a query.
const FOUND: usize = 6;
pub const COMMANDS: &str = "Commands";
pub const SETTINGS: &str = "Settings";
pub const THEMES: &str = "Themes";

/// Which list the palette shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Commands,
    /// The themes; `previous` is the theme to put back if none is chosen.
    Themes { previous: String },
}

#[derive(Default)]
pub struct Palette {
    pub query: TextEdit,
    pub view: View,
    /// The highlighted row's key; `None` highlights the default (the first, or the best match).
    pub lit: Option<String>,
    /// Where the pointer last moved over a row: only a moving pointer takes the highlight.
    pointer: Option<[f32; 2]>,
    /// Whether the last frame was drawn dark, for "Toggle light/dark" (`Tx` can't say what the
    /// system's scheme is). The view sets it.
    pub dark: Cell<bool>,
}

/// What Enter or a click on a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Runs the registered command.
    Command(&'static str),
    /// Hands the row to the source that listed it.
    Source(&'static str),
    /// In the theme list: keeps this theme.
    Theme(&'static str),
}

pub struct Entry {
    pub row: PaletteRow,
    pub pick: Pick,
}

/// Keeps `row` when every word of `query` is in its title or detail (fuzzily) or `keywords` (as
/// written), scoring title letters above the rest.
pub fn matched(mut row: PaletteRow, query: &str, keywords: &str) -> Option<PaletteRow> {
    for word in query.split_whitespace() {
        if let Some(m) = Match::word(word, &row.title) {
            row.score += m.score;
            row.marks.extend(m.ranges);
        } else if let Some(m) = Match::word(word, &row.detail) {
            row.score += m.score / 2;
            row.detail_marks.extend(m.ranges);
        } else if !Fold::default().find(keywords, word).is_empty() {
            row.score += word.chars().count() as i32;
        } else {
            return None;
        }
    }
    Some(row)
}

/// The commands that work now, and whether each is listed before anything is typed.
#[cfg(test)]
pub fn commands(s: &Shell) -> Vec<(&'static str, bool)> {
    s.kernel.commands().iter().filter(|c| c.available(s)).map(|c| (c.id, c.is_featured(s))).collect()
}

/// The rows the palette shows now, in order.
pub fn entries(s: &Shell) -> Vec<Entry> {
    let palette = &s.app().palette;
    let query = palette.query.text.trim();
    if let View::Themes { previous } = &palette.view {
        return themes(query, previous);
    }
    let mut out = Vec::new();
    for c in s.kernel.commands().iter().filter(|c| c.available(s)) {
        let lead = Lead::Icon(c.icon.unwrap_or(&ghost_ui::icons::SPARKLE));
        let row = PaletteRow::new(format!("cmd-{}", c.id), COMMANDS, c.title_for(s), String::new(), lead, keys(c.keys));
        let row = if query.is_empty() { c.is_featured(s).then_some(row) } else { matched(row, query, c.keywords) };
        out.extend(row.map(|row| Entry { row, pick: Pick::Command(c.id) }));
    }
    sort(&mut out, query);
    let mut last = Vec::new();
    for source in s.kernel.palette_sources() {
        if query.is_empty() && source.listing != Listing::Always {
            continue;
        }
        let mut rows: Vec<Entry> = (source.rows)(s, query).into_iter().map(|row| Entry { row, pick: Pick::Source(source.id) }).collect();
        sort(&mut rows, query);
        rows.truncate(source.limit.unwrap_or(usize::MAX));
        if source.listing == Listing::Last { last.extend(rows) } else { out.extend(rows) }
    }
    if query.is_empty() {
        return out;
    }
    // The group holding the best match first, so the first row is the best one; the last rows
    // (the search for what's typed) stay last.
    let mut groups: Vec<&str> = Vec::new();
    for e in &out {
        if !groups.contains(&e.row.group) {
            groups.push(e.row.group);
        }
    }
    let best = |g: &str| out.iter().filter(|e| e.row.group == g).map(|e| e.row.score).max();
    groups.sort_by_key(|g| std::cmp::Reverse(best(g)));
    let mut ordered: Vec<Entry> = Vec::with_capacity(out.len() + last.len());
    for g in groups {
        let (these, rest): (Vec<Entry>, Vec<Entry>) = out.into_iter().partition(|e| e.row.group == g);
        ordered.extend(these);
        out = rest;
    }
    ordered.extend(last);
    ordered
}

fn keys(keys: &'static [&'static str]) -> Trail {
    if keys.is_empty() { Trail::None } else { Trail::Keys(keys) }
}

/// Best first for a query; as listed without one.
fn sort(entries: &mut [Entry], query: &str) {
    if !query.is_empty() {
        entries.sort_by_key(|e| std::cmp::Reverse(e.row.score));
    }
}

/// The settings rows and themes `query` finds (shortcuts are commands' keys, so left out): the
/// shell's palette source. Those it finds only in their descriptions or keywords show only when
/// none has it in its name ("the" is in half the descriptions).
pub fn settings_rows(s: &Shell, query: &str) -> Vec<PaletteRow> {
    let words = settings::words(query);
    let mut rows = Vec::new();
    let mut themes = Vec::new();
    let found: Vec<(Item, (i32, i32))> = settings::shown(&s.kernel, query)
        .into_iter()
        .filter(|i| !matches!(i, Item::Row(r, _) if r.is_shortcut()))
        .filter_map(|i| Some((i, i.rank(&words)?)))
        .collect();
    let named = found.iter().any(|(_, (name, _))| *name > 0);
    let current = &s.app().settings.theme;
    for (item, (name, any)) in found {
        if named && name == 0 {
            continue;
        }
        let marks = marks(item.title(), &words);
        let mut row = match item {
            Item::Row(r, x) => {
                let detail = match r.detail {
                    Some(detail) => detail(s),
                    None => s.kernel.settings_page(x.page).map_or("", |p| p.title).to_owned(),
                };
                PaletteRow::new(item.key(), SETTINGS, r.title.into(), detail, Lead::Icon(&ghost_ui::icons::SETTINGS), Trail::None)
            }
            Item::Theme(t, _) => {
                let trail = if &t.id == current { Trail::Note("Current") } else { Trail::None };
                PaletteRow::new(item.key(), THEMES, t.name.clone(), String::new(), Lead::Swatch(t.id.as_str()), trail)
            }
        };
        (row.marks, row.score) = (marks, name.max(any));
        if row.group == SETTINGS { rows.push(row) } else { themes.push(row) }
    }
    let by_score = |v: &mut Vec<PaletteRow>| v.sort_by_key(|r| std::cmp::Reverse(r.score));
    by_score(&mut rows);
    by_score(&mut themes);
    rows.into_iter().take(FOUND).chain(themes.into_iter().take(FOUND)).collect()
}

/// A settings row or theme picked: applied when it acts, else its page opens with it marked.
pub fn run_setting(s: &mut Shell, row: &PaletteRow, query: &str, tx: &mut Tx) {
    let item = settings::shown(&s.kernel, "").into_iter().find(|i| i.key() == row.key);
    match item {
        Some(item) if item.acts() => settings::apply(s, item, query),
        _ => open_settings(s, Some(&row.key), tx),
    }
}

/// Where the query's words light `title`.
fn marks(title: &str, words: &[&str]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = words.iter().filter_map(|w| Match::word(w, title)).flat_map(|m| m.ranges).collect();
    ranges.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        if out.last().is_none_or(|l| r.start >= l.end) {
            out.push(r);
        }
    }
    out
}

/// Every theme (or those the query finds, best first); the one to go back to says so.
fn themes(query: &str, previous: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = ghost_ui::theme::all()
        .iter()
        .filter_map(|t| {
            let trail = if t.id == previous { Trail::Note("Current") } else { Trail::None };
            let row = PaletteRow::new(format!("theme-{}", t.id), THEMES, t.name.clone(), String::new(), Lead::Swatch(t.id.as_str()), trail);
            matched(row, query, &t.id).map(|row| Entry { row, pick: Pick::Theme(t.id.as_str()) })
        })
        .collect();
    sort(&mut out, query);
    out
}

/// The highlighted row: the one moved to, else the current theme in the themes, else the best
/// match for a query (the first of equals), else the first.
pub fn lit(s: &App, entries: &[Entry]) -> Option<usize> {
    if let Some(i) = s.palette.lit.as_ref().and_then(|k| entries.iter().position(|e| &e.row.key == k)) {
        return Some(i);
    }
    if entries.is_empty() {
        return None;
    }
    if let View::Themes { previous } = &s.palette.view
        && s.palette.query.text.trim().is_empty()
    {
        return entries.iter().position(|e| e.row.key == format!("theme-{previous}")).or(Some(0));
    }
    let best = entries.iter().enumerate().fold(0, |b, (i, e)| if e.row.score > entries[b].row.score { i } else { b });
    Some(best)
}

// ── Opening, closing, moving ────────────────────────────────────────────────────────────────

/// Opens the palette on its commands, empty and focused, or closes it (putting a previewed
/// theme back).
pub fn toggle(s: &mut App) {
    if s.overlay == Overlay::Palette {
        close(s);
    } else {
        open(s, View::Commands);
    }
}

fn open(s: &mut App, view: View) {
    s.overlay = Overlay::Palette;
    let dark = s.palette.dark.get();
    s.palette = Palette { view, dark: Cell::new(dark), ..Palette::default() };
    // A field whose edit says it's focused takes focus.
    s.palette.query.focused = true;
}

/// The palette's theme list ("Change theme…", the account menu's "All themes…").
pub fn open_themes(s: &mut App) {
    let previous = s.settings.theme.clone();
    open(s, View::Themes { previous });
}

/// Closes it; a theme only previewed goes back to the one before.
pub fn close(s: &mut App) {
    if let View::Themes { previous } = &s.palette.view {
        s.settings.theme = previous.clone();
    }
    s.palette.view = View::Commands;
    s.palette.query.focused = false;
    if s.overlay == Overlay::Palette {
        s.overlay = Overlay::None;
    }
}

/// Highlights the row `key`; in the themes, shows that theme.
fn light(s: &mut App, key: String) {
    if matches!(s.palette.view, View::Themes { .. })
        && let Some(id) = key.strip_prefix("theme-")
    {
        s.settings.theme = id.to_owned();
    }
    s.palette.lit = Some(key);
}

/// The query changed: the highlight starts again from the default (previewed, in the themes).
pub fn edited(s: &mut Shell) {
    s.app_mut().palette.lit = None;
    if matches!(s.app().palette.view, View::Themes { .. }) {
        let rows = entries(s);
        if let Some(key) = lit(s.app(), &rows).map(|i| rows[i].row.key.clone()) {
            light(s.app_mut(), key);
        }
    }
}

/// The pointer moved over row `key` at `at`: it takes the highlight (not when only the list
/// scrolled under a resting pointer). False when nothing changed.
pub fn pointed(s: &mut App, key: &str, at: [f32; 2]) -> bool {
    if s.palette.pointer.replace(at) == Some(at) || s.palette.lit.as_deref() == Some(key) {
        return false;
    }
    light(s, key.to_owned());
    true
}

/// The field's keys: ↑/↓ (wrapping), Home/End move, Enter runs, Escape closes, Backspace in
/// an empty field leaves the themes.
pub fn field_key(s: &mut Shell, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    let rows = entries(s);
    let app = s.app();
    let at = lit(app, &rows);
    let n = rows.len();
    let empty = app.palette.query.text.is_empty();
    let to = match ev.key {
        Key::Down if n > 0 => at.map_or(0, |a| (a + 1) % n),
        Key::Up if n > 0 => at.map_or(n - 1, |a| (a + n - 1) % n),
        Key::Home if n > 0 && empty => 0,
        Key::End if n > 0 && empty => n - 1,
        Key::Enter => {
            if let Some(a) = at {
                run(s, &rows[a], tx);
            }
            return true;
        }
        Key::Escape => {
            close(s.app_mut());
            return true;
        }
        Key::Backspace if empty && matches!(app.palette.view, View::Themes { .. }) => {
            back(s.app_mut());
            return true;
        }
        _ => return false,
    };
    if ev.mods.shift {
        return false;
    }
    let key = rows[to].row.key.clone();
    if to == 0 {
        tx.scroll_to_instant("palette-scroll", 0.0, 0.0);
    } else {
        tx.scroll_into_view(format!("pal-{key}"));
    }
    light(s.app_mut(), key);
    true
}

/// From the themes back to the commands, the theme put back.
pub fn back(s: &mut App) {
    if let View::Themes { previous } = std::mem::take(&mut s.palette.view) {
        s.settings.theme = previous;
    }
    s.palette.query = TextEdit::default();
    s.palette.query.focused = true;
    s.palette.lit = None;
}

/// Does what a row says, closing the palette first ("Change theme…" opens it again on the themes).
pub fn run(s: &mut Shell, e: &Entry, tx: &mut Tx) {
    // A chosen theme stays: no preview to put back.
    if let Pick::Theme(id) = e.pick {
        let app = s.app_mut();
        app.palette.view = View::Commands;
        app.set_theme(id);
        close(app);
        return;
    }
    let query = s.app().palette.query.text.clone();
    close(s.app_mut());
    match e.pick {
        Pick::Command(id) => {
            s.run_command(id, tx);
        }
        Pick::Source(id) => {
            if let Some(source) = s.kernel.palette_source(id).copied() {
                (source.run)(s, &e.row, &query, tx);
            }
        }
        Pick::Theme(_) => {}
    }
}

/// Settings, out of full screen (on the page of the item keyed `at`, marking it).
pub fn open_settings(s: &mut Shell, at: Option<&str>, tx: &mut Tx) {
    if s.app().fullscreen {
        s.app_mut().set_fullscreen(false, tx);
    }
    match at {
        Some(key) => settings::reveal(s, key),
        None => settings::open(s.app_mut()),
    }
}

/// "3h ago", as opencode-rune's `relative_time`: "Just now", minutes, hours and days, then the
/// local date ("Nov 3", with its year when not this year's).
pub fn ago(now: i64, then: i64) -> String {
    let s = (now - then).div_euclid(1000);
    let (m, h, d) = (s.div_euclid(60), s.div_euclid(3600), s.div_euclid(86_400));
    match () {
        _ if s < 60 => "Just now".into(),
        _ if m < 60 => format!("{m}m ago"),
        _ if h < 24 => format!("{h}h ago"),
        _ if d < 7 => format!("{d}d ago"),
        _ => {
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let (at, today) = (rune::LocalTime::at(then), rune::LocalTime::at(now));
            let month = MONTHS[(at.month.clamp(1, 12) - 1) as usize];
            if at.year == today.year { format!("{month} {}", at.day) } else { format!("{month} {}, {}", at.day, at.year) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{scene_grid, scene_watch};
    use media_core::{Visited, remember};

    fn titles(s: &Shell) -> Vec<String> {
        entries(s).into_iter().map(|e| e.row.title).collect()
    }

    fn typed(s: &mut Shell, q: &str) {
        s.app_mut().palette.query = TextEdit::new(q);
        edited(s);
    }

    fn shell(scene: fn(&mut App)) -> Shell {
        let mut app = App::new();
        scene(&mut app);
        crate::shell::build(app, true)
    }

    #[test]
    fn empty_lists_the_commands_that_work_here_then_recent() {
        let mut s = shell(scene_grid);
        remember(&mut s.app_mut().visits, Visited::Search { query: "lofi".into() }, 1);
        toggle(s.app_mut());
        let rows = entries(&s);
        let shown = titles(&s);
        assert_eq!(rows[0].row.group, COMMANDS);
        assert!(shown.contains(&"Home".to_owned()) && shown.contains(&"Refresh".to_owned()), "{shown:?}");
        assert!(!shown.contains(&"Full screen".to_owned()), "player commands only on the watch page");
        assert_eq!(rows.last().map(|e| (e.row.group, e.row.title.as_str())), Some(("Recent", "lofi")));
        assert_eq!(lit(s.app(), &rows), Some(0), "the first row is lit");
        let mut w = shell(scene_watch);
        toggle(w.app_mut());
        let shown = titles(&w);
        assert!(shown.contains(&"Theater mode".to_owned()) && shown.contains(&"Full screen".to_owned()), "{shown:?}");
        assert!(!shown.contains(&"Refresh".to_owned()));
    }

    #[test]
    fn typing_filters_fuzzily_and_ends_with_a_search() {
        let mut s = shell(scene_grid);
        toggle(s.app_mut());
        typed(&mut s, "sbscr");
        let rows = entries(&s);
        assert_eq!(rows[0].row.title, "Subscriptions");
        assert!(!rows[0].row.marks.is_empty(), "matched letters are lit");
        assert_eq!(rows.last().map(|e| e.row.group), Some("Search"));
        typed(&mut s, "nord");
        let rows = entries(&s);
        assert!(rows.iter().any(|e| e.row.group == THEMES && e.row.title == "Nord"));
        assert_eq!(rows[lit(s.app(), &rows).unwrap_or(0)].row.title, "Nord", "the best match is lit");
        typed(&mut s, "zzzzqqq");
        assert_eq!(titles(&s), ["Search YouTube for \u{201c}zzzzqqq\u{201d}"]);
    }

    #[test]
    fn relative_times_read_as_opencode_s() {
        // Late May 2026: forty days back is still this year.
        let now = 1_780_000_000_000;
        assert_eq!(ago(now, now - 5_000), "Just now");
        assert_eq!(ago(now, now - 5 * 60_000), "5m ago");
        assert_eq!(ago(now, now - 3 * 3_600_000), "3h ago");
        assert_eq!(ago(now, now - 2 * 86_400_000), "2d ago");
        assert!(ago(now, now - 40 * 86_400_000).split(' ').count() == 2, "a date this year");
    }
}
