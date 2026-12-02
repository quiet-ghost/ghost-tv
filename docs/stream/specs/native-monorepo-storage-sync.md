# Native monorepo: storage ownership and synchronization

> **Superseded (2026-11-10):** the current direction is [Standalone host](standalone-host.md): every install runs its own local service, with a Rune client and OpenTunnel pairing. This document is retained as decision history.

Date: 2026-09-28. Proposed architecture; no runtime migration implemented.

## Decision and workload

- Native **Electron or Tauri**, targeting Windows and Linux. PWA delivery was declined.
- Shared cloud data; current Ledger/Twitch permissions remain distinct.
- Initial capacity target: **one active user, one collecting broadcaster, 8–10-hour streams**.
- Collectors are required during app use, with the activity leases described in [the lifecycle assessment](desktop-cloud-activity-options.md).
- Working assumption: local SQLite is a rebuildable cache and draft/operation-recovery store. Cloud commands require connectivity; offline shared mutations have not been requested.

**Recommended split: two continuously active Twitch DOs during a session, D1 for relational financial/reference data, and native SQLite for desktop read caching.** Use server commit revisions and incremental changes. Keep DO-owned state in DO SQLite rather than periodically copying it into D1.

For this workload, read allowances are generous. The important budget controls are the number of continuously active Objects, saved-chat write amplification, indexed queries, and avoiding unchanged writes. Synchronization also improves responsiveness and eliminates repeated downloads of old financial history.

## 1. What becomes a Durable Object?

A DO is both a runtime owner and its own private SQLite database. It is not merely a cache for D1. This design has two principal classes:

### `TwitchAccount` DO — one per application/Twitch account

Owns:

- Encrypted user grant, session digests, refresh/revocation coordination and required validation deadlines.
- Actor-specific chat reader and separate private moderation reader. They can share an Object without sharing permissions or buffers.
- Account-wide watched channels and chat preferences.
- Native app-instance leases and private delivery connections.
- Bounded live chat/moderation state; reconnect epochs/cursors.
- Optional saved chat archive, generation/counters and deletion suppression.

Current tables mapped here:

```text
twitch_accounts
twitch_sessions
twitch_chat_preferences
twitch_chat_watches
twitch_chat_log_state
twitch_chat_logs
twitch_chat_log_deletions
```

Only this account authority refreshes its grant. Channel collectors acquire owner-authorized credentials/capabilities through that authority; they do not independently refresh the same grant. Local SQLite never receives token-vault keys, refresh tokens or raw server session tables.

**Redaction boundary:** existing archive deletion applies channel-wide across actors. One archived account makes this routing trivial. Multiple archived accounts require durable delivery of redaction/generation invalidations to every retained copy, including sleeping accounts. Inventory existing archives before migration; this guarantee cannot be deferred if multiple copies already exist. That routing may use additional event-driven Objects/records, but does not require another continuously active reader.

### `TwitchChannel` DO — one per collecting broadcaster

Owns:

- The shared channel-owner EventSub source used by calls and giveaways.
- Calls, aliases, accepted/pending/deferred viewer choices and ordering fences.
- Giveaway entrants, moderation fences, exclusions and focused winner state.
- Draw/command receipts and separate announcement outcomes.
- Collection demand, intake generations, source readiness and visible gaps.

Current tables mapped here:

```text
game_call_pools
game_call_draws
giveaway_pools
giveaway_entries
giveaway_moderation
giveaway_draws
giveaway_operations
```

Calls and giveaways share the source but retain independent operator authorization and demand. Preserve keyword precedence. Persist state/receipt transactions before exposing successful actions or animating winners.

**No additional permanently active DO per window, pool, winner, overlay, or sync connection.** Use the existing account/channel owners for live delivery. A DO class/instance that only handles occasional requests does not inherently consume full-stream duration.

Evidence: `src/storage/ledger-schema.ts:5–135`, `src/domain/twitch/events/shared-twitch-channel-source.ts`, `src/server/twitch-runtime.ts`.

## 2. What stays in D1?

D1 owns the low-frequency relational data and its transactional changefeed:

