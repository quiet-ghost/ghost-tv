//! The search field's suggestions: the list under it while it has focus and text. Local matches,
//! ranked by [`ghost_ui::fuzzy`] with their matched letters lit (recent searches, the account's
//! pages, and channels and videos the app already has: the feed, the queue, the watched video),
//! then YouTube's own autocomplete. That is asked for once typing rests for [`DEBOUNCE`], one
//! request at a time, and kept per query for the session; a reply for a query no longer typed
//! is cached but not shown.
//!
//! Keys (in the field): ↑/↓ light an entry, Enter runs it (or searches the text when none is
//! lit), Tab puts it in the field, Shift+Delete forgets a lit recent search, Escape closes the
//! list (a second Escape does what it did before).

use ghost_module_youtube::Page;
use crate::app::App;
use crate::feed::Source;
use ghost_ui::fuzzy::Match;
use ghost_module_youtube::protocol::{ChannelSort, ChannelTab, Request, Section, WorkerError, WorkerResult};
use media_core::Video;
use rune::{Key, KeyEvent, Tx};
use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

/// How long typing rests before YouTube is asked.
pub const DEBOUNCE: Duration = Duration::from_millis(150);
/// Recent searches kept.
const RECENT_KEPT: usize = 20;
/// The worker's limit for a query.
const QUERY_MAX: usize = 200;

/// The list's sections, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Recent,
    Pages,
    Channels,
    Videos,
    /// Twitch's categories (Twitch mode).
    Categories,
    Suggestions,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Recent => "Recent",
            Group::Pages => "Pages",
            Group::Channels => "Channels",
            Group::Videos => "Videos",
            Group::Categories => "Categories",
            Group::Suggestions => "Suggestions",
        }
    }

    /// At most this many of it show, so the list stays short.
    fn cap(self) -> usize {
        match self {
            Group::Recent | Group::Channels | Group::Categories => 3,
            Group::Pages => 2,
            Group::Videos => 4,
            Group::Suggestions => 5,
        }
    }
}

/// What choosing an entry does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Search(String),
    /// A page of the account, or a channel.
    Open(Source),
    Watch(Video),
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub group: Group,
    pub label: String,
    /// The letters the query matched in `label` (byte ranges).
    pub lit: Vec<Range<usize>>,
    /// A second, quieter line (a video's channel).
    pub detail: String,
    pub action: Action,
}

impl Entry {
    /// What Tab puts in the field.
    fn text(&self) -> &str {
        match &self.action {
            Action::Search(q) => q,
            Action::Open(_) | Action::Watch(_) => &self.label,
        }
    }
}

/// The list's state, and YouTube's suggestions as they arrive.
#[derive(Default)]
pub struct Suggest {
    /// Escape closed the list; an edit opens it again.
    pub closed: bool,
    /// The entry the arrows lit.
    pub pick: Option<usize>,
    /// Searches run, newest first.
    pub recent: Vec<String>,
    /// YouTube's suggestions per query (`key`), for the session.
    cache: HashMap<String, Vec<String>>,
    /// The query to ask about once typing rests.
    due: Option<(String, Instant)>,
    /// The request in flight, and its query.
    asking: Option<(u64, String)>,
    /// Twitch's channels and categories per query (Twitch mode), for the session.
    twitch: HashMap<String, ghost_module_twitch::Matches>,
    /// The Twitch request in flight, and its query.
    twitch_asking: Option<(u64, String)>,
}

