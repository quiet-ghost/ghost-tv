//! Every Settings page, what Direct video's row says, and the notices dialog, in Rosé Pine dark and light.

use super::{App, scene_grid, scene_settings_accounts};
use crate::settings::Appearance;
use crate::shell::native_video::{DirectVideo, Standing};
use crate::shell::settings::Notices;
use ghost_player::Unusable;
use std::sync::Arc;

/// Shaped as `scripts/notices` writes the file.
const SAMPLE: &str = "# Third-party notices

## 1. Code and assets copied into ghost-tv

### opencode-rune (MIT)

<https://github.com/anomalyco/opencode-rune>. Copied or adapted, each file saying so in its header.

````text
MIT License

Copyright (c) 2026 Anomaly

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the \"Software\"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.
````

## 2. Rune and its bundled font

### Inter (SIL Open Font License 1.1)

Rune embeds Inter as the UI font. <https://github.com/rsms/inter>.

## 4. Rust crates

| Licence | SPDX | Crates |
| --- | --- | --- |
| MIT License | `MIT` | 347 |
| Apache License 2.0 | `Apache-2.0` | 41 |
| ISC License | `ISC` | 24 |

### Apache License 2.0 (`Apache-2.0`)

Used by: [`ab_glyph 0.2.32`](https://github.com/alexheretic/ab-glyph), [`blake3 1.8.8`](https://github.com/BLAKE3-team/BLAKE3), [`typify 0.8.0`](https://github.com/oxidecomputer/typify)

````text
                                 Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

   1. Definitions.

      \"License\" shall mean the terms and conditions for use, reproduction,
      and distribution as defined by Sections 1 through 9 of this document.

      \"Licensor\" shall mean the copyright owner or entity authorized by
      the copyright owner that is granting the License.
````
";

fn page(s: &mut App, page: &'static str, light: bool) {
    s.settings.theme = "rosepine".into();
    s.settings.appearance = if light { Appearance::Light } else { Appearance::Dark };
    crate::shell::settings::open(s);
    crate::shell::settings::show(s, page);
}

macro_rules! pages {
    ($($dark:ident, $light:ident => $page:literal;)*) => {$(
        pub fn $dark(s: &mut App) {
            scene_grid(s);
            page(s, $page, false);
        }
        pub fn $light(s: &mut App) {
            scene_grid(s);
            page(s, $page, true);
        }
    )*};
}

pages! {
    general_dark, general_light => "general";
    appearance_dark, appearance_light => "appearance";
    playback_dark, playback_light => "playback";
    shortcuts_dark, shortcuts_light => "shortcuts";
    about_dark, about_light => "about";
}

pub fn accounts_dark(s: &mut App) {
    scene_settings_accounts(s);
    page(s, "accounts", false);
}

pub fn accounts_light(s: &mut App) {
    scene_settings_accounts(s);
    page(s, "accounts", true);
}

/// Direct video's row with its info icon's tooltip open.
fn direct_video_info(s: &mut App) {
    if let Some(p) = &mut s.settings_page {
        p.reach_info("direct-video", ghost_ui::info::InfoBy::Pointer, true);
    }
}

pub fn direct_video_info_dark(s: &mut App) {
    playback_dark(s);
    direct_video_info(s);
}

pub fn direct_video_info_light(s: &mut App) {
    playback_light(s);
    direct_video_info(s);
}

fn direct_video_unusable(s: &mut App) {
    s.settings.direct_video = Some(true);
    s.direct_video = DirectVideo { standing: Standing::Unusable(Unusable::NotWayland), ..DirectVideo::default() };
}

pub fn direct_video_unusable_dark(s: &mut App) {
    playback_dark(s);
    direct_video_unusable(s);
}

pub fn direct_video_unusable_light(s: &mut App) {
    playback_light(s);
    direct_video_unusable(s);
}

fn direct_video_restart(s: &mut App) {
    s.settings.direct_video = Some(true);
    s.direct_video = DirectVideo { standing: Standing::NeedsRestart, ..DirectVideo::default() };
}

pub fn direct_video_restart_dark(s: &mut App) {
    playback_dark(s);
    direct_video_restart(s);
}

pub fn direct_video_restart_light(s: &mut App) {
    playback_light(s);
    direct_video_restart(s);
}

pub fn notices_dark(s: &mut App) {
    about_dark(s);
    notices(s);
}

pub fn notices_light(s: &mut App) {
    about_light(s);
    notices(s);
}

fn notices(s: &mut App) {
    if let Some(p) = &mut s.settings_page {
        p.notices = Some(Notices { expanded: [0].into(), sample: Some(Arc::new(ghost_ui::notices::parse(SAMPLE))) });
    }
}