| Data                          | Current tables                                                                 | Desktop representation                                          |
| ----------------------------- | ------------------------------------------------------------------------------ | --------------------------------------------------------------- |
| Bets and import audit         | `bets`, `imports`                                                              | Authorized profile cache; changed facts and audits synchronized |
| Wallet funding/settings/audit | `wallet_transactions`, `wallet_settings`, `wallet_imports`, `wallet_revisions` | Separate wallet cache/revision                                  |
| Hunts and overlay management  | `bonus_hunts`, `hunt_overlays`                                                 | Changed hunt snapshots and safe settings/target projection      |
| Shared game catalog           | `hunt_game_catalog`                                                            | Versioned membership/metadata cache                             |
| Reference FX                  | `fx_quotes`                                                                    | Exact quote-text cache with its own revision                    |

Add scoped revision heads, committed change records and any import-job/publication metadata required by the hosted adapter. Keep native cache migrations separate from authoritative cloud migrations.

**Hunts and overlay target/credentials stay together in one authority.** Creation/reopen/archive/delete currently update them atomically. The sync projection includes safe management/display data, not credential ciphertext or source tokens.

The strongest alternative is an owner-scoped SQLite DO for hunts + overlays, or for financial imports if its synchronous transactions prove materially simpler. Such an Object should remain request-driven; it need not become a third full-stream runtime. The default here remains D1, conditional on the full-size import/transaction proof from [the migration assessment](cloudflare-full-project-migration.md). Merely putting a DO in front of D1 does not create an interactive D1 transaction.

**Large-import gate remains:** D1 `batch()` can atomically execute prepared statements, but separate read → JS merge → multiple committed batches are not one transaction. Preserve complete-import visibility, exact owner-wide bounds, source revision conflict rules and audit publication. Avoid a design that copies an entire growing ledger on every small import; assess changed-row/base-plus-delta staging where a bounded atomic batch cannot suffice. Sync cannot repair partially visible cloud imports. [C2]

Evidence: `src/domain/ledger/ledger-store.ts:52–70`, `src/storage/ledger/local-bets.ts:138–185`, `src/storage/wallet/local-wallet.ts:97–126`, `src/storage/hunts/local-bonus-hunts.ts`.

## 3. What belongs in local SQLite?

| Local data                                      | Authority / behavior                                                                   |
| ----------------------------------------------- | -------------------------------------------------------------------------------------- |
| Cached bets, wallets, quotes, catalog and hunts | Cloud-confirmed read model; rebuildable per authorized scope                           |
| Cached report buckets/results                   | Derived from complete inputs and explicit source revision vector                       |
| Device-specific layout and drafts               | Device-owned; draft is visibly distinct from saved shared state                        |
| Pending operation IDs and canonical receipts    | Recover an uncertain cloud command after crash/update; never invent a replacement draw |
| Sync cursors, staging pages and schema version  | Committed with the cache data they describe                                            |
| Optional cached saved chat                      | Only for enabled cloud archives, with generation/redaction handling                    |

Ordinary live chat remains bounded RAM by default. Saved logging is currently **off**; do not turn that into an undisclosed permanent local chat archive. When cloud logging is enabled, local cached history is a read optimization, not a second authority that uploads messages back later.

Use one native cache/sync owner for all renderer windows:

- **Electron:** main/utility-process SQLite adapter plus narrow validated IPC.
- **Tauri:** native SQLite adapter/SQLx with a native transaction operation for applying a complete page/commit. Its SQL plugin supports SQLite, but separate renderer-issued queries must not be assumed to share a transaction/connection. [D2]

The renderer requests domain queries/commands. It does not receive arbitrary database access, cloud credentials or privileged server records. Money and weighted-RTP calculations reuse the same pure domain code on both sides.

## 4. The sync model

**Cloud commit → committed changefeed → local cache.** Desktop commands go straight to the cloud; there is no periodic two-way database merge.

### Independent scopes

Maintain separate revision streams for:

```text
ledger:<owner>
wallet:<owner>
hunts-and-overlay:<owner>
catalog
fx
account:<twitch-account>      # safe settings/archive protocol
channel:<broadcaster>        # calls/giveaway live protocol
```

Chat traffic must not increment financial revisions. A display/layout change must not invalidate all bets. Server revisions represent **commit order**. Source CSV `Updated At`, event timestamps, process-local cache counters and SQLite `data_version` are not suitable sync cursors.

There is no single transaction or universal cursor spanning D1, two DOs and a desktop database. Each authority publishes its own ordered stream; the client stores a revision vector.

### D1 changefeed

Proposed logical records:

```text
domain_heads(scope, epoch, revision, earliestRetainedRevision)
sync_commits(scope, epoch, revision, operationId, manifest)
sync_changes(scope, epoch, revision, ordinal, entity, key, operation, afterImage)
```

