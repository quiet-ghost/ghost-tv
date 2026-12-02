//! Home's saved layouts (`homeLayouts` in the install's preferences): up to five named arrangements of the
//! dashboard, one shown at a time. Each keeps its panels' order, column and visibility, the main column's share of the
//! width, and what each of its up to four Activity feeds lists.

use serde_json::{Value, json};
use stream_contract::{HostPreferences, TwitchStreamActivityKind as Kind};

/// How many layouts an install keeps.
pub const MAX_LAYOUTS: usize = 5;
/// The longest layout name, in characters.
pub const MAX_NAME: usize = 32;

/// A dashboard panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelId {
    Now,
    Activity,
    Workspace,
    Health,
    Chat,
    ModActions,
    Automod,
    UnbanRequests,
    ActiveMods,
    Goals,
    Stats,
    Preview,
    Rewards,
    Whispers,
    /// Activity feeds added beside the first; each exists only while shown.
    Activity2,
    Activity3,
    Activity4,
}

impl PanelId {
    const ALL: [PanelId; 17] = [
        PanelId::Now,
        PanelId::Activity,
        PanelId::Workspace,
        PanelId::Health,
        PanelId::Chat,
        PanelId::ModActions,
        PanelId::Automod,
        PanelId::UnbanRequests,
        PanelId::ActiveMods,
        PanelId::Goals,
        PanelId::Stats,
        PanelId::Preview,
        PanelId::Rewards,
        PanelId::Whispers,
        PanelId::Activity2,
        PanelId::Activity3,
        PanelId::Activity4,
    ];

    pub fn title(self) -> &'static str {
        match self {
            PanelId::Now => "Now",
            PanelId::Activity | PanelId::Activity2 | PanelId::Activity3 | PanelId::Activity4 => {
                "Activity"
            }
            PanelId::Workspace => "Workspace",
            PanelId::Health => "Stream health",
            PanelId::Chat => "Chat",
            PanelId::ModActions => "Mod actions",
            PanelId::Automod => "AutoMod queue",
            PanelId::UnbanRequests => "Unban requests",
            PanelId::ActiveMods => "Mods in chat",
            PanelId::Goals => "Goals",
            PanelId::Stats => "Stream stats",
            PanelId::Preview => "Stream preview",
            PanelId::Rewards => "Rewards queue",
            PanelId::Whispers => "Whispers",
        }
    }

    /// Its id in the preferences.
    pub fn key(self) -> &'static str {
        match self {
            PanelId::Now => "now",
            PanelId::Activity => "activity",
            PanelId::Workspace => "workspace",
            PanelId::Health => "health",
            PanelId::Chat => "chat",
            PanelId::ModActions => "mod_actions",
            PanelId::Automod => "automod",
            PanelId::UnbanRequests => "unban_requests",
            PanelId::ActiveMods => "active_mods",
            PanelId::Goals => "goals",
            PanelId::Stats => "stats",
            PanelId::Preview => "preview",
            PanelId::Rewards => "rewards",
            PanelId::Whispers => "whispers",
            PanelId::Activity2 => "activity_2",
            PanelId::Activity3 => "activity_3",
            PanelId::Activity4 => "activity_4",
        }
    }

    fn from_key(key: &str) -> Option<PanelId> {
        PanelId::ALL.into_iter().find(|panel| panel.key() == key)
    }

    /// The Activity feed this panel is, if it is one.
    pub fn feed(self) -> Option<Feed> {
        Feed::ALL.into_iter().find(|feed| feed.panel() == self)
    }
}

/// One of the up to four Activity feeds. The first is a panel like any other; the others exist only while shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    First,
    Second,
    Third,
    Fourth,
}

impl Feed {
    pub const ALL: [Feed; 4] = [Feed::First, Feed::Second, Feed::Third, Feed::Fourth];

    pub fn panel(self) -> PanelId {
        match self {
            Feed::First => PanelId::Activity,
            Feed::Second => PanelId::Activity2,
            Feed::Third => PanelId::Activity3,
            Feed::Fourth => PanelId::Activity4,
        }
    }

