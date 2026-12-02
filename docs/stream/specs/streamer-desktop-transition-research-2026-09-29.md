# Streamer desktop suite: fresh transition research

> **Superseded (2026-11-10):** the current direction is [Standalone host](standalone-host.md): every install runs its own local service, with a Rune client and OpenTunnel pairing. This document is retained as decision history.

Date: 2026-09-29. Status: supporting source investigation and historical hosting comparison; not the current implementation plan.

**Current plan:** [Unified streaming platform: Cloudflare + desktop plan](cloudflare-streamer-platform-research-2026-09-29.md). Both streamer and moderator run the same Windows/Linux application; Cloudflare hosts the shared backend, browser access is optional, and delegated native actions travel through the streamer's paired desktop. The expanded goal includes visual automation plus sandboxed scripts in a new unified model; OBS remains the broadcaster, and existing-tool extension compatibility is not promised. That document owns current milestones, acceptance tests, and validation gates. The earlier Railway/browser-first recommendations and sequence below are retained as decision history, not competing implementation instructions.

## Initial recommendation before runtime-migration clarification

Build an **installed desktop streamer workspace with a shared hosted backend and a first-class browser client for moderators**.

**Confirmed constraint:** the streamer must never host the application server. The backend runs on independent hosted infrastructure operated for the product. Streamer and moderator applications are clients; shared tools and Twitch collection remain available when the streamer's computer is off.

- Reuse the React/Vite interface and existing TypeScript domains.
- Prefer **Electron** for the initial Windows/Linux desktop shell, subject to an actual streaming-workload spike.
- Initially host the existing **Bun/Hono runtime and SQLite storage as one always-on Railway service with a persistent volume**. Use Cloudflare R2 for off-provider backups and release assets. Preserve the current transactional behavior while introducing workspace authorization.
- Give each streamer a workspace with invitations and explicit tool permissions. Keep personal identities, Twitch authority, financial-data ownership, and local-device access distinct.
- Keep Twitch collection and shared tool state on the server. Give the desktop responsibility for windows, shortcuts, notifications, local files, and optional OBS control.
- Expand widgets from the existing hunt overlay; add alerts as a separate event-to-presentation workflow.

This provides a desktop application users can install and launch directly. Shared operations depend on an online service; full offline operation is a separate product choice.

The highest-leverage change is the **identity, ownership, and delegation model**. Choosing a desktop shell is the smaller part of the transition.

```text
Windows/Linux desktop ──┐
  shared React UI       ├── HTTPS commands + authorized realtime updates
Moderator browser ──────┘                   │
                                  Hosted Bun/Hono service
                                  workspace access + domains
                                  Twitch readers/collectors
                                  authoritative SQLite
                                           │
                                  read-only widget projection
                                           │
                                    OBS Browser Source

Desktop native process ── authenticated local obs-websocket ── OBS
```

## Confirmed requirements and research method

Confirmed with the user:

- Windows and Linux first.
- Own team initially, with a possible public product later.
- Moderators may use a browser or desktop application.
- Backend hosting must be independent of the streamer. Streamer-hosted operation was considered in the initial research and explicitly ruled out by the user.
- Research the current implementation and current external documentation independently of existing specs.

Prior specs were not used. Source findings describe the current working tree, including in-progress implementation. They are not a claim that every feature has passed live verification. External research uses primary documentation; Context7 lookup was attempted but its quota was exhausted.

## Current implementation: what transfers and what changes

| Finding                                                                                                                                       | Source evidence                                                                                                                                           | Consequence                                                                                          |
| --------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| Navigation already separates Twitch Dashboard, Chat, Giveaways, Widgets, and Rainbet features; financial queries are opt-in                   | `src/client/app/dashboard-views.ts:68-121`                                                                                                                | Reuse the UI composition and lazy/query-gated modules                                                |
| Twitch overview is a read-only title/category/live-state projection                                                                           | `src/domain/twitch/overview/twitch-overview.ts:8-34`                                                                                                      | Stream management and a full activity feed are additional features                                   |
| One Bun process owns SQLite, Hono, Twitch runtime, and two separate HTTP listeners                                                            | `src/server/local-server.ts:36-106`                                                                                                                       | Keep process ownership deliberate; OBS route isolation already exists but is not process isolation   |
| API dependencies and runtime lifecycle already have useful seams                                                                              | `src/api/ledger-api.ts:30-55`; `src/server/twitch-runtime.ts:40-86,211-250`                                                                               | Extract startup composition instead of rewriting feature services                                    |
| Storage uses `bun:sqlite`, WAL, and migrations on database open; several Twitch storage ports are synchronous                                 | `src/storage/local-ledger.ts:1-26`; `src/domain/twitch/auth/twitch-auth.ts:45-54`                                                                         | A persistent Bun deployment is substantially less disruptive than changing runtime/database          |
| Application profiles and Twitch linkage are fixed to Ghost, Member A, and Member B                                                                   | `src/domain/ledger-profile.ts:4-29`; `src/domain/twitch/auth/twitch-identity.ts:22-47`                                                                    | Arbitrary invited moderators need a new actor/membership model                                       |
| Twitch grants require a unique financial profile, and all Twitch routes sit behind Ledger authentication                                      | `src/storage/ledger-schema.ts:161-179`; `src/api/ledger-api.ts:68-96`                                                                                     | Streaming membership must become independent of Rainbet enrollment                                   |
| Local/tailnet access returns a Ledger administrator after network-policy checks                                                               | `src/server/local-access.ts:25-34`                                                                                                                        | Sharing this mode cannot represent individual moderator permissions                                  |
| Calls and giveaways collect from saved broadcaster grants, independently of visible browsers                                                  | `src/domain/twitch/calls/game-call-collector.ts:107-128,230-264`; `src/domain/twitch/giveaways/giveaway-collector.ts:253-279`                             | Preserve server-owned collection when introducing desktop clients                                    |
| Hunt commands carry owner/revision but no acting-member or operation receipt; selected hunts refresh through mutation responses/manual reload | `src/domain/hunts/bonus-hunt-service.ts:23-29`; `src/client/hunts/bonus-hunts.tsx:97-131`                                                                 | Add delegated-action attribution, cross-client updates, and deliberate uncertain-command recovery    |
| Widgets currently provide one bonus-hunt source per owner, with a narrow public projection and two-second polling                             | `src/storage/ledger-schema.ts:182-199`; `src/api/overlays/hunt-overlay-public-api.ts:9-48`; `src/overlay/hunt-overlay-client.ts:23-39`                    | Reuse the renderer/capability model; widget registry, alerts, and OBS control are new capabilities   |
| Browser transport is same-origin; hidden chat stops browser delivery; popouts use browser windows                                             | `src/client/http/ledger-client.ts:10-18`; `src/client/twitch/chat/use-chat-delivery.ts:19-37`; `src/client/twitch/chat/twitch-connected-chat.tsx:244-255` | Introduce desktop transport/window/background-notification ownership explicitly                      |
| Rainbet account history comes from previewed/confirmed CSV imports; the catalogue adapter only reads public game metadata                     | `src/client/imports/import-center.tsx:25-44,75-135`; `src/adapters/catalog/rainbet-game-catalog.ts:42-75`                                                 | Preserve ingestion/reporting; desktop packaging does not create live Rainbet account synchronization |
| Builds produce dashboard and overlay web assets; start runs the Bun TypeScript server                                                         | `package.json:6-23`                                                                                                                                       | Installers, native lifecycle, app-data layout, and desktop upgrade tests must be added               |

