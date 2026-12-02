//! How chat messages draw from the owner's saved appearance (`ChatPreferences.appearance`): the message font (the
//! app's bundled Inter, or an installed family once the system's fonts are listed), its size and line height, emote and
//! badge sizes that follow the text, name weight, row spacing, alternating rows, separators and the chat colours.
//!
//! The chat colours map the saved theme onto Rune: `dark` is the app's own Rosé Pine surface (what chat always looked
//! like here), `rose-pine` is Rosé Pine's deeper base, `light` and `custom` are the domain's palettes
//! (`ChatPreferences.palette`). They colour the message list only; the header, composer and the rest of the app stay
//! as they are.

use std::sync::{Mutex, OnceLock};

use rune::Color;
use rune::tok::{Family, TextStyle};
use rune_kit::Kit;
use stream_contract::{
    ChatPreferencesAppearance as Appearance, ChatPreferencesAppearanceTheme as Theme,
    ChatPreferencesAppearanceThemeVariant0Kind as ThemeKind,
};

use crate::app::state::{Command, State};
use crate::app::theme;

/// The font Rune bundles and the app draws with; saved as this name, it draws in the app's own font slot.
pub const APP_FONT: &str = "Inter";
/// The size the app's own text has, which badge and emote sizes are drawn relative to.
const BASE_SIZE: f32 = 13.0;
/// A badge's side at `BASE_SIZE`.
const BADGE: f32 = 18.0;
/// An emote's height at `BASE_SIZE` and 100%.
pub const EMOTE: f32 = 24.0;

/// The saved display settings as the service fills them in. The generated `Default` zeroes every field (a 0 pt font,
/// no badges), so it must never stand in for an unsaved appearance.
pub fn defaults() -> &'static Appearance {
    static DEFAULTS: OnceLock<Appearance> = OnceLock::new();
    DEFAULTS.get_or_init(|| {
        serde_json::from_str("{}").unwrap_or_else(|_| Appearance {
            badges: true,
            bold_names: true,
            compact: true,
            emote_scale: 1.0,
            font_size: 13,
            line_height: 1.35,
            show_deleted: true,
            animated_emotes: true,
            fade_in: true,
            channel_tabs: true,
            timestamps: true,
            ..Appearance::default()
        })
    })
}

/// The installed font families, listed off the window's thread the first time chat appearance needs them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Fonts {
    #[default]
    Unknown,
    Listing,
    /// Family names, sorted and without duplicates; only names the saved settings can hold.
    Ready(Vec<String>),
}

impl Fonts {
    pub fn installed(&self, name: &str) -> bool {
        match self {
            Fonts::Ready(names) => names.iter().any(|known| known.eq_ignore_ascii_case(name)),
            Fonts::Unknown | Fonts::Listing => false,
        }
    }
}

/// Asks the worker to list the installed families, once.
pub fn request_fonts(s: &mut State) {
    if s.chat.settings.fonts == Fonts::Unknown {
        s.chat.settings.fonts = Fonts::Listing;
        s.commands.send(Command::ListFonts);
    }
}

/// The worker listed the installed families.
pub fn listed(s: &mut State, families: Vec<String>) {
    s.chat.settings.fonts = Fonts::Ready(families);
}

/// How the saved family draws: the app font as itself, an installed family by name, anything else (not installed
/// here, not listed yet) in the app font, so a saved value never breaks rendering.
pub fn family(name: &str, fonts: &Fonts) -> Family {
    if name.trim().eq_ignore_ascii_case(APP_FONT) || !fonts.installed(name) {
        return Family::Sans;
    }
    intern(name).map_or(Family::Sans, Family::Named)
}

/// Rune names families by `&'static str`: each distinct installed family drawn is kept once for the process.
fn intern(name: &str) -> Option<&'static str> {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut names = NAMES.lock().ok()?;
    if let Some(known) = names.iter().find(|known| **known == name) {
        return Some(known);
    }
    let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.push(kept);
    Some(kept)
}

/// The chat's colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// The message list's background; `None` keeps the panel's own.
    pub background: Option<Color>,
    pub text: Color,
    /// Replies and secondary words.
    pub muted: Color,
    /// Timestamps, deleted messages and moderation lines.
    pub faint: Color,
    pub accent: Color,
    /// Separators.
    pub border: Color,
    /// Every other row's tint.
    pub alternate: Color,
    /// Light backgrounds darken names that would not read on them.
    pub light: bool,
}

fn hex(value: &str, fallback: Color) -> Color {
    rune::color::hex(value).unwrap_or(fallback)
}

