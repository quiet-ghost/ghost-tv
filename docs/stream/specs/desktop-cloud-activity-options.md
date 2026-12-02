# Desktop clients and activity-gated cloud hosting

> **Superseded (2026-11-10):** the current direction is [Standalone host](standalone-host.md): every install runs its own local service, with a Rune client and OpenTunnel pairing. This document is retained as decision history.

Research date: 2026-09-28. Follow-up to [full-project Cloudflare migration](cloudflare-full-project-migration.md).

Later decision: PWA delivery was declined. The target is Electron/Tauri in a monorepo, initially supporting one active user for 8–10-hour streams. See [native storage ownership and sync](native-monorepo-storage-sync.md) for the current recommendation; the packaging comparison below records the earlier options research.

## Updated requirements and recommendation

The user selected:

- **Windows + Linux** desktop support.
- **Shared cloud data**, retaining shared profiles and remote operation.
- Twitch collection **only needs to operate during app use**; collection may stop when the app/background process exits.

**Recommendation: keep one authoritative cloud backend, make Twitch collection demand-driven, and reuse the current React UI as an installable client.** Start with a PWA if an installed window/icon is sufficient. For a downloadable native installer, evaluate **Tauri 2** first, with **Electron** as the renderer-consistency alternative.

Most potential hosting savings come from reader lifetime, not from the desktop wrapper. The same collection policy can serve ordinary browser tabs, a PWA, Tauri or Electron. Local storage is useful for preferences/cache; moving the canonical shared ledger onto each PC would require a separate synchronization design.

This changes the previous always-available collection requirement. It does not remove the backend/storage migration needed to take the service off the current computer.

The follow-up working-tree inspection also found chat workspace/preferences and saved-log functionality added since the initial assessment: **24 declared application tables and ten migration entries**, including five new chat tables. Recheck the complete inventory at implementation/cutover. Saved logging is actor-owned and bounded; its current 250 ms flush timer must also become demand-driven. (`src/storage/ledger-schema.ts:5–24`, `migrations/meta/_journal.json`, `src/domain/twitch/chat/chat-archive.ts:15–27,49–72`.)

## Can a DO sleep until the stream goes live?

**Yes. Twitch can be the watcher.** Register EventSub `stream.online` and `stream.offline` **webhooks** to a Worker. A signed notification invokes the Worker, which can route to a sleeping channel Object and update its desired runtime state. No outbound WebSocket needs to remain open just to detect stream status. These event types do not require additional user scopes; webhook subscription creation still requires an app access token. [T1][T2]

On app startup, also fetch the current live state through Get Streams. A newly registered listener will not necessarily receive an online transition for a stream that was already live. Reconcile desired/actual subscriptions and tolerate duplicate, delayed and revoked notifications. Treat live/offline as a scheduling signal, not evidence that chat activity or a giveaway has ended. [T1][T3]

For the user's selected app-use model, live status alone need not start a collector when nobody is using the app. A suitable policy is:

```text
Run actor reader:
  current authenticated app session
  AND demand for that actor's chat/moderation features
  AND valid Twitch grant/role

Run owner collection:
  at least one current authorized operator session for this channel/feature
  AND calls/giveaway collection or claim/eligibility tracking is needed
  AND owner's required grant is valid

Stream online/offline:
  update live state and optional armed auto-start demand
  never reset a pool, erase a winner, or substitute for authorization
```

An open giveaway may need collection while the stream is offline. Closing calls can still leave retained candidates requiring ban monitoring. Stream-offline should not silently turn either into a completed/reset operation.

### Low-cost middle ground: webhooks plus session-scoped chat sockets

Keep low-volume **stream-status and ban/unban webhook subscriptions** registered. Let them wake Objects briefly when relevant events occur. Open outbound chat sockets only during the required app sessions.

This can retain moderation coverage for saved pools between sessions without an always-connected collector. Ban/unban webhook authorization uses the owner's existing `channel:moderate` grant; it does not require migrating all chat to the app-token bot-scope model. Switching the ordinary chat transport to webhooks still has the additional consent/permission work described in the earlier assessment. [T1][T2]

Retain a single authoritative intake path for each event family. Moving bans to webhooks requires order/deduplication tests against the concurrently arriving chat stream. Webhooks can also fail or be revoked; durable state preserves received events, not events never delivered.

### App presence needs leases

An application cannot reliably send “I closed” when its process crashes, its computer sleeps, or networking fails. Use a renewable **server-owned lease**, scoped to the authenticated actor, channel and requested feature.