The implemented chat workspace already includes monitored channels, tabs/splits, popouts, saved logs, preferences, emotes, and moderation. Its composer shortcuts are text expansion, not an autonomous bot engine. Source investigation found neither a general alert playback engine nor native OBS scene control.

### Existing invariants to carry forward

- Member A owns the legacy `local-owner` records. Preserve this mapping and existing person-specific grants explicitly during transition; never reinterpret that key as the new application's generic owner.
- Preserve exact 1/10,000 bet units, aggregate payout/stake RTP over completed bets, owner-scoped import merging, and rejection of conflicting revisions. Financial rules do not change with hosting.
- Preserve atomic hunt/overlay-target changes and manual widget-target choices.
- Preserve calls/giveaway receipts, ordering/generation fences, and distinct operator-versus-collector identities. Hunt-command receipts proposed below are additional work, not an existing guarantee.
- Preserve the public OBS route/asset allowlist and narrow projection. It must remain independent of dashboard authorization.

## Product shape

Organize navigation around a selected streamer workspace:

| Area                | Purpose                                                                                    |
| ------------------- | ------------------------------------------------------------------------------------------ |
| Live desk           | Stream information, connection health, useful live actions, eventual activity feed         |
| Chat and moderation | Personal multi-channel chat layout, actor-owned chat identity, authorized moderation tools |
| Gambling            | Bonus hunts, calls, Rainbet RTP/history, imports, explicitly authorized financial views    |
| Widgets             | Widget instances, configuration, previews, OBS source links; later alert controls          |
| Team                | Invitations, role presets, explicit grants, access removal, audit history                  |
| Settings            | Twitch connections, desktop devices, notifications, local OBS connection                   |

Personal chat tabs and watched channels remain actor/device preferences. Watching a public channel does not require creating a streamer workspace or gaining access to its private tools.

“Twitch dashboard” should become a prioritized set of supported Helix/EventSub features. Each new action needs its actual API, scopes, and execution identity identified; a desktop shell alone does not establish Creator Dashboard feature parity.

## Hosting decision

Independent hosted infrastructure is required. The table retains the initial comparison as decision history; streamer-hosted options are ruled out.

| Model                                           | Availability                                    | Advantages                                                                              | Costs and constraints                                                                                              | Fit                                                      |
| ----------------------------------------------- | ----------------------------------------------- | --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------- |
| Desktop hosts everything                        | Tools work while its runtime and PC are running | Local data; close fit to current Bun/SQLite deployment                                  | App exit, sleep, updates, and home-network outages stop shared tools; remote access needs authenticated networking | Ruled out by user requirement                            |
| Streamer hosts a separate always-on service     | Tools survive closing the desktop UI            | Same backend can run on a home server or privately managed machine                      | Someone owns uptime, backups, OAuth setup, and remote access; the host still determines availability               | Ruled out by user requirement                            |
| Hosted authority + desktop/browser clients      | Shared tools survive desktop exit               | Simplest moderator onboarding; one canonical state; straightforward public-product path | Ongoing hosting/operations; Internet dependency; explicit policy for hosting financial data                        | **Recommended**                                          |
| Replicated writable desktop and cloud databases | Potential offline editing plus collaboration    | Broadest offline promise                                                                | Conflict resolution, revocation while offline, duplicate draws, reconciliation of imports, and split ownership     | Only if offline collaboration becomes a core requirement |

### Why hosted authority wins here

Moderators collaborate on the streamer's resources from their own devices. Calls, giveaways, overlay state, and future alerts benefit from a runtime that is independent of any UI window. A single authoritative service also preserves the project's revision checks and command receipts.

Streamer.bot documents the local-host approach using LAN, VPN, and tunnels. StreamElements demonstrates the hosted approach with scoped manager invitations. The latter availability model matches the confirmed requirement; native desktop integrations can coexist with it.

A tunnel only supplies reachability. It does not supply workspace permissions or keep a sleeping computer online.

### Behavior during interruptions

| Event                                | Recommended behavior                                                                    |
| ------------------------------------ | --------------------------------------------------------------------------------------- |
| Desktop UI closes                    | Hosted collection, browser moderation, and hosted widget data continue                  |
| Desktop native process exits         | Its OBS bridge, shortcuts, and desktop notifications stop                               |
| Streamer's Internet connection fails | Local OBS controls can still work; cloud-dependent tools show disconnection             |
| Backend becomes unavailable          | Shared mutations are unavailable; last known views are visibly stale                    |
| Twitch connection is lost            | Show a collection gap; reconnect and restore subscriptions; do not invent missed events |
| Browser/desktop reconnects           | Fetch an authorized snapshot, then resume revisioned updates                            |

Desktop close-to-tray and explicit Quit should be separate, visible behaviors. Hosted overlays still require OBS itself and network access to render.

The current browser deliberately stops chat delivery when hidden. Reliable desktop background notifications therefore need a desktop-owned subscription and cross-window deduplication; merely minimizing the existing web page would not deliver that behavior.

### Cost shape

