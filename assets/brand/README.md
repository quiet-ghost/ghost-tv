# ghost-tv logo

NOTICE: The ghost-tv logo is the owner's (quietghost's) and is not covered by the MIT licence; all
rights reserved.

That covers every file in this folder and everything drawn from the logo: `assets/ghost-tv.png`,
`assets/ghost-tv.ico`, `assets/icons/`, `.github/assets/logo-*.png`, the site's favicons,
`apple-touch-icon.png`, `images/icon-64.webp`, `images/icon-128.webp` and `og.jpg`, and
`docs/images/brand-preview.png`.

## Files

The hooded mascot in blue ("original blue"), in two facings with the same files in each:

| File | What |
| --- | --- |
| `left/logo.svg` | The logo as drawn, facing left: a flat-fill vector. |
| `right/logo.svg` | The same paths mirrored by one `transform` on a root group. |
| `*/logo-1024.png` | The logo, transparent, on its 1024 px canvas. |
| `*/tile-512.png`, `tile-64.png` | The logo on the app icon's dark rounded tile. |
| `*/tile-32.png`, `tile-16.png` | The tile with the tighter, brighter crop used at small sizes. |

`scripts/icons` writes the PNGs from the SVGs (it describes the tile and the small-size crop), plus
the app icon and the site's icons.

## Which facing where

- **Beside the wordmark**, the logo faces the text: right-facing when it sits left of "ghosttv".
  That's the README logo (`.github/assets/logo-{dark,light}-right.png`), the site's header and
  footer (`images/icon-{64,128}.webp`) and `og.jpg`, all without the tile: a dark tile vanishes on
  a dark page.
- **The app icon** (hicolor, .ico, window icon) and the favicons face right too: right-facing is
  the main logo. The left-facing files are the logo as drawn, kept for layouts that need it.
- `.github/assets/logo-{dark,light}-left.png` are there for a layout with the logo right of the
  text.

The README logos are 520×128: the logo without the tile, 128 px tall and ending at x = 128, beside
the Inter wordmark ("ghost" bold and "tv" regular, `#e0def4`/`#ebbcba` on dark and
`#575279`/`#d7827e` on light).
