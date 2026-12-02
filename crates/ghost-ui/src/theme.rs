//! OpenCode's colour themes (`crates/ghost-ui/assets/themes/themes.json`, from opencode-rune) on
//! rune-kit's `Kit`.
//! A theme names colour tokens for light and dark; they're laid over rune-theme-opencode's kit,
//! which keeps its type, radii, motion and shadows. The default (`oc-2`) is that kit unchanged.
//! The JSON is only parsed once a non-default theme is drawn or the picker opens.

use rune::{Color, Cx};
use rune_kit::{Kit, StateColors};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const DEFAULT: &str = "oc-2";
/// The theme a fresh install starts with. (`DEFAULT` is the built-in kit theme, listed first.)
pub const INITIAL: &str = "rosepine";
const THEMES: &str = include_str!("../assets/themes/themes.json");

/// What a person picked for the look: the theme, its accent and the colour scheme. The app's
/// settings implement it, so this crate never sees how they're stored.
pub trait Look {
    /// The theme's id (`DEFAULT`, `rosepine`, …).
    fn theme(&self) -> &str;
    /// The accent picked for `theme` (a [`Hue`]'s id), `None` for the theme's own.
    fn accent(&self, theme: &str) -> Option<&str>;
    /// Whether to draw dark, given the system's scheme.
    fn dark(&self, system_dark: bool) -> bool;
}

pub struct Theme {
    pub id: String,
    pub name: String,
    /// Light, dark.
    tokens: [HashMap<String, Color>; 2],
}

impl Theme {
    pub fn token(&self, dark: bool, name: &str) -> Option<Color> {
        self.tokens[dark as usize].get(name).copied()
    }
}

#[derive(serde::Deserialize)]
struct Raw {
    id: String,
    name: String,
    #[serde(default)]
    light: HashMap<String, String>,
    #[serde(default)]
    dark: HashMap<String, String>,
}

/// Every theme, OpenCode first, then by name.
pub fn all() -> &'static [Theme] {
    static ALL: OnceLock<Vec<Theme>> = OnceLock::new();
    ALL.get_or_init(|| {
        let raw: Vec<Raw> = serde_json::from_str(THEMES).unwrap_or_else(|e| {
            eprintln!("ghost-tv: the bundled themes couldn't be read ({e}); only the default is available.");
            Vec::new()
        });
        let colours = |m: HashMap<String, String>| m.into_iter().filter_map(|(k, v)| Some((k, rune::color::hex(&v)?))).collect();
        let mut list: Vec<Theme> =
            raw.into_iter().map(|r| Theme { id: r.id, name: r.name, tokens: [colours(r.light), colours(r.dark)] }).collect();
        list.sort_by(|a, b| (a.id != DEFAULT).cmp(&(b.id != DEFAULT)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        if !list.iter().any(|t| t.id == DEFAULT) {
            list.insert(0, Theme { id: DEFAULT.into(), name: "OpenCode".into(), tokens: Default::default() });
        }
        list
    })
}

pub fn find(id: &str) -> Option<&'static Theme> {
    all().iter().find(|t| t.id == id)
}

/// The kit for the look's theme, accent and appearance in this window. Built once per theme,
/// accent, appearance and blend mode, then shared.
pub fn kit<S>(look: &impl Look, cx: &Cx<S>) -> &'static Kit {
    let dark = match snap_override().1 {
        Some(dark) => dark,
        None => look.dark(cx.system_dark()),
    };
    kit_in(look, dark)
}

/// The look's theme and accent in `dark` or light, whatever the window's appearance.
pub fn kit_in(look: &impl Look, dark: bool) -> &'static Kit {
    kit_with(chosen(look), dark, accent_choice(look))
}

/// The look's theme id, or in debug builds `GHOST_TV_THEME` when set (headless snapshots of any
/// theme: `GHOST_TV_THEME=nord GHOST_TV_APPEARANCE=light ghost-tv --snap …`).
pub fn chosen(look: &impl Look) -> &str {
    snap_override().0.as_deref().unwrap_or(look.theme())
}

