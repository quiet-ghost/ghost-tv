# Cloudflare migration for the three-person team

> **Superseded (2026-11-10):** the current direction is [Standalone host](standalone-host.md): every install runs its own local service, with a Rune client and OpenTunnel pairing. This document is retained as decision history.

Date: 2026-10-04. Status: proposed architecture and cost assessment; implementation starts with an isolated development/feasibility slice.

## Summary

**Move the current application to Workers, preserve the three existing identities and permissions, and keep Twitch collection cloud-owned.** Reuse React, Hono, domain rules and existing test scenarios. Bun remains the package manager/build tool/domain-test runner; production execution moves to workerd.

For this fixed-size team, first evaluate **one bounded team Twitch Durable Object**, with financial processing outside it. One continuously active Object can fit the existing Workers Paid duration allowance. A per-account/channel split is the fallback if runtime or load tests require it; three continuously active Objects add **$12.50/month in duration**, six add **$25/month**, before other usage.

Build **local synthetic development and separately deployed synthetic staging first**. The production service must remain independent of the developer's computer and development changes.

### Confirmed scope

- Today's dashboard, manual financial imports/reports, hunts, OBS widgets, Twitch chat/moderation, calls and giveaways.
- Ghost, Member A and Member B retain their current feature-specific permissions and data ownership.
- Start with continuous collection while configured/enabled, even with every client closed. Reconsider activity gating only after observing cost; no automatic stop/reset at a spending threshold.
- The existing **$5/month Workers Paid subscription** is already paid. Evaluate incremental usage charges, including hosted staging, against its remaining allowances.
- Consider a later Windows/Linux standalone client using the same backend. Its packaging, native OBS control and the broader automation platform are separate deliveries.
- Development uses dummy data and cannot acquire production storage or Twitch-effect capability through the normal dev/test workflow.

This narrows the immediate work from the [larger desktop/automation proposal](cloudflare-streamer-platform-research-2026-09-29.md). It also supersedes the app-use-only collection assumption in [activity-gated hosting](desktop-cloud-activity-options.md) for this migration. The [full-project assessment](cloudflare-full-project-migration.md) remains useful background on import, transaction and Twitch constraints.

## Current state and migration seams

There is no existing Workers deployment target or D1 adapter in `package.json`. The Hono API already injects storage, actor resolution, FX, clock, catalogue, overlays and Twitch services (`src/api/ledger-api.ts`). The largest changes are the composition roots and persistence/lifecycle adapters, not the UI.

Current source declares **24 application tables and ten migrations**: ten non-Twitch tables and fourteen Twitch/auth/chat/call/giveaway tables (`src/storage/ledger-schema.ts`, `migrations/meta/_journal.json`). This is a source inventory, not an inspection of private database contents. Financial storage contracts already return promises; Twitch storage contracts are synchronous. Keep those synchronous services beside Object-local SQL and make the outer Worker-to-Object boundary asynchronous.

- `src/storage/local-ledger.ts` opens Bun SQLite and applies filesystem migrations. Hosted storage needs its own adapters and migration ownership.
- `src/storage/ledger/local-bets.ts` re-reads current rows and **owner-wide** monetary totals inside the import transaction. Preserve that atomic merge, including stale/equal-revision behavior.
- `src/storage/hunts/local-bonus-hunts.ts` commits hunt lifecycle and overlay-target changes together. Keep both in the same canonical database.
- `src/server/twitch-runtime.ts` owns readers, collectors, maintenance timers and shutdown. Objects need durable desired state and restart recovery instead of process lifetime.
- `src/domain/twitch/auth/twitch-auth-service.ts` now provides thirty-day browser sessions, renewed at most daily by authenticated status checks. Preserve this behavior, encrypted grants, refresh serialization and revocation fences. Its pending OAuth state is still an in-memory Map and must become durable.
- `src/server/local-settings.ts` and `vite.config.ts` can load private local configuration even during builds. Hosted builds must be independent of this path.

The default `data/ledger.sqlite` file is **93,089,792 bytes (0.0931 GB)** by filesystem metadata on this date. Its WAL is 24,752 bytes. No database was opened to obtain these sizes. This is a useful small-storage baseline, not proof of the configured live DB path, row counts, hosted schema size or future growth.

## Recommended architecture

