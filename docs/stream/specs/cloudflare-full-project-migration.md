# Full-project Cloudflare migration assessment

> **Superseded (2026-11-10):** the current direction is [Standalone host](standalone-host.md): every install runs its own local service, with a Rune client and OpenTunnel pairing. This document is retained as decision history.

Research date: 2026-09-28. Scope: the entire current application, including Twitch chat, moderation, calls, giveaways, hunts, OBS widgets, and accounting. Start small, allow growth, and evaluate incremental cost above the existing $5 Workers Paid subscription.

Current three-person migration direction (2026-10-04): [updated architecture, incremental costs and isolated dummy-data development](cloudflare-three-person-migration.md). That follow-up returns to continuous collection and scopes the immediate move to today's application, with standalone-client compatibility considered separately.

Follow-up: the user selected Windows/Linux clients, shared cloud data, and collection only required during app use. See [desktop clients and activity-gated hosting](desktop-cloud-activity-options.md) for that refined scope and its cost implications.

Source snapshot note: initial discovery counted 19 tables/nine migrations. Follow-up inspection found five new chat workspace/log tables and migration `0009` (24 tables/ten migrations). The follow-up covers their collection-lifetime implications; re-inventory source before implementation.

## Verdict

**Cloudflare-native hosting is feasible and would meaningfully improve availability and independence from the desktop. It is a substantial backend migration, with Twitch lifecycle and atomic CSV imports determining the effort.**

- **Workers + Static Assets:** strong fit for the React frontend, API, OAuth callbacks, and OBS assets.
- **D1:** good default for relational ledger/history, wallets, hunts, shared catalog/FX, and their reporting. Existing SQLite does not make this a drop-in adapter swap.
- **SQLite-backed Durable Objects:** valuable for channel-owned calls/giveaways, durable command receipts, event ordering, and actor-owned Twitch connections/token coordination.
- **Private R2 Standard:** useful for bounded import staging and retained exports/backups. It is neither a live SQLite filesystem nor necessary for normal frontend assets.
- **Queues or Workflows:** useful if import work needs durable multi-step processing; add one deliberate job owner rather than several overlapping mechanisms.

**The existing subscription can cover a small, efficiently event-driven deployment, provided its allowances are available. A direct always-on Twitch port can exceed it even with only a few users.** Cloudflare hosting is an availability/operations improvement; faster financial calculations than local SQLite are not established.

Recommendation: perform a **2–4 engineer-day feasibility spike** on the two difficult seams before committing to the complete port. Allow **several focused weeks** for a production-quality full migration; the staged plan below makes the assumptions explicit.

## Evidence and confidence

This assessment combines the current repository with current Cloudflare and Twitch documentation. Prices are USD, before tax. Calculations are scenarios, not a measured production bill.

- No Cloudflare account usage/billing was available for inspection. Included allowances are account/product-wide and may already be used by other apps.
- Private SQLite contents and credentials were not opened. No private data was uploaded and no infrastructure was deployed.
- Context7 retrieval was attempted; its monthly quota was exhausted. Primary vendor documentation was fetched directly instead.
- No deployed workerd/D1/Twitch benchmark was performed. Existing local benchmark results are useful baselines, not evidence of hosted latency or memory use.
- The earlier [hosting/security research](cloudflare-hosting-security-research.md), dated September 17, predates much of the current live Twitch system. Its account-provider options remain separate from this hosting decision. Current Cloudflare Access verification already exists in `src/server/cloudflare-access.ts`.

### Current repository findings

| Finding                                                                       | Evidence                                                                                                                                                 | Migration consequence                                                                                        |
| ----------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| One WAL-mode SQLite connection composes every feature                         | `src/storage/local-ledger.ts:19–40`                                                                                                                      | Replace the composition root and explicitly allocate transaction ownership.                                  |
| Financial API has injected storage/identity/clock seams                       | `src/api/ledger-api.ts:30–74`, `src/domain/ledger/ledger-store.ts:52–70`                                                                                 | Much of the API/domain layer is reusable.                                                                    |
| Twitch auth/calls/giveaway storage methods are synchronous                    | `src/domain/twitch/auth/twitch-auth.ts:45–54`, `src/domain/twitch/calls/game-call-store.ts:16–42`, `src/domain/twitch/giveaways/giveaway-store.ts:14–43` | D1 requires async interface/service changes; Object-local SQL fits these transaction internals more closely. |
| Current database contains **19 application tables and nine migrations**       | `src/storage/ledger-schema.ts:5–263`, `migrations/meta/_journal.json`                                                                                    | The older seven-table migration inventory is obsolete.                                                       |
| Bet commit rechecks current rows and owner-wide totals inside its transaction | `src/storage/ledger/local-bets.ts:138–185`                                                                                                               | Preserve read/plan/write atomicity and exact aggregate monetary bounds.                                      |
| Hunt lifecycle changes update source targets atomically                       | `src/storage/hunts/local-bonus-hunts.ts:130–161,214–273`                                                                                                 | A failed revision guard must prevent every dependent write, including overlay/audit changes.                 |
| Cache invalidation relies on a local connection and stable arrays             | `src/storage/local-read-cache.ts:7–25`, `src/domain/ledger/profile-report.ts:54–94`                                                                      | Introduce durable revision keys; process-local cache invalidation is insufficient across isolates.           |
| Public source surface already has a narrow route/asset boundary               | `src/server/hunt-overlay-assets.ts:4–36`, `src/api/overlays/hunt-overlay-public-api.ts:9–47`                                                             | Preserve that boundary when replacing the second loopback listener.                                          |
| Worker entrypoint and D1 adapter remain unfinished                            | `README.md:343–356`, `package.json:7–23`                                                                                                                 | This assessment is a migration proposal, not deployment instructions for an existing hosted target.          |

