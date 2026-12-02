//! Emotes in the owner's chat: each channel's 7TV, BTTV and FFZ sets and the owner's own Twitch emotes
//! (`/api/chat/emotes/:channelId`), matched against whole words of messages as Chatterino does (Twitch's own emote
//! fragments stay as Twitch sent them), the picker beside the composer, and `:`, `@` and Tab completion.
//!
//! Emotes in a message are drawn inline at the line's height from their 2× art. Animated art plays through
//! `images::animation` (Rune paints images inside text without its animation clock): only on rows on screen, only while
//! chat shows in a window that draws, and still (first frame) when the chat setting "Animated emotes" is off or the
//! system asks for reduced motion. The picker's preview plays the same way.

use crate::StreamState;
use ghost_kernel::Shell;
use std::cell::Cell;
use std::collections::HashMap;

use rune::{El, KeyEvent, Pixels, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    IconButton, IconButtonVariant, Kit, Placement, SegmentedControl, TextInput, popover, scrim,
};
use stream_contract::{
    ChatEmoteProviderStatusProvider as StatusProvider, ChatEmoteProviderStatusScope as StatusScope,
    ChatEmoteProviderStatusState, OwnerChatEmote, OwnerChatEmoteProvider as Provider,
    OwnerChatEmoteScope as Scope, OwnerChatEmoteSet, TwitchMessagePart,
};

use super::{ChatView, Purpose, SHOWN};
use crate::app::images::animation::{Motion, Wake, Where};
use crate::app::images::{self, Images};
use crate::app::state::{Call, Command, Purpose as AppPurpose, State};
use crate::app::{icons, settings, theme, ui};
use crate::service::client::{Method, ServiceError, parse};

/// Images one message draws at most; later emotes stay as their names.
const MAX_IMAGES: usize = 64;
/// Emotes the picker shows at once; a search finds the rest.
const PICKER_SHOWN: usize = 300;
/// Completions offered at once.
const SUGGESTED: usize = 40;
/// Recent chatters `@` completion offers from.
const CHATTERS: usize = 100;
/// Emotes the Recent tab remembers on this install.
pub const RECENT: usize = 24;
/// The height emotes are drawn at in a message, and the widest a wide one may be.
const LINE: f32 = 24.0;
const WIDEST: f32 = LINE * 4.0;

/// A channel's emotes: asked for once its chat connects, kept while it is listed. A failed load is asked for again
/// with the channel's next full frame.
pub enum ChannelEmotes {
    Loading,
    Ready(Box<EmoteSet>),
    Failed(String),
}

/// One channel's emotes as the service sent them, with the words chat draws as images.
pub struct EmoteSet {
    emotes: Vec<OwnerChatEmote>,
    /// Third-party emotes by name: a channel's over the global sets, then 7TV over BTTV over FFZ.
    words: HashMap<String, usize>,
    /// Sets that could not be read, for the picker to name.
    unavailable: Vec<String>,
}

/// Which emote wins a name: the owner's own Twitch emote, then a channel's set over the global ones.
fn rank(emote: &OwnerChatEmote) -> u8 {
    let provider = match emote.provider {
        Provider::Twitch => return 100,
        Provider::X7tv => 3,
        Provider::Bttv => 2,
        Provider::Ffz => 1,
    };
    provider + if emote.scope == Scope::Channel { 10 } else { 0 }
}

pub fn provider_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Twitch => "Twitch",
        Provider::X7tv => "7TV",
        Provider::Bttv => "BTTV",
        Provider::Ffz => "FFZ",
    }
}

/// Where an emote comes from, as its tooltip and the picker's preview name it: "7TV · Channel", "Twitch · MemberA".
pub fn origin(emote: &OwnerChatEmote) -> String {
    format!(
        "{} · {}",
        provider_label(emote.provider),
        emote.group.as_str()
    )
}

impl EmoteSet {
    pub fn new(set: OwnerChatEmoteSet) -> Self {
        let mut words: HashMap<String, usize> = HashMap::new();
        for (index, emote) in set.emotes.iter().enumerate() {
            if emote.provider == Provider::Twitch {
                continue;
            }
            let name = emote.name.to_string();
            let better = words
                .get(&name)
                .and_then(|held| set.emotes.get(*held))
                .is_none_or(|held| rank(emote) > rank(held));
            if better {
                words.insert(name, index);
            }
        }
        let unavailable = set
            .providers
            .iter()
            .filter_map(|status| match &status.state {
                ChatEmoteProviderStatusState::Unavailable { message } => {
                    let provider = match status.provider {
                        StatusProvider::Twitch => "Your Twitch",
                        StatusProvider::X7tv => "7TV",
                        StatusProvider::Bttv => "BTTV",
                        StatusProvider::Ffz => "FFZ",
                    };
                    let scope = match status.scope {
                        StatusScope::User => "emotes",
                        StatusScope::Channel => "channel emotes",
                        StatusScope::Global => "global emotes",
                    };
                    Some(format!("{provider} {scope} are unavailable: {message}"))
                }
                ChatEmoteProviderStatusState::Ready { .. } => None,
            })
            .collect();
        Self {
            emotes: set.emotes,
            words,
            unavailable,
        }
    }

    /// The third-party emote a whole word of a message draws.
    pub fn word(&self, word: &str) -> Option<&OwnerChatEmote> {
        self.words
            .get(word)
            .and_then(|index| self.emotes.get(*index))
    }

    /// Emotes offered for typing, once per name, the winning one of each.
    fn listed(&self) -> impl Iterator<Item = &OwnerChatEmote> {
        let mut best: HashMap<&str, &OwnerChatEmote> = HashMap::new();
        for emote in self.emotes.iter().filter(|emote| emote.listed) {
            let held = best.get(emote.name.as_str());
            if held.is_none_or(|held| rank(emote) > rank(held)) {
                best.insert(emote.name.as_str(), emote);
            }
        }
        self.emotes.iter().filter(move |emote| {
            best.get(emote.name.as_str())
                .is_some_and(|won| std::ptr::eq(*won, *emote))
        })
    }

    fn named(&self, name: &str) -> Option<&OwnerChatEmote> {
        self.listed().find(|emote| emote.name.as_str() == name)
    }
}

/// The picker over one view's composer: the shown tab, its search, and the emote under the pointer.
pub struct Picker {
    /// The view whose composer it inserts into.
    pub view: ChatView,
    pub tab: Tab,
    pub search: TextEdit,
    hovered: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Recent,
    Twitch,
    SevenTv,
    Bttv,
    Ffz,
}

impl Tab {
    const ALL: [Tab; 5] = [Tab::Recent, Tab::Twitch, Tab::SevenTv, Tab::Bttv, Tab::Ffz];

    fn label(self) -> &'static str {
        match self {
            Tab::Recent => "Recent",
            Tab::Twitch => "Twitch",
            Tab::SevenTv => "7TV",
            Tab::Bttv => "BTTV",
            Tab::Ffz => "FFZ",
        }
    }

    fn provider(self) -> Option<Provider> {
        match self {
            Tab::Recent => None,
            Tab::Twitch => Some(Provider::Twitch),
            Tab::SevenTv => Some(Provider::X7tv),
            Tab::Bttv => Some(Provider::Bttv),
            Tab::Ffz => Some(Provider::Ffz),
        }
    }
}

/// A Tab completion under way: Tab again moves to the next option while the text is as it left it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cycle {
    start: usize,
    options: Vec<String>,
    index: usize,
    text: String,
    caret: usize,
}

/// The `:` and `@` lists under the composer and Tab completion.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Complete {
    pub active: usize,
    /// Escape closed the list for this text.
    pub dismissed: bool,
    cycle: Option<Cycle>,
}

