//! ghost-tv's look over rune-kit, shared by the shell and its modules (docs/architecture-plan.md
//! §4): OpenCode's themes as kits ([`theme`]: themes.json, `Ink`, accents), the style tokens
//! ([`style`]), the page's surfaces ([`surface`]), both icon sets ([`icons`]), round avatars
//! ([`avatar`]), the fuzzy matcher ([`fuzzy`]), and the parts of the shell's widgets that draw
//! no app state: the palette's ([`palette`]), the settings page's ([`settings`]), the info icon
//! ([`info`]), the account menu's head ([`account`]), the toast ([`toast`]) and About's notices parser ([`notices`]).
//!
//! No player, stream or Twitch code (scripts/arch-check.ts rule 3), and nothing tied to one OS:
//! the themes are compiled in.

#![forbid(unsafe_code)]

pub mod account;
pub mod avatar;
pub mod fuzzy;
pub mod icons;
pub mod info;
pub mod notices;
pub mod palette;
pub mod settings;
pub mod style;
pub mod surface;
pub mod theme;
pub mod toast;