Migration `0002` rebuilds bets and toggles foreign keys. Hosted schema migration needs a deliberate conversion and migration-history strategy rather than blindly running local startup migrations. (`migrations/0002_romantic_thanos.sql`; [C15].)

## What changes operationally

Today a Bun process owns local SQLite, HTTP listeners, Twitch readers, in-memory caches, timers, and graceful shutdown. The development stack and Tunnel depend on the desktop remaining online. A Tunnel publishes that origin; it does not move its execution to Cloudflare.

The target has no desktop runtime dependency:

```text
Private browser -> Cloudflare Access -> dashboard assets + API Worker
                                         |
                                         +-> D1: ledger, wallet, hunts, catalog, FX
                                         +-> actor Durable Object: Twitch identity/readers
                                         +-> channel Durable Object: calls/giveaways
                                         +-> private R2: staged imports / backup exports

Twitch -> signed EventSub webhook -> channel/actor Durable Object
          or outbound EventSub WebSocket owned by actor/channel Object

OBS -> separate public asset/API surface -> token-checked hunt projection
Import jobs / maintenance -> durable jobs, alarms, or scheduled Worker
```

Keep transactionally coupled state together: hunt + overlay target changes in the same database transaction; a giveaway draw + receipt + exclusions in the same channel Object transaction. D1 and a Durable Object's SQLite are separate databases with **no shared transaction**. Do not maintain two authoritative copies of the same live pool.

An Object is keyed by a real coordination boundary, such as channel or Twitch account, not by every browser tab or every message. Keep actor-private moderation data out of shared channel broadcasts. Separate heavy accounting/import execution from live-event processing so an import cannot stall a giveaway's event loop.

Eviction discards memory. Persist the bounded reconnect buffer and protocol position if continuity across hibernation is required, or explicitly emit a new epoch/gap when retention is lost. Avoid replacing today's bounded retention with an unlimited chat archive. Include buffer insertion/deletion and deduplication writes in the measured database cost.

## Product fit and trade-offs

| Product                 | Useful role                                                                       | Important limitation                                                                                                                                        |
| ----------------------- | --------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Workers + Static Assets | Existing Vite output, Hono API, OAuth, public overlay endpoints                   | Workers uses workerd, not Bun. `Bun.serve`, `Bun.file`, `bun:sqlite`, filesystem migrations, and daemon lifecycle need replacements.                        |
| D1                      | Queryable relational history, shared catalog, ledger reporting and administration | Remote async database; transactional batches are not arbitrary read → JS → write transactions. Each primary serializes SQL and each DB has a 10 GB maximum. |
| SQLite Durable Objects  | Atomic channel state, receipts, event fences, connections and scheduling          | Per-object serialization, 128 MB isolate memory, 10 GB/object, location-dependent latency, and active-duration billing.                                     |
| R2 Standard             | Upload staging, downloadable exports, longer-retention backups                    | Object store, not transactional row storage. Keep financial uploads private and expire temporary objects.                                                   |
| Queues / Workflows      | Recoverable large-import jobs                                                     | Retries require durable operation IDs/checkpoints and atomic visibility. A queue message is not the canonical job record.                                   |

D1 supports optional global read replicas without an additional replica storage charge, but the application must use its Sessions API. Replicas do not accelerate writes. Sessions/bookmarks preserve sequential consistency, not automatic awareness of another client's latest change. Use authoritative reads for permissions, revisions, and token revocation. [C3][C4][C9]

An alternative is a **ledger Object per owner**, keeping that owner's bets, wallet and transactional imports in Object-local SQLite. Its synchronous transaction API is closer to the current implementation and isolates owners' workloads. It also adds RPC, per-object migration/backup tooling, and fan-out for administrator comparisons. It still needs bounded imports and shares the 128 MB constraint. Prefer it if the D1 import spike shows materially better correctness/simplicity there; avoid adding D1 projections until a real reporting need justifies them. [C5][C8]

## The two major migration challenges

### 1. Twitch cannot be treated as an ordinary HTTP endpoint

The current runtime has three reader roles:

| Reader             | Current owner                                                        | Lifetime implication                                                            |
| ------------------ | -------------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| Rendered chat      | Acting Twitch user; one reader multiplexes permitted channels        | Starts lazily but continues independently of the browser once started.          |
| Calls + giveaways  | Channel owner's shared feed                                          | Server-owned; closing tabs does not stop collection or required ban monitoring. |
| Private moderation | Acting moderator; separate reader with actor/channel-private buffers | Requires actual Twitch role/scopes, independently of pool permissions.          |