#[derive(Default)]
pub struct Emotes {
    sets: HashMap<String, ChannelEmotes>,
    pub picker: Option<Picker>,
    /// Emotes used since the install's preferences were read, newest first; until then the saved ones.
    recent: Option<Vec<String>>,
    /// Set by the window each frame: the system asks for reduced motion, so previews stay still.
    pub reduced_motion: Cell<bool>,
}

impl Emotes {
    pub fn set(&self, channel: &str) -> Option<&EmoteSet> {
        match self.sets.get(channel)? {
            ChannelEmotes::Ready(set) => Some(set),
            ChannelEmotes::Loading | ChannelEmotes::Failed(_) => None,
        }
    }

    /// Forgets the emotes of channels no longer listed.
    pub fn retain(&mut self, listed: impl Fn(&String) -> bool) {
        self.sets.retain(|id, _| listed(id));
    }
}

/// Asks for a channel's emotes unless they are loading or loaded.
pub fn load(s: &mut State, channel: &str) {
    if matches!(
        s.chat.emotes.sets.get(channel),
        Some(ChannelEmotes::Loading | ChannelEmotes::Ready(_))
    ) {
        return;
    }
    s.chat
        .emotes
        .sets
        .insert(channel.to_string(), ChannelEmotes::Loading);
    s.commands.send(Command::Call(Call {
        purpose: AppPurpose::Chat(Purpose::Emotes(channel.to_string())),
        method: Method::Get,
        path: format!("/api/chat/emotes/{channel}"),
        body: None,
    }));
}

pub fn receive(s: &mut State, channel: String, result: Result<serde_json::Value, ServiceError>) {
    // A channel dropped from the list meanwhile keeps nothing.
    if !s.chat.emotes.sets.contains_key(&channel) {
        return;
    }
    let loaded = match parse::<OwnerChatEmoteSet>(result) {
        Ok(set) => ChannelEmotes::Ready(Box::new(EmoteSet::new(set))),
        // Chat reads on with emote names as text.
        Err(error) => ChannelEmotes::Failed(error.message()),
    };
    s.chat.emotes.sets.insert(channel.clone(), loaded);
    let shown: Vec<_> = s
        .chat
        .snapshots
        .get(&channel)
        .map(|snapshot| {
            let skip = snapshot.messages.len().saturating_sub(SHOWN);
            snapshot.messages[skip..].to_vec()
        })
        .unwrap_or_default();
    super::request_images(s, &shown);
    request_picker(s);
}

/// What an emote in a message is drawn from.
#[derive(Clone, Copy, Debug)]
pub enum Art<'a> {
    /// A Twitch emote fragment, as Twitch sent it.
    Native {
        id: &'a str,
        animated: bool,
    },
    Emote(&'a OwnerChatEmote),
}

/// The 2× art chat draws for a third-party emote: animated when it is (it plays or shows its first frame).
fn chat_url(emote: &OwnerChatEmote) -> &str {
    if emote.animated {
        emote.images.large.as_str()
    } else {
        emote.images.large_still.as_str()
    }
}

impl Art<'_> {
    fn url(&self) -> String {
        match self {
            Art::Native { id, animated } => images::emote_url(id, *animated),
            Art::Emote(emote) => chat_url(emote).to_string(),
        }
    }

    fn animated(&self) -> bool {
        match self {
            Art::Native { animated, .. } => *animated,
            Art::Emote(emote) => emote.animated,
        }
    }
}

/// An emote with the zero-width emotes stacked over it.
#[derive(Clone, Debug)]
pub struct Stack<'a> {
    /// What it reads as: the emotes' names, separated by spaces.
    pub name: String,
    pub base: Art<'a>,
    pub overlays: Vec<&'a OwnerChatEmote>,
}

impl Stack<'_> {
    /// The image this stack draws: the base alone, or the base with its overlays.
    fn key(&self) -> String {
        let base = self.base.url();
        if self.overlays.is_empty() {
            return base;
        }
        let overlays: Vec<&str> = self.overlays.iter().map(|emote| chat_url(emote)).collect();
        images::stack(&base, &overlays)
    }
}