/// `a` moved toward `b` by `t`.
fn mix(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

impl Palette {
    /// The app's own chat colours.
    pub fn app(k: &Kit) -> Self {
        Self {
            background: None,
            text: k.c.text_base,
            muted: k.c.text_muted,
            faint: k.c.text_faint,
            accent: theme::rose().rose,
            border: k.c.border_weak,
            alternate: k.alpha(k.c.text_base, 0.035),
            light: false,
        }
    }

    /// A palette from the domain's seven colours; faint is muted part way to the background.
    fn from_seven(seven: [&str; 7], app: &Self) -> Self {
        let [
            background,
            foreground,
            muted,
            accent,
            border,
            alternate,
            _highlight,
        ] = seven;
        let background = hex(background, theme::rose().surface);
        let muted = hex(muted, app.muted);
        Self {
            background: Some(background),
            text: hex(foreground, app.text),
            muted,
            faint: mix(muted, background, 0.3),
            accent: hex(accent, app.accent),
            border: hex(border, app.border),
            alternate: hex(alternate, app.alternate),
            light: background.luminance() > 0.5,
        }
    }

    pub fn of(theme: &Theme, k: &Kit) -> Self {
        let app = Self::app(k);
        match theme {
            Theme::Variant0 {
                kind: ThemeKind::Dark,
            } => app,
            Theme::Variant0 {
                kind: ThemeKind::RosePine,
            } => Self::from_seven(
                [
                    "#191724", "#e0def4", "#908caa", "#ebbcba", "#403d52", "#1f1d2e", "#403047",
                ],
                &app,
            ),
            Theme::Variant0 {
                kind: ThemeKind::Light,
            } => Self::from_seven(
                [
                    "#fafafa", "#252525", "#666666", "#6441a5", "#dddddd", "#eeeeee", "#fff0b3",
                ],
                &app,
            ),
            Theme::Custom {
                background,
                foreground,
                muted,
                accent,
                border,
                alternate,
                highlight,
                ..
            } => Self::from_seven(
                [
                    background.as_str(),
                    foreground.as_str(),
                    muted.as_str(),
                    accent.as_str(),
                    border.as_str(),
                    alternate.as_str(),
                    highlight.as_str(),
                ],
                &app,
            ),
        }
    }

    /// A name colour that reads on this background: light backgrounds darken pale names.
    pub fn name(&self, color: Color) -> Color {
        if !self.light || color.luminance() < 0.35 {
            return color;
        }
        mix(color, Color::BLACK, 0.45)
    }
}

/// How one line's text draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle {
    pub text: TextStyle,
    /// Timestamps and the "deleted" mark.
    pub small: f32,
    pub emote: f32,
    pub badge: f32,
    pub bold_names: bool,
    pub palette: Palette,
}

impl LineStyle {
    pub fn of(appearance: &Appearance, fonts: &Fonts, k: &Kit) -> Self {
        let size = (appearance.font_size as f32).clamp(10.0, 24.0);
        let ratio = size / BASE_SIZE;
        let line = (appearance.line_height as f32).clamp(1.1, 2.0);
        let scale = (appearance.emote_scale as f32).clamp(0.75, 2.0);
        Self {
            text: TextStyle {
                size,
                line_height: (size * line).round(),
                family: family(&appearance.font_family, fonts),
                // Tabular digits: timestamps of any hour take the same width, so names line up.
                features: "'tnum' 1",
                ..k.ty.ui
            },
            small: (size * 0.85).round(),
            emote: (EMOTE * ratio * scale).round(),
            badge: (BADGE * ratio).round(),
            bold_names: appearance.bold_names,
            palette: Palette::of(&appearance.theme, k),
        }
    }
}

impl Default for LineStyle {
    /// The app's own look, for lines drawn outside the chat (saved logs, the user card).
    fn default() -> Self {
        Self::of(defaults(), &Fonts::Unknown, theme::kit())
    }
}

/// How the list around the lines draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rows {
    /// A row's vertical padding and the room between rows.
    pub pad: f32,
    pub gap: f32,
    pub alternating: bool,
    pub separators: bool,
}

impl Rows {
    pub fn of(appearance: &Appearance) -> Self {
        let (pad, gap) = if appearance.compact {
            (2.0, 1.0)
        } else {
            (6.0, 4.0)
        };
        Self {
            pad,
            gap,
            alternating: appearance.alternating_rows,
            separators: appearance.separators,
        }
    }
}

/// Whether a family name can be saved (`fontFamily` on the service: 1–100 letters, digits, spaces and `_,'-`).
pub fn savable(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= 100
        && trimmed
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | ',' | '\'' | '-'))
}