Evidence: `src/domain/twitch/chat/twitch-chat-service.ts:28–95,167–187`, `src/domain/twitch/events/shared-twitch-channel-source.ts:11–55`, `src/domain/twitch/moderation/twitch-moderation-service.ts:16–26,59–100,190–234`.

Thus “three people” does not mean only three reader services. An account Object can own both actor readers while retaining separate permissions/buffers; owner collection belongs with its channel state. Treat the cost scenarios below as topology choices, not inferred present usage.

Cloudflare supports outbound WebSockets, but **outbound Twitch sockets cannot hibernate**. Hibernation applies to incoming browser WebSockets accepted using the hibernation API. Keeping the current browser SSE stream open inside an Object also prevents it from sleeping; merely changing Twitch to webhooks is insufficient to make the entire live-delivery path event-driven. [C6][C7]

Current Cloudflare lifecycle rules say an outbound connection independently prevents idle eviction for up to 15 minutes, after which normal eviction rules resume; this is **not a mandatory 15-minute socket disconnect**. Objects can also restart on deploys, runtime updates, or placement decisions. The design must persist desired subscriptions and recovery state, recreate readers, reconnect clients, and use durable scheduling for browser-independent work. `setInterval`, module globals, `waitUntil`, and process shutdown hooks cannot serve as durable orchestration. [C2][C7][C11]

Twitch's ordinary WebSocket disconnection requires reconnecting and recreating subscriptions; **events missed during that gap are not replayed**. Existing visible gaps must survive the port. Platform hosting removes home-PC outages but does not create lossless Twitch delivery. [T1]

#### Recommended transport strategy

1. **Owner-backed calls/giveaways:** investigate EventSub webhooks as the preferred hosted transport. Webhook headers retain message IDs and nanosecond timestamps; ban events retain permanent-ban identity. Signed events can be durably accepted into the appropriate channel Object before acknowledging Twitch.
2. **Personal chat and private moderation:** preserve actor-specific authorization. Retain outbound WebSockets where required for functional parity; use webhooks only where that actor has the required grants and channel relationship.
3. **Browser delivery:** a hibernating incoming WebSocket can replace SSE while retaining the existing epoch/revision/snapshot protocol. If SSE is retained initially, explicitly include its active Object time in the cost model.

**Webhooks are not a transparent replacement for every chat subscription.** They are created with an app access token, backed by the necessary user grants. For `channel.chat.message`, app-token subscriptions additionally need `user:bot` and either the broadcaster's `channel:bot` grant or moderator status. Thus a personal client reading arbitrary channels may still need user-token WebSockets. Reauthorization and a subscription-by-subscription scope matrix are migration work, not an assumed feature reduction. AutoMod/moderation webhook examples exist, but actor-private handling and live permission-loss behavior still need testing. [T2][T3][T4]

Webhook ingress must verify the HMAC over the raw body, reject replay/invalid subscriptions, preserve event timestamps without millisecond truncation, tolerate duplicates/out-of-order delivery, and acknowledge quickly **after durable acceptance**. Handle verification and revocation notifications as well as regular events. Twitch retries are finite in effect: repeated callback failures can revoke the subscription. Monitoring and reconciliation remain necessary. [T2][T3]

Do not automatically retry a giveaway announcement, moderation mutation, or chat send whose delivery is uncertain. Preserve the current distinction between a saved result and its separately recorded announcement outcome. Durable alarms are at-least-once and must not accidentally reroll or resend. [C11]

#### Concrete auth, SDK and ordering work

- **OAuth state is currently an in-memory Map.** Begin/callback requests may hit different isolates. Persist the single-use digest, browser/profile binding and expiry, then consume atomically. Browser sessions and account revisions must remain authoritative across async checks. (`src/domain/twitch/auth/twitch-auth-service.ts:38–154`.)
- **Refresh serialization and revocation callbacks are process-local.** Give one account authority ownership of refresh for each application/Twitch-user pair, retain revision compare-and-swap, and propagate authorization changes to channel readers. Persist maintenance deadlines instead of depending on the 30-minute process interval. (`src/domain/twitch/auth/twitch-auth-service.ts:167–239,272–337`, `src/server/twitch-runtime.ts:165–201`.)
- **Twurple 8.2.0 needs a real workerd smoke test.** Its connection packages have browser and Node exports; Node uses `ws`, while browser code uses global WebSocket. Cloudflare's improved Node compatibility does not prove the selected bundle, timers and SDK reconnect paths work. The raw owner adapter already has a socket-factory seam. (`src/adapters/twitch/events/twitch-channel-source.ts:71–75`; [C19].)
- **Current requested scopes omit both bot scopes.** Webhook chat needs deliberate reconsent; Ghost/Member B's application permissions do not create Twitch moderator status. App-token validation should be a separate server capability from existing user-identity validation. (`src/domain/twitch/moderation/twitch-moderation.ts:167–180`, `src/adapters/twitch/auth/twitch-identity.ts:6–15`.)
- **Webhook arrival order is not event-time order.** Current rendered-chat clear operations remove retained messages but lack an event-time clear fence; a delayed pre-clear webhook could reappear. Add clear fences and durable upstream IDs for moderation events before claiming transport parity. (`src/domain/twitch/chat/twitch-chat-service.ts:105–149`, `src/adapters/twitch/moderation/twitch-moderation-events.ts:164–181`.)
- **Rehydration is not an upstream outage.** Existing collector restart logic advances intake fences. Do not run that logic on every harmless hibernation while webhook subscriptions remain healthy. Preserve actual gap provenance and round/generation fences.
- **AutoMod decisions require an observed actor/channel hold.** Do not restore old holds as immediately actionable without provenance, settled-message tracking and revalidated permissions. (`src/domain/twitch/moderation/twitch-moderation-service.ts:38–48,77–121,317–350`.)
- **SSE currently samples every 250 ms and rechecks session roughly once/second.** Do not translate these local reads into remote D1 loops. Put delivery beside its authoritative bounded state, preserve slow-client/admission limits, and measure connected duration. (`src/api/twitch/twitch-auth-api.ts:172–281`.)