/// A query as the cache knows it: words single-spaced, lower case.
fn key(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Suggest {
    /// The field's text changed: lets go of the lit entry, opens the list, and schedules asking
    /// YouTube about `text` unless it's known. Returns when to look again.
    pub fn edited(&mut self, text: &str, mode: crate::platform::Mode) -> Option<Duration> {
        self.closed = false;
        self.pick = None;
        let query = key(text);
        let known = match mode {
            crate::platform::Mode::YouTube => self.cache.contains_key(&query),
            crate::platform::Mode::Twitch => self.twitch.contains_key(&query),
        };
        if query.is_empty() || query.len() > QUERY_MAX || known {
            self.due = None;
            return None;
        }
        self.due = Some((query, Instant::now() + DEBOUNCE));
        Some(DEBOUNCE)
    }

    /// The query typing rested on, to ask about (a scripted demo's, which answers it itself).
    pub fn take_due(&mut self) -> Option<String> {
        self.due.take().map(|(query, _)| query)
    }

    pub fn awaits(&self, request: u64) -> bool {
        self.asking.as_ref().is_some_and(|(r, _)| *r == request)
    }

    /// The worker's reply to the request in flight. A failure shows nothing: search still works,
    /// and the next edit asks again.
    pub fn receive(&mut self, outcome: Result<WorkerResult, WorkerError>) {
        let Some((_, asked)) = self.asking.take() else { return };
        if let Ok(WorkerResult::SearchSuggestions { query, suggestions }) = outcome
            && key(&query) == asked
        {
            self.store(&asked, suggestions);
        }
    }

    /// Twitch's matches for the query asked in `request`. `None` (it couldn't say) is kept as no
    /// matches, so the same query isn't asked again in a loop.
    pub fn receive_twitch(&mut self, request: u64, matches: Option<ghost_module_twitch::Matches>) {
        let Some((_, asked)) = self.twitch_asking.take_if(|(r, _)| *r == request) else { return };
        self.twitch.insert(asked, matches.unwrap_or_default());
    }

    /// Keeps Twitch's matches for `query` (scenes and tests).
    pub fn store_twitch(&mut self, query: &str, matches: ghost_module_twitch::Matches) {
        self.twitch.insert(key(query), matches);
    }

    /// Twitch's matches for `query`, else for the longest start of it already answered.
    fn twitch_matches(&self, query: &str) -> Option<&ghost_module_twitch::Matches> {
        let mut q = key(query);
        loop {
            if let Some(m) = self.twitch.get(&q) {
                return Some(m);
            }
            q.pop()?;
        }
    }

    /// Keeps YouTube's suggestions for `query`.
    pub fn store(&mut self, query: &str, suggestions: Vec<String>) {
        // Bounded by what one session types; a few KB.
        self.cache.insert(key(query), suggestions);
    }

    /// YouTube's suggestions for `query`, else for the longest start of it already answered
    /// (so the list doesn't empty while the next answer is on its way).
    fn suggestions(&self, query: &str) -> &[String] {
        let mut q = key(query);
        loop {
            if let Some(s) = self.cache.get(&q) {
                return s;
            }
            if q.pop().is_none() {
                return &[];
            }
        }
    }

    /// Puts `query` first among the recent searches, once.
    pub fn remember(&mut self, query: &str) {
        self.forget(query);
        self.recent.insert(0, query.to_owned());
        self.recent.truncate(RECENT_KEPT);
    }

    pub fn forget(&mut self, query: &str) {
        let k = key(query);
        self.recent.retain(|q| key(q) != k);
    }
}

/// Whether the list shows: the field has focus and text, and Escape didn't close it.
pub fn visible(s: &App) -> bool {
    s.search.focused && !s.suggest.closed && !s.search.text.trim().is_empty()
}

/// The best `cap` of `candidates` for `query`, best first (equals keep their order).
fn best<T>(query: &str, candidates: impl Iterator<Item = (T, String)>, cap: usize) -> Vec<(T, String, Match)> {
    let mut found: Vec<(T, String, Match)> =
        candidates.filter_map(|(t, label)| Match::of(query, &label).map(|m| (t, label, m))).collect();
    found.sort_by_key(|(_, _, m)| std::cmp::Reverse(m.score));
    found.truncate(cap);
    found
}

/// The list for what's typed, group by group.
pub fn entries(s: &App) -> Vec<Entry> {
    let query = s.search.text.trim();
    let mut out: Vec<Entry> = Vec::new();
    let mut push = |group: Group, found: Vec<(Action, String, Match)>, detail: &dyn Fn(&Action) -> String| {
        out.extend(found.into_iter().map(|(action, label, m)| Entry { group, detail: detail(&action), label, lit: m.ranges, action }));
    };
    let none = |_: &Action| String::new();
    let recent = best(query, s.suggest.recent.iter().map(|q| (Action::Search(q.clone()), q.clone())), Group::Recent.cap());
    let shown_recent: Vec<String> = recent.iter().map(|(_, label, _)| key(label)).collect();
    push(Group::Recent, recent, &none);
    if s.settings.mode == crate::platform::Mode::Twitch {
        // Twitch's own matches, live channels first, lit where the query matches.
        if let Some(m) = s.suggest.twitch_matches(query) {
            let mut channels: Vec<&ghost_module_twitch::helix::ChannelEntry> = m.channels.iter().collect();
            channels.sort_by_key(|c| c.live.is_none());
            out.extend(channels.into_iter().take(Group::Channels.cap()).map(|c| Entry {
                group: Group::Channels,
                lit: Match::of(query, &c.name).map(|m| m.ranges).unwrap_or_default(),
                label: c.name.clone(),
                detail: match &c.live {
                    Some(on) if on.game.is_empty() => "Live".to_owned(),
                    Some(on) => format!("Live · {}", on.game),
                    None => "Channel".to_owned(),
                },
                action: Action::Open(Source::Twitch(ghost_module_twitch::Page::Channel { login: c.login.clone() })),
            }));
            out.extend(m.categories.iter().take(Group::Categories.cap()).map(|c| Entry {
                group: Group::Categories,
                lit: Match::of(query, &c.name).map(|m| m.ranges).unwrap_or_default(),
                label: c.name.clone(),
                detail: "Category".to_owned(),
                action: Action::Open(Source::Twitch(ghost_module_twitch::Page::Category { id: c.id.clone(), name: c.name.clone(), language: None })),
            }));
        }
        return out;
    }
    if s.signed_in() {
        let pages = [Section::Home, Section::Shorts, Section::Subscriptions, Section::History, Section::WatchLater, Section::Liked]
            .map(|section| Source::YouTube(Page::Section(section)))
            .into_iter()
            .map(|source| (source.title(), source))
            .map(|(title, source)| (Action::Open(source), title));
        push(Group::Pages, best(query, pages, Group::Pages.cap()), &none);
    }
    // Videos the app knows: the feed, the queue and the watched one, each once.
    let mut videos: Vec<&Video> = Vec::new();
    for v in s.feed.iter().flat_map(|f| &f.videos).chain(&s.queue).chain(s.watching()) {
        if !videos.iter().any(|known| known.video_id == v.video_id) {
            videos.push(v);
        }
    }
    let mut channels: Vec<(String, String)> = Vec::new();
    let page = s.youtube.channel.as_ref().and_then(|c| c.info.ready()).map(|i| (i.channel_id.clone(), i.title.clone()));
    for (id, name) in page.into_iter().chain(videos.iter().filter_map(|v| Some((v.channel_id.clone()?, v.author.clone())))) {
        if !name.is_empty() && !channels.iter().any(|(known, _)| *known == id) {
            channels.push((id, name));
        }
    }
    let channels = channels.into_iter().map(|(channel_id, name)| {
        (Action::Open(Source::YouTube(Page::Channel { channel_id, tab: ChannelTab::Videos, sort: ChannelSort::Newest })), name)
    });
    push(Group::Channels, best(query, channels, Group::Channels.cap()), &|_| "Channel".into());
    let videos = videos.into_iter().map(|v| (Action::Watch(v.clone()), v.title.clone()));
    let author = |a: &Action| match a {
        Action::Watch(v) => v.author.clone(),
        _ => String::new(),
    };
    push(Group::Videos, best(query, videos, Group::Videos.cap()), &author);
    // YouTube's, in its order, less the typed text itself (Enter searches that) and those
    // already listed as recent.
    let typed = key(query);
    let youtube = s
        .suggest
        .suggestions(query)
        .iter()
        .filter(|q| key(q) != typed && !shown_recent.contains(&key(q)))
        .take(Group::Suggestions.cap());
    out.extend(youtube.map(|q| Entry {
        group: Group::Suggestions,
        lit: Match::of(query, q).map(|m| m.ranges).unwrap_or_default(),
        label: q.clone(),
        detail: String::new(),
        action: Action::Search(q.clone()),
    }));
    out
}

/// The lit entry, when it's still in the list.
pub fn lit(s: &App, entries: &[Entry]) -> Option<usize> {
    s.suggest.pick.filter(|&p| p < entries.len())
}

/// Runs an entry: searches, opens the page or channel, or watches the video.
pub fn run(s: &mut App, action: Action, tx: &mut Tx) {
    s.suggest.pick = None;
    match action {
        Action::Search(query) => {
            s.search.replace_text(query);
            s.submit_search();
            tx.blur();
        }
        // A category opens in the language last picked.
        Action::Open(Source::Twitch(ghost_module_twitch::Page::Category { id, name, .. })) => {
            s.open_category(&id, &name);
            tx.blur();
        }
        Action::Open(source) => {
            s.open(source);
            tx.blur();
        }
        Action::Watch(video) => s.watch_from(video, tx),
    }
}

/// Tab: the entry's text into the field, to refine before searching.
fn accept(s: &mut App, entry: &Entry, tx: &mut Tx) {
    s.search.replace_text(entry.text());
    let text = s.search.text.clone();
    if let Some(wait) = s.suggest.edited(&text, s.settings.mode) {
        tx.wake_after(wait);
    }
}

/// The search field's keys while the list shows (see the module).
pub fn field_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    if !visible(s) {
        // Down brings back a list Escape closed.
        if ev.key == Key::Down && s.suggest.closed && s.search.focused && !s.search.text.trim().is_empty() {
            s.suggest.closed = false;
            return true;
        }
        return false;
    }
    let list = entries(s);
    let count = list.len();
    if count == 0 {
        return false;
    }
    let at = lit(s, &list);
    match (&ev.key, ev.mods.shift) {
        (Key::Escape, _) => {
            s.suggest.closed = true;
            s.suggest.pick = None;
        }
        // Past either end is the typed text again.
        (Key::Down, false) => s.suggest.pick = at.map_or(Some(0), |a| (a + 1 < count).then_some(a + 1)),
        (Key::Up, false) => s.suggest.pick = at.map_or(Some(count - 1), |a| a.checked_sub(1)),
        (Key::Enter, false) => match at {
            Some(i) => run(s, list[i].action.clone(), tx),
            None => return false,
        },
        (Key::Tab, false) => accept(s, &list[at.unwrap_or(0)], tx),
        (Key::Delete, true) => match at.map(|i| &list[i]) {
            Some(Entry { group: Group::Recent, label, .. }) => s.forget_search(label),
            _ => return false,
        },
        _ => return false,
    }
    true
}

