# Bonus hunt tracker

Status: **Tracker implementation complete and verified. The subsequent OBS source is implemented in Widgets, and its public HTTPS shell is reachable. Actual OBS session verification remains pending.**

Follow-up: [OBS bonus-hunt overlay](obs-bonus-hunt-overlay.md) records the independent Widgets page and Ghost's newly authorized cross-profile hunt management. Those changes supersede the historical owner-only hunt-mutation and deferred-OBS choices below.

Opening can now return to collection through **Back to collection**, keeping payouts, notes, pinned rates, and the current unopened bonus's identity. Add/reorder bonuses and press **Open bonuses** to resume. The overlay scrolls during collection, then locks to the highlighted opening entry; bonus badges are inline outlined pills.

Final payouts resume result scrolling. Finishing retains the board until **Hide widget** is explicitly selected in the workspace/history; **Show widget** can replay saved history without reopening it. New hunts show automatically. Game search receives focus on opening, and its fixed result/pagination space and top-anchored dialog prevent list-loading position shifts.

Updated: 2026-09-19. Inputs: the planning conversation, three reference screenshots, repository discovery, and public catalog research.

## First implementation (supersedes draft choices below)

The user requested an original visual design, useful integration with imported data, and the tracker before OBS. Implemented scope:

- A native Rosé Pine hunt journal, collection workbench, focused opening desk, personal history, and read-only administrator history access.
- UI refinement: compact shared-card toolbar and history table, inline new-hunt setup, and an explicit Resume action for an existing active hunt. The active hunt is returned separately from paginated history and is never included in another profile's read-only response. Oversized intro copy and decorative hunt gradients were removed after user feedback.
- Manual entry, notes, four badge modes, queue sorting/shuffle/Supers Last, explicit zero returns, finish, archive, and owner-only reopen. One active hunt per profile. Reopening preserves entries, results, rates, and saved forecast baselines; already-opened payouts can be corrected in the opening desk.
- Persisted JSON hunt aggregates with revision-checked atomic updates, rather than the draft's separate entry table. New tables are `bonus_hunts` and `hunt_game_catalog`, in generated migrations `0003_wealthy_kronos` and `0004_demonic_toad`.
- Hunt-list responses expose an explicit `canEdit` capability; no CSV import permission is reused for hunt ownership.
- Shared, explicitly refreshed public Rainbet sitemap index, retaining unclassified games. Selecting a title parses verified title/provider/artwork from its public page's structured hydration data and caches it. Read-only live adapter verification on 2026-09-19 returned 7,380 slots and resolved Le Bandit correctly.
- Owner-scoped imported-game suggestions plus native-currency imported-game context inside the tracker, with a link to full game analysis. Exact title/provider matching is visible; ordinary bet results do not become bonus forecast samples.
- Forecasts use completed hunts for the same owner/game/badge. Catalog identity uses the public game ID; imported/manual entries use an exact provider/title key. This allows manually recorded history to become useful without fuzzy game matching. An unset fallback stays unavailable, not a fabricated baseline.
- Per-hunt dated FX snapshots: original money retained, identical stake/payout factors, quote values pinned, missing rates reported. A failed optional fetch returns a saved bonus with a visible warning. The hunt date works without imported CSV coverage.
- OBS routes, tokens, assets, and hosting changes are deferred.

### Further user-requested refinements

- The user confirmed the original create/add/open flow works; the active scope became layout cleanup, manual drag order, deletion, and full catalog access.
- Four aligned primary figures; secondary statistics, forecasts, highlights, and rates are expandable. Imported game context opens on selection rather than taking permanent sidebar space. Hunt actions are grouped in a compact menu.
- Mouse/touch and keyboard drag handles use `@dnd-kit/react` / `@dnd-kit/helpers` 0.5.0. Opening order can change while collecting or opening; current bonus identity and recorded results are preserved. Supers Last is a stable grouping operation.
- `DELETE /api/hunts/:id` deletes the owner-scoped aggregate only after explicit UI confirmation and a matching revision. Imported data and the shared game catalog are preserved. Other users' hunts remain read-only for administrators.
- Catalog data loads automatically from Rainbet when the shared index is empty. Every result is reachable through 60-item pages, with All Rainbet slots the default and From imports explicitly separate. A live adapter check returned 7,380 slot URLs and verified Le Bandit, Gates of Olympus Super Scatter, and Miami Rise metadata.
- Hunt money and multiplier displays use two decimals. Amount entry accepts leading-decimal shorthand such as `.85`; exact stored money and forecast calculations are not rounded to display precision.

The reference screenshots informed workflow and calculations; the visual layout is original. The remaining sections preserve the earlier design discussion and future overlay considerations, not a claim that every proposed module exists.

