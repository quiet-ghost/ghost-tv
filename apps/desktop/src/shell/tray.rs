//! The tray icon while streamer tools are on (the standalone app's menu, owned by the shell): the
//! window then closes to the tray, and the streamer service keeps hosting. A viewer-only install
//! has no tray, and closing the window quits.

use std::cell::RefCell;
use std::sync::OnceLock;

use crate::shell::AppState;
use ghost_kernel::Shell;
use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx};

/// The window's handle, from `App::on_ready` (windowed runs only).
static HANDLE: OnceLock<AppHandle<Shell>> = OnceLock::new();

thread_local! {
    /// The icon, on the UI thread that made it; dropping it removes it.
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// The window is up: the tray may show from the next frame.
pub fn attach(handle: AppHandle<Shell>) {
    // A reopened window keeps the first handle; it names the same app.
    HANDLE.set(handle).ok();
}

/// Whether the icon shows (closing the window then keeps the app running).
pub fn shown() -> bool {
    TRAY.with(|tray| tray.borrow().is_some())
}

/// Shows the icon once streamer tools are on (and the window is up), and removes it when they're
/// turned off. Never in headless runs.
pub fn sync(s: &mut Shell, _: f64, _: &mut Tx) -> bool {
    let wanted = !s.env.headless && s.app().settings.streamer_tools;
    if wanted == shown() {
        return false;
    }
    if !wanted {
        TRAY.with(|tray| tray.borrow_mut().take());
        return false;
    }
    let Some(handle) = HANDLE.get().cloned() else { return false };
    let spec = TraySpec::new(crate::APP_ID, crate::APP_ID, icon()).tooltip(crate::APP_ID).menu(menu());
    match Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token: Some(token) } => handle.activate(token),
        TrayEvent::Activate { token: None } => handle.open(),
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => handle.open(),
            "stop-hosting" => handle.update(|s, _| ghost_module_stream_legacy::stop_hosting(s)),
            "quit" => handle.update(ghost_module_stream_legacy::quit),
            _ => {}
        },
        _ => {}
    }) {
        Ok(created) => TRAY.with(|tray| *tray.borrow_mut() = Some(created)),
        // Without a tray, closing the window quits the app; the service keeps hosting.
        Err(error) => eprintln!("ghost-tv: no system tray ({error}); closing the window quits the app."),
    }
    false
}

fn menu() -> Vec<TrayItem> {
    vec![
        TrayItem::action("open", "Open ghost-tv"),
        TrayItem::action("stop-hosting", "Stop hosting"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit (stops hosting)"),
    ]
}

/// A 32×32 icon: a filled circle in the streamer tools' accent (Rosé Pine foam).
fn icon() -> TrayIcon {
    const SIZE: u32 = 32;
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let centre = (SIZE as f32 - 1.0) / 2.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let distance = ((x as f32 - centre).powi(2) + (y as f32 - centre).powi(2)).sqrt();
            let alpha = (centre + 0.5 - distance).clamp(0.0, 1.0);
            pixels.extend_from_slice(&[0x9c, 0xcf, 0xd8, (alpha * 255.0) as u8]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels)
}