Twitch allows three enabled WebSocket connections per application/user tuple. Today's rendered chat + owner feed + moderation can already occupy all three; running old and new collectors concurrently during testing/cutover can exceed that limit. Use a separate staging setup and transfer ownership deliberately. [T1]

Giveaway claim timers are browser calculations from saved timestamps, not a need for one server alarm per winner. Calls and giveaways also have different client recovery behavior: giveaway operation IDs survive reload in session storage; current call-draw uncertainty is held in React state. Preserve the documented guarantees rather than assuming both already behave identically. (`src/client/giveaways/giveaway-winner.tsx:5–39`, `src/client/giveaways/use-giveaway.ts:17–40`, `src/client/twitch/calls/use-game-call-pool.ts:60,123–149`.)

### 2. CSV imports need a real atomic publication design

The current advertised input limit is **20 MiB / 200,000 bet rows**; wallet imports allow **20 MiB / 100,000 rows**. The importer promises that malformed input/equal-revision conflicts reject the whole import, stale revisions are ignored, and records missing from a later export remain stored. Preview does not reserve the database state. (`src/domain/ledger/rainbet-csv.ts:38–78`, `src/domain/wallet/wallet-ledger.ts:129–155`.)

Workers has **128 MB per isolate**, shared across concurrent requests. A 20 MiB text file can expand substantially into strings, parsed rows, validation objects, merge maps and SQL bindings. Upload acceptance under the network body limit does not prove the importer fits in memory. More CPU allowance does not provide more RAM. [C2]

D1 and DO SQLite both document **100 bound parameters per SQL query**. D1 also documents a **30-second query/batch limit** and 1,000 queries per Paid invocation; general Workers subrequest documentation now allows more. Use the stricter D1-specific bound until verified, rather than assuming the general increase removed it. [C2][C4][C18]

The present bet insertion batch has **250 rows × 11 columns = 2,750 parameters**. Matched-ID reads reach 501 parameters and FX insert batches reach 1,250. History search can also exceed the ceiling. Catalog refresh can perform up to 25,000 individual upserts in a local transaction. These are concrete adapter changes, not merely theoretical limits. (`src/storage/ledger/local-bets.ts:85–95,143–163,197–207`, `src/storage/fx/local-fx.ts:25–35`, `src/storage/catalog/local-game-catalog.ts:151–161`.)

Both hosted SQLite products also document a 2 MB row/value ceiling and a 50-byte `LIKE`/`GLOB` pattern ceiling. Check large hunt snapshots and existing search inputs; preserve supported behavior with query/storage changes rather than silently truncating data. [C4][C18]

D1 `batch()` is transactional, but several successful chunks plus a final “complete” flag are not an atomic import: readers would already see partial writes. Likewise, an earlier revision check does not protect later independent commits. A conditional UPDATE matching zero rows does not itself fail the SQL batch; related audit/overlay writes must also be guarded or force an atomic rejection. [C10]

For preserving the current maximum input size, the candidate is:

```text
Authenticate/authorize upload
 -> stream original bytes to private R2
 -> durable import job + bounded parser/validation chunks
 -> staged effective owner history, preserving unmentioned old records
 -> recheck source revisions, owner-wide money bounds, and owner generation
 -> atomic publication of generation + import audit
 -> invalidate revision-keyed report caches
 -> expire upload/staging after receipt retention requirements are met
```

Every reader must honor the publication boundary. A durable job must recover after a crash between a database write and queue acknowledgement. Concurrent imports must either serialize through publication or reject/replan against a changed owner generation. A fully bounded single-transaction implementation may be simpler if real hosted measurements prove the accepted size fits; silently shrinking the current supported limit is a product change.

## Cost: what the existing $5 actually covers

All figures checked against current vendor pages. Included quotas are not a hard bill cap. The actual incremental bill is:

```text
cost(existing account usage + this project) - cost(existing account usage)
```