```text
Three browsers / future standalone clients
  -> hostname-based Cloudflare Access
  -> dashboard Static Assets + Hono API Worker
       -> D1: financial history, wallets, hunts + overlay targets, catalogue, FX
       -> team Twitch Durable Object: bounded realtime/auth/collection state
       -> private R2: staged original imports and retained exports
       -> durable import jobs only where bounded ingestion requires them

Twitch EventSub WebSockets -> team Twitch Object
Optional verified webhooks -> narrow ingress -> owning Twitch state

OBS -> separate public widget Worker/assets
    -> narrow token-checked hunt projection, not dashboard/private APIs
```

### Why start with a team Object?

The current installation already coordinates these three people in one Twitch runtime. A **team-scoped realtime Object** preserves that ownership and keeps synchronous auth/call/giveaway storage operations local to one transactional SQLite database. It avoids introducing an opaque-session directory and distributed token-refresh coordination merely to separate three accounts.

This Object owns Twitch coordination only: **financial imports/reports, catalogue refresh and static asset delivery stay outside its event loop**. Keep only the bounded matching data needed by calls inside Twitch execution. Existing services remain separate modules composed by the Object, rather than becoming one large class. It must preserve account/channel keys and every authorization check; physical co-location never grants access to another person's private moderation, logs or credentials.

The trade-off is shared event-loop/memory capacity and a shared Twitch restart boundary. Prove the three-actor maximum configured workspace, private feeds and burst workload under workerd's 128 MB isolate limit. If this fails, use account/channel Objects with explicit authoritative routing and repeat the cost model. Do not pick a global Object for a future public multi-team product; a team is the deliberate coordination boundary here.

The current maximum live-chat retention alone is **3 actors × 12 channels × 1 MiB = 36 MiB serialized**, before JS object overhead, SDKs, metadata caches, queues and private feeds. Three account Objects could each also own that account's broadcaster collection; six Objects are not automatically required. Splitting saved archives must also preserve today's observed-deletion redaction across actor archives while keeping archive reads actor-private (`src/storage/twitch/chat/local-chat-logs.ts`).

### Canonical state

| State                                                          | First candidate owner                             | Required guarantee                                                                                 |
| -------------------------------------------------------------- | ------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| Bets, wallet, import audit, FX, catalogue                      | D1                                                | Exact accounting, owner scope and atomic import publication                                        |
| Hunts and OBS target/token records                             | Same D1 database                                  | Revision guard, hunt change and target change commit together                                      |
| Twitch grants, hashed browser sessions, pending OAuth attempts | Team Twitch DO SQLite                             | One-use OAuth state; thirty-day renewal; refresh/logout/disconnect races retain current guarantees |
| Calls/giveaways, receipts, event-order fences                  | Team Twitch DO SQLite                             | Preserve owner-backed collection, permanent-ban identity, keyword precedence and receipt recovery  |
| Chat preferences, watched channels and opt-in saved logs       | Actor-keyed rows in Twitch storage                | Existing per-actor retention, deletion and purge rules                                             |
| Rendered chat/private feed buffers                             | Bounded memory or explicitly bounded durable rows | Rehydration emits correct epoch/gap; no invented replay or unbounded archive                       |
| Original uploads and backup exports                            | Private R2 Standard                               | Scoped immutable objects; an upload alone never commits an import                                  |

D1 is the first financial-storage candidate, not a drop-in replacement for `bun:sqlite`. If its full-size import spike is substantially more complex than owner-local DO SQLite, choose a dedicated ledger-owner Object instead. That Object must remain separate from Twitch execution. Choose one financial authority, not a writable D1/DO mirror.

### Critical adaptations

