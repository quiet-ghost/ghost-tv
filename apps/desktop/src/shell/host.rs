//! What the shell provides modules ([`ghost_kernel::Host`]), answered by the app's state while
//! it's one slot.

use crate::app::{App, Overlay};
use crate::platform::Mode;
use ghost_kernel::{Feedback, Host, Navigation, Overlays, SettingsStore, Tasks, Vault};

impl Navigation for App {
    fn mode(&self) -> &'static str {
        #[cfg(feature = "streamer-tools")]
        if self.stream {
            return ghost_module_stream_legacy::MODE;
        }
        self.settings.mode.id()
    }

    fn set_mode(&mut self, id: &str) {
        #[cfg(feature = "streamer-tools")]
        if id == ghost_module_stream_legacy::MODE {
            self.open_stream();
            return;
        }
        if let Some(mode) = Mode::ALL.into_iter().find(|m| m.id() == id) {
            App::set_mode(self, mode);
        }
    }

    fn go_back(&mut self) -> bool {
        App::go_back(self)
    }
}

impl Overlays for App {
    fn overlay_open(&self) -> bool {
        self.overlay != Overlay::None
    }

    fn close_overlays(&mut self) {
        self.overlay = Overlay::None;
    }
}

impl Feedback for App {
    fn toast(&mut self, message: String) {
        self.show_toast(message);
    }
}

impl Tasks for App {
    fn waker(&self) -> Option<rune::Waker> {
        self.waker.clone()
    }
}

impl SettingsStore for App {
    fn changed(&mut self) {
        self.store.settings_changed();
    }

    fn flush(&mut self) {
        // A headless run's state is a scene's sample data: never written over the saved files.
        if crate::app::headless() {
            return;
        }
        self.store.flush(&self.settings, &self.queue, &self.suggest.recent, &self.visits, true);
    }
}

impl Host for App {
    fn vault(&self) -> &dyn Vault {
        &super::vault::Keyring
    }

    fn settings(&mut self) -> &mut dyn SettingsStore {
        self
    }
}