| Meter             | Monthly included usage                        | Overage                                                                   |
| ----------------- | --------------------------------------------- | ------------------------------------------------------------------------- |
| Workers           | 10M requests; 30M CPU-ms                      | $0.30/M requests; $0.02/M CPU-ms                                          |
| Static Assets     | Asset requests and asset storage              | Ordinary asset serving is free; Worker execution is separately metered    |
| D1                | 25B rows read; 50M rows written; 5 GB storage | $0.001/M reads; $1/M writes; $0.75/GB-month                               |
| DO compute        | 1M requests; 400,000 GB-seconds               | $0.15/M requests; $12.50/M GB-seconds, with documented rounding           |
| DO SQLite storage | 25B rows read; 50M rows written; 5 GB-month   | $0.001/M reads; $1/M writes; $0.20/GB-month                               |
| R2 Standard       | 10 GB-month; 1M Class A; 10M Class B          | $0.015/GB-month; $4.50/M A; $0.36/M B, with rounding                      |
| Queues            | 1M operations                                 | $0.40/M operations; normally three operations per small delivered message |
| Workers Logs      | 20M events, seven-day retention               | $0.60/M events                                                            |

Sources: [C1][C3][C5][C12]. Workers/D1/R2 do not add ordinary egress-bandwidth charges. Avoid enabling the separately billed Workers Caching feature merely to serve already-free static assets. R2 is separately activated; use Standard rather than Infrequent Access for transient staging.

### DO duration is the main small-project cost trap

Cloudflare's current examples bill each active Object at **0.128 GB**, irrespective of actual memory use. Multiple sockets in the same Object share its duration; separate Objects add together. Duration is wall time, including non-hibernatable waiting, not just CPU.

```text
included Object-hours = 400,000 / 0.128 / 3,600 = about 868 hours/month
monthly GB-s = Object count × hours/day × 30 × 3,600 × 0.128
duration overage = ceil(max(0, monthly GB-s - 400,000) / 1,000,000) × $12.50
```

**Important:** the current pricing page explicitly rounds excess duration up to the next million GB-seconds. Do not assume a tiny excess costs only a few cents. [C5]

| Continuously billable workload, 30-day month |      GB-s | Extra DO duration | Existing base + duration only |
| -------------------------------------------- | --------: | ----------------: | ----------------------------: |
| 1 Object, 24/7                               |   331,776 |                $0 |                            $5 |
| 3 Objects, 8 hours/day each                  |   331,776 |                $0 |                            $5 |
| 3 Objects, 12 hours/day each                 |   497,664 |            $12.50 |                        $17.50 |
| 2 Objects, 24/7                              |   663,552 |            $12.50 |                        $17.50 |
| 3 Objects, 24/7                              |   995,328 |            $12.50 |                        $17.50 |
| 6 Objects, 24/7                              | 1,990,656 |               $25 |                           $30 |
| 10 Objects, 24/7                             | 3,317,760 |            $37.50 |                        $42.50 |

These rows exclude other Objects, requests, storage, jobs and existing account consumption. They are **Object-count examples, not user-count estimates**. One person's chat, owner collection and moderation can occupy different Objects if the topology splits them. Conversely, several authorized sockets can share one account Object without merging their permissions.

Do not close collectors just to meet the eight-hour example: calls retain ban monitoring when stopped, and giveaway collection is server-owned until reset. Automatic “offline means stop” would change current behavior.

### Small webhook-oriented scenario

An illustrative workload of three channels, each averaging one delivered event/second for eight hours/day, generates **2.592M webhook events/month**. At one DO invocation/event, this is $0.30 of DO request overage after the 1M allowance and rounding. At an assumed 20 ms of occupied DO time/event, event handling consumes only about 6,636 GB-s. The webhook Worker requests remain below 10M.

That makes **near-$5 hosting plausible**, but this is not a full-app forecast. Add browser/OBS/API traffic, actor WebSockets or SSE, private-feed fan-out, token refresh, log events, import work, retained storage and other account use. At ten times this event rate, webhook invocation and write costs grow even though there are still only three channels. Event-driven architecture reduces idle cost; it does not make high-volume chat free.

### OBS and data growth

- One two-second polling source makes **432,000 requests/month at eight hours/day**, or **1.296M at 24/7**. Three always-open sources make 3.888M. A DO hop adds its own request meter; indexed D1 reads have a different meter.
- **Twitch audience size is not OBS request count.** Viewers see the encoded stream; the OBS browser source makes the requests. Public direct embeds/tabs would add independent clients.
- D1 bills rows scanned, not only rows returned. Index maintenance, staging and cleanup also count as writes. Do not persist a complete pool document or the entire chat history per message.
- D1's 5 GB included storage and 10 GB/database maximum are different thresholds. Above 5 GB there is storage overage; approaching 10 GB requires sharding or a different storage arrangement.
- As a planning sensitivity, 1M retained bets at 1 KB/bet including indexes is roughly 1 GB. This is an assumption, not a measurement of the private DB; audit, wallet data, staging and backups add to it.
- Growth beyond the current three profiles also needs application work: `src/domain/ledger-profile.ts` fixes IDs and response bounds to Ghost, Member A and Member B. Cloudflare autoscaling does not add account provisioning or remove these product bounds.