1. **Imports:** current limits include 20 MiB/200,000 bet rows. Workers has 128 MB per isolate; D1/DO SQL statements allow 100 bound parameters. The current 250-row bet insert batches exceed that parameter limit. A D1 batch is transactional, but several committed chunks do not create an atomic import. Prove bounded parsing/staging and atomic publication, or a bounded single-transaction alternative, including late conflicts and concurrent imports. [C4][C8][C9]
2. **Reports:** replace process-local array identity/cache invalidation with data revisions and bounded queries. Measure cold reports and timelines, not just warm local caches.
3. **Twitch lifecycle:** persist desired readers/subscriptions, pending login attempts and maintenance deadlines. Restore after deploy/eviction without a browser visiting first. Timers, Maps and graceful shutdown are insufficient as durable ownership.
4. **Transport:** first prove the existing user-token WebSocket behavior in workerd. Twurple's Bun tests do not prove Workers compatibility. Outbound Twitch sockets cannot hibernate; incoming browser sockets can. Preserve the current snapshot/delta protocol, with hibernatable browser WebSockets where useful. [C5][C6]
5. **Webhooks:** an optional optimization for supported owner/moderator subscriptions, not a universal replacement for arbitrary-channel chat. App-token chat subscriptions additionally require `user:bot` and either broadcaster `channel:bot` consent or moderator status. Preserve signed raw-body verification, source identity, nanosecond order and durable deduplication. [T1]
6. **Continuity:** Twitch does not replay events missed after an ordinary socket disconnect. Recover subscriptions and expose gaps; do not promise zero-loss collection. Keep the three-connections-per-client/user limit in the staging/cutover plan. [T2]
7. **Storage edges:** check the hosted 2 MB row/value limit against full hunt/pool/receipt payloads, and the 50-byte SQL `LIKE` pattern limit against current longer chat-log searches. Returning `LedgerResult.error` from a transaction callback does not itself roll back writes; preserve adapter-local rollback behavior. [C4][C17]

### Access and public surfaces

Keep the three-person email allowlist and existing verified Access-to-Ledger mapping. Member A retains `local-owner`; Member B's cross-profile import restriction and Ghost's explicit override remain. Twitch identity, pool permissions and actual moderator authority remain distinct.

Use **hostname-based Access** for the dashboard/staging hostnames: current Worker-level Access policies do not support WebSocket upgrades. Keep existing JWT verification at the application boundary; current `ctx.access` is not propagated through the Static Assets router or service bindings. Protect or disable alternate dashboard hostnames/version URLs as well. [C12]

OBS uses its own source-token authorization and a narrow read-only projection. A future webhook ingress uses Twitch HMAC authorization. Neither receives a blanket route into the private dashboard. Cloudflare Access session expiry is separate from the Twitch thirty-day session and must be checked during login testing.

## Costs above the existing $5 subscription

Prices checked against current official pages on 2026-10-04; USD before tax. Included allowances are shared by this project's production/staging workloads and other projects in the account. Account billing/remaining allowances were not available through the connected tools.

```text
incremental bill = bill(existing usage + this project's prod + staging)
                 - bill(existing usage)
```

There is **no second $5 charge per Worker, environment or team member** when using the existing paid account. R2's Standard free tier is separately offered; it is not a second Workers subscription. Domain renewals, external CI and future desktop signing are separate costs.

| Meter                   | Monthly allowance                           | Overage                                                        |
| ----------------------- | ------------------------------------------- | -------------------------------------------------------------- |
| Workers HTTP execution  | 10M requests; 30M CPU-ms                    | $0.30/M requests; $0.02/M CPU-ms                               |
| Workers Static Assets   | Ordinary asset requests/storage included    | Dynamic execution remains metered                              |
| Durable Objects compute | 1M requests; 400,000 GB-s                   | $0.15/M requests; $12.50/M GB-s, with documented unit rounding |
| DO SQLite               | 25B rows read; 50M rows written; 5 GB-month | $0.001/M reads; $1/M writes; $0.20/GB-month                    |
| D1                      | 25B rows read; 50M rows written; 5 GB       | $0.001/M reads; $1/M writes; $0.75/GB-month                    |
| R2 Standard             | 10 GB-month; 1M Class A; 10M Class B        | $0.015/GB-month; $4.50/M A; $0.36/M B; unit rounding applies   |
| Queues, if required     | 1M operations                               | $0.40/M; normally three operations per delivered small message |
| Access                  | Free offering for teams under 50 users      | Three people fit, subject to existing seat usage/plan          |

Sources: [C1][C2][C3][C7][C13]. D1 and DO SQLite meters are distinct product usage; development and production do not each receive a fresh allowance. Avoid enabling paid Workers Caching merely for already-free Static Assets.

### Always-on duration scenarios

Cloudflare's examples bill each active Object at **0.128 GB**, independent of actual heap use. Multiple sockets in one Object share duration; additional Objects add duration. The included allowance is approximately **868 Object-hours/month**.

```text
GB-s = total active Object-hours × 3,600 × 0.128
duration overage = ceil(max(0, GB-s - 400,000) / 1,000,000) × $12.50
```