Verification: `bun run check` passed lint, formatting, strict typechecking, and 55 tests. Browser checks cover inline mobile creation, active-hunt resume, zero payouts, mixed currencies, full-catalog paging, pointer/keyboard ordering, stable Supers Last, rounding, and confirmed/canceled permanent deletion. The management flow also passed against the running Vite frontend and a cold-cache Vite instance with an isolated in-memory API. Drag dependencies are explicitly prebundled so a first visit does not need dependency rediscovery midway through the React session. Database checks used synthetic data. Generated migrations apply on the next normal app startup.

## Summary

Add a profile-owned **Bonus Hunts** section with three connected screens: collect bonuses, add/edit a bonus, and open bonuses. Preserve finished hunts and provide a stable read-only OBS browser-source link for each user. Each bonus retains its native currency; the hunt reports in its selected currency.

The reference screenshots establish the workflow and visible statistics. The app should use its existing Rose Pine styling and shared controls.

## Confirmed requirements

- Collect triggered bonuses, then open them; manual entry.
- Game, provider, bet size, payout, multiplier, notes, and optional bonus badge.
- Search the Rainbet-wide slot list, retaining games whose bonus capability is unknown. Manual entry covers missing titles. Exhaustive, verified bonus classification is not established.
- Sort/filter the collection list, shuffle opening order, and put super bonuses last.
- Each user owns their hunts. Administrators also view other users' hunt history.
- Each user eventually receives a copyable OBS browser-source URL; deferred from the first implementation.
- Hunt currency and entry currency are independent: an ARS hunt can contain USD bonuses whose amounts convert automatically into ARS.
- **Start Cost is the full starting target.** Unspent balance does not reduce it.
- Summary, required averages, current averages, cumulative multipliers, highest win, highest/lowest multiplier, projected returns, and approximate extra bonuses to break even.
- Forecasts use the owner's completed bonus history, matched by game and badge, with an editable expected-multiplier fallback.

## Proposed defaults for review

- One active hunt per profile; a stable OBS link follows that hunt. The latest completed result remains visible until the next hunt starts.
- Administrators' cross-profile hunt access is read-only and limited to finished history. Editing and overlay-link management belong to the owner.
- Freeze a dated FX snapshot per hunt. Keep the hunt currency fixed once entries exist.
- Save the chosen opening order when **Start** is pressed. Table inspection afterward does not silently reorder the opening queue.
- Payout is entered in the bonus currency; multiplier is calculated from payout and stake.
- Finished hunts are read-only in the first implementation. Correction and abandoned-hunt workflows need the lifecycle decision below.
- The first overlay uses transparent styling, a compact bonus list, current/next bonus, progress, and headline totals. Poll every two seconds, with a visible disconnected/stale state.

## Context and integration points