/// A message's text as chat draws it.
#[derive(Clone, Debug)]
pub enum Piece<'a> {
    Text(&'a str),
    Literal(&'a str),
    Mention { text: &'a str, user_id: &'a str },
    Emote(Stack<'a>),
}

/// The pieces of `parts`: Twitch's fragments as sent, and whole words of text that name a third-party emote in `set`
/// (no punctuation stripped, as Chatterino matches them). A zero-width emote after another emote, with only spaces
/// between, is stacked over it.
pub fn pieces<'a>(parts: &'a [TwitchMessagePart], set: Option<&'a EmoteSet>) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut drawn = 0;
    for part in parts {
        match part {
            TwitchMessagePart::Text { text } => words(text.as_str(), set, &mut out, &mut drawn),
            TwitchMessagePart::Literal { text } => out.push(Piece::Literal(text.as_str())),
            TwitchMessagePart::Mention { text, user_id } => out.push(Piece::Mention {
                text: text.as_str(),
                user_id: user_id.as_str(),
            }),
            TwitchMessagePart::Emote { text, id, animated } if drawn < MAX_IMAGES => {
                drawn += 1;
                out.push(Piece::Emote(Stack {
                    name: text.to_string(),
                    base: Art::Native {
                        id: id.as_str(),
                        animated: *animated,
                    },
                    overlays: Vec::new(),
                }));
            }
            TwitchMessagePart::Emote { text, .. } => out.push(Piece::Text(text.as_str())),
        }
    }
    out
}

/// Byte ranges of `text`'s whitespace-separated words.
fn word_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (at, character) in text.char_indices() {
        match (character.is_whitespace(), start) {
            (true, Some(from)) => {
                ranges.push((from, at));
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = start {
        ranges.push((from, text.len()));
    }
    ranges
}

fn words<'a>(
    text: &'a str,
    set: Option<&'a EmoteSet>,
    out: &mut Vec<Piece<'a>>,
    drawn: &mut usize,
) {
    let Some(set) = set else {
        if !text.is_empty() {
            out.push(Piece::Text(text));
        }
        return;
    };
    let mut pending = 0;
    for (start, end) in word_ranges(text) {
        let Some(emote) = set.word(&text[start..end]) else {
            continue;
        };
        if *drawn >= MAX_IMAGES {
            break;
        }
        let between = &text[pending..start];
        if emote.zero_width
            && between.chars().all(char::is_whitespace)
            && let Some(Piece::Emote(stack)) = out.last_mut()
            && stack.overlays.len() < images::MAX_OVERLAYS
        {
            stack.overlays.push(emote);
            stack.name.push(' ');
            stack.name.push_str(emote.name.as_str());
            *drawn += 1;
            pending = end;
            continue;
        }
        if start > pending {
            out.push(Piece::Text(between));
        }
        out.push(Piece::Emote(Stack {
            name: emote.name.to_string(),
            base: Art::Emote(emote),
            overlays: Vec::new(),
        }));
        *drawn += 1;
        pending = end;
    }
    if pending < text.len() {
        out.push(Piece::Text(&text[pending..]));
    }
}

/// The images a message's emotes draw: each base, and each stack.
pub fn message_images(set: Option<&EmoteSet>, parts: &[TwitchMessagePart]) -> Vec<String> {
    let mut urls = Vec::new();
    for piece in pieces(parts, set) {
        if let Piece::Emote(stack) = piece {
            urls.push(stack.base.url());
            if !stack.overlays.is_empty() {
                urls.push(stack.key());
            }
        }
    }
    urls
}

/// The images of a message's emotes that may move: an animated base, and each stack with a moving part. A row watches
/// them while on screen.
pub fn animated_images(set: Option<&EmoteSet>, parts: &[TwitchMessagePart]) -> Vec<String> {
    let mut keys = Vec::new();
    for piece in pieces(parts, set) {
        let Piece::Emote(stack) = piece else { continue };
        let overlays = stack.overlays.iter().any(|emote| emote.animated);
        if stack.base.animated() {
            keys.push(stack.base.url());
        }
        if !stack.overlays.is_empty() && (overlays || stack.base.animated()) {
            keys.push(stack.key());
        }
    }
    keys
}

/// Whether emotes move now: the chat setting "Animated emotes" is on and the system does not ask for reduced motion.
pub fn motion(s: &State) -> Motion {
    let enabled = super::settings::preferences(s)
        .appearance
        .as_ref()
        .is_none_or(|appearance| appearance.animated_emotes);
    if enabled && !s.chat.emotes.reduced_motion.get() {
        Motion::Play
    } else {
        Motion::Still
    }
}

/// Frame hook (`main.rs`): steps the animated emotes on screen, forgetting places that no longer show (chat hidden,
/// another channel shown, the picker closed), and asks for the frame of the next change. It never changes what the
/// view draws, so it returns false.
pub fn animate(s: &mut State, clock: f64, tx: &mut Tx) -> bool {
    let chat: Vec<String> = super::on_screen(s)
        .into_iter()
        .map(|(_, channel)| channel.user_id.to_string())
        .collect();
    let picker = s.chat.emotes.picker.is_some();
    let motion = motion(s);
    let player = &mut s.images.animations;
    player.retain_watched(|scope| match scope {
        Where::Chat(channel) => chat.contains(channel),
        Where::Picker => picker,
    });
    match player.tick(motion, clock) {
        Wake::Idle => {}
        Wake::At(at) => tx.wake_at(at),
        Wake::After(seconds) => tx.wake_after(std::time::Duration::from_secs_f64(seconds)),
    }
    false
}

/// An element filling its parent that tells the animation player while it is on screen, so `keys` play only then.
/// Its key names `keys`, so a row whose emotes change (its channel's sets loaded) reports again.
pub fn watcher(place: &str, scope: Where, keys: Vec<String>) -> El {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    keys.hash(&mut hash);
    let place = place.to_string();
    el().key(format!("emote-watch-{place}-{:x}", hash.finish()))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_visible(move |s: &mut Shell, on, tx| {
            let s = s.stream_mut();
            s.images
                .animations
                .watch(&place, scope.clone(), keys.clone(), on);
            // What is on screen is not drawn: the view need not run.
            tx.live_only();
        })
}

/// How an emote stack is drawn inline: its image (the stack once composed, else the base alone) and its width in
/// points, at the line's height; `None` while nothing has loaded, so its name stands in.
pub fn inline(images: &Images, stack: &Stack) -> Option<(Pixels, f32)> {
    let pixels = images
        .pixels(&stack.key())
        .or_else(|| images.pixels(&stack.base.url()))?;
    let (width, height) = pixels.size();
    let wide = if height == 0 {
        1.0
    } else {
        width as f32 / height as f32
    };
    Some((pixels, (LINE * wide).clamp(LINE, WIDEST)))
}

/// The emotes Recent shows, newest first: those used here, else the install's saved ones.
fn recent(s: &State) -> Vec<String> {
    s.chat.emotes.recent.clone().unwrap_or_else(|| {
        s.settings
            .preferences
            .as_ref()
            .map(|preferences| {
                preferences
                    .recent_emotes
                    .iter()
                    .map(|name| name.to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Puts `name` first in Recent and saves it with the install's preferences.
fn remember(s: &mut State, name: &str) {
    let mut names = recent(s);
    names.retain(|held| held != name);
    names.insert(0, name.to_string());
    names.truncate(RECENT);
    s.chat.emotes.recent = Some(names.clone());
    settings::save_recent_emotes(s, names);
}

/// The view the open picker inserts into.
fn picker_view(s: &State) -> ChatView {
    s.chat
        .emotes
        .picker
        .as_ref()
        .map_or(ChatView::Main, |picker| picker.view)
}

/// Inserts `name` at the picker's composer caret (over its selection) with a space either side as needed. The picker
/// closes and the composer keeps the caret unless `close` is false (Shift-click).
pub fn insert(s: &mut State, name: &str, close: bool) {
    let view = picker_view(s);
    let edit = &mut s.chat.view_mut(view).composer;
    let (start, end) = edit.range();
    let mut piece = String::new();
    if edit.text[..start]
        .chars()
        .next_back()
        .is_some_and(|character| !character.is_whitespace())
    {
        piece.push(' ');
    }
    piece.push_str(name);
    if edit.text[end..]
        .chars()
        .next()
        .is_none_or(|character| !character.is_whitespace())
    {
        piece.push(' ');
    }
    edit.insert(&piece);
    s.chat.view_mut(view).error = None;
    remember(s, name);
    if close {
        close_picker(s);
    }
}

/// Opens the picker over `view`'s composer for `channel` (moving it from another view), or closes it there.
pub fn toggle_picker(s: &mut State, view: ChatView, channel: &str) {
    let open_here = s
        .chat
        .emotes
        .picker
        .as_ref()
        .is_some_and(|picker| picker.view == view);
    if s.chat.emotes.picker.is_some() {
        close_picker(s);
    }
    if open_here {
        return;
    }
    let owned = s.chat.emotes.set(channel).is_some_and(|set| {
        set.emotes
            .iter()
            .any(|emote| emote.provider == Provider::Twitch)
    });
    let tab = if !recent(s).is_empty() {
        Tab::Recent
    } else if owned {
        Tab::Twitch
    } else {
        Tab::SevenTv
    };
    let mut search = TextEdit::default();
    search.focused = true;
    s.chat.view_mut(view).composer.focused = false;
    s.chat.emotes.picker = Some(Picker {
        view,
        tab,
        search,
        hovered: None,
    });
    load(s, channel);
    request_picker(s);
}

/// Closes the picker; typing goes on in its composer.
pub fn close_picker(s: &mut State) {
    let view = picker_view(s);
    s.chat.emotes.picker = None;
    s.chat.view_mut(view).composer.focused = true;
}

fn pick_tab(s: &mut State, tab: Tab) {
    if let Some(picker) = &mut s.chat.emotes.picker {
        picker.tab = tab;
        picker.hovered = None;
    }
    request_picker(s);
}

/// A titled group of the picker's grid.
struct Section<'a> {
    title: String,
    emotes: Vec<&'a OwnerChatEmote>,
}

/// How well `name` matches `query` (lowercase): exactly, by prefix, or anywhere; `None` when it does not.
fn score(name: &str, query: &str) -> Option<u8> {
    let lower = name.to_lowercase();
    if lower == query {
        Some(0)
    } else if lower.starts_with(query) {
        Some(1)
    } else if lower.contains(query) {
        Some(2)
    } else {
        None
    }
}

/// Listed emotes matching `query`, best first: exact, then by prefix, then anywhere, shorter names first.
fn search<'a>(set: &'a EmoteSet, query: &str) -> Vec<&'a OwnerChatEmote> {
    let query = query.to_lowercase();
    let mut found: Vec<(u8, &OwnerChatEmote)> = set
        .listed()
        .filter_map(|emote| score(emote.name.as_str(), &query).map(|score| (score, emote)))
        .collect();
    found.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.name.len().cmp(&b.1.name.len()))
            .then_with(|| a.1.name.as_str().cmp(b.1.name.as_str()))
    });
    found.into_iter().map(|(_, emote)| emote).collect()
}

/// The shown channel's display name, to put its owned emotes first.
fn channel_login(s: &State, channel: &str) -> String {
    s.chat
        .channels
        .iter()
        .find(|known| known.user_id.as_str() == channel)
        .map(|known| known.login.to_lowercase())
        .unwrap_or_default()
}

/// What the picker shows: its sections, and how many emotes they would hold unbounded.
fn sections<'a>(
    s: &State,
    set: &'a EmoteSet,
    picker: &Picker,
    channel: &str,
) -> (Vec<Section<'a>>, usize) {
    let query = picker.search.text.trim();
    let mut sections: Vec<Section<'a>> = if !query.is_empty() {
        vec![Section {
            title: "Results".into(),
            emotes: search(set, query),
        }]
    } else {
        match picker.tab.provider() {
            None => vec![Section {
                title: "Recently used".into(),
                emotes: recent(s)
                    .iter()
                    .filter_map(|name| set.named(name))
                    .collect(),
            }],
            Some(Provider::Twitch) => {
                let login = channel_login(s, channel);
                let mut groups: Vec<Section<'a>> = Vec::new();
                for emote in set
                    .listed()
                    .filter(|emote| emote.provider == Provider::Twitch)
                {
                    match groups
                        .iter_mut()
                        .find(|group| group.title == emote.group.as_str())
                    {
                        Some(group) => group.emotes.push(emote),
                        None => groups.push(Section {
                            title: emote.group.to_string(),
                            emotes: vec![emote],
                        }),
                    }
                }
                // The shown channel's emotes first, Twitch's own last, the rest by name.
                groups.sort_by_key(|group| {
                    let order = if group.title.to_lowercase() == login {
                        0
                    } else if group.title == "Twitch" {
                        2
                    } else {
                        1
                    };
                    (order, group.title.to_lowercase())
                });
                groups
            }
            Some(provider) => [(Scope::Channel, "Channel"), (Scope::Global, "Global")]
                .into_iter()
                .map(|(scope, title)| Section {
                    title: title.into(),
                    emotes: set
                        .listed()
                        .filter(|emote| emote.provider == provider && emote.scope == scope)
                        .collect(),
                })
                .filter(|section| !section.emotes.is_empty())
                .collect(),
        }
    };
    let total = sections.iter().map(|section| section.emotes.len()).sum();
    let mut room = PICKER_SHOWN;
    for section in &mut sections {
        section.emotes.truncate(room);
        room -= section.emotes.len();
    }
    sections.retain(|section| !section.emotes.is_empty());
    (sections, total)
}

