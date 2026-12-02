//! The app's look: the dashboard's Rosé Pine palette (`apps/dashboard/src/ledger.css`) applied to the Rune kit, and
//! the accent colours pages use for meaning (profit, loss, warnings, highlights).

use std::sync::OnceLock;

use rune::Color;
use rune_kit::{Kit, PaletteSeed};

/// Rosé Pine (main), as the dashboard uses it.
pub struct Rose {
    pub base: Color,
    pub surface: Color,
    pub overlay: Color,
    pub muted: Color,
    pub subtle: Color,
    pub text: Color,
    pub love: Color,
    pub gold: Color,
    pub rose: Color,
    pub foam: Color,
    pub iris: Color,
    pub pine: Color,
    pub highlight_med: Color,
}

fn color(hex: &str) -> Color {
    // Every literal below is a valid colour; a typo shows as magenta instead of crashing the app.
    rune::color::hex(hex).unwrap_or(Color {
        r: 1.0,
        g: 0.0,
        b: 1.0,
        a: 1.0,
    })
}

pub fn rose() -> &'static Rose {
    static ROSE: OnceLock<Rose> = OnceLock::new();
    ROSE.get_or_init(|| Rose {
        base: color("#191724"),
        surface: color("#1f1d2e"),
        overlay: color("#26233a"),
        muted: color("#6e6a86"),
        subtle: color("#908caa"),
        text: color("#e0def4"),
        love: color("#eb6f92"),
        gold: color("#f6c177"),
        rose: color("#ebbcba"),
        foam: color("#9ccfd8"),
        iris: color("#c4a7e7"),
        pine: color("#31748f"),
        highlight_med: color("#403d52"),
    })
}

/// The kit every view draws with, built once.
pub fn kit() -> &'static Kit {
    static KIT: OnceLock<Kit> = OnceLock::new();
    KIT.get_or_init(|| {
        let r = rose();
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: r.base,
            fg: r.text,
            accent: r.rose,
        });
        let c = &mut kit.c;
        c.page = r.base;
        c.bg_deep = r.base;
        c.layer_01 = r.surface;
        c.layer_02 = r.overlay;
        c.border_weak = r.highlight_med;
        c.text_base = r.text;
        c.text_muted = r.subtle;
        c.text_faint = r.muted;
        c.text_accent = r.rose;
        c.success.fg = r.foam;
        c.success.icon = r.foam;
        c.danger.fg = r.love;
        c.danger.icon = r.love;
        c.warning.fg = r.gold;
        c.warning.icon = r.gold;
        c.info.fg = r.iris;
        c.info.icon = r.iris;
        // Restrained motion: controls and overlays snap; disclosures (expanding sections) no longer drift open.
        kit.motion.control = rune::tok::motion::SNAP;
        kit.motion.overlay = rune::tok::motion::SNAP;
        kit.motion.disclosure = rune::tok::motion::SNAP;
        kit
    })
}

/// The dark stage behind overlay previews, like an OBS canvas.
pub fn stage() -> Color {
    color("#0f0e17")
}
