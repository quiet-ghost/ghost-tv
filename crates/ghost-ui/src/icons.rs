//! Line icons drawn in the OpenCode set's style (16-unit grid, 1-unit strokes, currentColor).

use rune::Icon;

const fn icon(name: &'static str, body: &'static str) -> Icon {
    Icon { name, view: 16.0, body }
}

/// The sidebar toggle's glyph: a window with its left panel, shown (filled) or hidden.
pub static PANEL_LEFT: Icon = icon("panel-left", r#"<rect x="2" y="2.5" width="12" height="11" rx="1.5" stroke="currentColor"/><path d="M6.5 2.5V13.5" stroke="currentColor"/>"#);
pub static PANEL_LEFT_FULL: Icon = icon(
    "panel-left-full",
    r#"<rect x="2" y="2.5" width="12" height="11" rx="1.5" stroke="currentColor"/><path d="M3.5 3H6.5V13H3.5A1 1 0 0 1 2.5 12V4A1 1 0 0 1 3.5 3Z" fill="currentColor"/>"#,
);
pub static MENU: Icon = icon("menu", r#"<path d="M2.5 4.5H13.5M2.5 8H13.5M2.5 11.5H13.5" stroke="currentColor" stroke-linecap="round"/>"#);
pub static HOME: Icon = icon("home", r#"<path d="M2.5 7L8 2.5L13.5 7V13.5H9.5V9.5H6.5V13.5H2.5V7Z" stroke="currentColor" stroke-linejoin="round"/>"#);
pub static SUBSCRIPTIONS: Icon = icon(
    "subscriptions",
    r#"<path d="M4.5 2.5H11.5M3.5 4.5H12.5M2.5 6.5H13.5V13.5H2.5V6.5Z" stroke="currentColor" stroke-linejoin="round"/><path d="M7 8.25V11.75L10 10L7 8.25Z" fill="currentColor"/>"#,
);
pub static HISTORY: Icon = icon(
    "history",
    r#"<path d="M2.6 8.6A5.5 5.5 0 1 0 4.1 4.1M2.5 2.5V4.6H4.6M8 5V8L10 9.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static WATCH_LATER: Icon = icon(
    "watch-later",
    r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor"/><path d="M8 5V8L10 9.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static LIKED: Icon = icon(
    "liked",
    r#"<path d="M5.5 7L7.5 2.5C8.33 2.5 9 3.17 9 4V6.5H12.55C13.2 6.5 13.68 7.11 13.53 7.74L12.35 12.74C12.24 13.19 11.84 13.5 11.38 13.5H5.5V7ZM5.5 7H2.5V13.5H5.5" stroke="currentColor" stroke-linejoin="round"/>"#,
);
/// A vertical frame with a play mark: short vertical videos.
pub static SHORTS: Icon = icon(
    "shorts",
    r#"<rect x="4.5" y="1.5" width="7" height="13" rx="2" stroke="currentColor"/><path d="M7 6.25V9.75L10 8L7 6.25Z" fill="currentColor"/>"#,
);
pub static REFRESH: Icon = icon(
    "refresh",
    r#"<path d="M13.4 8A5.4 5.4 0 1 1 11.8 4.2M12.5 1.8V4.6H9.7" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static SEARCH: Icon = icon(
    "search",
    r#"<circle cx="7" cy="7" r="4.5" stroke="currentColor"/><path d="M10.5 10.5L13.5 13.5" stroke="currentColor" stroke-linecap="round"/>"#,
);
pub static PLAY: Icon = icon("play", r#"<path d="M5 3.25V12.75L12.75 8L5 3.25Z" fill="currentColor"/>"#);
pub static PAUSE: Icon = icon("pause", r#"<path d="M4.5 3.5H6.5V12.5H4.5V3.5ZM9.5 3.5H11.5V12.5H9.5V3.5Z" fill="currentColor"/>"#);
pub static FULLSCREEN: Icon = icon(
    "fullscreen",
    r#"<path d="M2.5 6V2.5H6M10 2.5H13.5V6M13.5 10V13.5H10M6 13.5H2.5V10" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static EXIT_FULLSCREEN: Icon = icon(
    "exit-fullscreen",
    r#"<path d="M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10H13.5M2.5 10H6V13.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static VOLUME: Icon = icon(
    "volume",
    r#"<path d="M2.5 6H5L8.5 3V13L5 10H2.5V6Z" stroke="currentColor" stroke-linejoin="round"/><path d="M11 5.5C11.9 6.6 11.9 9.4 11 10.5M12.9 4C14.4 6 14.4 10 12.9 12" stroke="currentColor" stroke-linecap="round"/>"#,
);
pub static MUTED: Icon = icon(
    "muted",
    r#"<path d="M2.5 6H5L8.5 3V13L5 10H2.5V6Z" stroke="currentColor" stroke-linejoin="round"/><path d="M11 6L14 9M14 6L11 9" stroke="currentColor" stroke-linecap="round"/>"#,
);
pub static NEXT: Icon = icon("next", r#"<path d="M3.5 3.25V12.75L10.5 8L3.5 3.25Z" fill="currentColor"/><path d="M12.5 3.5V12.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
/// The mini-player: a screen with a small picture in its bottom-right corner.
pub static MINIPLAYER: Icon = icon(
    "miniplayer",
    r#"<rect x="1.5" y="3" width="13" height="10" rx="1.5" stroke="currentColor"/><rect x="8" y="8" width="5" height="3.5" rx="0.75" fill="currentColor"/>"#,
);
/// Back to the watch page from the mini-player: a box with an arrow out of its corner.
pub static EXPAND: Icon = icon(
    "expand",
    r#"<path d="M7 3H3.5C2.95 3 2.5 3.45 2.5 4V12.5C2.5 13.05 2.95 13.5 3.5 13.5H12C12.55 13.5 13 13.05 13 12.5V9M9.5 2.5H13.5V6.5M13.5 2.5L8 8" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static THEATER: Icon = icon("theater", r#"<rect x="1.5" y="4" width="13" height="8" rx="1" stroke="currentColor"/>"#);
pub static DEFAULT_VIEW: Icon = icon("default-view", r#"<rect x="1.5" y="3.5" width="13" height="9" rx="1" stroke="currentColor"/><rect x="3.5" y="5.5" width="7" height="5" rx="0.5" stroke="currentColor"/>"#);
pub static QUEUE_ADD: Icon = icon(
    "queue-add",
    r#"<path d="M2.5 4H9.5M2.5 7.5H9.5M2.5 11H6.5M11.5 8.5V13.5M9 11H14" stroke="currentColor" stroke-linecap="round"/>"#,
);
pub static QUEUE: Icon = icon(
    "queue",
    r#"<path d="M2.5 4H13.5M2.5 7.5H13.5M2.5 11H8.5" stroke="currentColor" stroke-linecap="round"/><path d="M10.5 9.75V13.25L13.5 11.5L10.5 9.75Z" fill="currentColor"/>"#,
);
pub static SETTINGS: Icon = icon(
    "settings",
    r#"<circle cx="8" cy="8" r="2" stroke="currentColor"/><path d="M8 1.5V3M8 13V14.5M1.5 8H3M13 8H14.5M3.4 3.4L4.46 4.46M11.54 11.54L12.6 12.6M3.4 12.6L4.46 11.54M11.54 4.46L12.6 3.4" stroke="currentColor" stroke-linecap="round"/><circle cx="8" cy="8" r="4.5" stroke="currentColor"/>"#,
);
pub static USER: Icon = icon(
    "user",
    r#"<circle cx="8" cy="5.5" r="2.5" stroke="currentColor"/><path d="M3 13.5C3.5 11 5.5 9.5 8 9.5C10.5 9.5 12.5 11 13 13.5" stroke="currentColor" stroke-linecap="round"/>"#,
);

/// A half-filled circle: the colour theme.
pub static THEME: Icon = icon(
    "theme",
    r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor"/><path d="M8 2.5A5.5 5.5 0 0 1 8 13.5V2.5Z" fill="currentColor"/>"#,
);
/// A crescent: light or dark.
pub static APPEARANCE: Icon = icon(
    "appearance",
    r#"<path d="M13.2 9.6A5.5 5.5 0 1 1 6.4 2.8A4.5 4.5 0 0 0 13.2 9.6Z" stroke="currentColor" stroke-linejoin="round"/>"#,
);
pub static SIGN_OUT: Icon = icon(
    "sign-out",
    r#"<path d="M9.5 2.5H12.5C13.05 2.5 13.5 2.95 13.5 3.5V12.5C13.5 13.05 13.05 13.5 12.5 13.5H9.5M6.5 5L3.5 8L6.5 11M3.5 8H10" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);

/// Back.
pub static ARROW_LEFT: Icon = icon("arrow-left", r#"<path d="M13 8H3M7 4L3 8L7 12" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#);
/// Settings' General page: three sliders.
pub static SLIDERS: Icon = icon(
    "sliders",
    r#"<path d="M2.5 4.5H13.5M2.5 8H13.5M2.5 11.5H13.5" stroke="currentColor" stroke-linecap="round"/><circle cx="5.5" cy="4.5" r="1.5" fill="currentColor"/><circle cx="10.5" cy="8" r="1.5" fill="currentColor"/><circle cx="7" cy="11.5" r="1.5" fill="currentColor"/>"#,
);
pub static KEYBOARD: Icon = icon(
    "keyboard",
    r#"<rect x="1.5" y="4" width="13" height="8" rx="1.5" stroke="currentColor"/><path d="M4 6.5H4.5M6.5 6.5H7M9 6.5H9.5M11.5 6.5H12M5 9.5H11" stroke="currentColor" stroke-linecap="round"/>"#,
);
pub static INFO: Icon = icon(
    "info",
    r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor"/><path d="M8 7.25V11" stroke="currentColor" stroke-linecap="round"/><circle cx="8" cy="5.25" r="0.75" fill="currentColor"/>"#,
);

/// YouTube's mark, simplified: a rounded screen with a play triangle.
pub static YOUTUBE: Icon = icon(
    "youtube",
    r#"<rect x="1.5" y="3.5" width="13" height="9" rx="2.5" stroke="currentColor"/><path d="M6.75 6V10L10.25 8L6.75 6Z" fill="currentColor"/>"#,
);
/// Twitch's mark, simplified: a speech panel with two bars.
pub static TWITCH: Icon = icon(
    "twitch",
    r#"<path d="M3 1.5H14.5V9.5L11.5 12.5H8.5L6 15V12.5H3V1.5Z" stroke="currentColor" stroke-linejoin="round"/><path d="M7.5 5V8M10.5 5V8" stroke="currentColor" stroke-linecap="round"/>"#,
);
/// Bringing a session over from a browser: an arrow down into a tray.
pub static IMPORT: Icon = icon(
    "import",
    r#"<path d="M8 2V10M8 10L5 7M8 10L11 7" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.5 10V13.5H13.5V10" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
/// Perks: a four-point sparkle.
pub static SPARKLE: Icon = icon(
    "sparkle",
    r#"<path d="M8 1.5C8.4 5 11 7.6 14.5 8C11 8.4 8.4 11 8 14.5C7.6 11 5 8.4 1.5 8C5 7.6 7.6 5 8 1.5Z" stroke="currentColor" stroke-linejoin="round"/>"#,
);

/// The guide docked or hidden: a window with its left column.
pub static SIDEBAR: Icon = icon(
    "sidebar",
    r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2" stroke="currentColor"/><path d="M6 2.5V13.5" stroke="currentColor"/><path d="M3.5 5H4M3.5 7H4" stroke="currentColor" stroke-linecap="round"/>"#,
);
/// Connecting an account: two links.
pub static LINK: Icon = icon(
    "link",
    r#"<path d="M7 9C7.8 9.9 9.2 9.9 10 9L12.5 6.5C13.3 5.7 13.3 4.3 12.5 3.5C11.7 2.7 10.3 2.7 9.5 3.5L8.75 4.25M9 7C8.2 6.1 6.8 6.1 6 7L3.5 9.5C2.7 10.3 2.7 11.7 3.5 12.5C4.3 13.3 5.7 13.3 6.5 12.5L7.25 11.75" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
/// Twitch's Browse: categories as a grid of box-art tiles (portrait, 3:4).
pub static BROWSE: Icon = icon(
    "browse",
    r#"<rect x="2" y="2" width="5" height="5.5" rx="1" stroke="currentColor"/><rect x="9" y="2" width="5" height="5.5" rx="1" stroke="currentColor"/><rect x="2" y="9.5" width="5" height="4.5" rx="1" stroke="currentColor"/><rect x="9" y="9.5" width="5" height="4.5" rx="1" stroke="currentColor"/>"#,
);
/// Live streams: a dot sending waves.
pub static BROADCAST: Icon = icon(
    "broadcast",
    r#"<circle cx="8" cy="8" r="1.5" fill="currentColor"/><path d="M5.5 10.5A3.5 3.5 0 0 1 5.5 5.5M10.5 5.5A3.5 3.5 0 0 1 10.5 10.5M3.4 12.6A6.5 6.5 0 0 1 3.4 3.4M12.6 3.4A6.5 6.5 0 0 1 12.6 12.6" stroke="currentColor" stroke-linecap="round"/>"#,
);
/// Channels: two people.
pub static CHANNELS: Icon = icon(
    "channels",
    r#"<circle cx="6" cy="5.5" r="2.25" stroke="currentColor"/><path d="M1.75 13.5C2.2 11.2 3.9 9.75 6 9.75C8.1 9.75 9.8 11.2 10.25 13.5" stroke="currentColor" stroke-linecap="round"/><path d="M10.5 3.4A2.25 2.25 0 0 1 10.5 7.6M11.75 9.9C13 10.4 13.95 11.7 14.25 13.5" stroke="currentColor" stroke-linecap="round"/>"#,
);
/// An external page (twitch.tv) opens in the browser.
pub static EXTERNAL: Icon = icon(
    "external",
    r#"<path d="M9 2.5H13.5V7M13.5 2.5L7.5 8.5M11.5 9.5V12.5C11.5 13.05 11.05 13.5 10.5 13.5H3.5C2.95 13.5 2.5 13.05 2.5 12.5V5.5C2.5 4.95 2.95 4.5 3.5 4.5H6.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
);

/// Chat: a speech bubble with lines.
pub static CHAT: Icon = icon(
    "chat",
    r#"<path d="M2.5 4C2.5 3.17 3.17 2.5 4 2.5H12C12.83 2.5 13.5 3.17 13.5 4V9.5C13.5 10.33 12.83 11 12 11H7L4 13.5V11H4C3.17 11 2.5 10.33 2.5 9.5V4Z" stroke="currentColor" stroke-linejoin="round"/><path d="M5 5.5H11M5 8H9" stroke="currentColor" stroke-linecap="round"/>"#,
);