- A lease has an opaque ID, server expiry, authorization binding and generation/fencing identity.
- Start/reconnect acquires or renews it; normal shutdown releases it.
- An expiry alarm removes abandoned demand. Renewals and alarm retries are idempotent.
- Multiple authorized operators share one channel collector. Closing one app must not stop another operator's active session.
- Logout/revocation invalidates that actor's leases; saved credentials alone do not prove that someone is using the app.
- Entering/exiting a UI page and closing the application are different events. A giveaway can remain intentionally running while its operator views another page.
- Calls and giveaways share the owner's source but need independently authorized consumer demand. A calls-only operator must not keep giveaway intake authorized through that shared socket. Preserve active-keyword precedence and retained accepted/pending/deferred call choices.
- A native client can renew from its main process while minimized. A PWA must be tested under browser background throttling and suspension; a tight renderer timer is not proof of liveness.

An example to measure is renewal roughly every 30 seconds with a two-to-three-minute expiry, rather than an instantaneous stop guarantee. These are proposed tuning values, not existing requirements. Grace, alarms, lease writes and maintenance add some usage.

When the last relevant lease expires, close upstream sockets, stop reconnection/heartbeat timers, and settle bounded already-accepted work using its receipts. An idle Object is duration-free only when all conditions for hibernation are satisfied. Its SQLite data remains saved, with normal storage billing. [C1][C2]

Current service `close()` methods are terminal. Add restartable per-channel suspension/reconciliation instead of repeatedly closing and reusing the same service. Gate backend startup, OAuth completion and lazy reader creation as well as ordinary API actions; recheck demand after network awaits and during intake, because a late alarm must not extend an expired lease. Saved-log capture needs queue fencing/flushing and visible gaps, and its flush timer must stop while unused. Keep sparse retention/auth maintenance in scheduled work. (`src/server/twitch-runtime.ts:89–136,183–217`, `src/domain/twitch/calls/game-call-collector.ts:230–265`, `src/domain/twitch/chat/chat-archive.ts:21–27`.)

### Paused collection must remain visible

Show a durable distinction between **saved pool state** and **currently collecting**. For example: “Collection paused — no active app session.” A saved active keyword must not be mistaken for a healthy listener.

On resume:

1. Validate grants/roles and reconnect required subscriptions.
2. Preserve the saved round, entrants, winners and command receipts.
3. Fence late events from the prior runtime generation.
4. Mark any unobserved interval. Do not claim to have received missed entries or winner messages.
5. Reconcile eligibility before allowing a draw if moderation coverage was lost.

Get Banned Users can check current permanent-ban status for retained candidates in batches of up to 100 IDs. Its required authorization differs from the existing `channel:moderate` event subscription. Current status cannot reconstruct every ban/unban interval or a missed winner claim, so reconciliation is not historical replay. If eligibility cannot be established under the rules, block the affected action pending an explicit recovery/reset decision. [T4]

In particular, ban → unban during a gap can require a viewer to re-enter even though they are not currently banned. The project has no current-ban-list reconciliation adapter, and its existing gap indicators do not generally block draws. A conservative new policy would mark eligibility unverified after lost moderation coverage and require an operator-confirmed Calls Clear / Giveaway Reset unless a stronger reconciliation protocol is implemented. This is a proposed behavior decision, not a feature already present. Low-volume continuous ban webhooks can avoid many such gaps without continuous DO duration.

A giveaway's claim timer currently derives from saved timestamps. Pausing intake does not automatically define whether that timer should freeze, and resuming does not prove an earlier claim happened. Preserve saved results and display the interruption; finalize claim-resume behavior before implementation.

## Cost effect

DO storage and DO active execution are separate. There is no need to run an Object continuously to preserve a ledger, pool, result or configuration. D1 also has no always-on instance charge. Under the small-group assumptions, keeping shared data in cloud storage is unlikely to be the dominant cost. [C1][C3]

Using the current 400,000 GB-s allowance and Cloudflare's 0.128 GB/Object billing convention:

| Example, 30-day month         | Object-hours | Duration GB-s | Extra duration cost |
| ----------------------------- | -----------: | ------------: | ------------------: |
| 3 active Objects, 6 hours/day |          540 |       248,832 |                  $0 |
| 6 active Objects, 4 hours/day |          720 |       331,776 |                  $0 |
| 6 active Objects, 6 hours/day |        1,080 |       497,664 |              $12.50 |