## Reliability and performance assessment

Existing local evidence: the September 20 synthetic fixture contains **209,570 bets**. Report latency was 45.33 ms first-in-sequence / 0.42 ms warm median; full timeline 232.22 ms / 6.44 ms; workspace 118.73 ms / 0.05 ms. Workspace ran first and warmed report buckets. Browser readiness was 965 ms under simulated 10 Mbps/50 ms networking. These figures show how much today's fast paths benefit from a persistent process. (`specs/performance-audit.md:239–281`.)

The September 23 Twitch fixture ran ten minutes and delivered 99,070 synthetic messages, with report HTTP p95 of 3.27 ms and 1,000-row import p95 of 48.86 ms. Reported 13.04–16.38 MB heap is **browser heap**, not server/import memory. Neither fixture establishes a maximum-size hosted import or workerd performance. (`specs/twitch-chat-research.md:435–462`.)

| Area                         | Expected outcome                                                                                                    | What must be demonstrated                                                             |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| Desktop independence         | Clear improvement: computer sleep, restarts, dev sessions and home connectivity stop taking the hosted service down | Entire Twitch collection and import lifecycle runs without a browser or local process |
| Static frontend / OBS assets | CDN delivery and managed TLS fit well                                                                               | Real remote load/asset routing; separate private and public surfaces                  |
| Financial reports            | Potentially good; not necessarily faster than local SQLite                                                          | Cold/warm p50/p95, query counts, rows scanned, Worker CPU and peak memory             |
| Live calls/giveaways         | Channel-local transactions and receipts are a strong DO fit                                                         | Duplicate/out-of-order events, deploy/reconnect, uncertain commands and role loss     |
| Data recovery                | D1 Paid and DO SQLite provide 30-day point-in-time recovery                                                         | Complete export/restore drill, including actor grants and operation receipts          |
| Growth                       | Workers scales stateless requests; independent channel/owner Objects scale horizontally                             | Hot-channel queueing and single-DB throughput, not only aggregate user count          |

State is not magically local to every user: a D1 primary and each Durable Object live in a particular location. Long chains of sequential database/RPC calls can be slower than today's same-process SQLite. Use deliberate placement, bounded/batched reads and report projections. DO location hints are best-effort and existing Objects do not currently relocate dynamically. [C4][C9][C14]

Specific performance work:

- Cold reports currently scan the owner to produce game/provider/currency/status/day buckets, then apply filters in JS. Revisioned daily rollups are a promising improvement if hosted measurements justify them; corrected bets must update both their old and new buckets. (`src/storage/ledger/local-report-rows.ts:15–87`.)
- Timeline output is capped at 1,500 points, but preparation can load/sort 100,000 bets and build Decimal-valued prefixes. Small responses do not imply small Worker heaps. (`src/domain/ledger/game-timeline.ts:118–175,247–268`.)
- Wallet history/import audit reads are unbounded; use targeted merge lookups and server pagination for growth. Hunt histories return full JSON snapshots, each potentially containing 500 bonuses: verify encoded row size against hosted limits. (`src/storage/wallet/local-wallet.ts:30–100`, `src/storage/hunts/local-bonus-hunts.ts:116–127,177–211`.)
- Calls persist whole-pool JSON and giveaway receipts can contain up to 5,000 candidates. Verify worst-case UTF-8 byte size against the row limit and normalize/chunk where necessary; element-count bounds alone are insufficient. (`src/storage/twitch/calls/local-game-call-pools.ts:65–69`, `src/domain/twitch/giveaways/giveaway.ts:86–131`.)
- Ante reference data contributes about 1.73 MB of source eagerly imported by its API. Measure bundled startup time rather than inferring it from source size. (`src/api/ante-prices/ante-prices-api.ts:1–3`.)

Point-in-time recovery improves recovery options, but restoring D1 rewinds the entire database. Cross-store restores need a consistent recovery procedure, including preventing old jobs or restored announcement records from replaying external actions. Keep retained exports in private R2 and a separately protected backup copy if independent disaster recovery is required. Same-account R2 is not independent of account deletion/compromise. D1 exports can block database requests; schedule them accordingly. [C8][C13][C15]

Keep the current verified Access actor mapping for a small private launch. Preserve separate Twitch identity and fresh moderator checks. OBS must retain its narrow token-checked public routes; Twitch webhooks need their own HMAC-authenticated ingress. Neither should receive dashboard-wide Access bypass. Hosted identity growth can be designed separately rather than adding a new login provider merely to move the runtime.

OBS token authorization, source-target selection and hunt projection currently share a SQLite snapshot. Keep these reads coherent in the hosted adapter. Preserve its current last-good-frame behavior on transient failures and immediate clearing for invalid credentials; the token remains in the URL fragment and subsequent Authorization header. (`src/storage/overlays/local-hunt-overlays.ts:187–207`, `src/overlay/hunt-overlay-client.ts:23–100`.)

## Alternatives and overall value