| Existing module                                    | Reuse / constraint                                                                                                                                          |
| -------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/domain/ledger-profile.ts`                     | Ghost, Member A, Member B; use `LedgerProfile.ownerId()`. Member A retains `local-owner`. Viewing scope is not mutation scope.                                         |
| `src/domain/bet-money.ts`                          | Eighteen currencies, exact native money at 1/10,000, `LedgerDecimal` arithmetic.                                                                            |
| `src/domain/fx/fx-report.ts`                       | Quotes, provider provenance, date selection, and FX seams. Its historical-USD/latest-display valuation is different from the proposed fixed hunt valuation. |
| `src/adapters/fx/frankfurter-fx.ts`                | Existing BCRA/ECB reference-rate source.                                                                                                                    |
| `src/api/ledger-api.ts`                            | Authenticated Hono factory, injected dependencies, no-store responses, structured failures.                                                                 |
| `src/storage/local-ledger.ts` / `ledger-schema.ts` | Private Bun/SQLite handles, Drizzle schema and generated migrations. Opening the default DB immediately applies migrations.                                 |
| `src/client/app/rainbet-dashboard.tsx`             | Shared navigation and profile selector. Hunts must work with zero imported bets and independently of ledger report filters.                                 |
| `src/client/http/ledger-client.ts`                 | Shared response parsing and stale-request cancellation.                                                                                                     |
| `src/client/catalog/provider-picker.tsx`           | Existing searchable-picker interaction.                                                                                                                     |
| `specs/cloudflare-tunnel-setup.md`                 | Documented hosting protects the whole dashboard hostname with Access. A login-free overlay needs a distinct access surface.                                 |

Local access mode resolves visitors as the local Ghost administrator. Real per-user separation uses the authenticated identity mapping; selecting another profile is a viewing action, not signing in as that person. Add an explicit signed-in profile to the validated profile response rather than inferring ownership from the selected profile or CSV import permissions.

## Domain language and accounting invariants

- **Hunt:** one owner's collection/opening session, target, reporting currency, saved order, and results.
- **Bonus entry:** one collected bonus. The same game can occur multiple times, at different stakes, currencies, and badges.
- **Bet size:** the native stake used to calculate that bonus's payout multiplier. It is not the acquisition cost of collecting the bonus.
- **Start Cost:** the manually entered full recovery target in the hunt currency. Internally name it `startTargetUnits` to make the chosen meaning clear.
- **Tracker PnL:** bonus winnings minus Start Cost. For a 100,000 start, 20,000 left over, and 100,000 in bonus payouts, Tracker PnL is zero; wallet change would be +20,000.
- **Badge:** entry metadata, such as normal, super, five scatters, or a custom label. A badge never silently changes stake, currency, or multiplier.
- **Unopened:** no result has been recorded. It differs from an opened bonus paying zero.
- **Opening position:** the selected entry in the queue. It differs from the count of opened results.
- **Projected return:** an estimate using declared baseline multipliers. Preserve provenance and sample counts.

Hunt data lives in its own tables. Existing bet-import gaming PnL and RTP continue to describe imported completed bets. Hunt bonus averages are not gaming RTP.

## Scope boundaries

The selected workflow is manual, individual hunting. Automatic capture, CSV bonus detection, collaborative editing, and chat-driven slot requests require separate decisions. Reference-screen controls do not implicitly add those features.

## Alternatives considered

| Decision       | Options                                                                          | Recommendation and trade-off                                                                                                                                                                                                            |
| -------------- | -------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Game inventory | Imported games; public Rainbet index; third-party list; verified structured feed | Public-index seed plus verified metadata enrichment and manual fallback. Imported games cover only played titles; third-party lists do not establish Rainbet availability. A verified feed could replace the acquisition adapter later. |
| FX             | Currency-separated totals; live conversion; frozen per-hunt conversion           | Frozen native-to-hunt conversion: automatic mixed-currency totals and reproducible history. It uses reference rates rather than Rainbet settlement rates.                                                                               |
| Forecast       | One editable baseline; personal history plus fallback                            | History plus fallback, as selected. Requires game/badge identity and explicit unavailable states.                                                                                                                                       |
| OBS updates    | Short polling; SSE                                                               | Polling first. SSE reduces latency but adds connection/reconnect behavior.                                                                                                                                                              |
| OBS access     | Scoped paths on the dashboard host; separate overlay hostname/listener           | Separate overlay-only listener and hostname. Adds routing configuration but gives the public surface a small, explicit route set.                                                                                                       |

## Screens and interactions

### 1. Collection screen

- Header: hunt title/date, selected reporting currency, Start Cost, lifecycle status.
- Summary cards follow the reference: Bonuses, Start Cost, Winnings, Tracker PnL, Avg Req, Cur Avg, Total X, Req X, Cur Avg X.
- Forecast panel shows projected winnings and projected Tracker PnL, the approximate extra-bonus count, and baseline provenance.
- Search/filter existing entries separately from catalog search in **Add Bonus**.
- Table: artwork, game, provider, badge, native bet size, converted bet size where different, payout, multiplier, edit/remove/open actions.
- Bet-size/date ordering, shuffle, and **Supers Last** prepare the queue. Supers Last moves `super` entries to the end; a five-scatter/custom badge does not become `super` implicitly.
- Sort monetary values by their unrounded hunt-currency values. If required FX is missing, converted ordering is unavailable; existing order and native values remain usable.
- Filtering changes visible rows, not hunt totals or queue membership. Shuffle persists the resulting entry-ID order rather than rerandomizing on refresh.
- **Start** requires at least one entry and saves the complete selected queue, including filtered-out entries.

### 2. Add/edit bonus dialog

1. Search game/provider and select a catalog result with available artwork.
2. Enter native bet size; entry currency defaults to the hunt currency.
3. Show the converted stake and rate date when currencies differ.
4. Add an optional note and one badge: None, Super Bonus, 5 Scatter, or Custom.
5. Save and return to the list. Keyboard navigation and Enter/Escape follow existing dialog patterns.

Native stake must be positive and exactly representable. Duplicate games are allowed. Manual missing-game entries require a title/provider and use the forecast fallback until explicitly linked to a catalog game; avoid fuzzy identity matches.

### 3. Opening screen

- Header: Game `i / total`, Opened `count / total`, Remaining, Start Cost, Winnings, Tracker PnL, Run Avg, Req Avg, Cum. X, and remaining break-even amount.
- Focus card: game, badge, notes, native stake/currency, native payout input, derived multiplier, converted values, and next game.
- Previous/next navigation does not settle an entry. **Continue** validates and saves the payout, then advances to the next unopened entry.
- A blank payout remains unopened; entering `0` explicitly records a zero-return bonus.
- Preserve an unsaved draft on save failure. Reload/reconcile a revision conflict before retrying; avoid duplicate completion or losing another tab's changes.
- While opening, owners can correct a recorded payout. Stats and extrema recalculate from canonical results.
- Highlight highest converted payout and highest/lowest native multiplier using opened entries only. Ties remain ties with stable queue ordering.
- **Finish Hunt** requires every included entry to have an explicit result. It persists the final state for history and the overlay.

## Metric definitions

Proposed definitions below are explicit; the screenshots alone cannot establish every live-update formula.

Let `C` be Start Cost, `O` the opened entries, `U` the unopened entries, `s_i` the exact stake converted into the hunt currency, and `p_i` the converted payout. Let `x_i = native payout / native stake`, `W = sum(p_i for O)`, and `R = max(C - W, 0)`.

| Label                     | Definition                                                                                                                                |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| Bonuses                   | Number of included entries.                                                                                                               |
| Winnings                  | `W`; unopened entries contribute no recorded return.                                                                                      |
| Tracker PnL               | `W - C`.                                                                                                                                  |
| Break Even / Still needed | `R`, an amount in the hunt currency.                                                                                                      |
| Avg Req                   | `R / count(U)`: average money return required per remaining bonus.                                                                        |
| Cur Avg                   | `W / count(O)`: observed average money return per opened bonus.                                                                           |
| Req X / Req Avg           | `R / sum(s_i for U)`: the stake-weighted average multiplier needed from remaining bonuses.                                                |
| Total X / Cum. X          | `sum(x_i for O)`: descriptive sum of recorded bonus multipliers.                                                                          |
| Cur Avg X / Run Avg       | `sum(x_i for O) / count(O)`: arithmetic mean of recorded bonus multipliers. This is distinct from the stake-weighted required multiplier. |
| Highest Win               | Maximum converted payout among opened entries.                                                                                            |
| Highest / Lowest Multi    | Maximum / minimum `x_i` among opened entries, including an explicit zero return.                                                          |

Cur Avg X is descriptive; financial totals use actual converted amounts. Explain the difference between arithmetic bonus average and weighted break-even in the existing info-popover pattern.

When there are no opened results, current averages/extrema are unavailable rather than observed zero. Cumulative winnings/Total X may be zero. If there are no unopened entries, required averages are unavailable; the amount still needed remains visible. If the target is covered and entries remain, required averages are zero. Missing required FX makes the affected aggregate unavailable, with native entry data still visible.

### Screenshot checks

- Collection: `C = ARS 2,000,000`; three stakes of ARS 450. Avg Req = ARS 666,666.67; Req X = 1,481.48x.
- Opening: four stakes of ARS 450. Req Avg = 1,111.11x. Game position is 1/4 while opened count is 0/4.
- The shown projected ARS 170,124.77 cannot be derived from stake and target alone. Under the same average future-bonus-return assumption, it is consistent with about 33 additional bonuses. Its original baseline source is unknown.

## Forecast history and fallback

For each entry, persist its forecast baseline when it is added:

1. Look up this owner's prior **completed hunts**, matching catalog game ID and exact badge key. Normal, super, five-scatter, and custom variants have separate samples.
2. Calculate the arithmetic mean of those native payout/stake multipliers. Include genuine zero payouts. Currency conversion is unnecessary for a dimensionless sample multiplier.
3. Record source, mean, sample count, and cutoff time. An available history sample is descriptive regardless of count; show the count rather than inventing a confidence claim.
4. With no matching history, use the hunt's explicitly entered expected multiplier. Do not silently invent a default such as 100x. If none is set, mark the forecast unavailable and offer the input.
5. Manual unlinked entries use the fallback. Other users' history and ordinary imported spins do not enter the model.

Let `e_i` be each saved expected multiplier:

```text
Projected winnings = W + sum(s_i * e_i for unopened entries)
Projected Tracker PnL = Projected winnings - C
Expected future bonus return = mean(s_i * e_i for all collected entries)
Approx. additional bonuses = ceil(
  max(C - Projected winnings, 0) / Expected future bonus return
)
```

The extra-bonus estimate assumes future bonuses resemble the current game/badge/stake mix and the Start Cost target stays fixed. Label it accordingly. With no entries, incomplete baselines/rates, or a zero expected future return while below target, the count is unavailable. If projected winnings cover the target, it is zero.

Editing the active hunt's fallback updates fallback-sourced estimates and unresolved entries without matching history. Editing an unopened entry's game or badge resolves a new baseline for that identity; changing stake/currency changes the valued amount without changing a matching historical multiplier. Completed hunts retain their saved baselines; later history additions do not retroactively improve their forecasts. Current actual payouts replace estimates for opened entries without treating the active hunt as its own historical training sample.

## Mixed-currency valuation

- Preserve native stake and payout as exact `MoneyUnits`; calculations use `LedgerDecimal`.
- Use the same conversion factor for an entry's stake and payout. Same-currency conversion is exactly identity.
- Pin an `asOf` calendar date to the hunt. For each required currency, select its designated provider's latest quote on/before that date, no more than seven days old, following the existing historical-source tolerance.
- Quotes are currency units per USD: `native / sourcePerUsd * targetPerUsd`. USD uses identity for its leg.
- Copy effective dates, providers, quote values, and retrieval times into the hunt's immutable snapshot; do not retain only mutable cache keys.
- Resolve available quotes at hunt creation/when needed. Already pinned quotes are not replaced by later refreshes. While active, missing legs may be filled for the same `asOf` date. Finalized snapshots follow the chosen finished-hunt correction policy; a generic cache refresh never changes them.
- Hunt FX loading uses the hunt date independently of imported CSV coverage. A failed rate request must not lose a manually collected bonus; preserve native entry data and mark affected combined metrics unavailable.
- Convert and sum before output rounding. Do not sum two-decimal display values. Unsupported native precision rejects rather than silently rounding.
- Surface reference-rate provenance in the private tracker and a concise estimate indicator in the overlay when conversion is used.

Illustrative check, not a real quote: ARS 1,000/USD means a USD 0.20 stake and USD 30 payout become ARS 200 and ARS 30,000, with the same 150x multiplier.

## Proposed domain contracts

These are contract sketches. Implement boundary schemas with the project's Zod conventions; derive domain types from parsed schemas and attach operations to their primary modules. IDs, timestamps, decimal text, badge labels, and array bounds require validation.

```ts
type BonusBadge =
  | { readonly kind: "none" }
  | { readonly kind: "super" }
  | { readonly kind: "five-scatter" }
  | { readonly kind: "custom"; readonly label: string };