The product operator provides a continuously running server, persistent disk, off-host backups, domain/TLS operation, and monitoring. Streamers install a client and sign in. Desktop release engineering and Windows signing are separate distribution costs.

Select a provider and budget after measuring the team workload. No vendor quote, production sizing result, or uptime guarantee is established by this research.

## Desktop shell decision

| Choice                               | Project advantages                                                                                                         | Trade-off                                                                                                                | Recommendation                                                              |
| ------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------- |
| Electron                             | Existing React UI; bundled Chromium; established windows/tray/notification/shortcut tooling; mature distribution ecosystem | Ships Chromium and Node; footprint and GPU contention need measurement                                                   | **First spike**                                                             |
| Tauri v2                             | Reuses React; capability-scoped native API; avoids bundling a full Chromium runtime by default                             | Rust host layer; Windows WebView2 versus Linux WebKitGTK behavior; Bun backend needs a sidecar when local                | Prefer if measured desktop footprint is decisive                            |
| Electrobun 2.x                       | Supports a real Bun main runtime and optional CEF                                                                          | Younger ecosystem; current default runtime is Cottontail, not Bun; Windows signing is outside Hutch's packaging pipeline | Bun-main integration offers less benefit with the backend hosted separately |
| Browser/PWA                          | Lowest initial client overhead and easy mod access                                                                         | Does not provide the same native-device and global-shortcut integration                                                  | Keep the browser client as a supported delivery target                      |
| Rewrite UI in another native toolkit | Potentially deeper native integration                                                                                      | Rebuilds the existing chat, reports, hunt UI, and accessibility behavior                                                 | Low value for the requested transition                                      |

Electron and OBS Browser Source share Chromium lineage, not necessarily the same Chromium version. Test both renderers. Framework marketing does not establish RAM, CPU, or OBS frame-time performance for this application.

An Electron main process is Node, not Bun. `bun:sqlite` cannot simply be imported into it. Bun and the authoritative database run on hosted infrastructure; the desktop package contains the client and native integrations.

### Distribution requirements

- Test packaged builds on Windows and representative Linux environments, including the team's Wayland desktop.
- Keep desktop resources in application data directories and application assets in the signed package.
- Treat API/client version compatibility as a release requirement: desktop users will not all update together.
- Plan Windows installer signing and independently verify the chosen update channel's authenticity guarantees. Code signing does not guarantee immediate SmartScreen reputation.
- Electron's built-in updater does not support Linux. Choose Linux package-manager distribution or a separately evaluated updater. Do not assume all installer formats have the same update behavior.
- Defer installing updates until the user chooses an appropriate time outside active local operations.
- Electron's Wayland global shortcuts use the desktop portal and require a valid application identity. Handle unavailable/conflicting bindings as visible results.

Electrobun's current documentation explicitly says its bundle hash is a routing identifier, not content authentication. Tauri's updater requires artifact signatures. These are meaningful release-engineering differences, separate from UI-engine choice.

## Earlier backend and persistence proposal (superseded)

### Initial hosted deployment

Use one supervised, continuously running Bun service on independent hosted infrastructure behind HTTPS, with SQLite on its persistent disk. Keep application-private APIs and public widget delivery separated by explicit route/origin policies. Serve the browser client from the authenticated application origin.

SQLite can serve a multi-user application through an application server. Clients must use the API, not open the database across a network share. Keeping one writer/runtime initially matches the existing storage transactions and in-process readers.

Before moving real data:

1. Rehearse the migration using synthetic data and a separately authorized consistent backup.
2. Verify row counts, owner mappings, monetary totals, hunt history, receipts, and widget targets.
3. Transfer authority in a controlled cutover. Do not operate desktop and hosted collectors as competing authorities for the same resources.
4. Keep a tested restore procedure and off-host backups, with encryption-key recovery handled separately.

Use the SQLite backup API or equivalent consistent snapshot operation for live backups. A copy of only the main database file is not a reliable live WAL backup.

### Concrete provider proposal: Railway Pro + Cloudflare R2

Recommend **Railway Pro** for the first team release. It runs the existing long-lived Bun process through a Docker deployment, provides persistent volumes and HTTPS ingress, and reduces host administration compared with a raw VPS. The application team still owns database recovery, application authorization, dependency updates, and Twitch connection health.

Cloudflare supplies DNS and R2 object storage. The application runtime remains on Railway; adopting R2 does not require moving the backend to Workers or D1.

```text
Streamer desktop / moderator desktop / moderator browser
                          │ HTTPS
               Railway-managed TLS ingress
                 ┌────────┴─────────┐
           app.example.com    widgets.example.com
             app/API port       public OBS port
                 └────────┬─────────┘
                 One Bun/Hono container
                 Twitch readers + collectors
                          │
                 Persistent volume: SQLite
                          │ consistent, encrypted snapshots
                 Private Cloudflare R2 bucket

Public release assets → separate R2 bucket → downloads.example.com
Cloudflare DNS resolves the domains; Railway handles application HTTPS.
```

| Component       | Initial configuration                                                                                                                                                  |
| --------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Railway account | Pro workspace operated by the product maintainer; streamers/mods do not need Railway accounts                                                                          |
| Application     | One Dockerized Bun service, pinned runtime, one replica, Serverless/app sleeping disabled                                                                              |
| Region          | One region near the core team; Railway currently lists Virginia, California, Amsterdam, and Singapore                                                                  |
| Resources       | Test a 2-vCPU / 4-GB memory ceiling against concurrent chat/import workloads; this is a starting test envelope, not reserved capacity or measured sizing               |
| Database        | Existing SQLite on a volume mounted at `/data`; explicit `DB_PATH`; database and WAL remain on that volume                                                             |
| Browser/API     | Compiled React client and authenticated APIs on `app.example.com`                                                                                                      |
| Widgets         | Dedicated public overlay listener on `widgets.example.com`; Railway supports different domain target ports on the same service                                         |
| Secrets         | Runtime service variables for OAuth client secret and encryption keys; grant records stay encrypted in SQLite; recovery keys retained separately from database backups |
| Backups         | Scheduled Railway volume backups plus application-consistent encrypted SQLite snapshots in a private R2 bucket; monitor backup age and rehearse restore                |
| Release files   | Separate R2 bucket for versioned desktop installers/update artifacts; the desktop update system supplies authenticity verification                                     |
| Deployments     | Production and synthetic staging environments; build assets/migrations into the image; controlled production releases outside active streams                           |
| Monitoring      | Service errors, external reachability, Twitch reader/collector health, gap events, disk use, backup freshness, and spending alerts                                     |