These are examples, not a forecast. Count **all active Objects**, including separate actor readers, channel state, browser streams and cleanup time. Multiple sockets in one Object share duration; different Objects add together. Other account usage consumes the same product allowance. Request, storage and other product charges remain separate; overage duration uses the documented million-GB-second rounding. [C1]

**Near the existing $5 base becomes more plausible with explicit session gating.** It is not guaranteed just because streamers are live for a few hours. Do not create one always-active Object per window or feature unnecessarily.

## What local storage would do

| Storage choice         | Role with shared cloud data                                                | Trade-off                                                                                                       |
| ---------------------- | -------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| Browser `localStorage` | Small preferences such as layout                                           | Synchronous, origin-local key/value storage; not a replacement for shared transactional accounting.             |
| IndexedDB              | Optional bounded local cache/read-only offline views in the web/PWA client | Needs revision/identity-aware invalidation; cached data must not be represented as current cloud state.         |
| Desktop SQLite         | Larger local cache or local compute workspace                              | Requires a cache/sync adapter and per-user application data directory; avoid adding it without a measured need. |
| Cloud D1 / DO SQLite   | Authoritative shared financial/live state                                  | Keeps Ghost/Member A/Member B edits consistent and available to other clients.                                         |
| R2                     | Private exports/backups; optional desktop installer/update artifacts       | Uploading SQLite snapshots does not create a safe multi-writer shared database.                                 |

For the selected requirements, begin with the existing bounded page-memory cache and persistent local preferences only. Add a disk cache when measured latency, download volume or an explicit offline-reading requirement warrants it.

Keep account-shared preferences and saved chat logs on their server-owned path. “Local preferences” here means device-specific layout or similar settings, not relocating those shared records. Logging limits currently include 100,000 messages and 128 MiB per actor plus a 500-entry capture queue; indexes, state and deletion records add storage/write overhead. (`src/domain/twitch/chat/chat-workspace.ts:10`, `src/domain/twitch/chat/chat-logs.ts:19–27`.)

Local CSV parsing could improve UI responsiveness, but the server must still authorize and validate committed changes and enforce whole-import invariants. A packaged client is not a trusted source of balances, winners or permissions. Desktop processing therefore does not automatically remove the hosted import redesign.

## Standalone packaging options

### 1. Installable PWA — smallest initial delivery

Keep the hosted React app, add the install manifest/icons and an appropriate app-shell/update strategy. Chrome/Chromium and Edge support installation on Windows/Linux, providing an application icon and standalone window. Browser choice matters. [D1]

**Advantages:** greatest reuse, same-origin API/auth flow, web access remains available, browser manages its engine updates, minimal packaging overhead.

**Trade-offs:** fewer native integrations; background behavior is browser-controlled. A service worker is not a permanent Twitch daemon. Keep collectors in the cloud behind activity leases. Cache assets deliberately; do not add blanket service-worker caching of private APIs or automatic retries of non-idempotent commands. [D2]

Best choice if “standalone” means launching an app from the taskbar rather than managing a development server or browser tab.

### 2. Tauri 2 — preferred native-installer candidate

Reuse the existing React/Vite frontend in a small native shell. Windows uses **WebView2/Chromium**; Linux uses **WebKitGTK**. Native window, tray, file dialog, deep-link and update support are available. Tauri can ship Windows installers and Linux AppImage/deb/rpm packages. [D3][D4][D5][D6]

**Advantages:** system WebView avoids bundling an entire browser engine; a cloud-backed client needs little native backend code. No rewrite of the React application or cloud domain logic into Rust is inherently required.

**Trade-offs:** adds Rust/native build tooling and OS release testing. Linux rendering is a different engine from the Chromium-tested app, so verify virtualized chat, emotes, drag/drop, charts, animations and keyboard completion. Actual installer size/RAM need measurement; framework minimum-size examples are not estimates for this app.

Tauri supports signed updater artifacts for Windows and Linux AppImage. Windows installer signing/reputation and updater signature verification are separate concerns; signing does not guarantee a new release never triggers SmartScreen. Plan Windows/Linux CI builds and a release/update channel. [D7][D8]

### 3. Electron — consistent Chromium, greater footprint

Reuse React/Vite inside bundled Chromium. Its Node main process manages windows, tray, native actions and app lifetime. This aligns more closely with the current Chromium browser verification across both target systems. [D9]

**Advantages:** mature desktop ecosystem, familiar TypeScript/Node tooling and more consistent rendering across Windows/Linux.

**Trade-offs:** bundles Chromium/Node and generally has a larger distribution/runtime footprint than a system-WebView shell. The project owns browser-engine updates through its release process. Electron's built-in updater supports Windows/macOS, not Linux; Linux distribution updates or an additional updater solution need an explicit choice. [D10]

