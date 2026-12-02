//! Channels' round avatars: on grid cards and the watch page's channel row. The photo once
//! fetched (`ghost_ui::avatar` draws it, or the channel's initial until then).

use ghost_images::Images;
use rune::El;
use rune_kit::Kit;

/// Every channel avatar decodes at the largest size it's drawn (the image cache keeps one size
/// per URL): the watch page's.
pub const DECODE_PT: f32 = 40.0;

/// A round avatar `size` points across.
pub fn round(images: Option<&Images>, url: Option<&str>, name: &str, size: f32, k: &Kit) -> El {
    ghost_ui::avatar::round(images.and_then(|t| t.image(url, DECODE_PT)), name, size, k)
}