Thirty-day examples, assuming no other account usage. These are **duration charges only**, not complete bills:

| Production + hosted staging                         | Monthly GB-s | Added duration charge | Existing $5 + duration |
| --------------------------------------------------- | -----------: | --------------------: | ---------------------: |
| 1 team Object 24/7; local dev only                  |      331,776 |                    $0 |                     $5 |
| 1 team Object 24/7 + 80 staging Object-hours        |      368,640 |                    $0 |                     $5 |
| 3 production Objects 24/7 + 80 staging Object-hours |    1,032,192 |                $12.50 |                 $17.50 |
| 3 production + 1 staging Object, all 24/7           |    1,327,104 |                $12.50 |                 $17.50 |
| 3 production + 3 staging Objects, all 24/7          |    1,990,656 |                   $25 |                    $30 |
| 6 production Objects 24/7 + 80 staging Object-hours |    2,027,520 |                   $25 |                    $30 |

Eighty staging Object-hours could mean one Object running four hours on twenty development days. Local simulated workerd usage adds no Cloudflare runtime bill. A retained, inactive staging database has storage usage but does not need an always-running Object.

**Planning target:** one team Object plus modest dummy staging could stay near **$0–5 extra/month** if other meters remain within allowance. Keep **$15–30 extra/month** as an initial planning reserve if isolation/load requires a three-to-six-Object continuous topology. These are conditional scenarios, not a spending cap or measured forecast.

The rounding matters: a small duration excess can add $12.50. Existing account usage matters too: the 1,032,192 GB-s scenario adds $12.50 with unused allowance, but adds $25 if other apps already consume exactly the 400,000 included GB-s. Inspect actual account usage before choosing the operating budget.

### What could cost more

- **Chat persistence churn:** 1 message/second combined across recorded feeds for thirty days is 2.592M messages. At an illustrative four billed row writes/message, that is 10.368M writes. At 10 messages/second it becomes 103.68M writes, roughly **$54 beyond a 50M-write allowance**, before other usage. Four is a sensitivity assumption, not a measured adapter cost. Index maintenance, expiry/deletion and duplicate per-actor capture matter. A bounded archive caps storage, not monthly writes.
- **Unnecessary persistence:** write relevant feature transitions and bounded log rows; do not persist an entire chat buffer per incoming message. Measure existing whole-pool JSON writes and normalize where hosted row-size or performance limits require it. Keep saved logging opt-in under current rules.
- **OBS polling:** three sources polling every two seconds for eight hours/day make 1.296M requests/month; 24/7 makes 3.888M. Stream viewers do not each poll the widget. A DO hop has an additional request meter.
- **RPC, webhooks and logging:** a DO RPC invocation is a request; incoming WebSocket messages use Cloudflare's documented 20:1 request-billing ratio. Extra forwarding, alarms and browser polling still count. Sample operational logs; never log grants or raw financial uploads.
- **Storage:** the default local ledger's roughly 93 MB is well below the 5 GB included D1 allocation, but hosted indexes, import staging, opt-in logs, other projects and retained exports add usage. A D1 database has a separate 10 GB maximum. [C4]
- **Logging price change:** through November, Workers Paid includes 20M log events with $0.60/M overage. From **2026-12-01**, the published model changes to 50 GB ingestion + 12 GB-month storage, then $0.25/GB ingestion and $0.10/GB-month storage. Recheck before rollout if migration crosses that date. [C1][C14]

Track per-environment Object-hours, delivered events, persisted rows, Worker CPU, RPC counts and retention. Review the measured forecast before changing continuous collection. Configuration limits/alerts are operational controls, not an account-wide hard bill cap.

## Development and production isolation

| Environment       | Runtime/data                                                                        | External effects                                                                      | Purpose/cost                                                                    |
| ----------------- | ----------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| Local development | workerd + local D1/DO/R2 simulations; dedicated local state directory               | Synthetic Twitch/OAuth/FX/catalogue; unexpected provider calls reject                 | Daily coding, deterministic seed/reset; no cloud usage                          |
| Shared staging    | Separately deployed Workers, DBs, DO namespaces, buckets and any queues; dummy data | Synthetic by default; dedicated test-channel integration only when explicitly enabled | Three-person testing, hosted lifecycle/cookie checks; shares account allowances |
| Production        | Production-only resources and grants                                                | Real configured Twitch accounts/channels                                              | Stable current application and continuous collection                            |