    fn index(self) -> usize {
        match self {
            Feed::First => 0,
            Feed::Second => 1,
            Feed::Third => 2,
            Feed::Fourth => 3,
        }
    }

    /// Hiding it removes it from the layout.
    pub fn extra(self) -> bool {
        self != Feed::First
    }
}

/// Which column a panel sits in: the wide main one, or the narrower side one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Main,
    Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub panel: PanelId,
    pub column: Column,
    pub visible: bool,
}

/// What a new install shows: running items, the workspace and health on the left; activity on the right; chat hidden.
/// The same as the service's `defaultHomeLayout`.
pub fn default_layout() -> Vec<Slot> {
    let slot = |panel, column, visible| Slot {
        panel,
        column,
        visible,
    };
    vec![
        slot(PanelId::Now, Column::Main, true),
        slot(PanelId::Workspace, Column::Main, true),
        slot(PanelId::Health, Column::Main, true),
        slot(PanelId::Activity, Column::Side, true),
        slot(PanelId::Stats, Column::Side, true),
        slot(PanelId::Chat, Column::Side, false),
        slot(PanelId::ModActions, Column::Side, false),
        slot(PanelId::Automod, Column::Side, false),
        slot(PanelId::UnbanRequests, Column::Side, false),
        slot(PanelId::ActiveMods, Column::Side, false),
        slot(PanelId::Goals, Column::Side, false),
        slot(PanelId::Preview, Column::Main, false),
        slot(PanelId::Rewards, Column::Side, false),
        slot(PanelId::Whispers, Column::Side, false),
    ]
}

/// `slots` with any default panel they lack appended in its default place.
pub fn filled(slots: &[Slot]) -> Vec<Slot> {
    let mut filled = slots.to_vec();
    for slot in default_layout() {
        if !filled.iter().any(|known| known.panel == slot.panel) {
            filled.push(slot);
        }
    }
    filled
}

/// The activity kinds in the service's order, with what a filter calls them.
pub const KINDS: [(Kind, &str); 8] = [
    (Kind::Follow, "Follows"),
    (Kind::Subscribe, "Subs"),
    (Kind::Resubscribe, "Resubs"),
    (Kind::Gift, "Gifts"),
    (Kind::Cheer, "Cheers"),
    (Kind::Raid, "Raids"),
    (Kind::Redemption, "Redemptions"),
    (Kind::HypeTrain, "Hype trains"),
];
const EVERY_KIND: u8 = 0xff;

fn bit(kind: Kind) -> u8 {
    KINDS
        .iter()
        .position(|(known, _)| *known == kind)
        .map_or(0, |at| 1 << at)
}

/// What an Activity feed lists: everything, or some kinds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityFilter {
    #[default]
    All,
    Only(Kinds),
}

/// At least one activity kind and not every one; built only through `ActivityFilter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kinds(u8);

impl ActivityFilter {
    /// No kind, or every kind, lists everything.
    fn from_bits(bits: u8) -> ActivityFilter {
        match bits {
            0 | EVERY_KIND => ActivityFilter::All,
            bits => ActivityFilter::Only(Kinds(bits)),
        }
    }

    pub fn includes(self, kind: Kind) -> bool {
        match self {
            ActivityFilter::All => true,
            ActivityFilter::Only(Kinds(bits)) => bits & bit(kind) != 0,
        }
    }

    /// Picking a kind in the filter's menu: from everything it lists only that kind; otherwise it adds or removes it,
    /// and removing the last one lists everything again.
    pub fn toggled(self, kind: Kind) -> ActivityFilter {
        match self {
            ActivityFilter::All => ActivityFilter::from_bits(bit(kind)),
            ActivityFilter::Only(Kinds(bits)) => ActivityFilter::from_bits(bits ^ bit(kind)),
        }
    }

    /// What it lists in a few words, for the panel's title; `None` for everything.
    pub fn label(self) -> Option<String> {
        let names: Vec<&str> = KINDS
            .iter()
            .filter(|(kind, _)| self != ActivityFilter::All && self.includes(*kind))
            .map(|(_, name)| *name)
            .collect();
        match names.as_slice() {
            [] => None,
            [one] => Some((*one).to_string()),
            [one, two] => Some(format!("{one}, {two}")),
            more => Some(format!("{} kinds", more.len())),
        }
    }