/// Asks YouTube once typing has rested, one request at a time. Runs after the worker's replies.
pub fn poll(s: &mut App, tx: &mut Tx) {
    // A scripted demo answers from its sample data (`app::scenes::demo`).
    if crate::app::demo::on() {
        crate::app::demo::suggest(s);
        return;
    }
    let Some((_, at)) = &s.suggest.due else { return };
    let twitch = s.settings.mode == crate::platform::Mode::Twitch;
    if !s.search.focused || (!twitch && s.youtube.worker.is_err()) {
        s.suggest.due = None;
        return;
    }
    if s.suggest.asking.is_some() || s.suggest.twitch_asking.is_some() {
        return;
    }
    if let Some(left) = at.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        tx.wake_after(left);
        return;
    }
    let Some((query, _)) = s.suggest.due.take() else { return };
    if twitch {
        if !s.suggest.twitch.contains_key(&query)
            && let Some(request) = s.twitch.suggest(&query)
        {
            s.suggest.twitch_asking = Some((request, query));
        }
        return;
    }
    if s.suggest.cache.contains_key(&query) {
        return;
    }
    if let Some(request) = s.send(Request::SearchSuggestions { query: &query }) {
        s.suggest.asking = Some((request, query));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scene_grid;
    use ghost_module_youtube::Account;

    fn typed(s: &mut App, text: &str) {
        s.search = rune::TextEdit::new(text);
        s.search.focused = true;
    }

    #[test]
    fn recent_searches_are_newest_first_once_and_bounded() {
        let mut g = Suggest::default();
        for q in ["a", "b", "A ", "c"] {
            g.remember(q);
        }
        assert_eq!(g.recent, ["c", "A ", "b"], "the same query (any case or spacing) moves up instead of repeating");
        for i in 0..30 {
            g.remember(&format!("q{i}"));
        }
        assert_eq!(g.recent.len(), RECENT_KEPT);
        g.forget("Q29");
        assert_eq!(g.recent[0], "q28");
    }

    #[test]
    fn typing_schedules_one_ask_and_a_known_query_none() {
        let mut g = Suggest::default();
        use crate::platform::Mode::{Twitch, YouTube};
        assert_eq!(g.edited("lofi", YouTube), Some(DEBOUNCE));
        g.store("LOFI", vec!["lofi girl".into()]);
        assert_eq!(g.edited(" lofi  ", YouTube), None, "cached per query, case and spacing aside");
        assert_eq!(g.edited(" lofi  ", Twitch), Some(DEBOUNCE), "each mode's suggestions are its own");
        g.store_twitch("lofi", ghost_module_twitch::Matches::default());
        assert_eq!(g.edited("lofi", Twitch), None);
        assert_eq!(g.edited("   ", YouTube), None);
        assert_eq!(g.edited(&"x".repeat(201), YouTube), None, "too long for the worker");
    }

    #[test]
    fn a_stale_reply_is_kept_but_the_list_shows_the_typed_query() {
        let mut g = Suggest { asking: Some((7, "lo".into())), ..Suggest::default() };
        assert!(g.awaits(7) && !g.awaits(8));
        g.receive(Ok(WorkerResult::SearchSuggestions { query: "lo".into(), suggestions: vec!["lofi".into(), "love".into()] }));
        assert!(!g.awaits(7));
        assert_eq!(g.suggestions("lo"), ["lofi", "love"]);
        assert_eq!(g.suggestions("lof"), ["lofi", "love"], "the longest answered start, until its own arrives");
        assert!(g.suggestions("x").is_empty());
        g.receive(Ok(WorkerResult::SearchSuggestions { query: "zz".into(), suggestions: vec!["zz".into()] }));
        assert!(g.suggestions("zz").is_empty(), "a reply nothing asked for is dropped");
    }

    #[test]
    fn local_matches_group_rank_and_light_their_letters() {
        let mut s = App::new();
        scene_grid(&mut s);
        s.suggest.recent = vec!["sample search".into(), "nothing alike".into()];
        s.suggest.store("smpl", vec!["SMPL".into(), "sample".into(), "Sample Search".into()]);
        typed(&mut s, "smpl");
        let list = entries(&s);
        let groups: Vec<Group> = list.iter().map(|e| e.group).collect();
        assert_eq!(groups, [Group::Recent, Group::Videos, Group::Videos, Group::Videos, Group::Videos, Group::Suggestions]);
        assert_eq!(list[0].action, Action::Search("sample search".into()));
        let lit: String = list[1].lit.iter().map(|r| &list[1].label[r.clone()]).collect();
        assert_eq!(lit.to_lowercase(), "smpl");
        assert_eq!(list[5].label, "sample", "YouTube's echo of the typed text and of a recent search are left out");
        typed(&mut s, "chnl 2");
        let list = entries(&s);
        assert_eq!(list.first().map(|e| (e.group, e.label.as_str())), Some((Group::Channels, "Channel 2")));
        typed(&mut s, "hist");
        assert_eq!(entries(&s).first().map(|e| e.label.as_str()), Some("History"), "the account's pages while signed in");
        s.youtube.account = Account::SignedOut { notice: None };
        assert!(entries(&s).iter().all(|e| e.group != Group::Pages));
    }

    #[test]
    fn twitch_mode_suggests_twitchs_channels_live_first_and_categories() {
        use ghost_module_twitch::helix::{Category, ChannelEntry, OnAir};
        let mut s = App::new();
        crate::app::scene_twitch(&mut s);
        let chan = |login: &str, live: bool| ChannelEntry {
            id: login.into(),
            login: login.into(),
            name: login.into(),
            live: live.then(|| OnAir { game: "Art".into(), ..OnAir::default() }),
            avatar: None,
        };
        let matches = ghost_module_twitch::Matches {
            channels: vec![chan("lirik_off", false), chan("lirik", true)],
            categories: vec![Category { id: "9".into(), name: "Lirik's Game".into(), box_art_url: String::new() }],
        };
        s.suggest.store_twitch("lir", matches);
        typed(&mut s, "lirik");
        let list = entries(&s);
        assert_eq!(list.iter().map(|e| (e.group, e.label.as_str())).collect::<Vec<_>>(), [
            (Group::Channels, "lirik"),
            (Group::Channels, "lirik_off"),
            (Group::Categories, "Lirik's Game")
        ], "the longest answered start shows until its own arrives");
        assert_eq!(list[0].detail, "Live · Art");
        assert_eq!(list[0].action, Action::Open(Source::Twitch(ghost_module_twitch::Page::Channel { login: "lirik".into() })));
        // A reply for the request in flight lands in the cache; others are dropped.
        s.suggest.twitch_asking = Some((5, "lirik".into()));
        s.suggest.receive_twitch(6, None);
        assert!(s.suggest.twitch_asking.is_some());
        s.suggest.receive_twitch(5, None);
        assert!(s.suggest.twitch.contains_key("lirik"), "a failure is remembered as no matches, not asked again");
    }

    mod dropdown {
        use crate::shell::AppState;
        use ghost_kernel::Shell;
        use crate::app::{App, Route, scene_grid};
        use rune::{Env, Key, KeyEvent, Mods, Runtime};

        fn focused_search() -> Runtime<Shell> {
            let mut s = App::new();
            scene_grid(&mut s);
            s.suggest.recent = vec!["sample one".into(), "lofi".into()];
            let mut rt = Runtime::new(crate::shell::build(s, true), crate::ui::view, (1440.0, 900.0), Env::new(true, 1.0));
            rt.on_key = Some(crate::shell::on_key);
            rt.frame(0.0);
            rt.update(|_, tx| tx.focus("search", true));
            rt.frame(1.0 / 60.0);
            rt
        }

        fn press(rt: &mut Runtime<Shell>, key: Key, mods: Mods) {
            rt.key(KeyEvent { key, mods });
            rt.frame(1.0 / 60.0);
        }

        fn type_in(rt: &mut Runtime<Shell>, text: &str) {
            for c in text.chars() {
                press(rt, Key::Text(c.to_string()), Mods::default());
            }
        }

        #[test]
        fn arrows_light_entries_and_enter_runs_the_lit_one() {
            let mut rt = focused_search();
            type_in(&mut rt, "sample");
            assert!(rt.find("search-suggest").is_some(), "the list shows under the field");
            assert!(rt.find("suggest-0").is_some());
            press(&mut rt, Key::Down, Mods::default());
            assert_eq!(rt.state.app().suggest.pick, Some(0));
            press(&mut rt, Key::Up, Mods::default());
            assert_eq!(rt.state.app().suggest.pick, None, "up from the first is the typed text again");
            press(&mut rt, Key::Up, Mods::default());
            press(&mut rt, Key::Down, Mods::default());
            assert_eq!(rt.state.app().suggest.pick, None, "down from the last too");
            rt.update(|s, _| { let s = s.app_mut(); s.suggest.recent.reverse() });
            rt.frame(1.0 / 60.0);
            press(&mut rt, Key::Down, Mods::default());
            press(&mut rt, Key::Enter, Mods::default());
            // No worker in tests: the search is asked for and remembered, the feed stays.
            assert_eq!(rt.state.app().search.text, "sample one", "the recent search ran");
            assert_eq!(rt.state.app().suggest.recent, ["sample one", "lofi"]);
            assert!(!rt.state.app().search.focused && rt.find("search-suggest").is_none(), "and the field let go");
        }

        #[test]
        fn enter_without_a_lit_entry_searches_the_text_and_remembers_it() {
            let mut rt = focused_search();
            type_in(&mut rt, "sample vid");
            press(&mut rt, Key::Enter, Mods::default());
            assert_eq!(rt.state.app().suggest.recent[0], "sample vid");
            assert!(!rt.state.app().search.focused);
        }

        #[test]
        fn a_video_entry_watches_it() {
            let mut rt = focused_search();
            type_in(&mut rt, "sample video 4");
            let at = crate::suggest::entries(rt.state.app()).iter().position(|e| e.label == "Sample video 4");
            rt.update(|s, _| { let s = s.app_mut(); s.suggest.pick = at });
            rt.frame(1.0 / 60.0);
            press(&mut rt, Key::Enter, Mods::default());
            assert!(matches!(rt.state.app().route(), Route::Watch(v) if v.title == "Sample video 4"));
        }

        #[test]
        fn tab_accepts_escape_closes_then_behaves_as_before_and_typing_reaches_no_shortcut() {
            let mut rt = focused_search();
            type_in(&mut rt, "lof");
            press(&mut rt, Key::Tab, Mods::default());
            assert_eq!(rt.state.app().search.text, "lofi", "Tab puts the first entry in the field");
            assert_eq!(rt.presented_focus_key(), Some("input"), "and focus stays");
            press(&mut rt, Key::Escape, Mods::default());
            assert!(rt.find("search-suggest").is_none(), "Escape closes the list");
            assert!(rt.state.app().suggest.closed);
            press(&mut rt, Key::Down, Mods::default());
            assert!(rt.find("search-suggest").is_some(), "Down brings it back");
            rt.update(|s, _| {
                let s = s.app_mut();
                crate::app::scene_watch(s);
                s.search.replace_text("");
                s.suggest.recent = vec!["tfm talk".into()];
            });
            rt.frame(1.0 / 60.0);
            rt.update(|_, tx| tx.focus("search", true));
            rt.frame(1.0 / 60.0);
            type_in(&mut rt, "tfm");
            assert!(rt.find("search-suggest").is_some());
            assert!(!rt.state.app().settings.theater && !rt.state.app().fullscreen && !rt.state.app().settings.muted, "player keys stay out of the field");
            press(&mut rt, Key::Escape, Mods::default());
            assert!(matches!(rt.state.app().route(), Route::Watch(_)), "the first Escape closes the list");
            press(&mut rt, Key::Escape, Mods::default());
            assert!(!rt.state.app().search.focused && matches!(rt.state.app().route(), Route::Watch(_)), "the second does what it did before: leaves the field");
            press(&mut rt, Key::Escape, Mods::default());
            assert!(matches!(rt.state.app().route(), Route::Browse), "then the video");
        }

        #[test]
        fn shift_delete_and_the_cross_forget_a_recent_search() {
            let mut rt = focused_search();
            type_in(&mut rt, "s");
            press(&mut rt, Key::Down, Mods::default());
            press(&mut rt, Key::Delete, Mods { shift: true, ..Mods::default() });
            assert_eq!(rt.state.app().suggest.recent, ["lofi"]);
            assert_eq!(rt.state.app().search.text, "s", "the field is untouched");
            rt.update(|s, _| { let s = s.app_mut(); s.search.replace_text("l") });
            rt.frame(1.0 / 60.0);
            let (x, y) = rt.find("suggest-forget-0").unwrap_or_else(|| panic!("no forget button"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            assert!(rt.state.app().suggest.recent.is_empty());
            assert_eq!(rt.state.app().search.text, "l", "the row's own press didn't run");
        }

        #[test]
        fn a_click_on_an_entry_runs_it() {
            let mut rt = focused_search();
            type_in(&mut rt, "lofi");
            let (x, y) = rt.find("suggest-0").unwrap_or_else(|| panic!("no entry"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.app().suggest.recent, ["lofi", "sample one"], "the search ran");
            assert!(!rt.state.app().search.focused);
        }

        #[test]
        fn a_channel_entry_opens_the_channel() {
            let mut rt = focused_search();
            type_in(&mut rt, "channel 3");
            let at = crate::suggest::entries(rt.state.app()).iter().position(|e| e.label == "Channel 3");
            rt.update(|s, _| { let s = s.app_mut(); s.suggest.pick = at });
            rt.frame(1.0 / 60.0);
            press(&mut rt, Key::Enter, Mods::default());
            assert_eq!(rt.state.app().youtube.channel.as_ref().map(|c| c.channel_id.as_str()), Some("UCsamplechannel0000003"));
        }
    }
}