### Required workflow

1. Introduce a **dedicated safe dev composition**. Current `dev:worktree` isolates its database/ports but can load live Twitch credentials; it is not the dummy environment requested here.
2. Make the cloud-dev launcher explicit about local simulation and its configuration. Disable Wrangler dotenv fallback and strip inherited app/deployment variables. Bun's `--no-env-file` alone does not control Wrangler/Vite's loading. Default dev requires no Cloudflare credentials or production configuration. [C10][C11]
3. Give staging/prod different physical D1 IDs, DO namespaces, R2 buckets, queues, service-binding targets, Access audiences, hostnames and encryption/source keys. An environment label or table prefix in one production DB is insufficient.
4. Validate resolved targets before seed/reset/migration/browser tests. Reject any production target from the dummy workflow. Fixture login/reset endpoints belong only to the fixture entrypoint; production cannot enable them through a request flag.
5. Reuse synthetic factories from `scripts/benchmarks/ledger-performance-fixture.ts` (209,570 bets, three profiles), `scripts/browser/smoke-browser.ts`, `smoke-twitch-browser.ts` and `smoke-hunt-overlay.ts`. Extract data generators from their Bun composition. Provide small/representative/stress presets, test identities and fake chat/moderation events. Never seed from copied real history or production grants.
6. Keep ordinary tests local. Browser smoke owns its own synthetic runtime and cannot accept an arbitrary production base URL. Hosted integration targets only staging and uses current migrations plus repeatable fake seed data.
7. For optional real Twitch tests, use a separate confidential Twitch application, separate grant-encryption key and **test accounts/channels**. Separate client IDs alone do not prevent a test from sending to a live production channel.
8. Keep production deployment credentials in the production release path, outside routine dev/staging jobs. Resource names are not credential isolation; validate the deploy token/account permission boundary before enabling hosted automation.
9. Promote reviewed code and migrations through staging to production. Do not promote the staging database. Preserve backward-compatible deployment/schema sequencing and rehearse restore before the data cutover.

Add `.dev.vars*` and environment-specific secret files to ignore rules while preserving the tracked `.env.example`. Keep private files outside emitted assets. Remove the current private-settings import from hosted builds before adding cloud credentials.

### Why a persistent staging environment?

It supports its own scheduled maintenance, queue consumers and fixed Twitch callback URL. Current Cloudflare branch Previews auto-isolate same-Worker DO namespaces, but D1/R2 isolation depends on the resources bound; queue consumers and Cron Triggers do not target Previews, and service bindings can target another Worker's production deployment. Old-style **Version URLs use production resources**. Use persistent staging first; optional branch Previews can be added with explicit safe bindings later. [C15][C16]

## Proposed contracts and execution flow

These are implementation sketches, not new APIs already present in the application. Retain owning domain schemas/result types and keep Cloudflare bindings at adapter/composition boundaries.

```ts
type HostedRuntimeMode =
  | {
      readonly kind: "fixture";
      readonly environment: "local" | "staging";
      readonly dataset: "small" | "representative" | "stress";
    }
  | {
      readonly kind: "twitch-integration";
      readonly environment: "staging";
      readonly allowedChannelIds: readonly TwitchUserId[];
    }
  | { readonly kind: "production" };

type HostedTwitchStatusPort = {
  status(
    sessionSecret: string | undefined,
    profileId: LedgerProfileId | null,
  ): Promise<
    LedgerResult<{
      readonly status: TwitchAuthStatus;
      readonly sessionMaxAgeSeconds: number;
    }>
  >;
};
```

The runtime mode is parsed from trusted deployment configuration, never selected by the request. Its tag alone does not prove isolation: resolved resource identities, fixture-only entrypoints and deployment credentials enforce it. The status contract mirrors today's server-only status/cookie-lifetime result; the HTTP route sends only `TwitchAuthStatus` and an HttpOnly cookie. Raw Twitch credentials never enter browser/desktop DTOs.