    fn json(self) -> Value {
        match self {
            ActivityFilter::All => json!({ "kind": "all" }),
            ActivityFilter::Only(_) => {
                let kinds: Vec<Value> = KINDS
                    .iter()
                    .filter(|(kind, _)| self.includes(*kind))
                    .filter_map(|(kind, _)| serde_json::to_value(kind).ok())
                    .collect();
                json!({ "kind": "only", "kinds": kinds })
            }
        }
    }

    fn from_json(value: &Value) -> ActivityFilter {
        let bits = value["kinds"]
            .as_array()
            .map(|kinds| {
                kinds
                    .iter()
                    .filter_map(|kind| serde_json::from_value::<Kind>(kind.clone()).ok())
                    .fold(0, |bits, kind| bits | bit(kind))
            })
            .unwrap_or(0);
        match value["kind"].as_str() {
            Some("only") => ActivityFilter::from_bits(bits),
            _ => ActivityFilter::All,
        }
    }
}

/// The main column's share of the row's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Split(f64);

/// The narrowest each column gets beside the other; below both, the columns stack.
pub const MAIN_MIN: f32 = 480.0;
pub const SIDE_MIN: f32 = 320.0;
/// The divider between the columns, which is also their gap.
pub const DIVIDER: f32 = 14.0;

impl Split {
    pub const MIN: f64 = 0.45;
    pub const MAX: f64 = 0.8;
    pub const DEFAULT: f64 = 0.72;

    /// `share` within the saved bounds, to a thousandth.
    pub fn new(share: f64) -> Split {
        if !share.is_finite() {
            return Split::default();
        }
        Split((share.clamp(Split::MIN, Split::MAX) * 1000.0).round() / 1000.0)
    }

    pub fn share(self) -> f64 {
        self.0
    }

    /// `share` for a row `width` points wide: also keeping the main column at least `MAIN_MIN` and the side one at
    /// least `SIDE_MIN` wide, when the row fits both.
    pub fn within(share: f64, width: f32) -> Split {
        let room = f64::from(width - DIVIDER);
        let low = Split::MIN.max(f64::from(MAIN_MIN) / room);
        let high = Split::MAX.min(1.0 - f64::from(SIDE_MIN) / room);
        if room <= 0.0 || low > high {
            return Split::new(share);
        }
        Split::new(share.clamp(low, high))
    }
}

impl Default for Split {
    fn default() -> Self {
        Split(Split::DEFAULT)
    }
}

/// One saved arrangement.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedLayout {
    pub name: String,
    pub split: Split,
    /// The panels in order; any default panel missing shows from the default (`filled`).
    pub slots: Vec<Slot>,
    /// What each Activity feed lists, by `Feed`.
    pub filters: [ActivityFilter; 4],
}

impl NamedLayout {
    fn new(name: &str) -> NamedLayout {
        NamedLayout {
            name: name.to_string(),
            split: Split::default(),
            slots: default_layout(),
            filters: [ActivityFilter::All; 4],
        }
    }

    pub fn filter(&self, feed: Feed) -> ActivityFilter {
        self.filters[feed.index()]
    }

    pub fn set_filter(&mut self, feed: Feed, filter: ActivityFilter) {
        self.filters[feed.index()] = filter;
    }

    /// The default arrangement under the same name.
    pub fn reset(&mut self) {
        *self = NamedLayout::new(&self.name);
    }

    fn json(&self) -> Value {
        let panels: Vec<Value> = filled(&self.slots)
            .iter()
            .map(|slot| {
                let column = match slot.column {
                    Column::Main => "main",
                    Column::Side => "side",
                };
                match slot.panel.feed() {
                    // An extra feed in the layout is shown; it has no visibility of its own.
                    Some(feed) if feed.extra() => {
                        json!({ "id": slot.panel.key(), "column": column, "filter": self.filter(feed).json() })
                    }
                    Some(feed) => json!({
                        "id": slot.panel.key(), "column": column, "visible": slot.visible,
                        "filter": self.filter(feed).json(),
                    }),
                    None => json!({ "id": slot.panel.key(), "column": column, "visible": slot.visible }),
                }
            })
            .collect();
        json!({ "name": self.name, "split": self.split.share(), "panels": panels })
    }