| Option                                        | Assessment                                                                                                                                                                                                                                                                      |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Full Cloudflare-native port**               | Best match for using managed Cloudflare primitives and scaling independent channels. Potentially little incremental cost, but the most significant application work.                                                                                                            |
| **Cloudflare Tunnel to current desktop**      | Already-compatible publication path, but does not achieve the goal of turning off the desktop.                                                                                                                                                                                  |
| **Bun on a small VPS, fronted by Cloudflare** | Lowest application-porting effort: keeps native SQLite, Twurple and process lifetime. Adds server maintenance and a separate VM bill. A published reference is DigitalOcean's $6/month 1 GiB or $12/month 2 GiB Basic VM, before backups; actual sizing needs measurement. [A1] |
| **Cloudflare Container running Bun**          | Supports the runtime, but current local disk is ephemeral across sleep/restart. It cannot safely hold the only ledger SQLite copy. Memory/disk/CPU plus Worker/DO meters also apply. Not a drop-in durable hosting solution. [C16][C17]                                         |

If the main objective is simply getting the current application off the desktop quickly, the VPS has the strongest short-term effort/payoff. If the objective is a Cloudflare-native service with managed persistence and channel-level scaling, the port is meaningful. Saving a few dollars of VM cost alone would not justify several weeks of migration engineering.

## Proposed implementation sequence

Planning estimates for one engineer familiar with the project; not delivery commitments. Current functionality is the acceptance baseline.

| Stage | Deliverable                                                                                                                                          | Effort         | Depends on |
| ----- | ---------------------------------------------------------------------------------------------------------------------------------------------------- | -------------- | ---------- |
| 1     | Disposable synthetic workerd/D1/DO slice: one full-size atomic import plus one durable Twitch event/receipt/reconnect path; collect billable metrics | L–XL, 2–4 days | —          |
| 2     | Worker composition, static dashboard/OBS assets, existing Access actor resolution, secrets/bindings and separate environments                        | L, 1–3 days    | 1          |
| 3     | Hosted storage adapters, bounded report/query/cache behavior, recoverable full-size bet/wallet imports, hunt/overlay atomicity                       | XL, 5–10 days  | 1–2        |
| 4     | Twitch actor/channel Objects, transport/scope parity, token lifecycle, delivery/snapshots, calls/giveaways/moderation                                | XL, 5–10 days  | 1–2        |
| 5     | Hosted load/restart/recovery tests, complete data-migration rehearsal, brief controlled cutover and observation                                      | XL, 3–5 days   | 3–4        |

Indicative total: **16–32 engineer-days**, roughly **3–7 working weeks**. Library compatibility, full-size import design, and live Twitch grant/transport testing could extend it. A partial dashboard prototype is much smaller but does not establish full-project feasibility.

### Boundary and execution sketches

Keep the existing API/domain vocabulary and result types. Raw Worker bindings belong in composition/storage adapters. A full implementation spec should name exact APIs after stage 1; this assessment does not declare speculative domain interfaces as existing code.

```text
HTTP command
 -> validate existing request schema + resolve Ledger/Twitch actor
 -> authorize requested profile/channel
 -> owner/channel adapter
 -> receipt lookup before revision rejection where existing commands require it
 -> bounded transaction: state + revision + receipt
 -> existing parsed response DTO

Twitch notification
 -> transport authentication + envelope parsing
 -> normalized event with source ID, original channel, nanosecond order and generation
 -> authorized actor/channel Object
 -> duplicate/order fences + giveaway-keyword precedence + eligibility update
 -> durable state/receipt/inbox commit
 -> bounded browser revision delta or full reconnect snapshot

Public OBS read
 -> source-token verification
 -> authoritative saved source target + saved hunt projection
 -> public-only response
```

Durable imports need an explicit job state such as `staged → validating → ready → publishing → committed`, with typed rejection/cancellation outcomes and a durable operation ID. Transitions and published generation must be database-owned; an expired browser request does not undo or duplicate a commit. Announcements remain an independent persisted outcome after a draw.

### Verification gates, delivered as vertical slices

1. Existing owner isolation and exact-money report through a real Worker + hosted storage adapter; then one valid import and one late-conflict rejection with no partial visibility.
2. Full 20 MiB/200k-row boundary, repeated overlapping exports, owner-wide monetary limits, concurrent imports and interruption between chunks; verify all previous source records and audit semantics.
3. Hunt creation/reopen/archive/delete and overlay target changes remain atomic; stale revisions reject; rotated/disabled source URLs stop working; public responses contain only the overlay projection.
4. One call/giveaway command persists its result and receipt; lose the response and retry after an Object restart; the same saved result is returned rather than another draw.
5. Duplicate/reordered chat and permanent-ban/unban notifications, delayed old-round work, full retained bounds and overload preserve current eligibility and visible gaps.
6. Actor token refresh/revocation, session expiry, moderator loss and private-buffer clearing survive eviction; external actions with uncertain delivery are not retried automatically.
7. Reconnect/hibernate/deploy while browsers are disconnected, then recover snapshots; verify collection continues through the expected period and compare active-duration metrics against the model.
8. Replay the existing synthetic ledger/Twitch load fixtures against the hosted boundary, including concurrent imports/reports and foreground browser input timing. Measure both cold and warm behavior.
9. Restore a migrated backup and reconcile counts, exact totals, revisions, winners, receipt identities and source targets before allowing writes.