Important implementation details:

- Add a hosted bootstrap with platform-reachable container listeners and real application authentication. The current loopback/local-admin entrypoint cannot be exposed unchanged. Preserve the separate public OBS route surface and canonical OAuth origin checks.
- Keep browser requests same-origin at the app domain. Use Cloudflare DNS-only records for the app/widget domains initially, leaving application TLS termination to Railway.
- Volumes mount at service startup, not build/pre-deploy time. Apply database migrations after the volume is mounted, before readiness; package migration files in the image.
- A volume-backed service cannot run replicas and has a short interruption on redeploy. Treat this as a single-instance team deployment, not high availability. SQLite persistence preserves committed records; Twitch events missed during a disconnected interval cannot be assumed recoverable.
- Railway currently permits HTTP streams for up to 15 minutes with activity. Test forced SSE disconnect/reconnect and authorized snapshots; this limit does not stop server-side Twitch collection. Railway's WebSocket connections are exempt from those HTTP duration limits.
- Disable Serverless explicitly so collection availability never depends on browser traffic. Set spending alerts; a hard spending cap takes workloads offline when reached and is an availability decision.
- Schedule SQLite snapshots inside the volume-owning service, or through its controlled maintenance seam. An independent cron container cannot assume it can mount the same volume.

### Initial operating budget

Prices checked against official pages on 2026-09-29; USD, before tax. These are published rates plus illustrative usage, not a measured project forecast.

Railway Pro has a **$20/month minimum including $20 of resource usage**. It is not a $20 fee added to all usage. Current container rates are $10/GB-month RAM, $20/vCPU-month actual CPU use, $0.15/GB-month volume storage used, and $0.05/GB egress.

Example steady monthly usage:

| Resource      | Assumption                         | Cost       |
| ------------- | ---------------------------------- | ---------- |
| RAM           | 2 GB average                       | $20.00     |
| CPU           | 0.25 vCPU average                  | $5.00      |
| Volume        | 10 GB used                         | $1.50      |
| Egress        | 50 GB                              | $2.50      |
| Railway total | $29 usage exceeds the included $20 | **$29.00** |

Railway backup storage, staging usage, R2, and tax are additional to that example. R2 Standard lists $0.015/GB-month, operation charges, no direct egress fee, and a free allowance of 10 GB-month plus specified operations. Transfers from Railway into R2 still consume Railway egress.

Use **$30–60/month as an initial small-team planning allowance**, excluding domain registration, desktop code signing, and CI charges. Actual retained memory, chat fan-out, logs, backup retention, and staging determine the bill. Re-estimate from the staging workload before production.

### Other providers considered

| Provider                                  | Assessment for this project                                                                                                                                                                                                                                                                                                                                                                            |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Hetzner Cloud                             | Good VPS control and potentially low fixed cost, especially EU cost-optimized instances. Requires operating the OS, ingress, deployment supervision, and recovery. Regional availability and 2026 price changes matter; the June list shows EU CPX22 at $22.99 and US CPX21 at $37.49 before IPv4, backups, and tax. Choose if direct server administration and predictable VM pricing are priorities. |
| Render                                    | Credible managed alternative with Docker and persistent disks. Its current Pro workspace is $25/month plus compute; the 2-GB/1-CPU service is $25/month, with disk and excess bandwidth additional. Volume-backed services also lose zero-downtime deployment and cannot scale to replicas. Hobby workspace pricing is lower but has different team/platform limits.                                   |
| Cloudflare Workers + Durable Objects + D1 | Larger runtime/storage transition, discussed below. Useful future choice when its architecture benefits justify the rewrite.                                                                                                                                                                                                                                                                           |

For a broader public launch or stronger availability needs, revisit PostgreSQL, API/collector separation, durable ingestion, and coordinated reader ownership. Buying a managed database alone does not provide safe multi-instance Twitch collection.

### When to change the database or runtime

**PostgreSQL:** Consider when write contention, report/import interference, availability requirements, or multiple backend instances justify it. Moving to PostgreSQL requires real storage-adapter and transaction work; it is not a prerequisite for workspace permissions or a team desktop release. Model tenant/resource scope now so a later database change does not become an ownership redesign.

**Cloudflare Workers + Durable Objects + D1:** Viable alternative architecture, but a larger transition. Workers' Node compatibility does not provide Bun's runtime or `bun:sqlite`. Existing process lifetimes, storage transactions, caches, and reader ownership need new implementations. Outbound WebSockets from Durable Objects do not hibernate; moving current Twitch readers there is not equivalent to cheap idle browser WebSockets. A webhook-driven ingestion design may fit better, with explicit authorization and delivery changes. D1 has documented per-database, query-duration, and parameter limits that must be tested against imports/reports.

Choose this rewrite when its operational benefits justify those costs, rather than coupling it to the first desktop release. Cloud hosting does not require adopting an edge/serverless runtime.

**Scale-out:** Adding multiple Bun instances also requires reader/collector ownership, shared realtime delivery, permission invalidation, and durable event handling. A shared PostgreSQL database alone does not solve those concerns.

## Workspace and permission model

### Distinct concepts

- **Actor:** the authenticated person, linked to a verified stable Twitch user ID.
- **Workspace:** a streamer's shared operational environment, initially associated with one verified broadcaster.
- **Membership:** a person's current access to that workspace.
- **Tool grant:** which operations that member may perform on a scoped resource.
- **Twitch connection:** an OAuth grant belonging to a specific Twitch identity.
- **Ledger owner:** ownership of financial/history records; not interchangeable with workspace membership.
- **Desktop device:** a paired installation with its own local-integration permissions.
- **Widget source:** a narrow, revocable read capability for a public projection.

Recommended role presets, with explicit grants underneath:

| Preset         | Starting permissions                                                                        |
| -------------- | ------------------------------------------------------------------------------------------- |
| Streamer/owner | Own workspace, membership administration, connection management, owned tools                |
| Lead mod       | Chat/moderation when Twitch permits; selected calls, giveaways, hunts, and widget operation |
| Mod            | Chat/moderation when Twitch permits; additional tool access only when granted               |