type BonusGame =
  | {
      readonly kind: "catalog";
      readonly gameId: string;
      readonly title: string;
      readonly provider: string | null;
      readonly imageUrl: string | null;
    }
  | { readonly kind: "manual"; readonly title: string; readonly provider: string };

type BonusResult =
  | { readonly kind: "unopened" }
  | { readonly kind: "opened"; readonly payoutUnits: MoneyUnits; readonly recordedAt: string };

type BonusForecast =
  | {
      readonly kind: "history";
      readonly expectedX: string;
      readonly sampleCount: number;
      readonly asOf: string;
    }
  | { readonly kind: "fallback"; readonly expectedX: string }
  | { readonly kind: "unavailable"; readonly reason: "fallback_not_set" };

type BonusEntry = {
  readonly id: string;
  readonly game: BonusGame;
  readonly currency: Currency;
  readonly stakeUnits: MoneyUnits;
  readonly badge: BonusBadge;
  readonly note: string;
  readonly collectedAt: string;
  readonly result: BonusResult;
  readonly forecast: BonusForecast;
};

type BonusHuntPhase =
  | { readonly kind: "collecting" }
  | { readonly kind: "opening"; readonly startedAt: string; readonly currentEntryId: string }
  | { readonly kind: "completed"; readonly startedAt: string; readonly completedAt: string };