/// The accent picked for the look's theme (Settings › Appearance › Accent colour), or in debug
/// builds `GHOST_TV_ACCENT` (a [`Hue`]'s id) when set. `None` is the theme's own.
pub fn accent_choice(look: &impl Look) -> Option<Hue> {
    match &snap_override().2 {
        Some(id) => Hue::parse(id),
        None => look.accent(chosen(look)).and_then(Hue::parse),
    }
}

fn snap_override() -> &'static (Option<String>, Option<bool>, Option<String>) {
    static OVERRIDE: OnceLock<(Option<String>, Option<bool>, Option<String>)> = OnceLock::new();
    OVERRIDE.get_or_init(|| {
        if !cfg!(debug_assertions) {
            return (None, None, None);
        }
        let var = |name: &str| std::env::var(name).ok().filter(|t| !t.is_empty());
        let dark = var("GHOST_TV_APPEARANCE").and_then(|a| match a.as_str() {
            "dark" => Some(true),
            "light" => Some(false),
            _ => None,
        });
        (var("GHOST_TV_THEME"), dark, var("GHOST_TV_ACCENT"))
    })
}

/// Theme `id`'s kit with its own accent.
pub fn kit_for(id: &str, dark: bool) -> &'static Kit {
    kit_with(id, dark, None)
}

/// Theme `id`'s kit with the accent from its `hue` family ([`palette`]), or its own for `None`
/// (or a hue the theme has no colour in for this appearance).
pub fn kit_with(id: &str, dark: bool, hue: Option<Hue>) -> &'static Kit {
    let hue = hue.filter(|h| find(id).is_some_and(|t| palette(t, dark).iter().any(|(x, _)| x == h)));
    if id == DEFAULT && hue.is_none() {
        return rune_theme_opencode::kit(dark);
    }
    type Key = (String, bool, bool, Option<Hue>);
    static KITS: OnceLock<Mutex<HashMap<Key, &'static Kit>>> = OnceLock::new();
    let srgb = rune::theme::blends_srgb();
    let key = (id.to_owned(), dark, srgb, hue);
    let mut kits = KITS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = kits.get(&key) {
        return k;
    }
    let kit = match find(id) {
        Some(theme) => rune::theme::with_blend(srgb, || {
            let mut k = if id == DEFAULT { rune_theme_opencode::kit(dark).clone() } else { build(theme, dark) };
            let raw = hue.and_then(|h| palette(theme, dark).into_iter().find(|(x, _)| *x == h)).map(|(_, c)| c).or_else(|| signature(theme, dark));
            paint_accent(&mut k, raw);
            k
        }),
        None => rune_theme_opencode::kit(dark).clone(),
    };
    // Bounded: themes × 2 appearances × 2 blend modes × (hues + 1).
    let kit: &'static Kit = Box::leak(Box::new(kit));
    kits.insert(key, kit);
    // A picked accent is the person's choice: only the theme's own washes quietly.
    if hue.is_none()
        && let Some((_, share)) = QUIET.iter().find(|(quiet, _)| *quiet == id)
    {
        quiet_kits().lock().unwrap_or_else(|e| e.into_inner()).insert(colours_of(kit), *share);
    }
    kit
}

/// Themes whose own accent is loud on the large fills it washes (a picked row or segment, a
/// tile, the palette's glow): those mix from the accent at this share of its chroma, so a wash
/// lifts the row as other themes' do instead of laying a field of colour. The ink itself (text,
/// icons, ticks, the focus ring) keeps the accent. See `docs/themes.md`.
const QUIET: &[(&str, f32)] = &[
    // Its yellow washes a warm brown over a near-grey page: twice the chroma other themes' do.
    ("gruvbox", 0.5),
];

/// A kit's page and accent, exactly: what names a [`QUIET`] theme's own kit, and the copies
/// views derive from it (`accented`, `style::derived`), which keep both.
type Colours = [u32; 8];

