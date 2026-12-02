//! What the streamer tools (`ghost_module_stream_legacy`, the standalone app as one transitional
//! module) ask of this window: whether they're on, and the chrome drawn above their page.

use crate::shell::AppState;
use ghost_module_stream_legacy::Window;

pub const WINDOW: Window = Window { enabled: |s| s.app().settings.streamer_tools, chrome: crate::ui::stream_chrome };