type BonusHunt = {
  readonly id: string;
  readonly profileId: LedgerProfileId;
  readonly title: string;
  readonly createdAt: string;
  readonly currency: Currency;
  readonly startTargetUnits: MoneyUnits;
  readonly fallbackExpectedX: string | null;
  readonly revision: number;
  readonly phase: BonusHuntPhase;
  readonly entries: readonly BonusEntry[];
  readonly entryOrder: readonly string[];
  readonly fx: { readonly asOf: string; readonly quotes: readonly FxQuote[] };
};

interface BonusHuntStore {
  create(ownerId: string, hunt: BonusHunt): Promise<LedgerResult<BonusHunt>>;
  read(ownerId: string, huntId: string): Promise<LedgerResult<BonusHunt>>;
  save(
    ownerId: string,
    expectedRevision: number,
    next: BonusHunt,
  ): Promise<LedgerResult<BonusHunt>>;
}
```

The store also needs bounded, date-sorted history listing, current/latest-completed selection, and game/badge-scoped completed forecast samples. Define their input/output schemas alongside the capability before implementation. The sketches intentionally do not choose the unresolved cancellation/correction lifecycle.

Domain operations: `create`, `addBonus`, `editUnopenedBonus`, `removeUnopenedBonus`, `setOpeningOrder`, `startOpening`, `selectOpeningEntry`, `recordPayout`, `setForecastFallback`, and `finish`. Validate that order is a permutation of entry IDs, current entry belongs to the hunt, stake is positive, and completion has all results.

Retain `LedgerResult`. Add hunt-specific not-found/conflict codes to the shared failure schema and exhaustive HTTP mapping; use existing invalid-input, access-denied, storage, and FX failures where their meanings fit. A conflict must tell the user their unsaved input remains in the form and that the current hunt must be reloaded before retrying.

## Seams, persistence, and boundaries

### Service and storage

The hunt service coordinates actor ownership, lifecycle operations, forecast lookup, FX snapshots, and revision-checked persistence. Dependencies are explicit: hunt store, catalog store, FX source/cache, clock, and ID generation. Domain calculations have no database or HTTP dependencies.

Proposed tables:

| Table                | Responsibility                                                                                                       |
| -------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `bonus_hunts`        | Owner + hunt ID, phase, timestamps, revision, validated hunt settings/snapshot payload.                              |
| `bonus_hunt_entries` | Owner + hunt + entry ID, order position, queryable catalog game/badge key, validated native/result/forecast payload. |
| `game_catalog`       | Local stable ID, Rainbet URL/slug, verified metadata, capability evidence, observation timestamps.                   |
| `hunt_overlay_links` | Owner, link identifier, token digest, active/revoked state.                                                          |

Use owner-scoped composite keys and indexes for history and forecast lookup. Persist linked hunt/entry/order changes atomically with a revision check; one active hunt is enforced within the storage transaction/constraint. Parse stored payloads before use. Copy game title/provider into the entry so catalog changes do not rewrite history.

Perform network work outside database transactions; check the expected revision again when committing. A stale revision fails rather than silently overwriting. Do not automatically replay mutations on ambiguous transport failures: reload the canonical state first. Read polling can retry independently.

### API sketch

| Entrypoint                       | Contract                                                                                                                    |
| -------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `GET /api/hunts?profile=...`     | Own active/history; administrators may request another profile's completed history. Bounded server-side history pagination. |
| `POST /api/hunts`                | Parsed title, currency, target, and forecast fallback; owner comes from the authenticated actor.                            |
| `GET /api/hunts/:id?profile=...` | Parsed hunt DTO and report, subject to phase-aware visibility.                                                              |
| `POST /api/hunts/:id/commands`   | Discriminated command + expected revision; owner-only mutation.                                                             |
| `GET /api/game-catalog?...`      | Authenticated, bounded title/provider search and explicit unknown metadata.                                                 |
| `POST /api/hunt-overlay-link`    | Owner-only issue/rotate; return the full URL once.                                                                          |
| `DELETE /api/hunt-overlay-link`  | Owner-only revoke.                                                                                                          |
| Overlay origin `GET /state`      | Bearer capability authorizes a single owner's overlay projection. No profile/hunt override from the caller.                 |

Parse request bodies, params, external catalog/FX responses, persisted payloads, and client responses. Project explicit DTOs. Owner/admin permissions are enforced server-side on every read and mutation; disabling a button is not authorization.

### Catalog acquisition

The research found a public sitemap with 7,380 slot URLs on 2026-09-19. Treat it as an inventory seed, not proof of account/region availability or immutable game IDs. Game pages can provide verified title/provider/artwork. Slug splitting is not a reliable provider parser.

Use an explicit bounded catalog-refresh operation, locally cached search, metadata provenance, and visible last-refresh state. Publish a successful refresh atomically; a failed refresh retains the last successful catalog. Record titles absent from a new index without deleting historical identities or asserting that they are unplayable.

Capability should be evidenced yes/no/unknown for a bonus feature and separately for bonus buy. Missing metadata is unknown. The confirmed broad-search workflow continues to expose those games. Arbitrary user-entered URLs must not become server fetch targets; the acquisition adapter uses the selected Rainbet sources.

### OBS projection and hosting

Use a dedicated overlay app/listener with only compiled overlay assets and its read endpoint. Connect a separate hostname to that listener. The existing authenticated application continues resolving signed-in actors; overlay requests use their own capability and never receive a local administrator actor.

Suggested URL shape: `https://<overlay-host>/hunt#<link-secret>`. The client sends the secret in the state request's authorization header. Store only a high-entropy token digest; never log the secret. Anyone possessing the URL can view the configured overlay, so issue/rotate/revoke actions live in the owner's authenticated screen. Show the issued URL once and offer rotation if it was lost rather than pretending a digest can recreate it.