fn colours_of(k: &Kit) -> Colours {
    let (p, a) = (k.c.bg_base, k.c.text_accent);
    [p.r, p.g, p.b, p.a, a.r, a.g, a.b, a.a].map(f32::to_bits)
}

/// The kits built for a [`QUIET`] theme's own accent, by their colours, with their share.
fn quiet_kits() -> &'static Mutex<HashMap<Colours, f32>> {
    static QUIET_KITS: OnceLock<Mutex<HashMap<Colours, f32>>> = OnceLock::new();
    QUIET_KITS.get_or_init(Default::default)
}

/// What `k`'s washes mix from: its accent ink, at [`QUIET`]'s share of its chroma for a quiet
/// theme.
fn wash_from(k: &Kit) -> Color {
    let accent = k.c.text_accent;
    let share = quiet_kits().lock().unwrap_or_else(|e| e.into_inner()).get(&colours_of(k)).copied();
    match share {
        Some(share) => {
            let [l, a, b, alpha] = accent.to_oklab();
            Color::from_oklab([l, a * share, b * share, alpha])
        }
        None => accent,
    }
}

/// WCAG contrast; `Color` is linear, so `luminance` is relative luminance.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (x, y) = (a.luminance() + 0.05, b.luminance() + 0.05);
    x.max(y) / x.min(y)
}

/// The accent text and fills must clear this against what they sit on (WCAG AA, with a hair
/// of room for rounding).
const READABLE: f32 = 4.6;

/// `c`, its lightness moved as little as it takes (up if `lighter`, else down; hue and chroma
/// kept as the gamut allows) to read at [`READABLE`] against every colour in `on`.
fn readable(c: Color, on: &[Color], lighter: bool) -> Color {
    let ok = |x: Color| on.iter().all(|&b| contrast(x, b) >= READABLE);
    if ok(c) {
        return c;
    }
    let [l, a, b, alpha] = c.to_oklab();
    let at = |l: f32| Color::from_oklab([l, a, b, alpha]);
    // The far end (white or black) reads; the colour doesn't: bisect between them.
    let (mut fail, mut pass) = if lighter { (l, 1.0) } else { (l, 0.0) };
    for _ in 0..24 {
        let mid = (fail + pass) / 2.0;
        if ok(at(mid)) {
            pass = mid;
        } else {
            fail = mid;
        }
    }
    at(pass)
}

/// The kit's accent slots from `raw`, the theme's signature colour (`None`: its own
/// `text-text-accent` and `background-bg-accent`), each in its readable variant: the ink on
/// the page and on a card, the fill under white.
fn paint_accent(k: &mut Kit, raw: Option<Color>) {
    let dark = is_dark(k);
    let c = &mut k.c;
    let (ink, fill) = match raw {
        Some(raw) => (raw, raw),
        None => (c.text_accent, c.bg_accent),
    };
    let ink = readable(ink, &[c.bg_base, c.layer_01], dark);
    let fill = readable(fill, &[Color::WHITE], false);
    if raw.is_some() {
        (c.icon_accent, c.border_focus) = (ink, ink);
    }
    (c.text_accent, c.bg_accent) = (ink, fill);
}

/// Themes whose `text-text-accent` (the theme's primary as opencode-rune maps it, mostly a blue
/// or cyan) isn't the colour the theme is known by, and the token that is. See `docs/themes.md`.
const SIGNATURE: &[(&str, &str)] = &[
    // The namesake rose (Dawn's #d7827e, deepened), not foam's cyan.
    ("rosepine", "syntax-primitive"),
    // Mauve, Catppuccin's default accent, not a slate lavender-blue.
    ("catppuccin", "syntax-keyword"),
    ("catppuccin-frappe", "syntax-keyword"),
    ("catppuccin-macchiato", "syntax-keyword"),
    // Gruvbox's warm yellow, not aqua: its neutral yellow (#d79921's shade), not the bright
    // #fabd2f, which glares on the washes it tints.
    ("gruvbox", "state-fg-warning"),
    // Ayu's orange-gold accent (#e6b450 / #ffaa33), not entity blue.
    ("ayu", "syntax-primitive"),
    // Cobalt2's yellow on blue.
    ("cobalt2", "syntax-primitive"),
    // Monokai's pink.
    ("monokai", "syntax-keyword"),
    // Synthwave '84's neon pink.
    ("synthwave84", "syntax-keyword"),
    // Palenight's purple.
    ("palenight", "syntax-keyword"),
    // Solarized blue in both appearances (its dark accent was violet, its light blue).
    ("solarized", "syntax-primitive"),
];