/// Asks for the still art of every emote the open picker shows.
fn request_picker(s: &mut State) {
    let Some(picker) = &s.chat.emotes.picker else {
        return;
    };
    let Some(channel) = picker
        .view
        .channel(s)
        .map(|channel| channel.user_id.to_string())
    else {
        return;
    };
    let Some(set) = s.chat.emotes.set(&channel) else {
        return;
    };
    let urls: Vec<String> = sections(s, set, picker, &channel)
        .0
        .iter()
        .flat_map(|section| {
            section
                .emotes
                .iter()
                .map(|emote| emote.images.large_still.clone())
        })
        .collect();
    for url in urls {
        images::request(s, url);
    }
}

fn emote_key(emote: &OwnerChatEmote) -> String {
    format!("{}:{}", provider_label(emote.provider), emote.name.as_str())
}

/// Shows `key`'s emote (`7TV:catJAM`) in the picker's preview, as hovering it does: for scenes.
pub fn hover_for_scene(s: &mut State, key: &str) {
    if let Some(picker) = &mut s.chat.emotes.picker {
        picker.hovered = Some(key.to_string());
    }
}

fn hover(s: &mut State, key: &str, url: &str, on: bool) {
    let Some(picker) = &mut s.chat.emotes.picker else {
        return;
    };
    if on {
        picker.hovered = Some(key.to_string());
        images::request(s, url.to_string());
    } else if picker.hovered.as_deref() == Some(key) {
        picker.hovered = None;
    }
}

/// How many times wider than tall `pixels` are, within what the picker draws (1–3).
fn aspect(pixels: &Pixels) -> f32 {
    let (width, height) = pixels.size();
    if height == 0 {
        1.0
    } else {
        (width as f32 / height as f32).clamp(1.0, 3.0)
    }
}

/// An emote's image `size` points tall in a slot `size * widest` wide (a wide emote uses more of it), or a quiet
/// stand-in while it loads; the slot keeps labels after it aligned.
pub fn art(k: &Kit, images: &Images, url: &str, size: f32, widest: f32) -> El {
    let image = match images.pixels(url) {
        Some(pixels) => el()
            .w(size * aspect(&pixels).min(widest))
            .h(size)
            .pixels_fit(&pixels, SurfaceFit::Fit),
        None => row().w(size).h(size).radius(size / 4.0).fill(k.c.layer_02),
    };
    row().w(size * widest).center_y().child(image)
}

fn cell(s: &State, k: &Kit, emote: &OwnerChatEmote, section: usize) -> El {
    let name = emote.name.to_string();
    let key = emote_key(emote);
    let current = s
        .chat
        .emotes
        .picker
        .as_ref()
        .is_some_and(|picker| picker.hovered.as_deref() == Some(key.as_str()));
    let preview = emote.images.large.clone();
    let hovered = key.clone();
    // A wide emote takes a wider cell, as it does in chat.
    let (body, width) = match s.images.pixels(&emote.images.large_still) {
        Some(pixels) => {
            let wide = aspect(&pixels);
            (
                el().w(28.0 * wide)
                    .h(28.0)
                    .pixels_fit(&pixels, SurfaceFit::Fit),
                28.0 * wide + 8.0,
            )
        }
        None => (
            text(name.chars().take(4).collect::<String>())
                .font(k.ty.small)
                .color(k.c.text_faint),
            36.0,
        ),
    };
    k.interactive(
        col()
            .key(format!("chat-emote-{section}-{key}"))
            .w(width)
            .h(36.0)
            .radius(6.0)
            .center()
            .fill(if current {
                k.c.layer_02
            } else {
                rune::Color::TRANSPARENT
            })
            .child(body),
    )
    .role("button")
    .label(format!("{name}, {}", origin(emote)))
    .help(format!("{name} · {}", origin(emote)))
    .on_press_tx(move |s: &mut Shell, tx| {
        let s = s.stream_mut();
        insert(s, &name, !tx.mods().shift)
    })
    .on_hover_change(move |s: &mut Shell, on, _| {
        let s = s.stream_mut();
        hover(s, &hovered, &preview, on)
    })
}

/// The footer: the emote under the pointer, larger, with its name and where it comes from.
fn preview(s: &State, k: &Kit, set: &EmoteSet, picker: &Picker) -> El {
    let hovered = picker
        .hovered
        .as_deref()
        .and_then(|key| set.emotes.iter().find(|emote| emote_key(emote) == key));
    let mut bar = row()
        .key("chat-emote-preview")
        .w_full()
        .h(56.0)
        .px(12.0)
        .gap(10.0)
        .center_y();
    match hovered {
        Some(emote) => {
            let still = s.chat.emotes.reduced_motion.get() || !emote.animated;
            let url = if still {
                &emote.images.large_still
            } else {
                &emote.images.large
            };
            let shown = s
                .images
                .pixels(url)
                .or_else(|| s.images.pixels(&emote.images.large_still));
            let mut art = match shown {
                Some(pixels) => el()
                    .w(40.0 * aspect(&pixels))
                    .h(40.0)
                    .pixels_fit(&pixels, SurfaceFit::Fit),
                None => row().w(40.0).h(40.0).radius(8.0).fill(k.c.layer_02),
            };
            if !still {
                art = art.child(watcher(
                    "picker-preview",
                    Where::Picker,
                    vec![url.to_string()],
                ));
            }
            bar = bar.child(art).child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(
                        text(emote.name.to_string())
                            .font(k.ty.ui)
                            .color(k.c.text_strong)
                            .truncate(),
                    )
                    .child(ui::caption(k, origin(emote)).truncate()),
            );
        }
        None => {
            bar = bar.child(ui::note(
                k,
                "Click to insert · Shift-click to keep the picker open",
            ));
        }
    }
    bar
}