    fn from_json(value: &Value) -> NamedLayout {
        let mut layout = NamedLayout::new(value["name"].as_str().unwrap_or("Default"));
        layout.split = Split::new(value["split"].as_f64().unwrap_or(Split::DEFAULT));
        layout.slots = Vec::new();
        for panel in value["panels"].as_array().into_iter().flatten() {
            let Some(id) = panel["id"].as_str().and_then(PanelId::from_key) else {
                continue;
            };
            if layout.slots.iter().any(|slot| slot.panel == id) {
                continue;
            }
            let column = match panel["column"].as_str() {
                Some("side") => Column::Side,
                _ => Column::Main,
            };
            let visible = panel["visible"].as_bool().unwrap_or(true);
            if let Some(feed) = id.feed() {
                if feed.extra() && !visible {
                    continue;
                }
                layout.set_filter(feed, ActivityFilter::from_json(&panel["filter"]));
            }
            layout.slots.push(Slot {
                panel: id,
                column,
                visible,
            });
        }
        layout.slots = filled(&layout.slots);
        layout
    }
}

/// Why a name was refused, said so the owner can fix it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    Taken,
    Full,
}

impl NameError {
    pub fn message(self) -> String {
        match self {
            NameError::Empty => "Enter a name for the layout.".into(),
            NameError::TooLong => format!("Keep the name to {MAX_NAME} characters."),
            NameError::Taken => "Another layout has that name; pick a different one.".into(),
            NameError::Full => format!(
                "You have {MAX_LAYOUTS} layouts, the most an install keeps. Delete one to save another."
            ),
        }
    }
}

/// The saved layouts and the one Home shows: always at least one, and the shown one among them.
#[derive(Clone, Debug, PartialEq)]
pub struct Layouts {
    list: Vec<NamedLayout>,
    active: usize,
}

impl Default for Layouts {
    fn default() -> Self {
        Layouts {
            list: vec![NamedLayout::new("Default")],
            active: 0,
        }
    }
}