/// The theme's signature colour where [`SIGNATURE`] names one, raw (before [`readable`]).
fn signature(theme: &Theme, dark: bool) -> Option<Color> {
    SIGNATURE.iter().find(|(id, _)| *id == theme.id).and_then(|(_, token)| theme.token(dark, token))
}

/// A family of hues a theme's palette offers as its accent (Settings › Appearance › Accent
/// colour), by OKLCH hue angle. Kept per theme by id, so a pick survives both appearances.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Hue {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Cyan,
    Blue,
    Purple,
    Pink,
}

impl Hue {
    pub const ALL: [Hue; 9] = [Hue::Red, Hue::Orange, Hue::Yellow, Hue::Green, Hue::Teal, Hue::Cyan, Hue::Blue, Hue::Purple, Hue::Pink];

    pub fn id(self) -> &'static str {
        match self {
            Hue::Red => "red",
            Hue::Orange => "orange",
            Hue::Yellow => "yellow",
            Hue::Green => "green",
            Hue::Teal => "teal",
            Hue::Cyan => "cyan",
            Hue::Blue => "blue",
            Hue::Purple => "purple",
            Hue::Pink => "pink",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Hue::Red => "Red",
            Hue::Orange => "Orange",
            Hue::Yellow => "Yellow",
            Hue::Green => "Green",
            Hue::Teal => "Teal",
            Hue::Cyan => "Cyan",
            Hue::Blue => "Blue",
            Hue::Purple => "Purple",
            Hue::Pink => "Pink",
        }
    }

    pub fn parse(id: &str) -> Option<Hue> {
        Hue::ALL.into_iter().find(|h| h.id() == id)
    }

    /// `c`'s family, or `None` for a grey (too little chroma to read as a hue).
    pub fn of(c: Color) -> Option<Hue> {
        let [_, a, b, _] = c.to_oklab();
        if a.hypot(b) < 0.045 {
            return None;
        }
        let h = b.atan2(a).to_degrees().rem_euclid(360.0);
        Some(match h {
            h if h < 12.0 => Hue::Pink,
            h if h < 45.0 => Hue::Red,
            h if h < 70.0 => Hue::Orange,
            h if h < 110.0 => Hue::Yellow,
            h if h < 165.0 => Hue::Green,
            h if h < 200.0 => Hue::Teal,
            h if h < 235.0 => Hue::Cyan,
            h if h < 280.0 => Hue::Blue,
            h if h < 330.0 => Hue::Purple,
            _ => Hue::Pink,
        })
    }
}

/// Where a theme's palette is read from, best first: a family takes the first colour found in it.
const PALETTE: [&str; 17] = [
    "syntax-keyword",
    "syntax-primitive",
    "syntax-constant",
    "syntax-type",
    "syntax-string",
    "syntax-property",
    "syntax-info",
    "text-text-accent",
    "icon-interactive-base",
    "agent-plan-solid",
    "agent-build-solid",
    "agent-explore-solid",
    "agent-review-solid",
    "state-fg-danger",
    "state-fg-warning",
    "state-fg-success",
    "state-fg-info",
];

/// The theme's own colours in `dark` or light, one per hue family, raw, in [`Hue::ALL`]'s order.
pub fn palette(theme: &Theme, dark: bool) -> Vec<(Hue, Color)> {
    let mut found: Vec<(Hue, Color)> = Vec::new();
    for c in PALETTE.iter().filter_map(|t| theme.token(dark, t)) {
        if let Some(h) = Hue::of(c)
            && !found.iter().any(|(x, _)| *x == h)
        {
            found.push((h, c));
        }
    }
    found.sort_by_key(|(h, _)| *h);
    found
}