The exact defaults need owner approval. Financial history, wallet data, import authority, member administration, and remote OBS control should be separately assignable; a lead-mod label should not silently grant them all.

An app role does not make someone a Twitch moderator. For actor-driven Twitch moderation, require the appropriate workspace permission where applicable, the actor's current actual Twitch authority, and the actor's required OAuth scopes. Personal chat sends remain attributable to that actor.

Giveaway management also currently requires actual Twitch owner/moderator authority. Preserve that rule alongside any new workspace grant. Other app-owned tools, such as hunts, can be delegated independently of the recipient's Twitch moderation role.

For broadcaster-bound features such as updating the stream title, Twitch's API requires the broadcaster's authorized token. Delegating that tool therefore means an explicit server-side workspace capability using the broadcaster connection, with the initiating member audited. It is not equivalent to giving the moderator the broadcaster's token or treating every moderator command as an owner command.

Invitations should be expiring and single-use, accepted by a verified identity. For the team alpha, bind each invitation to the intended Twitch user ID. Permission removal must affect API calls, active realtime subscriptions, caches, native command delivery, and future receipt reads. Resource lookup must validate workspace/resource ownership as well as the supplied identifier.

Initially enforce one canonical workspace per broadcaster channel, retaining today's channel-owned pools and giveaways. The same moderator may join several streamers' workspaces. Multiple independent workspaces controlling one channel would require a new collection-ownership policy and should be an explicit later decision.

Existing code uses “workspace” for both financial summaries and personal chat configuration. Use explicit `StreamerWorkspace` naming for this new team concept and distinguish it from the existing `/api/workspace` reporting route.

### Rainbet and private data

The simplest hosted version stores authorized imports and reports centrally behind resource-scoped permissions. Mods can receive hunt/widget access without raw bet history or wallet access.

If raw Rainbet history must stay on the streamer's device, a private client-side analysis feature could publish selected report projections. Shared tools would still use hosted state and remain independent of that device. This optional data-minimization design needs separate scoping; it must not turn the streamer into a server.

This data-location decision must be settled before any real history is uploaded. Continue using original CSV imports unless a supported, authorized Rainbet integration is independently established.

## Twitch authentication and event ownership

### Hosted version

Use the external system browser for Twitch sign-in and the hosted server for Twitch authorization-code exchange. Keep the client secret and encrypted Twitch refresh/access grants server-side. Reuse the existing validation and revision-checked refresh concepts.

The browser gets its normal secure application session. The desktop needs a separate app-session handoff bound to its initiating login attempt: short expiry, single-use redemption, and proof possessed by that installation. The handoff transports an application session, not Twitch tokens. The concrete handshake needs implementation-level review during the desktop spike.

A bundled desktop renderer cannot assume that the system browser's cookies appear in its own session. Its HTTP and realtime transport must deliberately implement authentication, cancellation, and reconnect. Prefer a narrow main-process transport with credentials outside renderer JavaScript; do not solve this by disabling browser security or adding wildcard credentialed CORS.

Also make expected-account/session-generation fencing consistent across mutations. Today `X-Twitch-User` is checked only when supplied (`src/api/twitch/twitch-auth-api.ts:104-117`), so a stale window is not universally prevented from issuing a command after an account switch. This fence asserts the account the UI rendered; it never chooses the authenticated actor.

### OAuth research note

Twitch also documents a public-client Device Code Flow. It was considered for the rejected fully local architecture; the selected design uses hosted authorization and server-owned Twitch grants.

Do not assume Twitch supports a generic authorization-code-with-PKCE flow: the current documented authorization-code exchange requires a client secret. The hosted app-session handoff is a separate protocol from Twitch's OAuth flow.

### Collection lifecycle

- Keep authoritative calls/giveaway/event collection independent of open desktop windows and browser tabs.
- Keep actor-private moderation feeds private. A shared workspace feed must not broadcast every moderator's privileged data.
- Preserve nanosecond event ordering, original-channel identity, duplicate handling, and gap indicators at the ingestion boundary.
- Budget connections across chat, collector, and moderation readers per app/user, not per renderer. Twitch currently documents three enabled WebSocket connections and 300 subscriptions per connection for a client/user tuple.
- Preserve startup and periodic token validation. Twitch requires validation at startup and at least hourly; the existing stricter schedule can remain.
- Preserve honest uncertain outcomes for Twitch mutations. A network timeout does not prove the mutation failed.

Retain current WebSocket ingestion for the team release if it meets the connection budget. Later hosted scale may justify EventSub webhooks/conduits. Webhooks require signature verification over the raw body, durable duplicate handling, quick acknowledgment, and explicit grant/subscription ownership. They do not provide an unlimited retrospective event history.

## Widgets, alerts, and OBS

### Widget foundation

Treat a widget as an instance with a typed kind, versioned configuration, authorized editor, data projection, and read-only source link. Start by adapting the existing bonus-hunt widget, then prove a second small widget before extracting more common infrastructure.

Dashboard configuration, local preview, and public OBS rendering have different data permissions. The public view should receive only its render model. It must not receive dashboard sessions, Twitch credentials, private chat/moderation data, or complete financial records.

OBS supports URL-based Browser Sources on Windows and Linux. Hosted widget URLs can therefore update from a moderator's browser without the streamer's desktop UI running. Local assets or a local fallback server are additional capabilities, not prerequisites for hosted overlays.

### Local OBS integration

OBS includes obs-websocket from version 28; the default v5 port is 4455. A desktop companion can connect locally with authentication to inspect scenes or perform explicitly supported actions. This does not require writing an OBS plugin.

The desktop is a client of OBS on the same machine. This optional local integration does not host the shared application backend or accept moderator connections.

For delegated local actions, the desktop opens an outbound authenticated connection to the backend. A mod requests a named allowed action; the backend checks membership and the selected device's policy; the desktop checks command identity, expiry, and current pairing before execution. Return an execution receipt. A disconnected device is unavailable, and expired commands should not unexpectedly execute when it returns.

Keep OBS credentials on the streamer device. App workspace membership is not permission for arbitrary native commands, filesystem access, or arbitrary obs-websocket requests.

### Alerts as the next event-driven module