- Index by scope/epoch/revision/ordinal for bounded keyset reads.
- A committed upsert contains an immutable after-image; deletions have tombstones.
- One business commit can contain many changes, including hunt + overlay updates.
- Business rows, revision, feed publication and receipt commit atomically in the authoritative store.
- A revision-guarded UPDATE matching zero rows must prevent dependent writes. It does not automatically abort a D1 batch.
- Journal rows are extra writes. They are justified by avoiding full-history reads; do not also maintain redundant per-device cloud copies.
- A starting retention target could be seven days plus a size bound. Pruned cursors receive an explicit reset response and rebuild only the affected scope. This is independent of D1 Time Travel.

For a large import, publish its changes as one logical commit with bounded transfer pages. Do not expose partially received import pages to reports on the desktop.

### Starting the app / first download

1. Open the local cache and display the last confirmed view with its freshness/coverage state.
2. Validate the cloud session and authorized scopes.
3. Fetch small revision heads; unchanged scopes need no data download.
4. Bootstrap the selected profile and required reference data in bounded pages, for example **500 records or 512 KiB per response**, whichever binds first. These are proposed initial limits to measure.
5. Apply changes into a shadow cache, then publish a complete revision atomically. An incomplete download must not be labeled “all imported.”

Two valid bootstrap mechanisms:

- If the import architecture provides immutable generations, pin one generation + watermark, download it, then catch up.
- Otherwise capture `H0`, keyset-scan current rows into a shadow cache using authoritative/sequential reads, capture `H1` after the scan, and replay every immutable after-image/tombstone in `(H0,H1]`. Publish only when replay completes. Retain the intervening feed and use immutable primary-key ordering.

The second mechanism repairs inserts behind the scan cursor, updates and deletions that happened during the scan. Fetching ordinary OFFSET history pages without a watermark/replay strategy does not provide a consistent bootstrap.

### During use

| Data/activity                                  | Proposed cadence                                                                                                               | Cloud I/O effect                                                             |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------- |
| Own committed financial/hunt change            | Show the canonical result immediately; apply an inline complete change group if its base matches the cache, otherwise catch up | Often avoids another full object fetch without skipping commits              |
| Other-client change hint                       | Pull the relevant scope after a short coalescing window                                                                        | Only changed records; hints can use existing live delivery                   |
| D1 fallback check while app is active          | One shared manifest/head check about every **60 seconds**                                                                      | Small indexed reads; no full ledger/report refresh                           |
| Long background period without financial views | Back off financial head checks; check immediately on return/reconnect                                                          | Twitch collection remains independently controlled                           |
| Live chat delivery                             | Push bounded frames around **100–250 ms**, subject to load                                                                     | No per-message financial D1 reads                                            |
| Calls/giveaway UI updates                      | Push committed changes, coalescing counters around **0.5–1 second**                                                            | Replace repeated full-pool polling; persistence still happens before success |
| Shared settings typing                         | Keep draft locally; save explicitly or debounce suitable settings around **300–500 ms**                                        | Avoid one cloud write per keystroke                                          |
| Native SQLite cache application                | Batch received changes; publish complete business commits                                                                      | Fewer IPC/transactions; preserves cursor/data consistency                    |
| App lease                                      | Renew around **30 seconds**, with measured two-to-three-minute expiry                                                          | Bounded control traffic; scoped to actual feature demand                     |
| OBS source                                     | Initially retain its **two-second** authorized state polling                                                                   | One lightweight projection; does not activate Twitch collection              |

These cadences are proposed tuning values, not new guarantees. Current calls already coalesce changes; the new protocol should extend existing epoch/revision/snapshot concepts rather than replace them wholesale.

Conditional requests/ETags can reduce response bytes, but a revision check may still read a database row. Do not model every unchanged response as zero database usage. A minute-level fallback is already tiny for one user.

### Cloud commands and uncertain responses

```text
User saves payout / imports / changes settings / rolls
 -> persist operation ID locally where retry recovery is required
 -> authenticated cloud command with expected revision
 -> validate authorization and current authoritative state
 -> transaction: business change + revision + receipt/feed
 -> canonical result returned
 -> apply a contiguous complete change group, or retain the result separately while catching up
 -> UI shows saved result / animates persisted winner
```

**Do not wait for a five-minute sync timer before saving money, a winner, a claim, or a hunt payout.** Debouncing visual updates is separate from delaying durable acceptance.