/// The picker while open over `view`'s composer, anchored to its emote button (keyed `chat-emote-button`).
pub fn picker(s: &State, k: &Kit, layer: &mut Vec<El>, view: ChatView, channel: &str) {
    let Some(picker) = s
        .chat
        .emotes
        .picker
        .as_ref()
        .filter(|picker| picker.view == view)
    else {
        return;
    };
    let mut body = col()
        .key("chat-emote-picker")
        .role("dialog")
        .label("Emotes")
        .w(372.0)
        .max_w(372.0)
        .min_h(0.0);
    let search = TextInput::new(&picker.search)
        .placeholder("Search emotes")
        .label("Search emotes")
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(move |s: &mut Shell| {
            let s = s.stream_mut();
            let chat = &mut s.chat;
            match &mut chat.emotes.picker {
                Some(picker) => &mut picker.search,
                // Closed meanwhile: the edit lands in the composer, which has the caret again.
                None => match view {
                    ChatView::Main => &mut chat.main.composer,
                    ChatView::Home => &mut chat.home.composer,
                },
            }
        })
        .on_change(|s: &mut Shell, _| {
            let s = s.stream_mut();
            request_picker(s)
        })
        .on_key(|s: &mut Shell, event: &KeyEvent, _| {
            let s = s.stream_mut();
            picker_key(s, event)
        })
        .build(k)
        .key("chat-emote-search");
    body = body.child(row().w_full().px(10.0).pt(10.0).child(search));
    let searching = !picker.search.text.trim().is_empty();
    let labels: Vec<&str> = Tab::ALL.iter().map(|tab| tab.label()).collect();
    let selected = Tab::ALL.iter().position(|tab| *tab == picker.tab);
    body = body.child(
        row().w_full().px(10.0).pt(8.0).child(
            SegmentedControl::new(&labels, (!searching).then_some(selected).flatten())
                .label("Emote sets")
                .width(None)
                .on_pick(|s: &mut Shell, index, _| {
                    let s = s.stream_mut();
                    if let Some(tab) = Tab::ALL.get(index) {
                        pick_tab(s, *tab);
                    }
                })
                .build(k)
                .key("chat-emote-tabs"),
        ),
    );
    let mut grid = col().w_full().gap(8.0).px(10.0).py(8.0);
    match s.chat.emotes.sets.get(channel) {
        None | Some(ChannelEmotes::Loading) => {
            grid = grid.child(ui::note(k, "Loading this channel's emotes…"));
        }
        Some(ChannelEmotes::Failed(message)) => {
            grid = grid.child(ui::error_text(k, "chat-emote-failed", message));
        }
        Some(ChannelEmotes::Ready(set)) => {
            let (shown, total) = sections(s, set, picker, channel);
            let named = shown
                .iter()
                .map(|section| section.emotes.len())
                .sum::<usize>();
            if shown.is_empty() {
                let empty = match (searching, picker.tab) {
                    (true, _) => "No emote matches that search.".to_string(),
                    (false, Tab::Recent) => "Emotes you insert show here.".to_string(),
                    (false, tab) => format!("No {} emotes in this channel.", tab.label()),
                };
                grid = grid.child(ui::note(k, empty).key("chat-emote-empty"));
            }
            for (index, section) in shown.iter().enumerate() {
                grid = grid
                    .child(
                        text(section.title.clone())
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .truncate(),
                    )
                    .child(
                        row()
                            .w_full()
                            .flex_wrap()
                            .gap(2.0)
                            .children(section.emotes.iter().map(|emote| cell(s, k, emote, index))),
                    );
            }
            if total > named {
                grid = grid.child(ui::note(
                    k,
                    format!("Showing {named} of {total}. Search to find the rest."),
                ));
            }
            let relevant = picker.tab.provider().map(provider_label);
            for problem in set.unavailable.iter().filter(|problem| {
                searching || relevant.is_none_or(|name| problem.starts_with(name))
            }) {
                grid = grid.child(ui::note(k, problem.clone()).color(theme::rose().gold));
            }
        }
    }
    body = body
        .child(
            col()
                .key("chat-emote-grid")
                .w_full()
                .h(272.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(grid),
        )
        .child(ui::divider(k));
    if let Some(ChannelEmotes::Ready(set)) = s.chat.emotes.sets.get(channel) {
        body = body.child(preview(s, k, set, picker));
    }
    layer.push(scrim("chat-emote-scrim", |s: &mut Shell| {
        close_picker(s.stream_mut())
    }));
    layer.push(popover::anchored(
        k,
        popover::raised(k, body, k.radius.md),
        &view.key("chat-emote-button"),
        Placement::TopEnd,
        8.0,
    ));
}

/// The picker's search field keys: Enter inserts the first emote shown, Escape closes.
fn picker_key(s: &mut State, event: &KeyEvent) -> bool {
    match event.key {
        rune::Key::Escape => close_picker(s),
        rune::Key::Enter => {
            let Some(channel) = picker_view(s)
                .channel(s)
                .map(|channel| channel.user_id.to_string())
            else {
                return false;
            };
            let first = match (&s.chat.emotes.picker, s.chat.emotes.set(&channel)) {
                (Some(picker), Some(set)) => sections(s, set, picker, &channel)
                    .0
                    .first()
                    .and_then(|section| section.emotes.first())
                    .map(|emote| emote.name.to_string()),
                _ => None,
            };
            if let Some(name) = first {
                insert(s, &name, !event.mods.shift);
            }
        }
        _ => return false,
    }
    true
}

/// `view`'s composer emote button.
pub fn button(s: &State, k: &Kit, view: ChatView, channel: &str, disabled: bool) -> El {
    let channel = channel.to_string();
    let open = s
        .chat
        .emotes
        .picker
        .as_ref()
        .is_some_and(|picker| picker.view == view);
    IconButton::new(&icons::SMILE)
        .variant(if open {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::Ghost
        })
        .label("Emotes")
        .help("Emotes")
        .disabled(disabled)
        .on_press(move |s: &mut Shell| {
            let s = s.stream_mut();
            toggle_picker(s, view, &channel)
        })
        .build(k)
        .key(view.key("chat-emote-button"))
}

/// What `:` or `@` before the caret offers.
#[derive(Clone, Debug, PartialEq)]
pub enum Suggestion {
    Emote {
        name: String,
        url: String,
        origin: String,
    },
    /// A recent chatter, with their name colour in chat.
    Chatter {
        login: String,
        name: String,
        color: rune::Color,
    },
}

impl Suggestion {
    pub fn id(&self) -> &str {
        match self {
            Suggestion::Emote { name, .. } => name,
            Suggestion::Chatter { login, .. } => login,
        }
    }

    /// What replaces the typed word.
    fn text(&self) -> String {
        match self {
            Suggestion::Emote { name, .. } => name.clone(),
            Suggestion::Chatter { name, .. } => format!("@{name}"),
        }
    }
}

/// The list open under the composer: emotes after `:`, recent chatters after `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    Emote,
    Mention,
}

pub struct Suggestions {
    pub trigger: Trigger,
    start: usize,
    pub items: Vec<Suggestion>,
}

