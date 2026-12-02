# Theme accents

Each theme's accent is the colour ghost-tv paints its accent roles with. These are: the picked nav item, the section ticks, the picked segment, the focus ring, links, the palette's glow, the seek bar and the toast. The accent should be the colour the theme is known by, used sparingly.

## The rule

`apps/desktop/src/theme.rs`:

1. **Default.** A theme keeps its own `text-text-accent` (ink) and `background-bg-accent` (fill). opencode-rune derives these from the theme's `primary`, which is usually its blue. For most themes, that blue is the right accent.
2. **Overrides.** Where `primary` isn't the theme's signature colour, `SIGNATURE` names the token that is. The accent ink, its icon and the focus ring all take that colour.
3. **Readability.** Every accent is shifted to its readable variant (`readable`). OKLab lightness moves as little as possible, while hue and chroma are kept where the gamut allows. Two contrast targets apply:
   - The ink must reach 4.6:1 against both the page (`bg_base`) and a card (`layer_01`).
   - The fill must reach 4.6:1 under white.

   Most default accents already pass, so they are unchanged. A few light themes deepen by a shade.
4. **Opaque tints.** The card, the picked segment and the picked theme cell are tinted with `theme::tint`, which mixes in Oklab. `Color::mix` worked in linear light, where 3.5% of a light accent roughly doubles a dark surface's luminance. That is what made Rosé Pine's cards slate-teal.
5. **Quiet washes.** The washes and tints (a picked row, segment or theme cell, a card, an icon badge, the palette's glow) mix from `Ink::wash_from`. That is the accent, except for themes listed in `QUIET`. Those mix from the accent at a share of its OKLab chroma, at the same strengths. The wash still lifts the picked row as much as other themes' do, but it doesn't lay a field of colour. The ink keeps the full accent: text, icons, ticks and the focus ring. A picked accent colour (below) is never quietened.

   | id | share | why |
   |---|---|---|
   | gruvbox | 0.5 | Its yellow washed a warm brown over a near-grey page. Measured on the drawn Home row (dark), the wash moved the page's OKLab chroma by 0.035, against 0.012–0.016 for Rosé Pine, Catppuccin and Tokyo Night. It now moves it by about 0.01. |

## Accent colour setting

Settings › Appearance › Accent colour shows the theme's own accent first. After it come the other hue families found in that theme's palette:

- **Families:** red, orange, yellow, green, teal, cyan, blue, purple and pink, binned by OKLCH hue.
- **Sources:** the theme's `syntax-*`, `agent-*-solid` and `state-fg-*` tokens. Within a family, the first match in `PALETTE` order wins.
- **Greys:** colours with chroma below 0.045 are skipped.
- **Storage:** the pick is saved per theme in `settings.json` as `"accents": { "<theme id>": "<hue id>" }`. A missing entry, an unknown id, or a hue the theme lacks in the current appearance all fall back to the theme's own accent.
- **Palette:** the command palette also lists the row. Enter with "accent purple" picks that hue, "accent default" restores the theme's own, and plain Enter cycles through the choices.
- **Debug snapshots:** `GHOST_TV_ACCENT=<hue id>` overrides the pick.

## Audit

The audit covers all 47 bundled themes. "Old" is the `text-text-accent` token, and "new" is the readable accent ink ghost-tv paints, both shown as dark / light. A missing new value means the accent is unchanged apart from the readability pass.

| id | old (dark / light) | new (dark / light) | why |
|---|---|---|---|
| oc-2 | kit blue | — | OpenCode's own kit, untouched |
| alabaster | #79ade0 / #2b59cb | — | blue is its one accent |
| amoled | #b590f9 / #5e39e0 | — | purple |
| aura | #b091ff / #8048e0 | — / #7e46de | purple |
| **ayu** | #54b6dc / #007c9c | **#ffb454 / #9c6100** | Ayu is known by its orange-gold accent (#e6b450 / #ffaa33), not entity blue → `syntax-primitive` |
| carbonfox | #9ac0ff / #1361f7 | — / #0e5df3 | IBM blue |
| **catppuccin** | #b6bff7 / #505ee0 | **#cba6f7 / #8637ed** | mauve, Catppuccin's default accent, rather than a slate lavender-blue → `syntax-keyword` |
| **catppuccin-frappe** | #9db8f4 / #505ee0 | **#ca9ee6 / #8637ed** | mauve → `syntax-keyword` |
| **catppuccin-macchiato** | #8eadec / #505ee0 | **#c6a0f6 / #8637ed** | mauve → `syntax-keyword` |
| **cobalt2** | #7eb9ff / #0066cc | **#ffc600 / #a76000** | Cobalt2's yellow on blue → `syntax-primitive` |
| cursor | #8bd0cc / #0d659b | — | teal / blue |
| cyberdream | #6ea9fc / #0057d1 | — | blue |
| dracula | #bb97f0 / #6b4feb | — | purple already |
| dune | #e1b561 / #825600 | — | sand gold |
| eink | #a8a8ac / #5d5d61 | — | grey by design |
| espresso | #dc9560 / #9b4700 | — | crema orange |
| everforest | #a9bf87 / #687700 | — / #647300 | green |
| flexoki | #74ade2 / #115dae | — | blue |
| github | #68abf9 / #0068dd | — | GitHub blue |
| **gruvbox** | #7db6a1 / #00697c | **#cd9b24 / #855400** | Gruvbox's warm yellow, not aqua. It uses the neutral yellow (`state-fg-warning`, the shade of Gruvbox's #d79921 / #b57614), not the bright #fabd2f (`syntax-type`), which glared on the fills it washes. Its washes are quiet (rule 5). → `state-fg-warning` |
| kanagawa | #8da8dd / #2b6388 | — | crystal / wave blue |
| lucent-orng | #fd7d55 / #c43c00 | — | orange |
| material | #88d0ed / #007f86 | — / #007a81 | Material's cyan-teal |
| matrix | #5fe387 / #007e2b | — / #007a26 | green |
| mercury | #90a5ec / #4357dd | — | indigo |
| modus | #4bb1f7 / #104cd6 | — | blue |
| **monokai** | #b895ff / #913fd3 | **#ff6597 / #c4346b** | Monokai's pink → `syntax-keyword` |
| nightowl | #87abf5 / #3566d2 | — / #3162cd | blue |
| nord | #85c1d2 / #476d9c | — / #436998 | frost |
| one-dark | #6fb3eb / #2864ed | — | blue |
| onedarkpro | #6cafe7 / #2a66e6 | — / #2763e3 | blue |
| orng | #fd7d55 / #c43c00 | — | orange |
| osaka-jade | #92d2ca / #007d68 | — / #007863 | jade |
| oxocarbon | #4cb1f5 / #1361f7 | — | blue; pink and purple offered |
| **palenight** | #8aaff9 / #3664e7 | **#c792ea / #9740de** | Palenight's purple → `syntax-keyword` |
| poimandres | #6bdcc2 / #006ebb | — / #006ab6 | mint |
| **rosepine** | #91d0db / #247593 | **#ebbcba / #a35351** | the namesake rose (Dawn's #d7827e, deepened), not foam cyan. Iris, gold, foam and love are offered. → `syntax-primitive` |
| sakura | #f07ab5 / #ca0075 | — / #c70072 | pink |
| shadesofpurple | #c496f6 / #7049f0 | — / #6d45ec | purple; its yellow is offered |
| **solarized** | #99a1ee / #0074b8 | **#40a1e8 / #0070b5** | Solarized blue in both appearances (its dark accent was violet) → `syntax-primitive` |
| **synthwave84** | #3fdedb / #007d8e | **#ff7edb / #da0057** | neon pink → `syntax-keyword` |
| tokyonight | #83a6f1 / #005fcb | — / #005bc6 | blue |
| vercel | #63acf9 / #006ae6 | — | blue |
| vesper | #eab991 / #a15000 | — | peach |
| vscode | #5dacff / #005fb8 | — | blue |
| witchhazel | #ccb3f8 / #7520cc | — | lavender |
| zenburn | #8ed0d2 / #357a99 | — / #327897 | its blue |
