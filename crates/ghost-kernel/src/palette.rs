//! Dynamic palette rows: what a [`PaletteSource`] lists beside the commands (recent visits, the
//! settings and themes a query finds, the search for what's typed). The shell ranks, groups and
//! draws them; a source only says what its rows are and what picking one does.

use std::fmt;
use std::ops::Range;

use rune::{Icon, Tx};

use crate::Shell;

/// When a source's rows show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    /// With nothing typed too (Recent).
    Always,
    /// Only for a query (settings, themes).
    Query,
    /// Only for a query, after every other group however well they match (the search row).
    Last,
}

/// What a row leads with.
#[derive(Clone, Debug)]
pub enum Lead {
    Icon(&'static Icon),
    /// A theme's swatch, by id.
    Swatch(&'static str),
    /// A video's thumbnail: its id in the image cache, and the URL to fetch.
    Thumbnail { id: String, url: Option<String> },
    /// A round avatar (the initial of `name` until the picture is in hand); `live` adds the
    /// live dot.
    Avatar { url: Option<String>, name: String, live: bool },
}

/// Icons compare by identity (each is one `static`), hash by name.
impl PartialEq for Lead {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Lead::Icon(a), Lead::Icon(b)) => std::ptr::eq(*a, *b),
            (Lead::Swatch(a), Lead::Swatch(b)) => a == b,
            (Lead::Thumbnail { id: a, url: u }, Lead::Thumbnail { id: b, url: v }) => a == b && u == v,
            (Lead::Avatar { url: u, name: a, live: x }, Lead::Avatar { url: v, name: b, live: y }) => u == v && a == b && x == y,
            _ => false,
        }
    }
}

impl Eq for Lead {}

impl std::hash::Hash for Lead {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        std::mem::discriminant(self).hash(h);
        match self {
            Lead::Icon(i) => i.name.hash(h),
            Lead::Swatch(id) => id.hash(h),
            Lead::Thumbnail { id, url } => (id, url).hash(h),
            Lead::Avatar { url, name, live } => (url, name, live).hash(h),
        }
    }
}

/// What a row ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trail {
    None,
    Keys(&'static [&'static str]),
    /// When it happened (Unix ms), shown as "3h ago".
    Ago(i64),
    Note(&'static str),
}

/// One row a source lists.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteRow {
    /// Unique in the palette; the element is `pal-<key>`.
    pub key: String,
    /// The group it shows under ("Recent", "Settings", …).
    pub group: &'static str,
    pub title: String,
    pub detail: String,
    pub lead: Lead,
    pub trail: Trail,
    /// The query's letters in the title and the detail (byte ranges), lit in the accent.
    pub marks: Vec<Range<usize>>,
    pub detail_marks: Vec<Range<usize>>,
    /// How well the query found it; the best row is highlighted.
    pub score: i32,
}

impl PaletteRow {
    pub fn new(key: String, group: &'static str, title: String, detail: String, lead: Lead, trail: Trail) -> Self {
        Self { key, group, title, detail, lead, trail, marks: Vec::new(), detail_marks: Vec::new(), score: 0 }
    }
}

/// A module's rows in the palette.
#[derive(Clone, Copy)]
pub struct PaletteSource {
    pub id: &'static str,
    /// Ascending, among sources; their groups show in this order when no query ranks them.
    pub order: u16,
    pub listing: Listing,
    /// At most this many of its rows show (best first for a query).
    pub limit: Option<usize>,
    /// Its rows for `query` (trimmed; empty for nothing typed), each scored and marked.
    pub rows: fn(&Shell, &str) -> Vec<PaletteRow>,
    /// Picking `row`: the palette has closed; `query` is what was typed.
    pub run: fn(&mut Shell, &PaletteRow, &str, &mut Tx),
}

impl fmt::Debug for PaletteSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaletteSource").field("id", &self.id).field("order", &self.order).field("listing", &self.listing).finish_non_exhaustive()
    }
}