A command response must not advance the general sync cursor over unseen intervening commits. If it carries a complete change group whose base matches the published cache, apply it atomically. Otherwise show its confirmed result separately and catch up through the feed; leave the published report cache on its last coherent revision until then. Do not mix a newer entity into a cache still labeled as a complete older snapshot. Recover an uncertain command through its existing operation ID/receipt. Twitch writes with ambiguous delivery must retain their separate unknown outcome and must not be automatically re-executed.

### Local atomicity and resets

- Validate the response before using it; preserve integer bet units and decimal-text wallet/FX values.
- Apply ordered upserts/deletes, derived-cache invalidation and the corresponding cursor in a native SQLite transaction.
- Stage multipart business commits until complete, then publish them together. A crash preserves the last published revision and a resumable staging position.
- Handle duplicates idempotently; reject wrong scope/epoch/protocol and out-of-order pages.
- Restore/reinitialization changes the scope epoch. Expired/pruned cursors or incompatible schemas request a fresh scoped bootstrap.
- Partition caches by environment, signed-in identity and authorized profile. Cached permissions never authorize cloud actions.

### Contract sketch

Illustrative shared types; runtime Zod schemas belong beside the relevant domain sync types. Concrete row schemas remain feature-owned rather than a bag of arbitrary database rows.

```ts
type SyncScope =
  | {
      readonly kind: "profile";
      readonly ownerId: string;
      readonly dataset: "ledger" | "wallet" | "hunts";
    }
  | { readonly kind: "reference"; readonly dataset: "catalog" | "fx" };

type SyncHead = {
  readonly scope: SyncScope;
  readonly epoch: string;
  readonly revision: number;
};

type CacheChange<Row> =
  | { readonly kind: "upsert"; readonly key: string; readonly value: Row }
  | { readonly kind: "delete"; readonly key: string };

type SyncReply<Row> =
  | { readonly kind: "unchanged"; readonly head: SyncHead }
  | {
      readonly kind: "commit-page";
      readonly base: SyncHead;
      readonly target: SyncHead;
      readonly commitId: string;
      readonly changes: readonly CacheChange<Row>[];
      readonly continuation:
        { readonly kind: "more"; readonly cursor: string } | { readonly kind: "complete" };
    }
  | {
      readonly kind: "reset-required";
      readonly head: SyncHead;
      readonly reason: "cursor-expired" | "epoch-changed" | "protocol-changed";
    };

type CacheApplyResult =
  { readonly kind: "staged" } | { readonly kind: "published"; readonly head: SyncHead };
```

The native cache exposes one fallible `applySyncReply` operation using the existing `LedgerResult` convention, and owns staging/transaction mechanics internally. Scope IDs/revisions/cursors require bounded parsing; revisions must remain safe integers. The cloud derives allowable scopes from the current principal instead of trusting the requested owner ID.

## 5. Reducing writes without changing results

### Financial/reference data

- Write new/actually revised source records; unchanged bets should not be rewritten.
- Keep audit/provenance behavior even when an import changes no bets; unchanged source data and a recorded import are different concepts.
- Synchronize changed rows rather than an entire history after every import.
- Batch statements within query/parameter/transaction limits; do not assume a batch turns hundreds of changed rows into one billed write.
- Recompute local report buckets only where source changes require it. A corrected bet can affect both old and new game/day/currency/status buckets, including maxima and first/last dates.
- Cache reports by owner, normalized filters, display currency, bet/wallet/FX revision vector and calculation version. Read inputs under one local snapshot.
- Preserve hunt-pinned FX independently of later global FX corrections.

### Twitch state

- Keep authoritative account settings and bounded state in their owning DO's memory between commits; avoid repeated SQL reads of unchanged preferences for every chat message.
- Persist qualifying entries, ordering fences, claims, moderation changes and command receipts. Ordinary nonqualifying chat need not create a D1 record.
- Repeated calls/keywords can advance order fences or prove post-unban re-entry. They cannot be discarded merely because their text or viewer repeats.
- Coalesce outbound UI frames, not acknowledged durable commands. Any batching of intake must preserve ordering, flush at command/draw boundaries and record interrupted intake honestly.
- Avoid rewriting a giveaway's immutable thousands-of-candidates snapshot for every mutable winner message; separate immutable receipt data from mutable outcome/message data where justified by size/CPU measurements.
- Do not mirror each DO event into D1 and R2. Optional exports/projections should have one durable, idempotent owner and no authority over the live result.

### Saved chat archive

The current archive defaults **off**, supports 1/7/30/90-day retention, and caps an account at **100,000 messages / 128 MiB counted bytes** across watched channels. The current index/write path has approximately:

- New saved message: one log row + four indexes + one counter update = **six logical row/index changes**.
- Deleting an old saved message: one row + four indexes = **five more**.
- At steady capacity: roughly **eleven changes per incoming archived message**, plus recount/redaction overhead.

These are code-derived logical changes, not a measured Cloudflare invoice. Actual `rowsWritten` must be collected from the hosted adapter. Table/index/internal accounting and batching affect the measured result.

Meaningful optimizations:

1. Aggregate count/byte changes once per actor/batch (`5B + 1` rather than `6B` for `B` new messages before deletions).
2. Prune only affected actors and actual expired/excess records; replace repeated whole-archive recounts with exact transactional deltas.
3. Audit indexes against actual queries. Current user search filters login while one index targets user ID; measure before removing/replacing it.
4. Preserve logging generations, pending-redaction suppression, clear semantics and access blocking after failed redaction.

**Retention bounds storage, not write volume.** A capped rolling archive still inserts new rows and deletes old ones throughout a stream. At 10 messages/second, a ten-hour stream contains 360,000 messages, exceeding the current 100,000-message capacity even before byte limits. The cap therefore does not represent a promise to retain a complete long stream.

If durable all-chat history becomes a high-volume requirement, evaluate compressed R2 segments + a bounded manifest/index and local SQLite search. That is a separate archive-format/search/redaction design, not transparent drop-in savings. The initial recommendation preserves current opt-in SQL archiving and measures it.

Evidence: `src/domain/twitch/chat/chat-preferences.ts`, `src/domain/twitch/chat/chat-workspace.ts`, `src/storage/twitch/chat/local-chat-logs.ts`, `migrations/0009_daily_true_believers.sql`.

## 6. Budget for one 8–10-hour streaming user

Conservative schedule: every day for a 30-day month. Two continuously billable Objects per active session. No other account usage assumed in this calculation.

| Meter                                    | Eight hours/day | Ten hours/day |
| ---------------------------------------- | --------------: | ------------: |
| Active Object-hours                      |             480 |           600 |
| DO duration at 0.128 GB/Object           |    221,184 GB-s |  276,480 GB-s |
| Share of 400,000 GB-s included           |           55.3% |         69.1% |
| One app lease renewal every 30 seconds   |          28,800 |        36,000 |
| One D1 head check every 60 seconds       |          14,400 |        18,000 |
| One OBS source polling every two seconds |         432,000 |       540,000 |

Even a 31-day month at ten hours/day uses 285,696 GB-s for those two Objects. Extra event-driven work, grace periods and existing account consumption still need headroom. A third continuously active Object at ten hours/day for 30 days would alone push the three-Object total to 414,720 GB-s and trigger documented duration overage rounding. [C1]

For perspective, a single ten-hour session needs **600 minute-level head checks**, versus **18,000 two-second polls per endpoint**. Five small revision rows per check would be about 90,000 rows/month, before authentication/other query work. That is far below the published **25 billion monthly rows-read** inclusion. Avoid expensive scans behind those small responses. [C3]

Chat sensitivity at ten hours/day, 30 days:

| Aggregate incoming chat rate | Messages/month | Current archive base logical changes, before deletion |
| ---------------------------- | -------------: | ----------------------------------------------------: |
| 1 message/second             |          1.08M |                                                 6.48M |
| 5 messages/second            |           5.4M |                                                 32.4M |
| 10 messages/second           |          10.8M |                                                 64.8M |
| 100 messages/second          |           108M |                                                  648M |

D1 and SQLite DO pricing each publish a **50M monthly rows-written** allowance for their respective SQL meter. Track actual usage for the chosen authority; do not treat duplicate storage as free. At ten messages/second, indexing every archived message already threatens that allowance before eviction. Logging off eliminates ordinary archive-message writes, while relevant calls/giveaway writes remain required. [C1][C3]

**Conclusion:** two-DO duration and ordinary ledger synchronization fit the target comfortably on these assumptions. A strict $5 total still depends on actual message rates, logging policy, imports, other account use and request meters. Long sessions alone are not the dominant write cost.

## 7. Monorepo layout

Start with four meaningful workspaces using Bun's existing workspace support. No extra monorepo orchestration service is required. [D1]

