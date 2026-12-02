# Ledger and dashboard design direction

The owner's reference is opencode's web console (Activity overview and the My usage detail page). ghost takes its structure and feel, styled with ghost's own tokens (`apps/desktop/src/ui/style.rs`), each theme's signature accent, and the semantic tokens planned in `ghost-ui` (`profit`, `loss`, `warning`, `highlight`). This applies to the Rainbet Ledger first, then the streamer dashboard.

## What the reference does

### Overview page
- **Hero metric:** one large number with a short label and its change against the previous period ("−87% vs. last period"). A "Details ›" button sits at the section's top right.
- **Main chart (line):**
  - a thin line with a soft area fill under it;
  - y gridlines that are sparse, faint and labelled on the left;
  - an x axis drawn as a band under the chart, with the hovered date in bold;
  - on hover, a vertical crosshair and a small raised tooltip card: the date, a colour tick with the series name and value, then secondary rows (daily change, count);
  - point markers only where the value changes or under the pointer;
  - a forecast continues the line in a second colour, with the area hatched and the end value labelled;
  - below the chart: an insight line on the left ("X is 60% of spend") and a legend on the right, colour ticks and names.
- **Side column:**
  - "Logs": a mini bar strip of the last N events, with failures marked in the loss colour; then rows of a status chip, name · source, and relative time.
  - "Audit": a timeline of dots joined by a thin vertical line; each entry has a title, actor (avatar + name) and date; the newest dot uses the accent.
- **Card row (three cards):** each has a title, a one-line subtitle and a chevron to its detail page. Bodies are:
  - a big value with a small delta;
  - a mini bar chart with the current bar highlighted;
  - hairline-separated key/value rows;
  - a recessed footer well holding a note or link ("No spend limits · Add limit").

### Detail page
- **Header:** breadcrumbs ("Activity › My usage"), a title and a one-line description. On the right, a range picker ("Last 30 days") and a granularity picker ("Daily").
- **Balance card:** a big value and its label, with a footer row for a rule and an "Edit" link.
- **Stat tiles:** three in a row, each a small label with a large value.
- **Bar chart:**
  - a segmented toggle switches the metric (Cost / Tokens);
  - dashed faint gridlines;
  - neutral bars, so colour is saved for meaning;
  - dates as x labels.
- **Breakdown table:**
  - a section title with a count chip ("13 models") and a description;
  - a sortable header ("↓ Cost") and an icon per row;
  - right-aligned tabular numbers, "-" for none and "<$0.01" for tiny values.
- **Top navigation:** text tabs with an underline on the active one.

### Feel
- **Flat surfaces:** content sits on one raised panel with hairline borders and quiet greys.
- **Restrained colour:** colour appears only where it means something: the series, failures, the forecast and the accent.
- **Hierarchy through type:** large figures, small muted labels and tabular numbers carry it.

## ghost's spin
- **Our tokens throughout:** radii, type scale, section labels with the accent tick, accent-tinted selection, and the Rosé Pine default.
- **Colours from the theme:** profit and loss come from each theme's success and error colours, the forecast and highlight from its warning colour, and the main series from the theme's accent. Nothing is hard-coded, so all 47 themes work, in light and dark.
- **Motion:** the chart animates between ranges with the same springs as the sidebar; the hover tooltip follows the pointer smoothly.
- **Built once, used everywhere:** the charts (line with forecast and crosshair, bar with toggle, mini bar strip, sparkline) are shared components in `ghost-ui`, used by the ledger, the streamer dashboard and stream stats.

## Mapping to the Rainbet Ledger (proposal, for the owner to refine)

| Reference | Ledger |
| --- | --- |
| Workspace usage hero | Net result for the period (profit/loss colour) with change vs. the last period |
| Usage line + forecast | Cumulative net result over the period; optional trend projection |
| Logs strip and rows | Recent imports and data refreshes: wallet CSVs, game catalog and prices, with failures marked |
| Audit timeline | Changes: imports, manual overrides, catalog updates, who made them |
| My usage card | This session or stream: wagered, won, net, observed RTP |
| Leaderboard card | Crew comparison (owner, Member A, Member B), each on their own account |
| Billing card | Wallet balances per currency, with a footer for limits or notes |
| Detail: range and granularity | Same pickers: last stream, 7 days, 30 days, custom; per bet, hour, day |
| Detail: stat tiles | Wagered, Won, Net, Observed RTP |
| Detail: bar chart with toggle | Daily net (or wagered), toggle Net / Wagered / Bets |
| Detail: breakdown table | Per game: icon, bets, wagered, won, net, observed RTP vs. published RTP, sortable |

### Owner decisions (2026-11-29)

- **Overview hero:** net result and observed RTP side by side, each with its change vs. the last period. Observed RTP is compared with the games' published RTP.
- **Projection:** none. The main chart shows real data only.
- **Currencies:** everything converts to one display currency chosen in Settings; per-currency detail shows on hover and in the breakdown table.
- **Crew leaderboard:** only for members invited through the streaming tools (host pairing) and granted access to it. Without that grant there is no leaderboard and nothing is shared; a solo install shows its own figures only.
