//! The window's mode: YouTube or Twitch (`settings.mode`), or the Stream mode over them (the
//! streamer tools, with streamer tools on).

use super::{App, Page, Route, Section, Source};
use crate::platform::Mode;

impl App {
    /// Switches the window to `mode` and opens its first page: Following on Twitch, Home on
    /// YouTube (or the search prompt when signed out).
    pub fn set_mode(&mut self, mode: Mode) {
        // Leaving the Stream mode shows the mode's page again, wherever it was left.
        if std::mem::take(&mut self.stream) && mode == self.settings.mode && self.feed.is_some() {
            return;
        }
        if mode == self.settings.mode && matches!(self.route(), Route::Browse) && self.feed.is_some() {
            return;
        }
        match mode {
            Mode::Twitch => self.open(Source::Twitch(ghost_module_twitch::Page::Following)),
            Mode::YouTube if self.signed_in() => self.open(Source::YouTube(Page::Section(Section::Home))),
            Mode::YouTube => {
                self.leave_watch();
                if let Some(current) = self.feed.take().map(|f| f.source) {
                    self.back.push(current);
                }
                self.set_mode_only(Mode::YouTube);
            }
        }
    }

    /// Records the mode without navigating (pages of a mode switch to it as they open).
    pub(super) fn set_mode_only(&mut self, mode: Mode) {
        if self.settings.mode != mode {
            self.settings.mode = mode;
            self.store.settings_changed();
        }
    }

    /// Shows the Stream mode (the streamer tools) in the window; a video playing goes to the
    /// mini-player, as leaving any watch page does.
    #[cfg(feature = "streamer-tools")]
    pub fn open_stream(&mut self) {
        self.leave_watch();
        self.settings_page = None;
        self.overlay = super::Overlay::None;
        self.stream = true;
    }

    /// Streamer tools on or off: the Stream mode and its service follow at the next frame.
    #[cfg(feature = "streamer-tools")]
    pub fn toggle_streamer_tools(&mut self) {
        self.settings.streamer_tools = !self.settings.streamer_tools;
        self.store.settings_changed();
    }
}