/// The accents Settings offers for `theme` in `dark` or light: each palette family but the one
/// the theme's own accent is in, as the ink it would paint.
pub fn accent_choices(theme: &Theme, dark: bool) -> Vec<(Hue, Color)> {
    let own = Hue::of(kit_for(&theme.id, dark).c.text_accent);
    palette(theme, dark).into_iter().filter(|(h, _)| Some(*h) != own).map(|(h, _)| (h, kit_with(&theme.id, dark, Some(h)).c.text_accent)).collect()
}

/// The app's colour roles beyond the kit's slots: where the theme's accent and red show,
/// read from the kit so every theme (the default too) gets them. Mostly as opencode-rune paints
/// them: `text-text-accent` as ink (links, a lit row), `background-bg-accent` as a fill with
/// white on it (the slider), a picked row washed in the accent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    /// Accent ink, readable on the page: a link under the pointer, the selected guide item, the
    /// wordmark's "tv", a selected tab's underline.
    pub accent: Color,
    /// The accent as a fill: the seek bar's played part and handle, a selected chip, the toast.
    pub fill: Color,
    /// Text and icons on `fill`.
    pub on_fill: Color,
    /// What washes and tints mix from: `accent`, or a [`QUIET`] theme's accent with less chroma.
    pub wash_from: Color,
    /// A selected row's wash, and the same under the pointer.
    pub selected: Color,
    pub selected_hover: Color,
    /// A soft accent edge (the queue panel).
    pub edge: Color,
    /// The LIVE badge's fill (white on it) and the live dot on the page.
    pub live: Color,
    pub live_dot: Color,
    /// A thumbnail's duration badge: the theme's darkest ink, translucent, white on it.
    pub badge: Color,
}

impl Ink {
    pub fn of(k: &Kit) -> Ink {
        let c = &k.c;
        let dark = is_dark(k);
        let wash = wash_from(k);
        Ink {
            accent: c.text_accent,
            fill: c.bg_accent,
            on_fill: Color::WHITE,
            wash_from: wash,
            selected: k.alpha(wash, if dark { 0.15 } else { 0.11 }),
            selected_hover: k.alpha(wash, if dark { 0.22 } else { 0.16 }),
            edge: k.alpha(wash, if dark { 0.32 } else { 0.28 }),
            // Dark themes' red ink is light; their `state-border-danger` is a deep red white reads
            // on, lifted a quarter toward the ink (still ≥ 4.5:1 under white in every bundled
            // theme). Light themes' ink is already that deep.
            live: if dark { c.danger.border.mix(c.danger.fg, 0.25) } else { c.danger.fg },
            live_dot: c.danger.fg,
            badge: if dark { c.bg_deep } else { c.text_strong }.alpha(0.82),
        }
    }
}

