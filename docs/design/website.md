# Website: design brief and direction (DEV-857)

The brief for ghost-tv's website: what was taken from four sites the owner likes, the three
directions that were mocked up, and the one that was built. The owner picked **A · Quiet console**;
it now lives in `apps/site/public`.

![The site in dark, desktop](website/shots/desktop-dark.webp)

More screenshots of the site are in `website/shots/`: desktop light, and mobile in dark and light.

## What to borrow

| | Site | Borrow | Leave |
|---|---|---|---|
| <img src="website/ref/spaceman-hero.webp" width="220" alt="Spaceman's hero: a photographic desk scene with a large headline low on the left"> | [Spaceman](https://anoma.ly/spaceman/) | A full-bleed scene with the headline set low on the left (Inter 600, 76 px, tracking −4%). Two pill buttons: a solid "get it" and a quieter "Watch the demo · 2 min". Abstract window illustrations instead of raw screenshots. A shortcuts table in key chips. A download card with a copyable install command and a SHA-256 note. A one-line footer. | The 3D room. It's their story, not ours. |
| <img src="website/ref/spaceman-download.webp" width="220" alt="Spaceman's download card with a terminal command and checksum note"> | | | |
| <img src="website/ref/opencode-hero.webp" width="220" alt="OpenCode's hero: a mono headline and four product cards"> | [opencode.ai](https://opencode.ai) | A mono headline (their OpenMono, 58 px, weight 400) over Inter body text. A numbered left rail (`[1] Docs`). Hairline rules between sections; mono section labels on the left, content on the right. Square, flat buttons, and a "Download for Linux ▾" split button that guesses your OS. Big mono numbers for stats. A huge outlined pixel wordmark in the footer. Light and dark from the system. | Logo walls and the long product carousel. |
| <img src="website/ref/opencode-footer.webp" width="220" alt="OpenCode's footer: a bracketed link list and an outlined pixel wordmark"> | | | |
| <img src="website/ref/console-hero.webp" width="220" alt="OpenCode Console's hero: a mono headline on a faint dot grid, framed by vertical hairlines"> | [OpenCode Console](https://opencode.ai/console) (public pages, signed out) | Near-black (#0c0c0c) with two vertical hairlines framing the column. A faint dot grid behind the hero. Uppercase mono labels (13 px, +0.06em). Product data drawn in HTML: tables whose last rows fade out, rather than screenshots. | Pricing tables and FAQs. |
| <img src="website/ref/console-mock.webp" width="220" alt="A model table drawn in HTML whose last rows fade out"> | | | |
| <img src="website/ref/scrawl-hero.webp" width="220" alt="Scrawl's hero: the app icon above a centred headline with key chips"> | [Scrawl](https://scrawl.kitlangton.com/) | The app icon above a centred headline. Key chips inside the subhead ("Press ⌥ ⇧ S…"). One button for your platform (it read "Linux: coming soon" here), with "Other platforms" folded away. A segmented switch over a scripted, chaptered demo of the real UI, with hand-drawn red marks. Copyable install blocks. | The full fake desktop; we have real screenshots and a real film. |
| <img src="website/ref/scrawl-demo.webp" width="220" alt="Scrawl's demo: a fake desktop with playback controls and chapter marks"> | | | |

All four sites share a lot. They use one sans (Inter or the system font), with mono as an accent or
for headlines. They are dark-first with one accent, use plain words, and have one obvious download
button. They show the real product early and have tiny footers. None uses trackers or web-font
CDNs. Their motion is small: OpenCode uses CSS scroll timelines and honours reduced motion in 27
rules.

## What fits ghost-tv

- **Lead with watching:** YouTube and Twitch together in one fast native app, the mini-player, the
  play queue, Twitch live, <kbd>Ctrl</kbd> <kbd>K</kbd>, sign-in from your browser, and privacy.
  Themes get one small line at most: "Light and dark, with your choice of theme." Never mention ads.
- **Rosé Pine** for dark and **Dawn** for light, with tokens from `crates/ghost-ui`: modest radii
  (10/8/7/4), Inter, and a tight title scale. Rose is the accent. **Gold** and **iris** are second
  voices. On Dawn the rose deepens to `#9b4a49` to keep
  4.5:1 contrast.
- **The hooded logo** and the ghost**tv** wordmark carry the brand. Use the real logo
  (`assets/brand/`) and wordmark as they are; no redrawn or pixel versions. Beside the wordmark
  the logo faces the text.
- **Fast and native:** the numbers are real. About 1.1 s from click to playing after a hover, and
  about 1.8 s for a live stream (`docs/development.md`). Up to 4K with hardware decoding.
- **Downloads:** Linux AppImage and Windows installer (x64, per user, no admin rights). Show the
  SHA-256 with a copy button. Add the SmartScreen line from `apps/site/public/site.js`. Pick the
  visitor's OS as the main button.

## The directions

Three mockups were made for this brief. They were removed once A was picked, so their files
never reached master. They're in commit `e2cd1ae`, the first push of PR #20.

- **A · Quiet console** (picked): OpenCode-like restraint. A ruled column with IBM Plex Mono
  headlines and labels over Inter, monochrome Rosé Pine with one rose accent, and a dot-grid hero.
  The real screens sit behind mono tabs, with the real timings. Downloads are a release table
  showing file, size and SHA-256, with verify commands and a SmartScreen note.
- **B · Night screening:** Spaceman-like. The promo film plays full-bleed behind huge type, and
  the tour is told by scrolling.
- **C · Show and tell:** Scrawl-like. A guided tour with hand-drawn notes, and the hooded icon as
  a mascot.

## How the site is built

- **Plain files:** `index.html`, `styles.css`, `site.js` and `404.html`, with no framework. The
  CSS is about 19 KB and the JavaScript about 8 KB.
- **The showcase** uses radio buttons, so it works without JavaScript. Images have explicit sizes
  and 800/1600 `srcset`s, and every screen but the first loads lazily.
- **CSP:** `_headers` keeps the strict CSP. It adds only `font-src 'self'`, for the fonts in
  `/fonts`, which are Inter (400, 500, 600) and IBM Plex Mono (400). They're subset to Latin from
  Rune's assets, about 20 KB each, and cached as immutable, so a changed font needs a new file
  name.
- **Light and dark:** `site.js` sets the theme before the first paint: the saved choice, else the
  system's. It follows the system until the visitor picks with the switch. Without JavaScript the
  page is dark. `<meta name="darkreader-lock">` stops Dark Reader repainting the page.
- **Downloads:** each row of the table says "Coming soon" until `release.json` names a release.
  `site.js` then validates it as before and fills in the file, size, SHA-256 (with Copy) and
  download link. The hero's button names the visitor's platform.
- **Icons:** `scripts/icons` writes them from the logo in `assets/brand/`. `favicon.ico` (16, 32,
  48 px), `favicon-32.png` and `apple-touch-icon.png` are the app icon. `images/icon-64.webp` and
  `icon-128.webp` (header, footer, 404) are the right-facing logo without the tile (a dark tile
  vanishes on the dark theme), so it faces the wordmark.
  The 1200×630 `og.jpg` has the right-facing logo, without the tile, beside the wordmark.
- **Trailer:** under the hero, from R2 at `media.quietghost.dev` (the CSP's `media-src`, and
  `img-src` for its poster, allow that host only). `preload="none"` and a poster, so nothing
  loads until a visitor plays it; screens up to 900 px get the 720p cut. No autoplay: a click plays
  it with sound and controls. Made outside this repository; its credits are in
  `docs/images/CREDITS.md`.

## How this was made

The reference pages were captured signed out, with a headless Playwright at 1440 and 390 px, then
checked in the owner's browser with the `browse` tools. In the owner's browser, opencode.ai/console
opened a signed-in dashboard. Those captures were deleted and not used. The site screenshots in
`website/shots/` come from the owner's browser, served by `wrangler dev` with the real `_headers`.
The thumbnails in `website/ref/` are small crops (under 25 KB each) for reference
only. No code or assets were taken from these sites.