```text
Browser status / authorized Twitch command
 -> Access JWT + current browser secret -> parsed actor/command
 -> owning Twitch Object -> current session/grant/role checks
 -> domain service -> local guarded transaction / explicit provider effect
 -> parsed response or saved receipt; no automatic ambiguous-effect retry

OAuth begin -> durable hashed one-use attempt + browser/profile binding
 -> Twitch callback -> atomic attempt consumption -> validated encrypted grant
 -> hashed persistent browser session -> thirty-day cookie

CSV preview/commit
 -> actor + LedgerProfile.selectImport -> bounded original-byte upload
 -> parser/validation + canonical staged merge
 -> recheck current source revisions and exact owner-wide balances
 -> atomic publication + audit -> revision-based report invalidation

Twitch event / Object restart
 -> persisted desired subscriptions + current grant -> connection/reconciliation
 -> validated event with original channel/nanosecond order
 -> dedupe/generation/eligibility fences -> persist command state/receipt
 -> authorized bounded delivery; expose real gaps

Dummy seed/reset
 -> non-production target verification -> synthetic fixtures -> isolated stores
 -> same API/UI paths -> recorded fake effects, never production mutations
```

If import processing needs jobs, use one explicit durable job owner with staged/validating/ready/publishing/committed/rejected states. Queue redelivery recovers progress/receipts; a queued job is not permission to repeat a financial publication or Twitch message.

## Standalone client consideration

Keep one cloud backend and the shared React UI. A later Windows/Linux Electron or Tauri client can use the same parsed HTTP/realtime contracts. It does not need a writable local ledger, a local application server or its own authoritative Twitch collector.

During migration, keep API origin/session transport and realtime delivery behind the existing client HTTP/delivery seams. A bundled UI will need a deliberate system-browser login and one-use installation-bound session handoff; browser and desktop cookie stores are not automatically shared. Cloudflare service tokens, Twitch client secrets and grant-encryption keys stay off the client. Desktop session issuance must retain the three-person application allowlist as well as Twitch identity.

Packaging/updaters/signing and two-OS testing add implementation/distribution costs later. Installing a thin client does not itself multiply always-on backend collectors or require another Workers subscription.

## Implementation file boundaries

Proposed locations follow the current feature/layer organization; none of these runtime additions are implemented by this assessment.

| Area                                                                       | Planned change                                                                                                                |
| -------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `src/server/worker.ts`, `src/server/twitch-durable-object.ts`              | New hosted entrypoints/composition; parse environment once and own Object recovery                                            |
| `src/storage/ledger/`, `wallet/`, `hunts/`, `overlays/`, `catalog/`, `fx/` | Hosted adapters beside current adapters; preserve transaction-owning feature boundaries                                       |
| `src/storage/twitch/`                                                      | Object-local SQL adapters and versioned schema ownership for the fourteen Twitch tables plus durable OAuth attempts           |
| `src/domain/twitch/auth/`, `src/api/twitch/`                               | Durable login-attempt seam and asynchronous hosted boundary; retain public schemas and authorization rules                    |
| `src/server/local-settings.ts`, `vite.config.ts`, `scripts/build/`         | Remove private local settings from the hosted build dependency path                                                           |
| `scripts/dev/`, existing browser/benchmark fixtures                        | Safe cloud-dev launcher, reusable synthetic generators, guarded seed/reset and test-owned workerd lifecycle                   |
| Wrangler configs, `package.json`, `.gitignore`, hosted migration files     | Explicit local/staging/production targets, pinned tooling, secret-file exclusions and independently targeted D1/DO migrations |
| `src/client/http/`, `src/client/twitch/chat/use-chat-delivery.ts`          | Preserve parsed client contracts; adapt hosted realtime transport and keep future desktop transport localized                 |

## Delivery sequence and verification

The backend port remains a several-focused-weeks change; the previous 16–32 engineer-day estimate is a planning reference, not a delivery commitment. Prove the runtime/storage choices before bulk porting.