/// The installed families' names, sorted case-insensitively without duplicates; hidden system faces (a leading dot)
/// and names the saved settings cannot hold are left out. Slow (it reads every installed font's names): call it off
/// the window's thread.
pub fn installed_families() -> Vec<String> {
    let mut collection = fontique::Collection::new(fontique::CollectionOptions {
        shared: false,
        system_fonts: true,
    });
    let mut names: Vec<String> = collection
        .family_names()
        .filter(|name| !name.starts_with('.') && savable(name))
        .map(|name| name.trim().to_string())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

#[cfg(test)]
mod tests {
    #[test]
    fn chat_lines_use_tabular_digits_so_times_line_up() {
        let style = super::LineStyle::of(
            super::defaults(),
            &super::Fonts::Unknown,
            crate::app::theme::kit(),
        );
        assert!(style.text.features.contains("'tnum' 1"));
    }

    use super::*;
    use stream_contract::ChatPreferencesRecord;

    const FIXTURE: &str = include_str!(
        "../../../../../../crates/stream-contract/tests/fixtures/chat-preferences.json"
    );

    fn fixture() -> ChatPreferencesRecord {
        serde_json::from_str(FIXTURE).expect("chat-preferences fixture")
    }

    fn with(change: serde_json::Value) -> Appearance {
        serde_json::from_value(change).expect("appearance")
    }

    #[test]
    fn the_defaults_are_the_services_not_zeroes() {
        let saved = fixture().preferences.appearance.expect("appearance");
        let defaults = defaults();
        assert_eq!(
            serde_json::to_value(defaults).expect("defaults"),
            serde_json::to_value(&saved).expect("saved")
        );
        assert_eq!(defaults.font_size, 13);
        assert!(defaults.badges && defaults.compact && defaults.timestamps);
    }

    #[test]
    fn text_emotes_and_badges_follow_the_saved_size() {
        let k = theme::kit();
        let standard = LineStyle::of(defaults(), &Fonts::Unknown, k);
        assert_eq!(
            (standard.text.size, standard.emote, standard.badge),
            (13.0, 24.0, 18.0)
        );
        assert_eq!(standard.text.line_height, 18.0);
        let large = LineStyle::of(
            &with(
                serde_json::json!({ "fontSize": 20, "lineHeight": 1.6, "emoteScale": 1.5, "boldNames": false }),
            ),
            &Fonts::Unknown,
            k,
        );
        assert_eq!(
            (large.text.size, large.text.line_height, large.small),
            (20.0, 32.0, 17.0)
        );
        assert_eq!((large.emote, large.badge), (55.0, 28.0));
        assert!(!large.bold_names);
        let rows = Rows::of(&with(
            serde_json::json!({ "compact": false, "alternatingRows": true, "separators": true }),
        ));
        assert_eq!(
            rows,
            Rows {
                pad: 6.0,
                gap: 4.0,
                alternating: true,
                separators: true
            }
        );
    }

    #[test]
    fn a_saved_family_draws_only_once_it_is_known_installed() {
        let listed = Fonts::Ready(vec!["DejaVu Sans".into(), "Noto Serif".into()]);
        assert_eq!(family("Inter", &listed), Family::Sans);
        assert_eq!(family("Segoe UI", &listed), Family::Sans);
        assert_eq!(family("noto serif", &Fonts::Unknown), Family::Sans);
        assert_eq!(family("Noto Serif", &listed), Family::Named("Noto Serif"));
        assert!(savable("Noto Sans CJK JP") && savable("Comic Sans MS"));
        assert!(!savable("Bad;Name") && !savable("  "));
    }

    #[test]
    fn themes_map_to_the_chat_colours() {
        let k = theme::kit();
        let dark = Palette::of(&with(serde_json::json!({})).theme, k);
        assert_eq!(dark.background, None, "dark keeps the app's own surface");
        let light = Palette::of(
            &with(serde_json::json!({ "theme": { "kind": "light" } })).theme,
            k,
        );
        assert!(light.light);
        assert_eq!(light.background, rune::color::hex("#fafafa"));
        let pale = rune::color::hex("#f6c177").expect("colour");
        assert!(light.name(pale).luminance() < pale.luminance());
        let custom = Palette::of(
            &with(serde_json::json!({ "theme": {
                "kind": "custom", "background": "#102030", "foreground": "#ffffff", "muted": "#aaaaaa",
                "accent": "#ff0000", "border": "#333333", "alternate": "#152535", "highlight": "#404040"
            } }))
            .theme,
            k,
        );
        assert_eq!(custom.background, rune::color::hex("#102030"));
        assert_eq!(custom.text, Color::WHITE);
    }
}