Use a durable chain: verified Twitch event → deduplicated activity record → eligible alert presentation → authorized overlay output. Keep previews separate from live events.

Before implementation, decide how alerts expire, which OBS output owns playback, what reconnect does, and how ambiguous playback acknowledgments behave. One incoming subscription event should not produce duplicate live sounds merely because two dashboard windows are open. Durable recording can be idempotent; exactly-once visual/audio playback cannot be assumed across process crashes.

## Proposed seams and contract sketches

These sketches explain boundaries, not finalized API names. Implement schemas using the project's Zod conventions and keep expected failures in its result style.

```ts
type WorkspaceRole = "owner" | "lead-mod" | "mod";

type WorkspaceCapability =
  | "hunts.manage"
  | "calls.manage"
  | "giveaways.manage"
  | "widgets.configure"
  | "widgets.operate"
  | "stream.manage"
  | "moderation.use"
  | "members.manage"
  | "obs.control";

// IDs below are distinct parsed/branded values in the implementation.
type WorkspaceMembership =
  | {
      readonly kind: "owner";
      readonly workspaceId: WorkspaceId;
      readonly actorId: ActorId;
      readonly revision: number;
    }
  | {
      readonly kind: "delegate";
      readonly workspaceId: WorkspaceId;
      readonly actorId: ActorId;
      readonly role: "lead-mod" | "mod";
      readonly capabilities: readonly WorkspaceCapability[];
      readonly revision: number;
    };

// Ledger access is resource-scoped, rather than implied by a workspace role.
type LedgerGrant = {
  readonly actorId: ActorId;
  readonly ownerId: LedgerOwnerId;
  readonly capabilities: readonly (
    "reports.read" | "history.read" | "imports.write" | "wallet.read"
  )[];
};

type WorkspaceFailure =
  | { readonly kind: "unauthenticated" }
  | { readonly kind: "forbidden" }
  | { readonly kind: "revision-conflict"; readonly currentRevision: number }
  | { readonly kind: "reauthorization-required"; readonly scopes: readonly string[] }
  | { readonly kind: "device-unavailable"; readonly deviceId: DesktopDeviceId }
  | { readonly kind: "outcome-unknown"; readonly operationId: OperationId };

type DeviceCommandOutcome =
  | { readonly kind: "completed"; readonly operationId: OperationId }
  | {
      readonly kind: "rejected";
      readonly operationId: OperationId;
      readonly reason: "expired" | "revoked" | "unsupported" | "obs-unavailable";
    }
  | { readonly kind: "outcome-unknown"; readonly operationId: OperationId };
```

| Boundary                                    | Responsibility                                                                                                                |
| ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| HTTP/session → workspace access             | Parse input, resolve authenticated actor, load current membership and resource ownership                                      |
| Workspace access → existing domain services | Pass authorized scope and validated commands; never trust a client-supplied role                                              |
| Domain service → storage                    | Commit revision checks, state, and receipts atomically; recheck permission revision where needed to fence revoked queued work |
| Twitch adapter → event domain               | Preserve source identity and timestamps; parse/deduplicate without exposing transport details to feature rules                |
| Browser → backend                           | Same-origin authenticated HTTP plus existing realtime delivery                                                                |
| Desktop renderer → main                     | Named, parsed requests from allowed frames; no generic native execution bridge                                                |
| Desktop main → backend                      | Installation session, fixed application endpoints, cancellable requests, bounded realtime subscriptions                       |
| Widget URL → public API                     | Validate source capability, project only render data, apply revocation                                                        |

Proposed first API seams:

| Entrypoint                                                          | Input → result                                                                                                       |
| ------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `GET /api/streamer-workspaces`                                      | Authenticated actor → accessible workspace summaries/capabilities                                                    |
| `POST /api/streamer-workspaces/:workspaceId/invitations`            | Intended Twitch user ID + current membership revision + validated grant preset → expiring single-use invitation      |
| `POST /api/streamer-workspace-invitations/accept`                   | Invitation secret in body + verified actor → membership or structured rejection                                      |
| `POST /api/streamer-workspaces/:workspaceId/hunts/:huntId/commands` | Operation ID + expected hunt revision + parsed existing command → authorized mutation receipt                        |
| `GET /api/streamer-workspaces/:workspaceId/events`                  | Authorized session + resume cursor → bounded revision notifications or reconnect snapshot                            |
| Desktop session start/complete                                      | Bound login attempt + one-use proof → installation-scoped application session; handshake details belong to the spike |

Reuse HTTP plus SSE where already sufficient. Add hunt/workspace revision delivery with polling fallback rather than silently assuming chat SSE synchronizes every feature. The native-device command channel can use an outbound WebSocket when bidirectional delivery is needed. Membership changes must invalidate delivery authorization, not just change the visible navigation.

Session secrets belong in OS-backed credential storage. On Linux, handle unavailable secret services explicitly; Electron documents a `basic_text` fallback that is not protected secret storage. A session-only login is preferable to silently persisting an unprotected credential.

## Call stacks and data flow

### Lead mod updates a bonus hunt

```text
Browser or desktop hunt form
  → validated HTTP command with workspace/resource ID, operation ID, expected revision
  → application session resolves the actual actor
  → current membership + hunts.manage + resource ownership
  → existing hunt service rules
  → SQLite transaction: revision check + hunt/widget projection changes + receipt
  → authorized response and revision notification
  → both clients refresh; OBS receives its public projection
```

Authorize receipt access before lookup. For an authorized caller, recover a matching prior receipt before rejecting an old expected revision. Bind the operation ID to the request/resource so retry cannot select a new result or silently change payload.

This adds hunt-command receipt support and acting-member attribution to the current revision-only command path. Until that support exists, keep uncertain hunt writes visible and require state refresh rather than automatic resubmission. Calls/giveaways already provide useful receipt patterns to reuse.

### Moderator times out a viewer

```text
Parsed moderation command
  → verified actor + relevant workspace access
  → fresh Twitch authority/scopes check
  → actor's Twitch connection
  → Helix timeout request
  → confirmed result or explicit outcome-unknown
  → actor/workspace-scoped audit and private feed update
```

App permissions do not substitute for Twitch's own checks. Broadcaster-token actions use a separate, explicitly delegated execution path.

### Desktop sign-in