Electron's Node process does **not** run `bun:sqlite` or `Bun.serve` unchanged. A thin cloud-backed client does not need those APIs locally; a full local backend would need a compiled Bun sidecar or a backend adaptation.

### 4. Compiled Bun app, optionally with a desktop shell

Bun supports standalone Windows/Linux executables, bundled frontend assets, and `bun:sqlite`. This can package the existing server plus UI behind a launcher or as a Tauri/Electron sidecar. Users would not install Bun or run the development stack. [D11][D12]

This is attractive for a **local-data** edition. Existing filesystem migrations, asset paths, writable database location, credentials, startup/shutdown and updates still need packaging work. A SQLite database embedded into the executable is not the durable user database: Bun documents that mutations to an embedded database are lost when the process exits. Keep mutable user data in an external application data directory. [D11]

For **shared cloud data**, merely compiling the current server creates independent local databases rather than the required shared service. Moving only Twitch readers onto desktops also introduces leader election, token ownership, duplicated subscriptions, reliable upload/reconciliation and an event-authenticity boundary. Prefer keeping the shared channel authority in the cloud unless a separate local-agent proof clearly justifies that complexity.

## Desktop authentication is the main packaging seam

The current frontend makes relative API requests (`src/client/http/ledger-client.ts:11–18`), and the existing auth design expects a configured HTTPS origin with browser cookies. A packaged UI at an app-local origin cannot simply point at the API and assume Access/Twitch sessions follow it.

Specific seams: Twitch Connect uses `window.location.assign`, connection controls compare `window.location.origin` with the configured origin, SSE uses relative `EventSource`, and mutation/callback routes enforce canonical Origin/host and browser-bound cookies. Registered callback validation currently supports HTTPS or loopback HTTP, not arbitrary desktop schemes. A custom scheme can receive the app's completion handoff without pretending it is already a supported Twitch callback. (`src/client/twitch/chat/twitch-chat.tsx:49–56,126–134`, `src/client/twitch/chat/twitch-chat-store.ts:315–326`, `src/api/twitch/twitch-auth-api.ts:55–85,107–145`, `src/server/twitch-settings.ts:11–22`.)

Two possible client delivery modes:

- **Hosted-origin client:** PWA or a narrowly privileged shell displaying the hosted app. Closest to today's same-origin flow; verify login redirects and popup/system-browser behavior in the actual shell.
- **Bundled React assets + remote API:** better-controlled installed UI, but requires a deliberate desktop session flow, API origin configuration, allowed transport/origin handling and API-version compatibility.

For external-browser login, the system browser and WebView do not automatically share cookies. A native flow needs an authenticated, short-lived, one-use handoff tied to a challenge created by that app instance, returning through a verified deep link or loopback callback. Native deep-link support exists, but it does not implement the application's session security by itself. [D6]

Keep Twitch client secrets, cloud credentials and owner token-vault keys on the backend. Neither broadening CORS nor embedding a Cloudflare Access service token establishes a user's identity. Preserve personal Ledger and Twitch authorization at the cloud API.

Giveaway operation IDs currently live in sessionStorage: browser reload recovery does not guarantee full native-app restart recovery. If retries must survive app termination/update, persist the pending operation ID in a narrowly scoped device store and recover its server receipt before offering a new command. (`src/client/giveaways/use-giveaway.ts:17–39`.)

## Proposed shape

```text
Windows/Linux PWA or desktop shell
  -> authenticated shared API
  -> server-issued channel/feature activity leases
  -> D1 for shared ledger/hunts/catalog
  -> account/channel DOs for live state and active readers

Twitch stream + ban/unban webhooks
  -> verified Worker ingress
  -> wake the relevant DO briefly

Last authorized operator exits / lease expires
  -> record suspended intake and generation boundary
  -> close chat sockets and timers
  -> retain database state; allow DO hibernation

OBS
  -> existing narrow public cloud URL
  -> saved hunt projection, independent of desktop UI process
```

OBS polling must not silently count as an authorized operator lease and keep Twitch readers running. Keep saved overlay display available after desktop exit; collector liveness is a different concern from reading a completed/current hunt projection.

## Implementation order and proof

The prior cloud-storage/import work remains a prerequisite for a fully desktop-independent shared backend. The following are additions/refinements to that plan, not a promise that packaging replaces it.

