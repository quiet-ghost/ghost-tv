# Rainbet Ledger performance audit

Date: September 20, 2026.

## Summary

The highest-value improvements are removing an unnecessary history sort, reusing report data, reducing search requests, and improving static asset delivery. These bottlenecks are measurable at the current dataset size.

Recommended order:

1. Fix history ordering so SQLite can use the existing date index.
2. Cache workspace/report resources and debounce network-backed searches.
3. Compress production assets and cache content-hashed files.
4. Remove startup request waterfalls and unnecessary report work.
5. Reuse daily report buckets and timeline prefix calculations.
6. Optimize import lookups and isolate long synchronous work as history grows.

The improvements are implemented. The original findings below record the pre-change baseline; their line ranges refer to the audited source. Current measurements and complexity notes follow in [Implementation results](#implementation-results).

## Measurement scope

- Runtime: Bun 1.4.2, bundled SQLite 3.53.2, production Vite build.
- A local read-only database was measured. Personal row counts, profile sizes, and file sizes are omitted.
- Database measurements used a read-only connection. No migrations or imports were run against personal history. Timings below are warm medians of 15 runs, except import preview, which used five runs.
- Browser measurements used sandboxed Helium through Playwright, an isolated in-memory SQLite ledger with 209,570 synthetic bets, stubbed FX, a seeded catalog, and a 1440 × 1000 viewport.
- Browser cold loads used fresh browser contexts. The simulated remote connection used 10 Mbps bandwidth and 50 ms configured latency, with no CPU throttling. This measures direct-origin delivery, not the live Cloudflare route or mobile hardware.
- Compression was an isolated static-asset experiment. Its timings are single-run lab observations, not guaranteed production savings.

### Database and calculation baseline

| Operation                                                                   |    Median |
| --------------------------------------------------------------------------- | --------: |
| Current first-page history SELECT                                           |  85.44 ms |
| Same SELECT without redundant NULL ordering                                 |   0.09 ms |
| Separate history count                                                      |   3.39 ms |
| Report SQL aggregation                                                      | 100.42 ms |
| Validate 1,297 report buckets                                               |   4.62 ms |
| Prepare historical FX factors                                               |   1.05 ms |
| FX preparation plus report calculation                                      |  25.38 ms |
| Report SQL, validation, and calculation                                     | 131.08 ms |
| Imported-game suggestions, searched                                         |  18.88 ms |
| Catalog search alone                                                        |   7.02 ms |
| Catalog search plus imported suggestions                                    |  26.59 ms |
| Read and validate largest game history                                      |  40.64 ms |
| Calculate largest game timeline, all bets                                   | 132.31 ms |
| Read, validate, and calculate that timeline                                 | 186.50 ms |
| Calculate last 100 checkpoints from already loaded history                  |  25.19 ms |
| Wallet report calculation from loaded data                                  |  27.69 ms |
| Preview one unchanged bet, including existing-history read/validation/merge | 339.65 ms |

These are component measurements, not complete HTTP round-trip times. For example, the faster history SELECT still requires its count query and response processing.

### Browser baseline

| Metric                                     | Local cold load | Simulated remote cold load | Remote with gzip experiment |
| ------------------------------------------ | --------------: | -------------------------: | --------------------------: |
| First contentful paint                     |          136 ms |                     716 ms |                      376 ms |
| Observed largest contentful paint          |          416 ms |                   1,072 ms |                      740 ms |
| Dashboard chart and game table ready       |          742 ms |                   1,709 ms |                    1,089 ms |
| Initial JS/CSS body bytes                  |       1,030,332 |                  1,030,332 |                     310,065 |
| Observed layout-shift sum before readiness |         0.00059 |                    0.00059 |                     0.00059 |

The observed LCP and layout stability are good against [Web Vitals thresholds](https://web.dev/articles/vitals). LCP does not capture waiting for every chart/table to finish. INP and field 75th-percentile metrics were not measured.

Other observed interactions:

- Revisiting Overview from Account took about 181 ms and fetched the same report again.
- Opening the synthetic 9,720-bet game took about 655 ms until its chart appeared; its history, summary, and timeline were separate requests.
- Typing eight catalog-search characters at 70 ms intervals produced eight catalog requests, totaling about 204 ms of server-handler work.
- Typing eight history-search characters produced seven report requests plus seven search-history requests, in addition to the initial history request. The handlers consumed about 1.29 seconds of work in total. This is aggregate handler time, not a single request's latency.

## 1. Fix history ordering — high impact, small change

Source: `src/storage/local-ledger.ts:159–197`.

Every history sort starts with `sortColumn IS NULL`. For the default date sort, the column is declared `NOT NULL`. That expression prevents SQLite from streaming rows in date-index order and causes a full temporary sort of the matching history.

Read-only experiment on the largest profile:

```sql
-- Current default ordering: 85.44 ms, full temporary ORDER BY B-tree.
SELECT * FROM bets
WHERE owner_id = ?
ORDER BY created_at IS NULL ASC, created_at DESC, created_at DESC, id DESC
LIMIT 50;

-- Candidate ordering: 0.09 ms, date index plus sorting within timestamp ties.
SELECT * FROM bets
WHERE owner_id = ?
ORDER BY created_at DESC, id DESC
LIMIT 50;
```

The returned rows and order were identical in the experiment. Apply NULL-last ordering only to genuinely nullable expressions: completed-only multiplier and PnL. Retain deterministic ID tie-breaking and sorting before pagination.

Deeper pages still pay OFFSET costs. A separate Python/SQLite cross-check measured the 50,000-row offset at about 158 ms currently versus 24 ms with the candidate ordering. Consider an ID tiebreaker in the relevant compound indexes and cursor pagination after the first fix, if deep pagination remains important.

Verification: ascending/descending dates, same-second ties, all statuses, nullable sorts, and stable page boundaries.

## 2. Cache resources and reuse report calculations — high impact

Sources:

- `src/client/http/ledger-client.ts:55–99`
- `src/client/app/rainbet-dashboard.tsx:123–150`
- `src/storage/local-ledger.ts:125–156,225–293`
- `src/domain/ledger/profile-report.ts:45–98`

The resource hook stores only its last response. It fetches again when a view remounts or its request path changes back, and it has no shared response cache or in-flight deduplication. The server also rebuilds identical reports.

Recommended first step:

- Add a bounded client resource cache keyed by authenticated scope, profile, normalized parameters, and data revision. Reuse ready data on return navigation and deduplicate concurrent identical reads.
- Keep already displayed same-profile results visible during refresh, with an explicit updating state. A profile switch must immediately select only that profile's cached state.
- Cache server workspace metadata and report results with explicit invalidation after relevant imports and FX updates. Resolve authorization before cache lookup.
- Track bet, wallet/settings, and FX revisions separately so unrelated changes do not flush every resource. Refresh must invalidate the appropriate cached data.

For fast new filter combinations, reuse the daily game/currency/status buckets: the measured profile had far fewer buckets than bets. The raw SQL aggregation costs about 100 ms of the 131 ms report path. Filtering/revaluing cached buckets avoids that repeated scan. A bounded in-process cache is a smaller first step than persistent rollup tables.

Workspace also repeatedly scans unchanged history. Its combined `min(created_at), max(created_at)` query took about 9.8 ms in the Python cross-check; two indexed endpoint lookups took about 0.004 ms. Cache workspace metadata and simplify this query. Consider a covering owner/status index only after checking the remaining workspace cost.

Cache invalidation must follow committed changes. Any later persistent rollup needs to update both old and new buckets when a revision changes a bet's date, game, provider, currency, or status.

## 3. Reduce search work — high impact while typing

Sources:

- `src/client/reports/report-filters.tsx:56–63`
- `src/client/hunts/bonus-game-picker.tsx:50–59`
- `src/storage/local-ledger.ts:26–40`
- `src/api/hunts/bonus-hunt-api.ts:225–252`
- `src/storage/hunts/local-bonus-hunts.ts:58–79`
- `src/storage/catalog/local-game-catalog.ts:25–77`

Report search updates the request on each input change. The bonus picker uses `useDeferredValue`, but the observed eight-request sequence confirms that it does not debounce network requests. History search can run both a report aggregation and history count/sort for each query update.

Recommended changes:

- Keep the input immediate; debounce only the committed network query, initially around 100–150 ms. Normalize whitespace and case in cache keys where semantics permit, so equivalent searches reuse results.
- Preserve cancellation and stale-response protection. Aborting a browser fetch does not stop a synchronous SQLite query already running on the server.
- Search a small owner-scoped distinct-game index for imported suggestions, rather than grouping the full bets table each time.
- Fetch only the selected source in the bonus picker. The current endpoint searches both the public catalog and imported bets even when only one source is displayed. Imported suggestions account for roughly 19 ms of the measured 27 ms combined search.
- Cache catalog size/refreshed-at metadata rather than scanning for it with every search.

The `instr(lower(...))` predicates cannot become substring indexes merely by adding normal title/provider B-tree indexes. At 7,380 catalog entries, the catalog alone is about 7 ms; optimize redundant imported-history work first. A normalized search index or FTS5 trigram search is a later option if catalog scale justifies it. Preserve substring behavior and short-query matching when changing search strategy.

## 4. Improve static delivery and remove loading waterfalls — high impact remotely

Sources:

- `src/server/local-server.ts:27–28`
- `src/client/app/rainbet-dashboard.tsx:41–55,102–150,536–605`
- `vite.config.ts`

The direct production origin returned the 384,645-byte main JS file without `Content-Encoding`, `Cache-Control`, `ETag`, or `Last-Modified`, even when gzip/Brotli were accepted. Hashed assets currently have no explicit long-lived caching policy.

The Overview cold load fetches about 1.03 MB of JS/CSS. Initial main/shared JS alone is about 555 KB; chart and table chunks arrive later. The isolated gzip experiment reduced these assets by about 70% and dashboard-ready time by about 620 ms on the simulated remote connection.

Recommended changes:

- Generate precompressed static assets and serve negotiated gzip/Brotli. The installed Hono static middleware supports precompressed variants.
- Send long-lived immutable caching for content-hashed `/assets/*` files. Keep the HTML entry revalidated so deployments discover new hashes.
- Keep personalized API caching separate from public static caching. The API currently sends `no-store`; a private in-memory data cache can improve navigation independently.
- Fetch workspace and report concurrently once the authorized profile is known, instead of waiting for workspace to confirm data first.
- Start loading the current view's chart/table modules while its data is loading. In the remote baseline, these imports did not begin until about 1,056 ms, after the report response.
- Prefetch likely navigation targets on intent where useful. Less-used eagerly imported views, such as Account, are candidates for additional splitting, but measure the resulting chunk graph before changing it.

Cloudflare may already compress responses on its public route. Verify authenticated edge headers before attributing the direct-origin compression savings to that route.

## 5. Reuse timeline prefixes and avoid oversized reports — medium/high impact

Sources:

- `src/domain/ledger/game-timeline.ts:108–240`
- `src/client/app/rainbet-dashboard.tsx:536–605`
- `src/client/reports/game-timeline-chart.tsx:134–139`
- `src/domain/ledger/profile-report.ts:63–98`
- `src/client/imports/import-center.tsx:62–66,322–323`
- `src/api/wallet/wallet-api.ts:29–43`

Each timeline zoom/display-currency request reloads and validates all selected game bets, prepares valuation, and rebuilds running totals. The 1,500-point response cap bounds chart output, but it does not bound the amount of source computation. The existing largest timeline costs about 186 ms before HTTP delivery.

Cache chronological, USD-based prefix data by owner, game/provider, date/source filters, bet revision, and FX revision. Reuse it for display conversion and zoom windows, then sample real extrema. Load timeline data/modules alongside the selected game's report rather than waiting for the report to finish.

Several views also receive more report data than they use:

- History needs summary cards plus paginated records, but `/api/report` also builds and sends all game aggregates and daily series.
- Currency totals and profile comparison display summaries but receive full `LedgerReport` objects.
- Imports requests `/api/wallet` only to display its audit entries. That route also reads wallet records, aggregates bets, reads FX, and computes account totals.

Use focused summary/audit responses and reuse cached aggregates. The measured full report is about 128 KB for 342 games and 67 days; its game/series payload is unnecessary for summary-only views. The dedicated wallet audit read is a particularly small improvement with a clear boundary.

Preserve exact money, historical FX weighting, full-period running totals, and extrema-preserving chart sampling.

## 6. Bound import work — medium impact, grows with history

Sources: `src/storage/local-ledger.ts:69–87`, `src/domain/ledger/bet-import.ts:45–53`, `src/storage/wallet/local-wallet.ts:79–108`.

Even previewing a single unchanged bet loads and validates the owner's entire history, builds a full ID map, and scans all balances. That measured about 340 ms for the measured owner's full history. Preview and commit repeat this work. Personal record counts are omitted.

Load existing records only for incoming IDs, in bounded batches, and obtain exact owner/currency totals through a separate aggregation or revisioned cache. Commit must still recompute inside its transaction and enforce revision conflicts and exact monetary-range checks.

The Bun SQLite adapter and Decimal calculations run synchronously despite Promise-returning interfaces. Heavy imports/reports can delay other requests on the same server event loop. Cache/reduce work first; move sustained import/analytical work to an owned worker if concurrent-use measurements still show queueing. `Promise.all` alone will not parallelize these synchronous operations.

## Lower-priority areas

- FX lookup preparation measured about 1 ms; replacing its linear quote searches is not an early win at current scale.
- Wallet search filters and sorts the full loaded record list on each render. With 250 records this is secondary; memoize stable sorting and later introduce server pagination if volume grows.
- Hunt report calculations rerun on workspace renders, and hunt list responses contain full snapshots. There are no saved hunts in the inspected dataset, so measure a realistic populated hunt before prioritizing memoization, virtualization, or storage redesign.
- Existing table pagination, lazy hunt/chart chunks, cached FX, disabled chart animations, and bounded timeline output already help performance.

## Verification for implementation

Keep a reproducible synthetic benchmark near the existing browser smoke setup. Measure current-scale and larger datasets, warm revisits, search request counts, first/deep history pages, timeline zooms, and import concurrency. Record endpoint median/tail latency separately from browser paint/readiness.

Use behavioral tests for ordering/page stability, cache invalidation, profile isolation, import revision conflicts, exact totals, and timeline zoom prefixes. Build and browser smoke should validate static delivery and loading changes. Proposed performance budgets should target warm cached interactions under 100 ms and avoid a new request for every rapid keystroke; establish tail budgets from repeat runs on the intended devices.

## Implementation results

Implemented and verified on September 20, 2026:

- Removed NULL ordering from non-nullable history sorts. Sparse substring searches now resolve game identities from cached daily buckets and seek through `bets_owner_game_date`; broad matches retain a bounded-parameter fallback. History counts are cached separately.
- Added bounded LRU caches for storage reads and computed reports. Same-connection imports/FX/catalog writes invalidate their caches; `PRAGMA data_version` catches other connections' commits. Cached rows and FX quotes are exposed as readonly inputs.
- Added typed browser caches with a 30-second monotonic-clock expiry, 16-entry/4 MiB JSON-weight budget per resource source, in-flight deduplication, and reference-counted cancellation. Mutation attempts invalidate related resources, including uncertain responses after a possible commit.
- Debounced normalized network search by 120 ms, while keeping inputs immediate. Catalog and imported suggestions use separate endpoints; imported suggestions search a distinct-game index, and resolved catalog identities use a keyed map.
- Cached USD timeline prefixes and extrema selections. Zooms retain full-period totals and project only selected checkpoints. Historical FX lookups now use per-currency binary search; repeated missing date/currency combinations are checked once.
- Added summary-only reporting for history, currencies, and comparisons, plus a wallet audit/count endpoint independent of bet aggregation and FX.
- Limited import record reads to incoming IDs, with exact owner-wide BigInt balance checks retained inside the commit transaction.
- Added build-time Brotli/gzip assets, immutable hashed-asset caching, revalidated HTML, and compression for larger JSON report/history routes.
- Loaded report/workspace data concurrently after identity, preloaded active view modules, split secondary views, and started game timelines independently of report completion. Chart/table memoization avoids rerendering unchanged results during draft search input.
- Retained visible results during refresh, including history sort/filter changes, with updating indicators and currency labels taken from the retained result. Wallet sorting and hunt calculations are memoized.

### Reproduce

```sh
CHROMIUM_PATH=/usr/bin/chromium bun run benchmark
```

`scripts/benchmarks/ledger-performance-fixture.ts` seeds the in-memory fixture. `scripts/benchmarks/benchmark-ledger.ts` measures complete Hono response creation/body consumption, followed by 15 warm samples per API case. The browser gets a separate fresh database/application instance. These API measurements include serialization but exclude network transport; they are not directly interchangeable with the earlier real-database component timings.

| Operation                     | First request in benchmark sequence | Warm median |
| ----------------------------- | ----------------------------------: | ----------: |
| Workspace                     |                           118.73 ms |     0.05 ms |
| Full report                   |                            45.33 ms |     0.42 ms |
| History first page            |                             5.76 ms |     0.63 ms |
| History text search           |                             1.75 ms |     0.73 ms |
| Summary text search           |                             0.92 ms |     0.10 ms |
| Full game timeline            |                           232.22 ms |     6.44 ms |
| Last 100 timeline checkpoints |                             0.85 ms |     0.79 ms |
| Catalog search                |                             7.62 ms |     0.06 ms |
| Imported-game suggestions     |                             3.75 ms |     0.10 ms |
| Wallet audit/counts           |                             0.45 ms |     0.10 ms |
| Preview one unchanged bet     |                            12.84 ms |     0.14 ms |

The first workspace request warms daily buckets reused by the first report; the full timeline warms prefixes reused by the zoom. The fixture has no wallet movements, so its wallet-audit time is an empty-audit baseline. During implementation, the same synthetic history-search benchmark fell from about 25.93 ms to 0.73 ms after indexed matching-game lookup and count reuse.

Browser observations at 1440 × 1000, 10 Mbps / 50 ms configured latency, with no CPU throttling:

| Measurement                     | Original audit | Implemented |
| ------------------------------- | -------------: | ----------: |
| Remote cold dashboard readiness |       1,709 ms |      965 ms |
| Remote first contentful paint   |         716 ms |      356 ms |
| Initial JS/CSS body bytes       |      1,030,332 |     279,416 |

The comparable synthetic cold-load observations show about **44% less time to dashboard readiness** and **73% fewer asset bytes**. They are single-run lab measurements. A cached Overview revisit measured **63 ms with zero report requests**. Typing eight search characters at 20 ms intervals produced **one report request**.

### Complexity and limits

Let `N` be an owner's bets, `B` daily game/currency/status buckets, `G` distinct games, `Q` FX quotes, `I` incoming import records, and `P` returned chart points.

| Path                                       | Implemented behavior                                                                                                                                                     |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Warm report/workspace/catalog cache lookup | Average O(1) lookup; response serialization still depends on output size.                                                                                                |
| New report filter after owner warmup       | Scans O(B) buckets rather than O(N) bets; full game/day ordering adds its usual sorting work.                                                                            |
| Imported suggestions                       | O(G) substring matching, stopping after 20 matches; the distinct-game index is reused.                                                                                   |
| Sparse history text search                 | Cached game selection/counts, then indexed game-range reads and sorting of matching records. Broad searches and non-indexed sorts still depend on matching history size. |
| Warm chart zoom                            | O(P) projection after O(1) prefix/window lookup; an unseen large window also scans its window for extrema.                                                               |
| FX source lookup                           | O(log Q) per unique currency/date after indexing; latest display quote lookup is O(1).                                                                                   |
| Import matching                            | O(I log N) indexed lookups with O(I) merge working data, instead of loading all N records. Owner-wide balance aggregation remains a cold O(N) read and is cached.        |

Cold aggregation/prefix construction and deep OFFSET pagination still require data-dependent work. Caches are limited by both entry count and retained row/JSON weight; oversized results are served without retention. Persistent rollup tables, worker isolation, and cursor pagination remain follow-up options if larger-scale measurements justify their added complexity.

Validation passed: `bun run check` (66 tests), production build, and full browser smoke. Added coverage includes bounded eviction, shared request cancellation, external SQLite commits, bet/FX cache invalidation, exact import limits, sparse-search ordering/pagination, compressed responses, independent wallet audit reads, warm navigation, rapid search, and retained currency labels during a deliberately delayed conversion.