impl Layouts {
    pub fn list(&self) -> &[NamedLayout] {
        &self.list
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn current(&self) -> &NamedLayout {
        // `active` is always within `list`, which is never empty.
        &self.list[self.active.min(self.list.len() - 1)]
    }

    pub fn current_mut(&mut self) -> &mut NamedLayout {
        let at = self.active.min(self.list.len() - 1);
        &mut self.list[at]
    }

    pub fn full(&self) -> bool {
        self.list.len() >= MAX_LAYOUTS
    }

    /// Shows layout `index`; false when there is none, or it already shows.
    pub fn switch(&mut self, index: usize) -> bool {
        if index >= self.list.len() || index == self.active {
            return false;
        }
        self.active = index;
        true
    }

    /// `typed` as a layout name, unless it is empty, too long or taken by a layout other than `except`.
    fn name(&self, typed: &str, except: Option<usize>) -> Result<String, NameError> {
        let name = typed.trim();
        if name.is_empty() {
            return Err(NameError::Empty);
        }
        if name.chars().count() > MAX_NAME {
            return Err(NameError::TooLong);
        }
        let taken = self.list.iter().enumerate().any(|(at, layout)| {
            Some(at) != except && layout.name.to_lowercase() == name.to_lowercase()
        });
        if taken {
            return Err(NameError::Taken);
        }
        Ok(name.to_string())
    }

    /// Saves the arrangement on screen as a new layout called `typed`, and shows it.
    pub fn save_as(&mut self, typed: &str) -> Result<(), NameError> {
        if self.full() {
            return Err(NameError::Full);
        }
        let name = self.name(typed, None)?;
        let mut copy = self.current().clone();
        copy.name = name;
        self.list.push(copy);
        self.active = self.list.len() - 1;
        Ok(())
    }

    pub fn rename(&mut self, index: usize, typed: &str) -> Result<(), NameError> {
        let name = self.name(typed, Some(index))?;
        if let Some(layout) = self.list.get_mut(index) {
            layout.name = name;
        }
        Ok(())
    }

    /// Deletes layout `index`, unless it is the last one; the shown one stays, or its neighbour shows.
    pub fn remove(&mut self, index: usize) -> bool {
        if self.list.len() <= 1 || index >= self.list.len() {
            return false;
        }
        self.list.remove(index);
        if index < self.active || self.active >= self.list.len() {
            self.active = self.active.saturating_sub(1);
        }
        true
    }

    /// `homeLayouts` as the service takes it.
    pub fn json(&self) -> Value {
        let layouts: Vec<Value> = self.list.iter().map(NamedLayout::json).collect();
        json!({ "active": self.active, "layouts": layouts })
    }

    /// The saved layouts in the install's preferences, read through their JSON names.
    pub fn from_preferences(preferences: &HostPreferences) -> Layouts {
        let Ok(value) = serde_json::to_value(&preferences.home_layouts) else {
            return Layouts::default();
        };
        let list: Vec<NamedLayout> = value["layouts"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_LAYOUTS)
            .map(NamedLayout::from_json)
            .collect();
        if list.is_empty() {
            return Layouts::default();
        }
        let active = value["active"]
            .as_u64()
            .and_then(|active| usize::try_from(active).ok())
            .filter(|active| *active < list.len())
            .unwrap_or(0);
        Layouts { list, active }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_stays_within_its_bounds_and_keeps_both_columns_wide_enough() {
        assert_eq!(Split::new(0.2).share(), Split::MIN);
        assert_eq!(Split::new(0.95).share(), Split::MAX);
        assert_eq!(Split::new(f64::NAN), Split::default());
        assert_eq!(Split::new(0.66666).share(), 0.667);
        // 1414 wide: 1400 to share, so the side column's 320 caps main at 0.771 and main's 480 floors it at 0.45.
        assert_eq!(Split::within(0.79, 1414.0).share(), 0.771);
        assert_eq!(Split::within(0.3, 1414.0).share(), Split::MIN);
        // 914 wide: main needs 0.533 of 900, the side column allows up to 0.644.
        assert_eq!(Split::within(0.45, 914.0).share(), 0.533);
        assert_eq!(Split::within(0.72, 914.0).share(), 0.644);
        // Too narrow for both: the columns stack and the split keeps its saved bounds only.
        assert_eq!(Split::within(0.6, 700.0).share(), 0.6);
    }

    #[test]
    fn a_filter_lists_one_kind_then_more_and_everything_once_emptied_or_full() {
        let raids = ActivityFilter::All.toggled(Kind::Raid);
        assert!(raids.includes(Kind::Raid));
        assert!(!raids.includes(Kind::Follow));
        assert_eq!(raids.label().as_deref(), Some("Raids"));
        let subs = ActivityFilter::All.toggled(Kind::Subscribe);
        assert_eq!(subs.label().as_deref(), Some("Subs"));
        let two = raids.toggled(Kind::Cheer);
        assert_eq!(two.label().as_deref(), Some("Cheers, Raids"));
        assert_eq!(two.toggled(Kind::Gift).label().as_deref(), Some("3 kinds"));
        assert_eq!(raids.toggled(Kind::Raid), ActivityFilter::All);
        let every = KINDS.iter().skip(1).fold(
            ActivityFilter::All.toggled(Kind::Follow),
            |filter, (kind, _)| filter.toggled(*kind),
        );
        assert_eq!(every, ActivityFilter::All);
        assert_eq!(ActivityFilter::All.label(), None);
    }

    #[test]
    fn filters_round_trip_through_the_preferences() {
        let filter = ActivityFilter::All
            .toggled(Kind::HypeTrain)
            .toggled(Kind::Follow);
        assert_eq!(
            filter.json(),
            json!({ "kind": "only", "kinds": ["follow", "hype_train"] })
        );
        assert_eq!(ActivityFilter::from_json(&filter.json()), filter);
        assert_eq!(
            ActivityFilter::from_json(&json!({ "kind": "only", "kinds": [] })),
            ActivityFilter::All
        );
    }

    #[test]
    fn saving_as_copies_the_arrangement_and_names_must_be_distinct_and_short() {
        let mut layouts = Layouts::default();
        layouts.current_mut().split = Split::new(0.6);
        assert_eq!(layouts.save_as("  Raids  "), Ok(()));
        assert_eq!(layouts.active(), 1);
        assert_eq!(layouts.current().name, "Raids");
        assert_eq!(layouts.current().split, Split::new(0.6));
        assert_eq!(layouts.save_as("raids"), Err(NameError::Taken));
        assert_eq!(layouts.save_as(" "), Err(NameError::Empty));
        assert_eq!(
            layouts.save_as(&"x".repeat(MAX_NAME + 1)),
            Err(NameError::TooLong)
        );
        assert_eq!(layouts.save_as(&"x".repeat(MAX_NAME)), Ok(()));
        assert_eq!(layouts.save_as("Four"), Ok(()));
        assert_eq!(layouts.save_as("Five"), Ok(()));
        assert!(layouts.full());
        assert_eq!(layouts.save_as("Six"), Err(NameError::Full));
        assert_eq!(layouts.list().len(), MAX_LAYOUTS);
    }

    #[test]
    fn renaming_keeps_its_own_name_free_and_deleting_never_removes_the_last() {
        let mut layouts = Layouts::default();
        assert_eq!(layouts.rename(0, "default"), Ok(()));
        assert_eq!(layouts.current().name, "default");
        assert!(!layouts.remove(0), "the last layout stays");
        layouts.save_as("Live").ok();
        layouts.save_as("Late").ok();
        assert_eq!(layouts.rename(2, "LIVE"), Err(NameError::Taken));
        // Deleting one before the shown layout keeps it shown.
        assert_eq!(layouts.active(), 2, "saving shows the new layout");
        assert!(!layouts.switch(2), "it already shows");
        assert!(layouts.remove(0));
        assert_eq!(layouts.current().name, "Late");
        // Deleting the shown last one shows its neighbour.
        assert!(layouts.remove(1));
        assert_eq!(layouts.current().name, "Live");
        assert!(!layouts.switch(5));
    }

    #[test]
    fn layouts_round_trip_through_the_preferences_with_extra_feeds_and_their_filters() {
        let mut layouts = Layouts::default();
        layouts.save_as("Raids").ok();
        let current = layouts.current_mut();
        current.slots.insert(
            0,
            Slot {
                panel: PanelId::Activity3,
                column: Column::Main,
                visible: true,
            },
        );
        current.set_filter(Feed::Third, ActivityFilter::All.toggled(Kind::Raid));
        let body = layouts.json();
        assert_eq!(body["active"], 1);
        assert_eq!(
            body["layouts"][1]["panels"][0],
            json!({ "id": "activity_3", "column": "main", "filter": { "kind": "only", "kinds": ["raid"] } })
        );
        assert_eq!(
            body["layouts"][0]["panels"][3],
            json!({ "id": "activity", "column": "side", "visible": true, "filter": { "kind": "all" } })
        );
        let preferences = serde_json::from_value::<HostPreferences>(json!({
            "revision": 1, "enabledTools": [], "homeLayouts": body, "quickActions": [],
        }));
        let Ok(preferences) = preferences else {
            panic!("preferences parse")
        };
        assert_eq!(Layouts::from_preferences(&preferences), layouts);
    }

    #[test]
    fn the_default_matches_the_services_default_layout() {
        let layout = NamedLayout::new("Default").json();
        assert_eq!(layout["split"], 0.72);
        let ids: Vec<&str> = layout["panels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|panel| panel["id"].as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "now",
                "workspace",
                "health",
                "activity",
                "stats",
                "chat",
                "mod_actions",
                "automod",
                "unban_requests",
                "active_mods",
                "goals",
                "preview",
                "rewards",
                "whispers"
            ]
        );
    }
}