| Slice | Deliverable                                                                                                 | Effort/dependency                            | Exit test                                                                                                                                                         |
| ----- | ----------------------------------------------------------------------------------------------------------- | -------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1     | Local synthetic Worker entrypoint, fixture extraction, environment validation, isolated staging definitions | L; first                                     | Dev starts without production settings; deliberate wrong-target seed/test/migration fails before mutation                                                         |
| 2     | Team Twitch DO and D1-versus-ledger-DO feasibility proofs                                                   | L–XL; after 1; roughly 2–4 focused days      | Three synthetic actors, session renewal/revocation, closed-browser recovery and a full-size atomic import work in workerd; memory/duration/write metrics recorded |
| 3     | Hosted financial/import/report and hunt/widget adapters                                                     | XL; after 2                                  | Exact-money, owner isolation, late-conflict rollback and hunt/overlay atomicity match current fixtures                                                            |
| 4     | Complete Twitch feature parity and durable collection                                                       | XL; after 2                                  | Saved receipts, ban/unban order, keyword precedence, actor-private feeds and opt-in logs survive restart/duplicates; no uncertain write repeats                   |
| 5     | Hosted staging soak, restore rehearsal and controlled cutover                                               | L–XL; after 3–4                              | Production can run with the PC off; test/prod are isolated; backup restore reconciles state; measured cost accepted                                               |
| 6     | Optional standalone client                                                                                  | Separately scoped; cloud contracts available | Real Windows/Linux login, updates and shared-state workflows pass                                                                                                 |

Use one vertical red-green-refactor behavior slice at a time. Keep `bun:test` for existing portable rules and add real workerd/D1/DO integration coverage. Reuse the actual adapters in tests, with synthetic sources through existing injection seams rather than module mocks.

The cutover migrates the complete table inventory, retaining Member A's legacy owner key, source IDs, Unicode, exact money, FX, hunt targets, actor preferences, grants where keys/app identity permit, and call/giveaway receipts. Take a consistent SQLite backup, pause local writes, transfer collector ownership once, reconcile, then switch hostnames. Rollback after cloud writes requires preserving those newer writes; DNS reversal alone is not data rollback.

### Evidence still needed

| Gate                                                           | Owner / resolution                                                                          |
| -------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| Available account allowances and existing overages             | Operator: inspect current account billing/usage; recompute incremental bill                 |
| One team Object memory/throughput and compatible Twitch bundle | Runtime spike: maximum three-actor workspace and burst tests, including deploy/idle restart |
| D1 atomic full-size import versus ledger-owner Object          | Storage spike: select one canonical store after conflict/restart/memory tests               |
| Actual chat/log write amplification and collector hours        | Staging telemetry: measured monthly projection, not user-count extrapolation                |
| Production/staging credential and resource isolation           | Maintainer: resolved-config checks, separate grants and negative integration tests          |
| Live test-channel identities and accepted release budget       | Operator: select during hosted integration preparation                                      |

## Sources

- [C1 — Workers, Queues, Logs and service-binding pricing](https://developers.cloudflare.com/workers/platform/pricing/)
- [C2 — Durable Objects pricing, allocation and rounding](https://developers.cloudflare.com/durable-objects/platform/pricing/)
- [C3 — D1 pricing and index write accounting](https://developers.cloudflare.com/d1/platform/pricing/)
- [C4 — D1 limits](https://developers.cloudflare.com/d1/platform/limits/)
- [C5 — Durable Object lifecycle](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/)
- [C6 — Durable Object WebSockets](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
- [C7 — R2 pricing](https://developers.cloudflare.com/r2/pricing/)
- [C8 — Workers limits](https://developers.cloudflare.com/workers/platform/limits/)
- [C9 — D1 batch transactions](https://developers.cloudflare.com/d1/worker-api/d1-database/#batch)
- [C10 — Local development, simulation and remote bindings](https://developers.cloudflare.com/workers/local-development/)
- [C11 — Wrangler environment bindings and secret loading](https://developers.cloudflare.com/workers/wrangler/environments/)
- [C12 — Workers Access, WebSocket and Static Assets limitations](https://developers.cloudflare.com/workers/configuration/cloudflare-access/)
- [C13 — Cloudflare plans / Zero Trust Free](https://www.cloudflare.com/plans/)
- [C14 — Observability pricing from December 1, 2026](https://developers.cloudflare.com/observability/pricing/)
- [C15 — Previews versus Version URLs and environments](https://developers.cloudflare.com/workers/previews/compare-workflows/)
- [C16 — Preview resource isolation and current limitations](https://developers.cloudflare.com/workers/previews/resources/)
- [C17 — Durable Object SQL and runtime limits](https://developers.cloudflare.com/durable-objects/platform/limits/)
- [T1 — Twitch chat subscription authorization](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#channelchatmessage)
- [T2 — Twitch WebSocket reconnect, ordering and connection limits](https://dev.twitch.tv/docs/eventsub/handling-websocket-events/)