The overlay DTO explicitly contains only display title, hunt currency/phase, ordered display entries, current/next entry, badge/artwork, and chosen summary stats. Private notes, actor identity, ledger/wallet records, forecast samples, and overlay-link management stay outside this DTO. Empty, revoked, stale, and finished displays are explicit states.

The host computer and app must remain available for the source to update. Polling cancels on unmount/reload, avoids overlapping requests, and retains last known data with a stale indicator during transient failures. Token failure clears displayed data rather than continuing to show it as live.

Before publishing, inspect actual Access hostname/wildcard coverage and tunnel routes. The local setup document is not evidence of the live account's current policy. Confirm the new host reaches only the overlay listener, normal dashboard requests require Access, and protected APIs reject overlay credentials. Selecting the hostname and publishing it require a separate user decision.

## Call stacks and data flow

```text
Collect a bonus
  Dialog text + selected game + native currency/badge
  -> validated command request
  -> authenticated actor -> owner authorization
  -> parsed current hunt + catalog identity
  -> own completed history lookup -> saved forecast baseline
  -> FX snapshot preparation (network outside transaction)
  -> BonusHunt.addBonus -> revision-checked SQLite transaction
  -> explicit hunt/report DTO -> client schema -> refreshed list

Record payout
  Native payout text + entry ID + expected revision
  -> input parser -> owner authorization -> parsed hunt
  -> BonusHunt.recordPayout -> atomic save + advance cursor
  -> BonusHuntReport / BonusHuntForecast projections
  -> response validation -> opening screen
  Failure -> preserve input; show parse, access, storage, or revision error

Overlay
  Browser-source URL fragment -> Authorization header
  -> token digest lookup -> fixed owner
  -> current/latest-completed hunt -> parsed domain state
  -> overlay-only DTO -> no-store response -> schema-checked render

Catalog refresh
  Explicit refresh -> bounded public source fetch -> source parser
  -> normalized IDs/verified metadata with provenance
  -> atomic catalog update -> cached, authenticated search
  Failure -> last successful catalog remains searchable
```