/// The word the caret ends: where it starts and what it is; `None` with a selection or after a space.
fn word_before_caret(edit: &TextEdit) -> Option<(usize, &str)> {
    let (start, end) = edit.range();
    if start != end {
        return None;
    }
    let before = &edit.text[..end];
    let from = before
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace())
        .map_or(0, |(at, character)| at + character.len_utf8());
    let word = &before[from..];
    (!word.is_empty()).then_some((from, word))
}

/// Someone who wrote in a channel's kept chat.
struct Chatter {
    login: String,
    name: String,
    color: rune::Color,
}

/// People who wrote in `channel`'s kept chat, newest first, once each.
fn chatters(s: &State, channel: &str) -> Vec<Chatter> {
    let mut found: Vec<Chatter> = Vec::new();
    let Some(snapshot) = s.chat.snapshots.get(channel) else {
        return found;
    };
    for message in snapshot.messages.iter().rev() {
        if found.len() >= CHATTERS {
            break;
        }
        let login = message.login.to_string();
        if !found.iter().any(|held| held.login == login) {
            found.push(Chatter {
                login,
                name: message.name.to_string(),
                color: super::name_color(message),
            });
        }
    }
    found
}

fn emote_suggestion(emote: &OwnerChatEmote) -> Suggestion {
    Suggestion::Emote {
        name: emote.name.to_string(),
        url: emote.images.large_still.clone(),
        origin: origin(emote),
    }
}

/// The `:` or `@` list for `view`'s composer text in `channel`, unless Escape closed it.
pub fn suggestions(s: &State, view: ChatView, channel: &str) -> Option<Suggestions> {
    let pane = s.chat.view(view);
    if pane.complete.dismissed {
        return None;
    }
    let (start, word) = word_before_caret(&pane.composer)?;
    if let Some(query) = word.strip_prefix(':') {
        if query.chars().count() < 2 {
            return None;
        }
        let items = s
            .chat
            .emotes
            .set(channel)
            .map(|set| {
                search(set, query)
                    .into_iter()
                    .take(SUGGESTED)
                    .map(emote_suggestion)
                    .collect()
            })
            .unwrap_or_default();
        return Some(Suggestions {
            trigger: Trigger::Emote,
            start,
            items,
        });
    }
    let query = word.strip_prefix('@')?.to_lowercase();
    let items = chatters(s, channel)
        .into_iter()
        .filter(|chatter| {
            chatter.login.starts_with(&query) || chatter.name.to_lowercase().starts_with(&query)
        })
        .take(SUGGESTED)
        .map(|chatter| Suggestion::Chatter {
            login: chatter.login,
            name: chatter.name,
            color: chatter.color,
        })
        .collect();
    Some(Suggestions {
        trigger: Trigger::Mention,
        start,
        items,
    })
}

/// Replaces bytes `start..` up to the caret with `with` and a space (unless one follows), leaving the caret after it.
fn replace_word(edit: &mut TextEdit, start: usize, with: &str) -> usize {
    let (_, caret) = edit.range();
    let spaced = edit.text[caret..]
        .chars()
        .next()
        .is_some_and(char::is_whitespace);
    let piece = if spaced {
        with.to_string()
    } else {
        format!("{with} ")
    };
    edit.set_selection(start, caret);
    edit.insert(&piece);
    edit.focused = true;
    start + piece.len()
}

/// Completes the word typed in `view` with the suggestion `id` from the open list.
pub fn choose(s: &mut State, view: ChatView, channel: &str, id: &str) {
    let Some(list) = suggestions(s, view, channel) else {
        return;
    };
    let Some(picked) = list.items.iter().find(|item| item.id() == id) else {
        return;
    };
    let with = picked.text();
    let pane = s.chat.view_mut(view);
    replace_word(&mut pane.composer, list.start, &with);
    pane.complete = Complete::default();
    pane.error = None;
    if let Suggestion::Emote { name, .. } = picked {
        remember(s, name);
    }
}

/// Tab (or Shift-Tab back) completes the word before the caret, Chatterino-style: emote names, then the names of
/// recent chatters (with `@`, chatters only), cycling while the text stays as completion left it.
fn cycle(s: &mut State, view: ChatView, channel: &str, back: bool) -> bool {
    let pane = s.chat.view(view);
    let (_, caret) = pane.composer.range();
    let current = pane.complete.cycle.clone().filter(|cycle| {
        cycle.text == pane.composer.text && cycle.caret == caret && !cycle.options.is_empty()
    });
    let (start, options, index) = match current {
        Some(cycle) => {
            let count = cycle.options.len();
            let index = if back {
                cycle.index.checked_sub(1).unwrap_or(count - 1)
            } else {
                (cycle.index + 1) % count
            };
            // The last completion's text is put back as the word before replacing it.
            (cycle.start, cycle.options, index)
        }
        None => {
            let Some((start, word)) = word_before_caret(&s.chat.view(view).composer) else {
                return false;
            };
            let options = completions(s, channel, word);
            if options.is_empty() {
                return false;
            }
            let index = if back { options.len() - 1 } else { 0 };
            (start, options, index)
        }
    };
    let Some(option) = options.get(index) else {
        return false;
    };
    let pane = s.chat.view_mut(view);
    let caret = replace_word(&mut pane.composer, start, option);
    pane.complete.cycle = Some(Cycle {
        start,
        options,
        index,
        text: pane.composer.text.clone(),
        caret,
    });
    true
}

/// What Tab offers for `word`: emote names it begins (exact case first, shorter first), then chatters' names.
fn completions(s: &State, channel: &str, word: &str) -> Vec<String> {
    let (mention, prefix) = match word.strip_prefix('@') {
        Some(rest) => (true, rest),
        None => (false, word),
    };
    let lower = prefix.to_lowercase();
    let mut options: Vec<String> = Vec::new();
    if !mention && let Some(set) = s.chat.emotes.set(channel) {
        let mut found: Vec<&str> = set
            .listed()
            .map(|emote| emote.name.as_str())
            .filter(|name| name.to_lowercase().starts_with(&lower))
            .collect();
        found.sort_by(|a, b| {
            (!a.starts_with(prefix))
                .cmp(&!b.starts_with(prefix))
                .then(a.len().cmp(&b.len()))
                .then_with(|| a.cmp(b))
        });
        options.extend(found.into_iter().map(str::to_string));
    }
    if mention || !prefix.is_empty() {
        for chatter in chatters(s, channel) {
            if chatter.login.starts_with(&lower) || chatter.name.to_lowercase().starts_with(&lower)
            {
                options.push(if mention {
                    format!("@{}", chatter.name)
                } else {
                    chatter.name
                });
            }
        }
    }
    options.dedup();
    options.truncate(50);
    options
}

/// The composer's keys for completion: in an open `:`/`@` list arrows move, Tab or Enter picks and Escape closes;
/// otherwise Tab and Shift-Tab cycle completions. False leaves the key to the composer.
pub fn complete_key(s: &mut State, view: ChatView, channel: &str, event: &KeyEvent) -> bool {
    use rune::Key;
    if let Some(list) = suggestions(s, view, channel) {
        let count = list.items.len();
        let complete = &mut s.chat.view_mut(view).complete;
        let active = complete.active.min(count.saturating_sub(1));
        match &event.key {
            Key::Escape => {
                complete.dismissed = true;
                return true;
            }
            Key::Down if count > 0 => {
                complete.active = (active + 1) % count;
                return true;
            }
            Key::Up if count > 0 => {
                complete.active = active.checked_sub(1).unwrap_or(count - 1);
                return true;
            }
            Key::Tab | Key::Enter if count > 0 => {
                if let Some(item) = list.items.get(active) {
                    let id = item.id().to_string();
                    choose(s, view, channel, &id);
                }
                return true;
            }
            _ => {}
        }
    }
    if event.key == Key::Tab {
        return cycle(s, view, channel, event.mods.shift);
    }
    false
}