Keep Bun tests for portable domain logic. Add real workerd/storage-boundary coverage for the hosted adapter; passing the existing Bun-only suite cannot prove platform compatibility.

### Cutover outline

1. Rehearse with synthetic data and a separate staging namespace/Twitch setup.
2. Take a consistent SQLite backup using the backup API or `VACUUM INTO`.
3. Migrate the complete application table inventory, mapping each to its chosen canonical store (24 declared tables at follow-up, including new chat workspace/log tables). Preserve Member A's `local-owner` key, source IDs, Unicode, exported clock, exact money, pinned hunt FX, revisions, encrypted grants and command receipts.
4. Configure existing encryption keys as Worker secrets where preserving encrypted records/OBS links; register the hosted Twitch callback. New app IDs or key changes require an explicit reauthorization/re-encryption plan.
5. Pause local writes and transfer collector ownership in a controlled window. Reconcile final state, then route the stable dashboard/OBS hostnames to the hosted service.
6. Keep a read-only local recovery copy. A rollback after new cloud writes requires reconciling those writes; pointing DNS back to the old DB alone would discard them.

## Open decisions and evidence required

| Question                                                                                            | Owner / resolution                                                                                      |
| --------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| How much of the account's Workers/DO/D1/R2 allowance is already consumed?                           | Operator: inspect current billing/usage before estimating incremental spend precisely.                  |
| Which personal chat subscriptions require arbitrary-channel WebSockets, and which can use webhooks? | Migration spike: map every current subscription and exercise actual grants/roles.                       |
| Does full-size atomic ingestion fit D1 cleanly, or is owner-local DO SQLite substantially simpler?  | Migration spike: test real transaction/visibility behavior and memory, then select one canonical store. |
| What peak reader/object hours and event rates represent actual use?                                 | Staging telemetry: measure collectors, actor readers, SSE/WS delivery and maintenance together.         |
| What are acceptable p95 response/reconnect times?                                                   | Compare hosted measurements with current local/remote use; agree targets before production cutover.     |
| When does growth require more than the three fixed profiles?                                        | Product decision: separate account provisioning/permissions work from infrastructure capacity.          |

**Go/no-go recommendation:** proceed with stage 1. Commit to the complete Cloudflare-native migration if full-size import correctness and browser-independent Twitch recovery pass and measured active Object time fits an acceptable incremental bill.

## Sources

- [C1 — Workers pricing, assets, Queues and Logs](https://developers.cloudflare.com/workers/platform/pricing/)
- [C2 — Workers limits and lifetime](https://developers.cloudflare.com/workers/platform/limits/)
- [C3 — D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)
- [C4 — D1 limits and single-primary throughput](https://developers.cloudflare.com/d1/platform/limits/)
- [C5 — Durable Objects pricing and rounding examples](https://developers.cloudflare.com/durable-objects/platform/pricing/)
- [C6 — Durable Objects WebSockets and hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
- [C7 — Durable Object lifecycle and outbound connections](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/)
- [C8 — DO SQLite transactions and point-in-time recovery](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/)
- [C9 — D1 read replication and consistency](https://developers.cloudflare.com/d1/best-practices/read-replication/)
- [C10 — D1 batch and Sessions APIs](https://developers.cloudflare.com/d1/worker-api/d1-database/)
- [C11 — Durable Object alarms and retries](https://developers.cloudflare.com/durable-objects/api/alarms/)
- [C12 — R2 pricing](https://developers.cloudflare.com/r2/pricing/)
- [C13 — D1 Time Travel and backups](https://developers.cloudflare.com/d1/reference/time-travel/)
- [C14 — Durable Object data location](https://developers.cloudflare.com/durable-objects/reference/data-location/)
- [C15 — D1 SQLite import/export constraints](https://developers.cloudflare.com/d1/best-practices/import-export-data/)
- [C16 — Containers persistence and runtime FAQ](https://developers.cloudflare.com/containers/faq/)
- [C17 — Containers pricing](https://developers.cloudflare.com/containers/platform/pricing/)
- [C18 — Durable Objects limits](https://developers.cloudflare.com/durable-objects/platform/limits/)
- [C19 — Workers Node.js compatibility](https://developers.cloudflare.com/workers/runtime-apis/nodejs/)
- [C20 — Static Assets billing](https://developers.cloudflare.com/workers/static-assets/billing-and-limitations/)
- [T1 — Twitch EventSub WebSockets, loss and reconnect](https://dev.twitch.tv/docs/eventsub/handling-websocket-events/)
- [T2 — Twitch webhook verification and delivery](https://dev.twitch.tv/docs/eventsub/handling-webhook-events/)
- [T3 — Twitch subscription authorization and limits](https://dev.twitch.tv/docs/eventsub/manage-subscriptions/)
- [T4 — Twitch subscription-specific scopes and transports](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#channelchatmessage)
- [A1 — DigitalOcean Basic VM and backup pricing](https://www.digitalocean.com/pricing/droplets)