Cancellation propagates through catalog/FX fetches. An aborted browser request does not prove a SQLite write failed; reconcile from the read endpoint. Profile/hunt changes cancel stale reads and discard unsaved form state only through the intended navigation interaction.

## Files to add or change

Proposed module names; split by the domain capability rather than introducing generic helpers.

| Area                               | Files                                                                                                                                                                      |
| ---------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Hunt model, calculations, workflow | Add `src/domain/hunts/bonus-hunt.ts`, `bonus-hunt-report.ts`, `bonus-hunt-forecast.ts`, `bonus-hunt-store.ts`, `bonus-hunt-service.ts`.                                    |
| Catalog                            | Add `src/domain/catalog/game-catalog.ts`, `src/adapters/catalog/rainbet-game-catalog.ts`, `src/storage/catalog/local-game-catalog.ts`, and an explicit refresh entrypoint. |
| Storage                            | Add `src/storage/hunts/local-bonus-hunts.ts`; extend `ledger-schema.ts` / local composition; generate migrations when implementation begins.                               |
| Authenticated API                  | Add `src/api/hunts/bonus-hunt-api.ts`; mount from `ledger-api.ts`; extend profile DTO and failure mapping.                                                                 |
| UI                                 | Add `src/client/hunts/bonus-hunts.tsx`, `bonus-hunt-editor.tsx`, `bonus-hunt-opening.tsx`, `bonus-game-picker.tsx`; extend dashboard navigation and CSS.                   |
| Overlay                            | Add `src/domain/overlays/hunt-overlay.ts`, `src/api/overlays/hunt-overlay-api.ts`, `src/client/hunt-overlay.tsx`, and dedicated server/build wiring.                       |
| Runtime / docs                     | Update local server/settings, build/dev scripts as needed for the overlay entrypoint, `.env.example`, and hosting setup once topology is approved.                         |

The dedicated listener must not inherit the dashboard's SPA fallback or development file-serving surface. No deployed policy or database migration is part of this design draft.

## Vertical implementation and RGR verification plan

Use `bun:test`, in-memory SQLite, real Hono requests, injected actors/clock/FX/catalog sources, and browser smoke through built assets. Add one failing observable behavior, implement it, then expand the slice; avoid module mocks.