```text
Desktop main starts a bound login attempt
  → external browser opens hosted login
  → Twitch authorization + server-side code exchange + token validation
  → one-use app-session handoff redeemed by the initiating desktop
  → credential stored outside renderer
  → authenticated HTTP/realtime adapter supplies parsed DTOs to shared React UI
```

Canceling the attempt cancels polling/listeners and expires pending state. Browser logout, desktop-device logout, and revoking the underlying Twitch connection need explicit, different semantics.

### Permission removal

```text
Owner removes grant
  → membership revision changes transactionally
  → affected live subscriptions reauthorize/close
  → private client caches clear
  → new/queued commands fail current authorization
  → paired-device delivery rejects revoked/expired authority
```

An action already completed cannot be undone by later revocation. History records who authorized and executed it.

## Earlier migration sequence (superseded)

Effort is relative: L is a focused cross-cutting slice; XL requires multiple slices. The overall transition is a multi-week product effort, not just installer work. Calendar estimates should follow the first spike.

| Phase | Deliverable                                   | Effort | Dependency and exit criterion                                                                                                      |
| ----- | --------------------------------------------- | ------ | ---------------------------------------------------------------------------------------------------------------------------------- |
| 1     | Desktop/runtime spike with synthetic data     | L      | Run packaged Electron on Windows/Linux, authenticate a browser and desktop, render busy chat and a hunt widget, measure OBS impact |
| 2     | Workspace identity and first delegation slice | XL     | Owner invites one lead mod; mod edits one authorized hunt; another workspace and financial records remain inaccessible             |
| 3     | Hosted runtime and controlled team cutover    | XL     | Shared collection survives desktop exit; backup/restore and single authority verified; real-data location explicitly chosen        |
| 4     | First-class desktop distribution              | XL     | Persistent app login, tray/popouts/notifications, release compatibility, installers, tested updates; optional local OBS status     |
| 5     | Generalize remaining tool permissions         | XL     | Calls, giveaways, widgets, stream actions, imports/report access each honor the new grants and original feature rules              |
| 6     | Widget expansion and one alert type           | XL     | Existing hunt widget plus a second widget; duplicate/reconnect behavior proven for the first alert                                 |
| 7     | Public-product readiness                      | XL     | Self-service workspace onboarding, quotas, isolation, grant/key lifecycle, recoverable operations, supported release matrix        |

The earlier demonstration used streamer desktop plus mod browser. The current plan replaces it with **two instances of the same desktop app**, shared hunt/widget editing, and one explicitly delegated local OBS action. Browser access remains optional; it does not satisfy the desktop-to-desktop acceptance test.

That proves the product's differentiator before investing in a large widget editor or automation framework.

## Source organization for implementation

Keep the current client/domain/API/adapters/storage organization. Add a desktop entrypoint and workspace feature slices; extract shared packages only when separate builds actually require them. A monorepo reorganization is not required to prove desktop delivery.

Proposed additions:

- `src/desktop/`: main/preload composition, window lifecycle, session transport, native OBS adapter.
- `src/domain/workspaces/`: workspace identity, membership, scoped authorization rules.
- `src/api/workspaces/`: invitations, members, workspace selection and authenticated commands.
- `src/storage/workspaces/`: membership/grant persistence and revision fencing.
- `src/client/workspaces/`: workspace selector and team settings.
- `scripts/desktop/`: packaging and synthetic desktop smoke checks, following existing script groups.

Principal existing modules to change:

| Module                                                               | Intended change                                                                                                     |
| -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `src/server/local-server.ts`                                         | Extract explicit server startup/close composition so importing shared code cannot open the personal database        |
| `src/server/twitch-runtime.ts`                                       | Resolve authorized broadcaster/workspace configuration, retain one reader owner and explicit maintenance lifetime   |
| `src/api/ledger-api.ts`                                              | Replace the universal financial-profile gate with application identity plus feature/resource authorization          |
| `src/domain/ledger-profile.ts`                                       | Preserve legacy data ownership through explicit actor-to-ledger grants                                              |
| `src/domain/twitch/auth/twitch-identity.ts` and `twitch-auth.ts`     | Remove mandatory three-profile membership from verified Twitch identity                                             |
| `src/storage/ledger-schema.ts`                                       | Add membership/resource grants and deliberate legacy linkage migrations; preserve exact financial rows              |
| `src/client/http/ledger-client.ts` and chat delivery                 | Introduce browser/desktop transport seams while preserving response parsing and bounded caches                      |
| `src/domain/hunts/bonus-hunt-service.ts` and hunt storage/API/client | Add actor attribution, scoped authorization, cross-client revision delivery, and defined uncertain-command recovery |
| `src/client/app/`                                                    | Workspace selector, capability-aware navigation, identity-fenced cache/resource lifecycle                           |

Existing feature modules should adopt the new scope through their current service boundaries. Avoid copying implementations into desktop-only versions. Keep widget source delivery as its own public entrypoint.

## Vertical verification plan

Use adjacent `bun:test` tests, real in-memory SQLite, and injected Twitch/clock/actor adapters. Add one failing behavioral slice, implement it, then continue.

1. **Invitation and scope:** a verified user accepts once; a wrong user/resource/workspace cannot gain access; current legacy ownership survives mapping.
2. **Delegated hunt:** two authenticated clients observe the same update; conflicting revisions do not overwrite results; a lost-response retry recovers one receipt.
3. **Private-data separation:** hunt access does not expose reports, raw bets, wallet records, exports, or private moderation buffers.
4. **Revocation:** removal blocks existing HTTP sessions and realtime delivery; stale UI/queued device actions do not preserve authority.
5. **Independent runtime:** collection continues with both clients closed; process restart restores durable state; connection loss is reported as a gap.
6. **Desktop boundary:** external-browser login reaches only its initiating installation; untrusted navigation/frames cannot invoke native operations; unavailable Linux key storage is handled explicitly.
7. **OBS and updates:** a real OBS Browser Source renders only its projection; packaged Windows/Linux clients survive relaunch and an update without losing device configuration.
8. **First alert:** duplicate input produces one durable presentation record; preview never creates a live alert; reconnect follows the chosen stale-event policy.

Reuse the existing chat/import browser workload for CPU, memory, typing latency, and OBS rendering/dropped-frame measurements. Measure actual Windows/Linux packaged builds rather than extrapolating from framework bundle sizes.