/// After an edit in `view`: the lists open afresh and their emotes' art is asked for.
pub fn edited(s: &mut State, view: ChatView, channel: &str) {
    let complete = &mut s.chat.view_mut(view).complete;
    complete.active = 0;
    complete.dismissed = false;
    let urls: Vec<String> = suggestions(s, view, channel)
        .map(|list| {
            list.items
                .into_iter()
                .filter_map(|item| match item {
                    Suggestion::Emote { url, .. } => Some(url),
                    Suggestion::Chatter { .. } => None,
                })
                .collect()
        })
        .unwrap_or_default();
    for url in urls {
        images::request(s, url);
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use serde_json::{Value, json};

    /// An emote as the service sends it; `zero` makes it zero-width.
    pub fn emote(provider: &str, scope: &str, name: &str, group: &str, zero: bool) -> Value {
        let host = match provider {
            "twitch" => "https://static-cdn.jtvnw.net/emoticons/v2",
            "7tv" => "https://cdn.7tv.app/emote",
            "bttv" => "https://cdn.betterttv.net/emote",
            _ => "https://cdn.frankerfacez.com/emote",
        };
        json!({
            "name": name, "provider": provider, "scope": scope, "group": group,
            "images": {
                "small": format!("{host}/{name}/1x.webp"), "large": format!("{host}/{name}/2x.webp"),
                "still": format!("{host}/{name}/1x_static.webp"), "largeStill": format!("{host}/{name}/2x_static.webp")
            },
            "animated": provider == "7tv", "zeroWidth": zero, "listed": true
        })
    }

    pub fn set(emotes: Vec<Value>, providers: Value) -> Value {
        json!({ "channelId": "1001", "emotes": emotes, "providers": providers })
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{emote, set};
    use super::*;
    use serde_json::json;

    fn sample() -> EmoteSet {
        let value = set(
            vec![
                emote("twitch", "user", "Kappa", "Twitch", false),
                emote("7tv", "global", "EZ", "Global", false),
                emote("bttv", "global", "EZ", "Global", false),
                emote("bttv", "channel", "catJAM", "Channel", false),
                emote("7tv", "channel", "catJAM", "Channel", false),
                emote("7tv", "channel", "RainTime", "Channel", true),
                emote("ffz", "global", "LULW", "Global", false),
            ],
            json!([{ "provider": "bttv", "scope": "channel", "state": { "kind": "unavailable", "message": "BTTV did not answer." } }]),
        );
        EmoteSet::new(serde_json::from_value(value).expect("set"))
    }

    fn parts(value: Value) -> Vec<TwitchMessagePart> {
        serde_json::from_value(value).expect("parts")
    }

    use serde_json::Value;

    /// What each piece reads as: text, or `[name]` for an emote with its overlays' names after `+`.
    fn read(pieces: &[Piece]) -> Vec<String> {
        pieces
            .iter()
            .map(|piece| match piece {
                Piece::Text(text) | Piece::Literal(text) => (*text).to_string(),
                Piece::Mention { text, .. } => format!("<{text}>"),
                Piece::Emote(stack) => {
                    let base = match stack.base {
                        Art::Native { id, .. } => format!("twitch:{id}"),
                        Art::Emote(emote) => {
                            format!("{}:{}", provider_label(emote.provider), emote.name.as_str())
                        }
                    };
                    let overlays: Vec<&str> = stack
                        .overlays
                        .iter()
                        .map(|emote| emote.name.as_str())
                        .collect();
                    if overlays.is_empty() {
                        format!("[{base}]")
                    } else {
                        format!("[{base}+{}]", overlays.join("+"))
                    }
                }
            })
            .collect()
    }

    #[test]
    fn whole_words_become_emotes_with_channel_sets_and_7tv_first() {
        let set = sample();
        let parts =
            parts(json!([{ "kind": "text", "text": "EZ catJAM catJAM, EZclap (EZ) ez  LULW" }]));
        assert_eq!(
            read(&pieces(&parts, Some(&set))),
            vec![
                "[7TV:EZ]",
                " ",
                "[7TV:catJAM]",
                " catJAM, EZclap (EZ) ez  ",
                "[FFZ:LULW]"
            ],
            "punctuation, other case and longer words stay text"
        );
        // Without the channel's emotes everything is text, as sent.
        assert_eq!(
            read(&pieces(&parts, None)),
            vec!["EZ catJAM catJAM, EZclap (EZ) ez  LULW"]
        );
        assert_eq!(
            set.unavailable,
            vec!["BTTV channel emotes are unavailable: BTTV did not answer."]
        );
    }

    #[test]
    fn zero_width_emotes_stack_over_the_emote_before_them_and_native_fragments_stay_authoritative()
    {
        let set = sample();
        let parts = parts(json!([
            { "kind": "emote", "text": "Kappa", "id": "25", "animated": false },
            { "kind": "text", "text": " RainTime then RainTime alone, EZ  RainTime RainTime" },
            { "kind": "mention", "text": "@EZ", "userId": "4004" },
            { "kind": "literal", "text": " EZ" }
        ]));
        assert_eq!(
            read(&pieces(&parts, Some(&set))),
            vec![
                "[twitch:25+RainTime]",
                " then ",
                "[7TV:RainTime]",
                " alone, ",
                "[7TV:EZ+RainTime+RainTime]",
                "<@EZ>",
                " EZ"
            ]
        );
        // A word naming the owner's own Twitch emote is not drawn: Twitch sends a fragment when it is one.
        let typed = parts_text("Kappa");
        assert_eq!(read(&pieces(&typed, Some(&set))), vec!["Kappa"]);
    }

    fn parts_text(text: &str) -> Vec<TwitchMessagePart> {
        parts(json!([{ "kind": "text", "text": text }]))
    }

    #[test]
    fn a_message_draws_at_most_64_images() {
        let set = sample();
        let text = vec!["EZ"; 70].join(" ");
        let drawn = pieces(&parts_text(&text), Some(&set))
            .into_iter()
            .filter(|piece| matches!(piece, Piece::Emote(_)))
            .count();
        assert_eq!(drawn, MAX_IMAGES);
    }

    #[test]
    fn stacks_ask_for_their_base_and_the_composed_image() {
        let set = sample();
        // 7TV's samples are animated: chat draws their animated art (it plays, or shows its first frame).
        let urls = message_images(Some(&set), &parts_text("EZ RainTime"));
        let stacked = images::stack(
            "https://cdn.7tv.app/emote/EZ/2x.webp",
            &["https://cdn.7tv.app/emote/RainTime/2x.webp"],
        );
        assert_eq!(
            urls,
            vec![
                "https://cdn.7tv.app/emote/EZ/2x.webp".to_string(),
                stacked.clone()
            ]
        );
        // Both may move, so a row watches both; a still emote's art is its still, and nothing to watch.
        assert_eq!(
            animated_images(Some(&set), &parts_text("EZ RainTime")),
            vec!["https://cdn.7tv.app/emote/EZ/2x.webp".to_string(), stacked]
        );
        let monka = parts_text("LULW");
        let still = pieces(&monka, Some(&set));
        let [Piece::Emote(stack)] = still.as_slice() else {
            panic!("LULW is an emote: {still:?}");
        };
        assert_eq!(
            stack.base.url(),
            "https://cdn.frankerfacez.com/emote/LULW/2x_static.webp"
        );
        assert!(animated_images(Some(&set), &parts_text("LULW hello")).is_empty());
        // A native animated fragment moves on its own.
        let native: Vec<TwitchMessagePart> = serde_json::from_value(serde_json::json!([
            { "kind": "emote", "text": "blinkWave", "id": "e1", "animated": true },
            { "kind": "emote", "text": "Kappa", "id": "25", "animated": false }
        ]))
        .expect("parts");
        assert_eq!(
            animated_images(Some(&set), &native),
            vec![images::emote_url("e1", true)]
        );
    }

    #[test]
    fn search_ranks_exact_then_prefix_then_anywhere_and_lists_each_name_once() {
        let set = sample();
        let names = |query: &str| -> Vec<String> {
            search(&set, query)
                .into_iter()
                .map(|emote| format!("{}:{}", provider_label(emote.provider), emote.name.as_str()))
                .collect()
        };
        assert_eq!(names("ez"), vec!["7TV:EZ"]);
        assert_eq!(
            names("a"),
            vec!["Twitch:Kappa", "7TV:catJAM", "7TV:RainTime"]
        );
        assert_eq!(names("jam"), vec!["7TV:catJAM"]);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn the_word_before_the_caret_ends_at_the_caret() {
        let mut edit = TextEdit::new("hi :cat");
        assert_eq!(word_before_caret(&edit), Some((3, ":cat")));
        edit.set_caret(2);
        assert_eq!(word_before_caret(&edit), Some((0, "hi")));
        edit.set_caret(3);
        assert_eq!(word_before_caret(&edit), None);
        edit.set_selection(0, 2);
        assert_eq!(word_before_caret(&edit), None);
    }

    mod view {
        use super::super::super::test_support::{compose, key, press, scene, settle, typed};
        use super::*;
        use rune::{Key, KeyEvent, Mods};

        fn shift_tab(rt: &mut rune::Runtime<Shell>) {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods {
                    shift: true,
                    ..Mods::default()
                },
            });
            settle(rt);
        }

        #[test]
        fn the_picker_searches_inserts_with_spacing_and_keeps_the_composer_focused() {
            let mut rt = scene("chat-emotes");
            compose(&mut rt, "gg");
            press(&mut rt, "chat-emote-button");
            assert!(rt.find("chat-emote-picker").is_some());
            assert!(
                rt.state
                    .stream()
                    .chat
                    .emotes
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.search.focused),
                "the search takes the caret"
            );
            typed(&mut rt, "cat");
            assert!(rt.find("chat-emote-0-7TV:catJAM").is_some());
            assert!(
                rt.find("chat-emote-0-7TV:EZ").is_none(),
                "filtered as typed"
            );
            press(&mut rt, "chat-emote-0-7TV:catJAM");
            assert_eq!(rt.state.stream().chat.main.composer.text, "gg catJAM ");
            assert!(rt.state.stream().chat.emotes.picker.is_none());
            assert!(
                rt.state.stream().chat.main.composer.focused,
                "typing goes on in the composer"
            );
            typed(&mut rt, "nice");
            assert_eq!(rt.state.stream().chat.main.composer.text, "gg catJAM nice");
            // Recent remembers it, and the install's preferences are asked to keep it.
            assert_eq!(recent(rt.state.stream()), vec!["catJAM".to_string()]);
            assert!(rt.state.stream().commands.sent.iter().any(|command| matches!(
                command,
                Command::Call(call) if call.path == "/api/host/preferences"
                    && call.body.as_ref().is_some_and(|body| body["recentEmotes"] == json!(["catJAM"]))
            )));
        }

        #[test]
        fn shift_inserting_keeps_the_picker_open_and_enter_inserts_the_first_result() {
            let mut rt = scene("chat-emotes");
            press(&mut rt, "chat-emote-button");
            rt.update(|s, _| {
                let s = s.stream_mut();
                insert(s, "EZ", false)
            });
            settle(&mut rt);
            assert!(rt.state.stream().chat.emotes.picker.is_some());
            assert_eq!(rt.state.stream().chat.main.composer.text, "EZ ");
            typed(&mut rt, "lul");
            key(&mut rt, Key::Enter);
            assert_eq!(rt.state.stream().chat.main.composer.text, "EZ LULW ");
            assert!(rt.state.stream().chat.emotes.picker.is_none());
            // Recent shows them newest first.
            press(&mut rt, "chat-emote-button");
            assert_eq!(
                rt.state
                    .stream()
                    .chat
                    .emotes
                    .picker
                    .as_ref()
                    .map(|picker| picker.tab),
                Some(Tab::Recent)
            );
            assert!(rt.find("chat-emote-0-FFZ:LULW").is_some());
            key(&mut rt, Key::Escape);
            assert!(rt.state.stream().chat.emotes.picker.is_none());
        }

        #[test]
        fn colon_lists_matching_emotes_and_enter_completes_the_word() {
            let mut rt = scene("chat-emotes");
            compose(&mut rt, "so :c");
            assert!(
                rt.find("chat-emote-complete-content").is_none(),
                "two characters first"
            );
            typed(&mut rt, "a");
            assert!(rt.find("chat-emote-complete-option-catJAM").is_some());
            key(&mut rt, Key::Enter);
            assert_eq!(rt.state.stream().chat.main.composer.text, "so catJAM ");
            assert!(rt.find("chat-emote-complete-content").is_none());
            assert!(
                !rt.state.stream().chat.main.sending,
                "picking sends nothing"
            );
            // Escape closes the list for this text.
            typed(&mut rt, ":ez");
            assert!(rt.find("chat-emote-complete-option-EZ").is_some());
            key(&mut rt, Key::Escape);
            assert!(rt.find("chat-emote-complete-content").is_none());
            assert_eq!(rt.state.stream().chat.main.composer.text, "so catJAM :ez");
        }

        #[test]
        fn at_lists_recent_chatters_and_tab_picks_one() {
            let mut rt = scene("chat-emotes");
            compose(&mut rt, "hey @");
            assert!(rt.find("chat-mention-complete-option-membera").is_some());
            typed(&mut rt, "cr");
            assert!(rt.find("chat-mention-complete-option-membera").is_none());
            key(&mut rt, Key::Tab);
            assert_eq!(rt.state.stream().chat.main.composer.text, "hey @CrewMod ");
            assert!(rt.state.stream().chat.main.composer.focused);
        }

        #[test]
        fn tab_cycles_completions_of_the_word_and_shift_tab_goes_back() {
            let mut rt = scene("chat-emotes");
            compose(&mut rt, "nice ca");
            key(&mut rt, Key::Tab);
            assert_eq!(rt.state.stream().chat.main.composer.text, "nice catJAM ");
            key(&mut rt, Key::Tab);
            // Then chatters' names that begin the same.
            assert_eq!(rt.state.stream().chat.main.composer.text, "nice Caster ");
            shift_tab(&mut rt);
            assert_eq!(rt.state.stream().chat.main.composer.text, "nice catJAM ");
            // Typing ends the cycle: Tab completes the new word.
            typed(&mut rt, "L");
            key(&mut rt, Key::Tab);
            assert_eq!(
                rt.state.stream().chat.main.composer.text,
                "nice catJAM LULW "
            );
            // A word nothing begins leaves Tab alone.
            typed(&mut rt, "qqq");
            key(&mut rt, Key::Tab);
            assert_eq!(
                rt.state.stream().chat.main.composer.text,
                "nice catJAM LULW qqq"
            );
        }

        #[test]
        fn the_slash_command_list_still_wins_over_completion() {
            let mut rt = scene("chat-emotes");
            compose(&mut rt, "/");
            assert!(rt.find("chat-commands-option-help").is_some());
            key(&mut rt, Key::Tab);
            assert!(rt.state.stream().chat.main.composer.text.starts_with('/'));
            assert!(rt.state.stream().chat.main.composer.text.ends_with(' '));
        }
    }
}