| Slice | Deliverable                                                                                                           | Effort / dependency | Key checks                                                                                                                                                                                 |
| ----- | --------------------------------------------------------------------------------------------------------------------- | ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 1     | Owner can create, manually collect, open, and finish a single-currency hunt; saved history works without CSV imports. | L / none            | Member A storage ownership; Member B/Ghost own creation; cross-owner writes denied; admin completed-history reads; unopened vs zero; reload preserves order/results.                              |
| 2     | Catalog picker, badges/notes, queue preparation, and opening UI.                                                      | L / 1               | Missing/unclassified game remains selectable; duplicate games; sort/filter membership; shuffle persists; Supers Last; cursor vs opened count; catalog refresh failure preserves inventory. |
| 3     | Native-currency entry and frozen conversion, prepared in the model from slice 1.                                      | M-L / 1             | USD-to-ARS literal example; identity conversion; missing rates preserve entries; quote refresh cannot alter pinned values; converted sorting/extrema; precision rejection.                 |
| 4     | Personal history forecasts, fallback, summary cards, and pace analysis.                                               | M-L / 1, 2, 3       | Exact game/badge and owner isolation; zero-result samples; unavailable baseline; saved provenance; formula examples; no active-hunt self-training; final history remains reproducible.     |
| 5     | Stable owner OBS link, overlay rendering, and scoped hosting integration.                                             | L / 1, 2, 3, 4      | Login-free read; token isolation/rotation/revocation; allowlisted DTO; no writable/protected API through overlay origin; stale/disconnected UI; next hunt follows same link.               |

Overall effort: **XL**, a cross-cutting feature. Catalog metadata acquisition and live overlay routing are the main uncertainties.

Independent arithmetic fixtures:

- Screenshot values above are literal regression expectations, not values computed by the implementation under test.
- Mixed stakes: C=1000; opened stake 1 pays 100, opened stake 2 pays 400; unopened stake 2. W=500, Tracker PnL=-500, Cur Avg=250, Total X=300x, Cur Avg X=150x, Req X=250x. This catches accidental substitution of descriptive averages for financial totals.
- Forecast: C=1000; one unopened stake 1 with history 100x, one unopened stake 2 with fallback 150x. Projected winnings=400; expected future bonus return=200; approximately 3 more. After the first pays 50, projected winnings=350 and approximately 4 more under the saved future-mix assumption.

Meaningful failure tests include invalid order permutations, stale concurrent writes, malformed stored/catalog/API payloads, inaccessible owners, FX unavailability, and opening an entry with a blank rather than explicit-zero payout. Migration preservation tests use synthetic legacy data, never the personal default database.

Run the smallest relevant tests per slice; then `bun run check`, `bun run build`, and `CHROMIUM_PATH=/usr/bin/chromium bun run test:browser` for the completed feature. Check this document separately with `bunx --bun oxfmt --check specs/bonus-hunt-tracker.md`.

## Risks and open decisions

| Item                                                                | Treatment / owner                                                                                                                              |
| ------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| Catalog breadth vs verified availability                            | Keep provenance/unknowns and manual entry. Developer validates refresh/enrichment before relying on a complete catalog claim.                  |
| Forecast sample bias and sparse history                             | Show source/count; use explicit fallback. Estimates describe past observations and assumptions.                                                |
| FX unavailable or revised upstream                                  | Save native values and copied quote legs; missing conversions remain explicit.                                                                 |
| Public overlay isolation                                            | Dedicated app/listener and narrow projection; developer verifies routing before publication. User selects hostname and authorizes deployment.  |
| One active hunt, fixed reporting currency, and final-result display | Proposed UX defaults; user review.                                                                                                             |
| Finished corrections, abandoned hunts, and discarding an empty hunt | User lifecycle decision before implementation. Define explicit transitions and history eligibility; do not improvise deletion/reopening rules. |
| Overlay dimensions and visible detail                               | User review of a compact preview; core read-only link contract is settled.                                                                     |
| Exact statistics while results arrive                               | Proposed formulas above need user review; reference screenshots confirm only the pre-opening examples.                                         |

## Sources

- User-provided collection, add-bonus, and opening screenshots, plus the decisions recorded in this conversation.
- [Rainbet public game sitemap](https://rainbet.com/sitemap/games.xml), [robots.txt](https://rainbet.com/robots.txt), and [public game-page example](https://rainbet.com/casino/slots/hacksaw-le-bandit), researched 2026-09-19. The sitemap is a URL index, not a verified bonus-capability feed.
- [Rainbet help: Slots](https://help.rainbet.com/en/articles/15268603-slots).
- [Cloudflare self-hosted public applications](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/self-hosted-public-app/) and [application path coverage](https://developers.cloudflare.com/cloudflare-one/access-controls/policies/app-paths/), retrieved 2026-09-19. Context7 retrieval was quota-limited; these are direct official documentation sources.