```text
apps/
  desktop/
    host/                   # Electron main/preload OR Tauri native host
    renderer/               # Native app entry; consumes shared React UI
    cache/                  # SQLite adapter, local migrations, sync controller
  cloud/
    api/                    # Hono routes, identity, native-session boundary
    runtime/                # Worker composition, DO classes, scheduling
    adapters/               # Twitch/FX/catalog network adapters
    storage/                # D1 and DO SQLite adapters
    migrations/             # Authoritative schemas; runtime-owned
packages/
  domain/
    ledger/ wallet/ hunts/  # Pure types, calculations, rules and narrow ports
    twitch/                 # Pure shared event/command models and rules
    ...                     # Feature-owned request/response/sync schemas
  ui/
    dashboard/              # Existing React feature UI
    overlay/                # Existing public OBS build entry
    ...                     # Shared components/theme
```

The cloud workspace builds/serves the dedicated public OBS assets from the shared overlay entry. Its asset/route allowlist and token-checked API remain separate from the private dashboard/native API surface.

Dependency rules:

- Shared domain/contracts have no Bun SQLite, Electron, Tauri, Twurple or Cloudflare-binding dependency.
- UI receives typed read/command/delivery capabilities; it does not open databases or own cloud credentials.
- Cloud adapters own authoritative writes. Desktop adapters own cached reads and native transactions.
- One desktop sync controller serves all windows. One account/channel runtime owns the corresponding Twitch effects.
- Import feature modules through explicit subpaths, not a catch-all shared barrel.
- Keep cloud, native-cache and DO migration histories separate. A local cache can be rebuilt after a schema reset; authoritative history cannot be treated that way.
- Keep strict shared compiler settings but use runtime-specific type environments; the current root config globally includes Bun and Vite types.
- Keep Bun domain tests and existing browser fixtures; add native-cache and real workerd storage-boundary tests. Choosing Electron does not make Bun APIs available in its Node runtime.

Current migration starting points: `src/client/`, `src/domain/`, `src/api/`, `src/adapters/`, `src/storage/`, `src/server/`, `src/overlay/`, `tsconfig.json`, `package.json`.

## 8. Ordered verification slices

1. **Workspace boundary:** move one pure money/report module and one UI entry with the current checks passing; prove server/native dependencies do not enter the renderer.
2. **Native cache transaction:** apply one validated scoped change plus cursor; interrupt before commit; old published state remains usable. Then duplicate/out-of-order page handling.
3. **D1 financial command/feed:** real authorized mutation publishes its business row, revision and feed atomically; a stale revision/conflict publishes none.
4. **Bootstrap during mutation:** keyset scan while records are inserted behind the cursor, revised and deleted; watermark replay produces the exact final authorized dataset.
5. **Large import visibility:** apply multipart changes in a shadow cache; reports continue to see a complete old or new import, never a partial one. Exercise the full advertised cloud import boundary separately.
6. **Hunt/overlay group:** create/reopen/archive/delete produces coherent hunt and source-target state; local cache/public source cannot select mismatched revisions.
7. **Two live DOs:** one account and one channel collect, commit a receipt, reconnect and return that receipt after response loss. No third continuously active sync runtime.
8. **Idle transition:** last lease expires, intake is fenced, timers/sockets stop, state survives. A second valid app lease prevents premature suspension.
9. **Logging/redaction:** verify opt-in behavior, generation changes, capacity/byte limits, ban/delete/clear ordering and every retained local/cloud copy. Measure real row amplification.
10. **Long-session gate:** run an 8–10-hour representative stream with actual expected aggregate message rate, bursts, imports, OBS and reconnects. Record GB-s, SQL rows read/written, archive size, Worker CPU, latency and native memory before promising an incremental bill.

Open decisions: Electron versus Tauri; required cloud saved-log volume; final pause/recovery behavior after lost moderation coverage; and the authoritative import adapter selected by the existing feasibility gate. These do not change the one-authority-per-domain or incremental-cache model.

## Sources and verification status

Current repository and primary platform documentation were inspected. Context7 remained quota-limited. Arithmetic above was calculated from the published rates and explicit workload assumptions; no Cloudflare account usage, private database, deployed storage benchmark or native runtime was exercised.

- [C1 — Durable Objects pricing and rounding](https://developers.cloudflare.com/durable-objects/platform/pricing/)
- [C2 — D1 transactions/batches and Sessions](https://developers.cloudflare.com/d1/worker-api/d1-database/)
- [C3 — D1 row/index billing](https://developers.cloudflare.com/d1/platform/pricing/)
- [D1 — Bun workspaces](https://bun.com/docs/pm/workspaces)
- [D2 — Tauri SQL support](https://v2.tauri.app/plugin/sql/)