/// `base` nudged `t` of the way toward `accent`, perceptually (in Oklab). `Color::mix` blends in
/// linear light, where a few percent of a light accent doubles a dark surface's luminance.
pub fn tint(base: Color, accent: Color, t: f32) -> Color {
    let (a, b) = (base.to_oklab(), accent.to_oklab());
    Color::from_oklab(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// Whether `k` draws dark (its page is dark).
pub fn is_dark(k: &Kit) -> bool {
    k.c.bg_base.luminance() < 0.25
}

/// `k` with the accent where kit controls paint neutral ink, hover and edges: an outline
/// button's icon and ring (Sign in), a menu's check mark and lit row (Quality). Text keeps
/// `k`'s colour. Built once per kit.
/// Which theme and appearance `k` is, for memo keys: kits are interned (one per theme and
/// appearance), so a view memoized with it rebuilds when the theme changes.
pub fn id(k: &'static Kit) -> usize {
    std::ptr::from_ref(k) as usize
}

pub fn accented(k: &'static Kit) -> &'static Kit {
    static KITS: OnceLock<Mutex<HashMap<usize, &'static Kit>>> = OnceLock::new();
    let mut kits = KITS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    // Kits are built once and never freed, so the address names one.
    let id = std::ptr::from_ref(k) as usize;
    if let Some(a) = kits.get(&id) {
        return a;
    }
    let ink = Ink::of(k);
    let mut a = k.clone();
    (a.c.icon_base, a.c.std_icon) = (ink.accent, ink.accent);
    (a.c.border_muted, a.c.hover, a.c.surface_raised_hover) = (ink.edge, ink.selected, ink.selected);
    a.c.pressed = ink.selected_hover;
    // Bounded: one per kit.
    let a: &'static Kit = Box::leak(Box::new(a));
    kits.insert(id, a);
    a
}

/// Background, raised surface, text and accent, for the picker's swatches.
pub fn swatch(theme: &Theme, dark: bool) -> [Color; 4] {
    let k = kit_for(&theme.id, dark);
    [k.c.bg_base, k.c.layer_02, k.c.text_strong, k.c.text_accent]
}

/// The theme's tokens over OpenCode's kit, as opencode-rune's `opencode-ui` maps them
/// (`palette.rs`, `kit_from`), plus the v1 tokens this app's views use.
fn build(theme: &Theme, dark: bool) -> Kit {
    let mut k = rune_theme_opencode::kit(dark).clone();
    let t = |n: &str| theme.token(dark, n);
    let c = &mut k.c;
    let set = |slot: &mut Color, name: &str| {
        if let Some(v) = t(name) {
            *slot = v;
        }
    };
    set(&mut c.page, "background-bg-base");
    set(&mut c.bg_base, "background-bg-base");
    set(&mut c.bg_deep, "background-bg-deep");
    set(&mut c.layer_01, "background-bg-layer-01");
    set(&mut c.layer_02, "background-bg-layer-02");
    set(&mut c.layer_03, "background-bg-layer-03");
    set(&mut c.layer_04, "background-bg-layer-04");
    set(&mut c.bg_inverse, "background-bg-inverse");
    set(&mut c.bg_contrast, "background-bg-contrast");
    set(&mut c.bg_button_neutral, "background-bg-button-neutral");
    set(&mut c.bg_icon_button_contrast, "background-bg-icon-button-contrast");
    set(&mut c.bg_accent, "background-bg-accent");
    set(&mut c.text_base, "text-text-base");
    set(&mut c.text_muted, "text-text-muted");
    set(&mut c.text_faint, "text-text-faint");
    set(&mut c.text_inverse, "text-text-inverse");
    set(&mut c.text_contrast, "text-text-contrast");
    set(&mut c.text_accent, "text-text-accent");
    set(&mut c.icon_base, "icon-icon-base");
    set(&mut c.icon_muted, "icon-icon-muted");
    set(&mut c.icon_faint, "icon-icon-faint");
    set(&mut c.icon_inverse, "icon-icon-inverse");
    set(&mut c.icon_contrast, "icon-icon-contrast");
    set(&mut c.icon_accent, "icon-icon-accent");
    set(&mut c.border_muted, "border-border-muted");
    set(&mut c.border_base, "border-border-base");
    set(&mut c.border_strong, "border-border-strong");
    set(&mut c.border_focus, "border-border-focus");
    set(&mut c.hover, "overlay-simple-overlay-hover");
    set(&mut c.pressed, "overlay-simple-overlay-pressed");
    set(&mut c.contrast_hover, "overlay-simple-overlay-contrast-hover");
    set(&mut c.contrast_pressed, "overlay-simple-overlay-contrast-pressed");
    set(&mut c.scrim, "overlay-simple-overlay-scrim");
    // v1 tokens: what the app's own views paint with.
    set(&mut c.text_strong, "text-strong");
    set(&mut c.text_weak, "text-weak");
    set(&mut c.std_text, "text-base");
    set(&mut c.std_icon, "icon-base");
    set(&mut c.icon_weaker, "icon-weak-base");
    set(&mut c.surface_raised, "surface-raised-stronger-non-alpha");
    set(&mut c.surface_raised_hover, "surface-raised-base-hover");
    set(&mut c.surface_hover, "overlay-simple-overlay-hover");
    set(&mut c.surface_base, "background-bg-layer-01");
    set(&mut c.surface_raised_base, "background-bg-layer-01");
    set(&mut c.surface_weak, "background-bg-layer-02");
    set(&mut c.surface_float, "background-bg-layer-02");
    set(&mut c.border_weak, "border-border-muted");
    for (state, name) in [(&mut c.success, "success"), (&mut c.warning, "warning"), (&mut c.danger, "danger"), (&mut c.info, "info")] {
        let (bg, fg, border) =
            (t(&format!("state-bg-{name}")), t(&format!("state-fg-{name}")), t(&format!("state-border-{name}")));
        if let (Some(bg), Some(fg), Some(border)) = (bg, fg, border) {
            *state = StateColors { bg, fg, border, icon: fg };
        }
    }
    k.blend_over = Some(k.c.bg_base);
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look as the app's settings keep one: a theme and an accent per theme.
    struct TestLook {
        theme: String,
        accents: HashMap<String, String>,
    }

    impl Look for TestLook {
        fn theme(&self) -> &str {
            &self.theme
        }
        fn accent(&self, theme: &str) -> Option<&str> {
            self.accents.get(theme).map(String::as_str)
        }
        fn dark(&self, system_dark: bool) -> bool {
            system_dark
        }
    }

    #[test]
    fn every_bundled_theme_reads_with_both_appearances() {
        let themes = all();
        assert!(themes.len() >= 40, "{} themes", themes.len());
        assert_eq!(themes[0].id, DEFAULT);
        for t in &themes[1..] {
            for dark in [false, true] {
                assert!(t.token(dark, "background-bg-base").is_some(), "{} ({dark}) has no background", t.id);
                assert!(t.token(dark, "text-strong").is_some(), "{} ({dark}) has no text", t.id);
            }
        }
    }

    #[test]
    fn accent_and_live_colours_stay_readable_in_every_theme_and_accent() {
        for t in all() {
            for dark in [false, true] {
                let hues = std::iter::once(None).chain(palette(t, dark).into_iter().map(|(h, _)| Some(h)));
                for hue in hues {
                    let k = kit_with(&t.id, dark, hue);
                    let ink = Ink::of(k);
                    let at = format!("{} ({}, {hue:?})", t.id, if dark { "dark" } else { "light" });
                    assert_eq!(is_dark(k), dark, "{at}");
                    assert!(contrast(ink.accent, k.c.bg_base) >= 4.5, "{at}: accent text on the page");
                    assert!(contrast(ink.accent, k.c.layer_01) >= 4.5, "{at}: accent text on a card");
                    // The picked segment (`style::segmented`): the page tinted toward the accent.
                    let pick = tint(k.c.bg_base, ink.wash_from, if dark { 0.2 } else { 0.13 });
                    assert!(contrast(ink.accent, pick) >= 3.0, "{at}: accent text on a picked segment");
                    assert!(contrast(ink.on_fill, ink.fill) >= 4.5, "{at}: text on the accent fill");
                    assert!(contrast(Color::WHITE, ink.live) >= 4.5, "{at}: LIVE on its badge");
                    if let Some(h) = hue {
                        // Deepening a yellow leans it toward orange at the gamut's edge; no further.
                        let angle = |c: Color| {
                            let [_, a, b, _] = c.to_oklab();
                            b.atan2(a).to_degrees()
                        };
                        let raw = palette(t, dark).into_iter().find(|(x, _)| *x == h).map(|(_, c)| c).expect("offered");
                        let drift = (angle(ink.accent) - angle(raw)).rem_euclid(360.0);
                        assert!(drift.min(360.0 - drift) <= 20.0, "{at}: the readable variant keeps its hue ({drift:.0}°)");
                    }
                }
            }
        }
    }

    #[test]
    fn signature_themes_paint_their_namesake_colour() {
        let hue = |id: &str, dark: bool| Hue::of(kit_for(id, dark).c.text_accent);
        for dark in [false, true] {
            assert_eq!(hue("rosepine", dark), Some(Hue::Red), "Rosé Pine's rose");
            assert_eq!(hue("catppuccin", dark), Some(Hue::Purple), "Catppuccin's mauve");
            assert_eq!(hue("dracula", dark), Some(Hue::Purple));
            assert_eq!(hue("gruvbox", dark), Some(Hue::Yellow));
            assert_eq!(hue("synthwave84", dark), Some(Hue::Pink));
        }
        assert_eq!(kit_for("rosepine", true).c.border_focus, kit_for("rosepine", true).c.text_accent, "focus follows");
        assert!(SIGNATURE.iter().all(|(id, token)| find(id).is_some_and(|t| t.token(true, token).is_some() && t.token(false, token).is_some())));
    }

    /// Gruvbox washes its picked rows from a quieter yellow, also through the kits
    /// views derive from it, while its ink stays the yellow; a picked accent washes as usual.
    #[test]
    fn a_quiet_theme_washes_with_less_colour_but_keeps_its_ink() {
        let chroma = |c: Color| {
            let [_, a, b, _] = c.to_oklab();
            a.hypot(b)
        };
        for dark in [false, true] {
            let k = kit_for("gruvbox", dark);
            let ink = Ink::of(k);
            assert_eq!(Hue::of(ink.accent), Some(Hue::Yellow));
            assert!(chroma(ink.wash_from) < chroma(ink.accent) * 0.6, "the wash mixes from less colour");
            assert_eq!(Ink::of(accented(k)), ink, "a derived kit washes the same");
            let picked = kit_with("gruvbox", dark, Some(Hue::Red));
            assert_eq!(Ink::of(picked).wash_from, picked.c.text_accent, "a picked accent isn't quietened");
            let rosepine = kit_for("rosepine", dark);
            assert_eq!(Ink::of(rosepine).wash_from, rosepine.c.text_accent, "other themes wash as before");
        }
    }

    #[test]
    fn a_picked_accent_repaints_only_the_accent_and_offers_the_themes_own_hues() {
        let own = kit_for("rosepine", true);
        let iris = kit_with("rosepine", true, Some(Hue::Purple));
        assert_ne!(own.c.text_accent, iris.c.text_accent);
        assert_eq!(own.c.bg_base, iris.c.bg_base);
        let choices: Vec<Hue> = accent_choices(find("rosepine").expect("bundled"), true).into_iter().map(|(h, _)| h).collect();
        assert!(choices.contains(&Hue::Purple) && choices.contains(&Hue::Cyan) && !choices.contains(&Hue::Red), "{choices:?}");
        let eink = find("eink").expect("bundled");
        let missing = Hue::ALL.into_iter().find(|h| !palette(eink, true).iter().any(|(x, _)| x == h)).expect("E-Ink lacks some hue");
        assert!(std::ptr::eq(kit_with("eink", true, Some(missing)), kit_for("eink", true)), "a hue the theme lacks is its own accent");
        let mut s = TestLook { theme: "rosepine".into(), accents: Default::default() };
        s.accents.insert("rosepine".into(), "purple".into());
        assert_eq!(accent_choice(&s), Some(Hue::Purple));
        s.accents.insert("rosepine".into(), "chartreuse".into());
        assert_eq!(accent_choice(&s), None, "an unknown id is the theme's own");
    }

    #[test]
    fn a_theme_repaints_the_kit_and_an_unknown_one_falls_back() {
        let nord = kit_for("nord", true);
        let base = rune_theme_opencode::kit(true);
        assert_ne!(nord.c.bg_base, base.c.bg_base);
        assert_eq!(nord.ty.body, base.ty.body, "type stays OpenCode's");
        assert_eq!(kit_for("no-such-theme", true).c.bg_base, base.c.bg_base);
        assert!(std::ptr::eq(kit_for("nord", true), nord), "built once");
    }
}