## Risks and decisions before implementation

| Decision/risk                               | Proposed default or mitigation                                                                                                 | Owner                        |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ | ---------------------------- |
| Hosting provider and operation              | Independent hosted backend is confirmed; select provider, budget, and operator                                                 | Product owner                |
| Raw financial data location                 | Hosted with explicit agreement; optional private client-side analysis must preserve independent hosted shared tools            | Data owners + product owner  |
| Role presets and delegation                 | Lead mod receives selected tools; finance, membership, and devices are separately scoped                                       | Streamer owners              |
| Existing person-specific access             | Preserve ownership and current grants through an explicit migration mapping; do not infer account ownership from display names | Maintainer + affected owners |
| Desktop footprint during streaming          | Electron spike with actual chat/OBS workload; switch shell if measured constraints justify it                                  | Maintainer                   |
| Supported Linux environments                | Name initial distro/package and Wayland/X11 test targets; validate keyring/tray/shortcut behavior                              | Maintainer + team            |
| Twitch connection budget                    | Inventory readers by app/user before changing topology; consolidate compatible subscriptions when required                     | Maintainer                   |
| Backend process pauses from imports/reports | Measure concurrent collection latency; isolate heavy work only if needed                                                       | Maintainer                   |
| Legacy routes bypass new workspace rules    | Test every retained route against the new authorization boundary; close implicit local-admin paths in distributed builds       | Maintainer                   |
| Future alert playback semantics             | Define ownership, expiry, and uncertain acknowledgments before implementing the queue                                          | Product owner                |

Railway Pro plus R2 was the earlier lower-change provider proposal. It is superseded by the current Cloudflare-native plan, with Bun retained as tooling rather than the production server. Shell performance, financial-data policy, role defaults, transport/storage feasibility, and release/cutover approval remain explicit gates in that plan.

## Primary research sources

Accessed 2026-09-29.

### Desktop and runtime

- [Electron security and native/renderer boundaries](https://www.electronjs.org/docs/latest/tutorial/security)
- [Electron packaging/signing](https://www.electronjs.org/docs/latest/tutorial/tutorial-packaging)
- [Electron updater platform support](https://www.electronjs.org/docs/latest/api/auto-updater)
- [Electron global shortcuts and Wayland portals](https://www.electronjs.org/docs/latest/api/global-shortcut)
- [Electron secret storage and Linux fallback](https://www.electronjs.org/docs/latest/api/safe-storage)
- [Tauri architecture/start](https://v2.tauri.app/start/), [sidecars](https://v2.tauri.app/develop/sidecar/), [updater signatures](https://v2.tauri.app/plugin/updater/)
- [Electrobun runtime options](https://framework.blackboard.sh/electrobun/guides/native-main-process/), [platform compatibility](https://framework.blackboard.sh/electrobun/guides/compatability/), [code signing](https://framework.blackboard.sh/electrobun/guides/code-signing/), [update authenticity](https://framework.blackboard.sh/electrobun/guides/updates/)
- [Bun standalone executables, platform targets, and SQLite](https://bun.sh/docs/bundler/executables)
- [Bun container deployment](https://bun.sh/docs/guides/ecosystem/docker)

### Twitch and OBS

- [Twitch OAuth flows, including public-client Device Code Flow](https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/)
- [Twitch token-validation requirements](https://dev.twitch.tv/docs/authentication/validate-tokens/)
- [Twitch chat authentication models](https://dev.twitch.tv/docs/chat/authenticating/)
- [Twitch EventSub WebSockets: limits, reconnect, and missing-event behavior](https://dev.twitch.tv/docs/eventsub/handling-websocket-events/)
- [Twitch EventSub webhook signatures and delivery](https://dev.twitch.tv/docs/eventsub/handling-webhook-events/)
- [Twitch moderation APIs](https://dev.twitch.tv/docs/chat/moderation/)
- [Modify Channel Information: broadcaster-bound authorization](https://dev.twitch.tv/docs/api/reference/#modify-channel-information)
- [Ban User: current authorization rules](https://dev.twitch.tv/docs/api/reference/#ban-user)
- [OBS Browser Source: URL-based rendering and CEF](https://obsproject.com/kb/browser-source)
- [obs-websocket: built-in availability, authentication, protocol, and default port](https://github.com/obsproject/obs-websocket)

### Hosting and comparable products

- [Railway plans, included usage, and resource rates](https://docs.railway.com/reference/pricing/plans)
- [Railway Docker deployments](https://docs.railway.com/guides/dockerfiles)
- [Railway volumes, replica restrictions, and deployment downtime](https://docs.railway.com/reference/volumes)
- [Railway volume mounting and startup lifecycle](https://docs.railway.com/guides/volumes)
- [Railway backups and incremental storage billing](https://docs.railway.com/volumes/backups)
- [Railway custom domains and target ports](https://docs.railway.com/networking/domains/working-with-domains)
- [Railway HTTP/WebSocket limits](https://docs.railway.com/networking/public-networking/specs-and-limits)
- [Railway Serverless/app-sleep behavior](https://docs.railway.com/deployments/serverless)
- [Railway cost controls and hard-limit shutdown behavior](https://docs.railway.com/guides/optimize-usage)
- [Railway regions](https://docs.railway.com/reference/regions)
- [Cloudflare R2 pricing and allowances](https://developers.cloudflare.com/r2/pricing/)
- [Render pricing](https://render.com/pricing) and [persistent disk constraints](https://docs.render.com/disks)
- [Hetzner June 2026 regional price adjustments](https://docs.hetzner.com/general/infrastructure-and-availability/price-adjustment)
- [SQLite: appropriate server-side use and concurrency trade-offs](https://sqlite.org/whentouse.html)
- [Cloudflare Workers runtime compatibility](https://developers.cloudflare.com/workers/runtime-apis/nodejs/)
- [Durable Objects: inbound versus outbound WebSocket hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
- [D1 current limits](https://developers.cloudflare.com/d1/platform/limits/)
- [Streamer.bot: remote access to a local runtime](https://docs.streamer.bot/api/websocket/recipes/remote-access)
- [StreamElements: delegated dashboard permissions and invitations](https://support.streamelements.com/hc/en-us/articles/10474423976594-Granting-Dashboard-Access-to-Your-Mods)