1. **Define/test collection session semantics (L–XL).** Explicit paused status, per-feature/channel leases, two-operator behavior, grace expiry, logout/revocation, late old-generation events and winner/ban recovery. Test crash/network loss, not just clean app exit.
2. **Prove cloud demand gating (L–XL).** One channel DO wakes, collects, saves a receipt, loses its last lease and becomes hibernatable; all state survives. Measure active-duration and the absence of leftover timers. Verify stream/ban webhooks while chat is paused.
3. **Deliver an installable client (M–L for a PWA once hosting exists).** Test actual Windows/Linux installation, login, updates and hidden/minimized liveness. Keep browser access useful.
4. **If native installers are required, prototype Tauri (L), then harden release/auth integration (XL).** A basic shell is a days-scale prototype. Budget roughly **1–3 additional weeks** for a reliable two-OS native release with login handoff, updates, lifecycle and rendering tests; this is an engineering estimate after the backend is ready.
5. **Choose Electron if Tauri's Linux engine creates material compatibility/performance problems.** Compare the same synthetic chat load and charts rather than selecting solely from generic RAM claims.

Acceptance examples:

- A second operator keeps the same collector alive when the first quits; only one owner feed exists.
- A crashed or sleeping client loses its lease after the measured grace; reopening cannot process stale queued work as current intake.
- An inactive keyword/pool is visibly paused; a saved receipt still returns its original result after a restart.
- A permanent ban received while the Object sleeps is applied before the next draw; missed moderation coverage blocks unsafe resumption under the chosen rules.
- A forged/stale desktop login handoff cannot establish a session; profile and Twitch identities remain separate.
- Updates during a stream do not duplicate commands or erase drafts/receipts; foreground performance stays acceptable on Windows Chromium and Linux WebKit if Tauri is selected.
- OBS keeps the saved board and token revocation behavior while every desktop app is closed.

## Remaining product choices

- Does closing the last window quit, or leave an explicit tray process collecting? Recommended initial default: closing quits; minimized remains running. Tray continuation can be an explicit later feature.
- When every operator disappears with an unclaimed winner, should resumption require operator review/reroll, or permit the next newly observed eligible message? Saved draws must never change implicitly.
- Is an installed PWA window sufficient, or is a downloadable `.exe`/AppImage a requirement? This determines the client packaging effort, not the cloud storage choice.
- Which Linux distributions/versions must a release support? Verify the actual WebKitGTK baseline for Tauri rather than assuming the development host represents them all.

The immediate recommendation is **activity-gated shared cloud hosting plus a PWA**, with **Tauri as the first native-installer candidate**. This directly targets recurring compute cost while preserving shared data and remote operation.

## Sources

Primary vendor documentation checked on the research date. Context7 was attempted but remained quota-limited; direct documentation was used. No runtime implementation, private data migration, deployment or desktop benchmark was performed.

- [C1 — Durable Objects pricing, duration and hibernation eligibility](https://developers.cloudflare.com/durable-objects/platform/pricing/)
- [C2 — Durable Object lifecycle](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/)
- [C3 — D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)
- [T1 — Twitch stream, ban/unban and chat subscription types](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/)
- [T2 — Twitch subscription management and app/user token distinction](https://dev.twitch.tv/docs/eventsub/manage-subscriptions/)
- [T3 — Get Streams](https://dev.twitch.tv/docs/api/reference/#get-streams)
- [T4 — Get Banned Users](https://dev.twitch.tv/docs/api/reference/#get-banned-users)
- [D1 — Installing PWAs](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps/Guides/Installing)
- [D2 — PWA offline/background lifetime](https://developer.mozilla.org/en-US/docs/Web/Progressive_web_apps/Guides/Offline_and_background_operation)
- [D3 — Tauri overview](https://v2.tauri.app/start/)
- [D4 — Tauri WebView engines](https://v2.tauri.app/reference/webview-versions/)
- [D5 — Tauri distribution formats](https://v2.tauri.app/distribute/)
- [D6 — Tauri deep linking](https://v2.tauri.app/plugin/deep-linking/)
- [D7 — Tauri updater](https://v2.tauri.app/plugin/updater/)
- [D8 — Windows installer signing and reputation](https://v2.tauri.app/distribute/sign/windows/)
- [D9 — Electron process model](https://www.electronjs.org/docs/latest/tutorial/process-model)
- [D10 — Electron built-in updater platform support](https://www.electronjs.org/docs/latest/api/auto-updater)
- [D11 — Bun standalone executables, assets and SQLite](https://bun.sh/docs/bundler/executables)
- [D12 — Tauri sidecars](https://v2.tauri.app/develop/sidecar/)
