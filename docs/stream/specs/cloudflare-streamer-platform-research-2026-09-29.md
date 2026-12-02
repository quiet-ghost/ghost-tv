# Unified streaming platform: Cloudflare + desktop plan

> **Superseded (2026-11-10):** the current direction is [Standalone host](standalone-host.md): every install runs its own local service, with a Rune client and OpenTunnel pairing. This document is retained as decision history.

Date: 2026-09-29. Status: current planning baseline; technical validation and release decisions remain gated. Updating this plan does not authorize implementation, deployment, or real-data migration.

## Confirmed direction

- **One desktop application for streamers and moderators**, Windows/Linux first. Roles and selected workspace change available tools, not the installed application.
- **Cloudflare-hosted authority**, independent of the streamer's computer. Browser access is optional, never a moderator prerequisite.
- **Cloud-backed dashboard, hunts, calls, giveaways, widgets, and authorized Twitch tools**, reusing the existing React UI and TypeScript domain rules.
- **OBS companion, not OBS replacement.** OBS retains capture, compositing, encoding, and broadcasting. Paired desktops execute permitted local effects; remote mod requests travel through Cloudflare.
- **Visual automation plus sandboxed scripts**, using a new unified definition/action model rather than promising compatibility with existing Streamer.bot, Firebot, or other extensions.
- **One ambitious platform**, combining automation, chat/moderation, dashboards, widgets/alerts, audience tools, integrations, hunts/reporting, and remote team control. This expands the earlier dashboard/companion scope; it does not imply existing-tool parity is already implemented.
- **Own-team release first, staged delivery within one product.** The collaboration foundation remains the first proof; general automation and scripting now become core roadmap work, not permanent exclusions.

The backend plan uses **Workers + SQLite-backed Durable Objects + D1 + R2**, with Queues for durable background jobs. **Electron is the proposed desktop shell**, subject to packaged Windows/Linux performance and security checks alongside OBS; it is not a requirement to keep Electron if that spike fails.

The streamer never hosts the application server. Cloudflare owns the running infrastructure; the product owns its deployment, authorization rules, and data. Streamer/moderator devices are clients and permitted local executors. Twitch collection and shared tools operate independently of those devices; local OBS/audio/hardware effects require their target device to be available.

**Bun can remain the package manager, build tool, and existing domain-test runner. Production APIs run in Workers' runtime.** Hono already supports Workers, so this changes server composition, storage, and connection ownership rather than requiring a new UI or domain language.

This supersedes the Railway recommendation in the [initial desktop research](streamer-desktop-transition-research-2026-09-29.md). Railway was the lower-change path for retaining the existing Bun server. Cloudflare-native is the preferred path under the clarified runtime constraint.

## Product ambition and coverage

The goal is **one coherent streaming operations and automation platform**, not several copied tools behind tabs. Shared identity, resource scope, events, typed actions, configuration, approvals, and execution traces connect the modules. Existing domain services remain responsible for their own rules.

Canonical domain language is recorded in [CONTEXT.md](../CONTEXT.md); an automation definition, run, action, principal and external effect attempt are different concepts.

| Product area        | Intended combined capability                                                                                                      | Existing foundation / new work                                                                                 |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| Automation          | Visual triggers, conditions, variables, branches, delays, queues, reusable rules, script transforms, simulation and run debugging | General engine/editor/sandbox are new; feature-specific services and receipts provide seams                    |
| Chat/moderation     | Multi-channel layouts, emotes, highlights, logs, personal identities, supported moderation queues/actions                         | Substantial Twitch implementation exists; desktop delivery, broader platforms and shared scope need work       |
| Stream desk         | Live status, activity feed, connection health, supported stream settings, polls/predictions and other permitted platform actions  | Overview is currently read-only; expanded actions/events must be implemented against actual APIs               |
| Widgets/alerts      | Multiple configured instances, editor/preview, revocable browser sources, media/TTS, presentation controls                        | One hunt overlay exists; general widget composition and alert playback are new                                 |
| Audience tools      | Commands, timers, giveaways, viewer queues, loyalty balances and interactive features                                             | Calls/giveaways exist; general commands/economy/games are roadmap work, not implied financial features         |
| Native integrations | OBS scenes/sources/audio/replays, local playback, hotkeys, Stream Deck/MIDI and other approved integrations                       | Paired OBS visibility is the first new device slice; additional integrations need individual adapters/policies |
| Team operations     | Invites, multiple workspaces, per-tool/resource/device permissions, rule review, remote execution, audit/revocation               | New workspace/desktop authorization foundation shared by every module                                          |
| Specialty tools     | Bonus hunts, game-call pools, manual Rainbet imports, exact reporting and privacy-aware finance views                             | Reuse implemented domains; migrate storage/identity without weakening accounting or ownership                  |

Twitch-first remains the initial working scope; the model should admit additional platforms through explicit event/action adapters. Exact platform and integration priorities are a product-owner gate. Different providers expose different APIs: a common UI does not promise identical features or scopes everywhere.

"All tools combined" is a long-term coverage goal, not a finite first-release specification. Maintain a supported-use-case matrix with current implementation, required provider APIs/scopes, effect location, permissions, test evidence, and the next target release. Community extension ecosystems, undocumented APIs, and OBS encoding are not silently included.

### What must be better, not just broader

- One invited mod can operate a reviewed workflow without configuring a VPN, sharing owner credentials, or assembling several apps.
- Visual forms and scripts use the same typed action surface, with visible required scopes/devices and clear failures at the exact step.
- Duplicate input, restart, access removal, and ambiguous external effects have explicit outcomes instead of silent repeated commands.
- Simulation/debugging never accidentally plays live alerts, sends chat, changes OBS, or mutates financial data.
- Windows/Linux desktop responsiveness and OBS impact pass agreed workload budgets; feature count alone is not a superiority claim.

Full automation-platform delivery adds multiple XL workstreams beyond the earlier companion migration. The staged own-team release is still the first useful product, not a separate reduced application.

## Current implementation and scope

The source investigation remains grounded in the current working tree, not older feature specs:

| Current seam                                                                                                                  | Planning consequence                                                                                           |
| ----------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `src/api/ledger-api.ts` injects runtime-neutral Hono dependencies but gates all APIs with a financial actor                   | Reuse routes/services; separate application identity from financial grants                                     |
| `src/domain/twitch/auth/twitch-identity.ts` and `twitch-auth.ts` require one of three financial profiles                      | Invited Twitch users must be valid app actors without Rainbet enrollment; adapt synchronous auth storage ports |
| `src/domain/hunts/bonus-hunt.ts` embeds `LedgerProfileId`; hunt commands lack acting-member receipts                          | Introduce explicit workspace ownership and receipt support without rewriting hunt transitions                  |
| `src/storage/hunts/local-bonus-hunts.ts` commits hunt/overlay-target changes together                                         | Preserve that boundary inside one workspace's DO SQLite storage                                                |
| `src/server/twitch-runtime.ts` owns process-local readers and collectors                                                      | Replace lifetime/ownership composition, not the existing collection rules                                      |
| `src/client/http/ledger-client.ts` uses same-origin fetch and validated responses                                             | Add desktop session/transport seams while retaining schemas and bounded cache ownership                        |
| `src/domain/twitch/events/twitch-channel-event.ts` preserves source-channel identity and nanosecond order                     | Reuse parsed owner events, not a generic callback that discards moderation/order metadata                      |
| Calls/giveaway stores have feature-specific receipts; hunts and ordinary call changes do not have equivalent generic receipts | Add run/step receipts while preserving each feature's own command boundary                                     |

### Team release goals

- Same application supports owning a workspace and moderating other workspaces with distinct identities.
- Streamer invites a mod, grants selected tools, and removes access without relying on a client to hide buttons.
- Both desktops observe one hunt/widget state; authorized OBS actions return visible device outcomes.
- Existing chat/moderation, calls/giveaways, and manual Rainbet imports/reports migrate without changing their business rules or weakening privacy.
- Shared collection and widget data survive desktop exit. Shared mutations require an online backend; an unavailable OBS device is shown separately.
- A mod can invoke one published visual automation, inspect its authorized trace, and use one bounded script transform through the same checked action surface.

### Non-goals for the first release

- No desktop-hosted shared application authority. Optional private financial analysis requires separate scoping and data-owner approval.
- No offline shared writes, replicated writable ledgers, or automatic replay of uncertain Twitch/OBS writes.
- No unrestricted OBS proxy, remote shell, unscoped filesystem access, or exposing OBS to the Internet. Additional native capabilities require explicit owner-approved device policies.
- No claim of full Twitch Creator Dashboard parity or automated Rainbet account synchronization.
- No capture/encoding replacement, existing-tool runtime/extension compatibility, arbitrary native plugin execution, macOS release, or mandatory monorepo rewrite.
- No all-platform/all-integration parity promise in the first release. Broad automation and alerts are now core roadmap items, delivered as validated slices.

## Shared desktop application

The primary product is desktop-to-desktop collaboration. Both people install the same application, sign in with their own Twitch identities, and open the streamer's cloud-backed workspace.

1. The streamer creates their workspace, authorizes Twitch, and pairs their desktop's local OBS connection.
2. The streamer invites a lead mod/mod and assigns tool permissions.
3. The moderator installs the same app, accepts the invitation, and selects that streamer's workspace.
4. Both see authorized shared dashboard, hunt, widget, and team state. Chat and Twitch moderation remain attributable to the acting Twitch account.

Roles belong to workspace memberships, not to the installed application. One person can own their own streaming workspace and moderate another streamer's workspace in the same app. A workspace switch must also switch permissions, resources, device targets, and private caches.

| Tool                                | Streamer desktop                                    | Moderator desktop                                                                |
| ----------------------------------- | --------------------------------------------------- | -------------------------------------------------------------------------------- |
| Stream dashboard                    | Own workspace                                       | Invited workspace with authorized views/actions                                  |
| Chat and Twitch moderation          | Own Twitch identity and scopes                      | Mod's own Twitch identity, scopes, and actual channel authority                  |
| Hunts, calls, giveaways             | Authorized management                               | Delegated management, retaining feature-specific Twitch role requirements        |
| Widget/browser-source configuration | Edit appearance/data and manage source links        | Same operations when explicitly granted                                          |
| Actual OBS sources/scenes           | Local authenticated OBS connection                  | Named, delegated actions relayed through the cloud to the paired streamer device |
| Rainbet/financial tools             | Explicit owned-data access                          | Explicit financial grants, independent of hunt/moderation access                 |
| Automation                          | Author/review/publish rules and grant their effects | Invoke or edit permitted rules; native/script approval is separately controlled  |

Browser access provides another way to join the same workspace. It is not required for moderators to use the desktop product.

### Identity, permissions, and desktop trust

Keep six concepts distinct: verified actor, streamer workspace, membership/tool grant, Twitch OAuth grant, ledger owner/financial grant, and paired desktop device. Initially use one canonical workspace per enrolled broadcaster. Public-channel watching remains a personal chat feature and does not require joining that channel's workspace.

Use owner/lead-mod/mod as proposed presets over explicit capabilities. Hunt/widget access does not imply financial access, member administration, source-link rotation, or remote OBS control. Actual Twitch moderation additionally requires the acting user's current channel authority and scopes. Broadcaster-only actions use an explicitly delegated server-side broadcaster grant and audit the initiating member.

New workspace hunts must not require an arbitrary invited user to acquire a legacy financial profile. Historical hunt/profile linkage and Member A's `local-owner` records need an explicit reviewed mapping; imported-game/history enrichment must not become a route around financial permissions.

Desktop sign-in uses the external system browser and hosted Twitch code exchange. Redeem a short-lived, single-use app-session handoff bound to the initiating installation's proof; Twitch tokens and client secret remain server-side. The renderer receives parsed application DTOs, not session secrets or Twitch/OBS credentials.

Package the shared React interface with the app. Keep renderer sandboxing, context isolation, and browser security enabled; preload exposes named parsed operations, not generic IPC, fetch-to-any-URL, or native execution. Main owns credential storage, fixed-origin authenticated transport, window/notification lifecycle, and the local OBS adapter. Validate IPC sender/frame and external navigation. If protected credential storage is unavailable on Linux, use an explicit session-only path rather than silently persisting plaintext-equivalent secrets.

Account/workspace switches cancel old requests, close or reauthorize subscriptions, clear private caches/drafts, and deselect incompatible device targets. Main owns one installation session/bridge across its windows; opening a mod popout must not start another authoritative collector.

## Infrastructure

```text
Streamer desktop / moderator desktop / optional browser / OBS
                              │ HTTPS / WebSocket
                  Cloudflare Workers + Static Assets
                    ├── Application API + OAuth
                    ├── Separate public widget API/assets
                    ├── StreamerWorkspace Durable Objects
                    │     membership, hunts, calls, giveaways,
                    │     widgets, published automations, runs,
                    │     approvals, receipts, live updates
                    ├── TwitchAccount Durable Objects
                    │     actor grants, refresh coordination,
                    │     private feeds, required socket readers
                    ├── D1: ledger/history + directory data
                    ├── R2: imports, exports, media, installers
                    ├── Queues: replay-safe background jobs
                    └── Dynamic Workers: isolated script evaluation

Twitch EventSub ── signed webhook Worker ── owning DO durable inbox
Twitch WebSockets ── cloud-side account reader where required

Moderator desktop ── authorized command via Cloudflare ── streamer desktop
                                                          │ named local effects
                                                          OBS / audio / hardware
```

| Cloudflare component      | Responsibility                                                                                                                             |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| Workers + Hono            | HTTP APIs, session resolution, OAuth callbacks, response parsing/projection, Twitch REST requests                                          |
| Workers Static Assets     | Existing React/Vite dashboard and a separately isolated overlay build                                                                      |
| Workspace Durable Object  | One canonical coordination owner per enrolled broadcaster; persistent shared state and authorized client updates                           |
| Automation runner         | Trusted domain/service over Workspace DO run storage; bounded matching, step claims, delays, traces and authorized dispatch                |
| Dynamic Workers           | Candidate isolated JS script adapter with denied outbound access and no privileged mutation bindings; validate in a security/runtime spike |
| Account Durable Object    | One owner per verified Twitch account for encrypted grants, refresh/revocation coordination, and actor-private runtime state               |
| D1                        | Rainbet bets/wallet history, import records, resource-scoped financial grants, catalogue/reporting data, and discovery indexes             |
| R2                        | Private import files and exports, separately published widget media and desktop update artifacts                                           |
| Queues                    | Retryable imports/projection/export jobs with bounded messages and a dead-letter path                                                      |
| DO alarms / Cron Triggers | Token validation, subscription reconciliation, expiry, and scheduled maintenance                                                           |
| Worker secrets + logs     | Application secrets and operational diagnostics; per-user grant records remain encrypted in their owning storage                           |

Use `app.example.com` for the dashboard/API and `widgets.example.com` for the public widget surface. OBS receives a revocable read capability for its render model. Public widget handlers should not receive access to the financial database or account-token namespace. No private API response should depend on a cacheable static asset route.

Cloudflare Access can protect operator tooling if desired; product membership and Twitch identity belong to the application. Streamers and mods do not need Cloudflare accounts.

## State ownership and transactions

Durable Objects are useful here because a streamer and several mods need one authoritative place to coordinate a hunt, giveaway, or widget. They are persistent actors with private transactional SQLite storage, not permanent PCs or one virtual machine per streamer.

Start with two object classes, instantiated per workspace/account. Add further boundaries only when workload or isolation requires them.

| State                                                         | Authoritative owner                      | Consistency rule                                                                             |
| ------------------------------------------------------------- | ---------------------------------------- | -------------------------------------------------------------------------------------------- |
| Workspace membership and tool grants                          | Workspace DO                             | Check current membership inside each operation; revision-fence work after external awaits    |
| Device pairing policy and OBS command receipts                | Workspace DO                             | Bind commands to this workspace/device; claim with current permission and pairing revisions  |
| Published automation versions, approvals and run/step records | Workspace DO                             | Pin each run to an immutable version; reauthorize and claim every effect                     |
| Hunt state, widget target, command receipt                    | Same Workspace DO                        | Commit together in one storage transaction                                                   |
| Calls/giveaways and their eligibility/order fences            | Workspace DO                             | Preserve existing business rules, timestamps, receipts, and generation fencing               |
| Twitch tokens, sessions, refresh/revocation revision          | Account DO                               | Serialize refresh ownership and persist revisions; credentials never enter a client DTO      |
| Private moderation observations                               | Actor/channel-scoped state in Account DO | Workspace membership alone never authorizes disclosure or Twitch actions                     |
| Financial records and financial grants                        | D1                                       | Enforce data-owner scope and current financial authorization at the financial write boundary |
| Workspace/user discovery lists                                | D1 projections                           | Useful for listing; never substitute for the owning object's current authorization           |
| Files                                                         | R2                                       | Immutable/scoped object references; a file write alone does not commit an import             |

The paired desktop owns local integration credentials, owner-confirmed resource bindings, and a bounded execution journal. It does not become an alternative authority for shared hunts, published automations, or ledger history. User-authored scripts do not execute in the desktop main/preload process.

**DO SQLite and D1 are different stores.** A DO transaction cannot atomically commit a D1 update. Keep hunt state and widget targets together. Project discovery/reporting indexes through a durable outbox when needed. Do not keep two writable authorities for the same hunt or assume an asynchronously mirrored role grants immediate access.

Membership removal must reauthorize live connections, reject further commands, and clear private client views. Financial ownership remains a separate explicit grant; linking a Twitch account must not reassign Member A's legacy `local-owner` history.

External HTTP calls must finish outside storage transactions. After fetching FX or checking Twitch authority, recheck the relevant revision before committing. A single-threaded object still permits request interleaving across external awaits.

## Twitch delivery: use the correct transport for each feature

### Enrolled streamer channels

Prefer EventSub webhooks for server-owned collection and alerts where the subscription supports them and the appropriate grants exist:

```text
Twitch notification
  → Worker verifies signature, timestamp, subscription identity, and payload
  → route to the workspace/account identified by the registered subscription
  → owning DO persists deduplicated input and relevant generation metadata
  → acknowledge Twitch after durable acceptance
  → apply domain transition and publish authorized updates
```

Bound synchronous processing so acknowledgment is quick. If more work is needed, record it durably for an alarm/job. `waitUntil()` is not a durable queue. If durable acceptance fails, return failure so Twitch can retry; monitor revocations and delivery failures. Webhooks do not supply an unlimited retrospective replay history.

Preserve nanosecond timestamps, original-channel/source-message identity, permanent-ban versus timeout identity, and the existing delayed-event fences. The current narrow raw adapter already demonstrates why a generic chat callback is insufficient.

### Arbitrary watched channels

There is an important authorization difference: Twitch's `channel.chat.message` documentation requires `user:read:chat`, and when an **app access token** is used, additionally `user:bot` from the listening user plus either `channel:bot` from the broadcaster or moderator status.

The current chat workspace can monitor public channels where the actor is not a moderator and the broadcaster has not enrolled. A webhook-only migration would not preserve that behavior automatically.

Retain a cloud-side, user-token WebSocket reader for those cases, owned by the Account DO. Persist desired subscriptions, reconnect/backoff state, and generation ownership; recover through alarms/reconciliation after lifecycle interruptions. Budget Twitch's connection limits across all subscriptions belonging to that client/user.

Outbound WebSockets prevent DO hibernation and incur duration charges. They do not promise a permanent process: current Cloudflare documentation says each outbound connection prevents idle eviction for up to 15 minutes, after which normal lifecycle rules apply; this is not a fixed socket-disconnection timer. Deployments and runtime changes can also restart objects. Verify idle, disconnect, and restart recovery in the spike.

If a needed SDK/reader cannot satisfy Workers lifecycle behavior, a narrowly scoped Cloudflare Container collector remains a fallback. Its accepted events and desired state must live in durable Cloudflare storage, not its filesystem. No connection owner moves onto the streamer's PC.

### Moderation and identity

Actor-driven chat/moderation continues using the correct person and current Twitch authority/scopes. Private AutoMod/suspicious-user webhook notifications route to the granting actor's lane, not the workspace's public stream. Giveaway authorization retains its actual owner/moderator rule.

Broadcaster-only API actions remain explicitly delegated operations using the broadcaster's server-owned grant, with the initiating team member audited. A runtime migration does not broaden who may impersonate the broadcaster.

Test Twurple components individually under Workers. Reuse compatible REST components, but replace process-oriented auth/listener lifecycle mechanics where needed. Existing domain services should depend on parsed adapters rather than the selected SDK.

## Client realtime and jobs

Use authenticated **hibernatable WebSockets** from desktop/browser clients to the appropriate object for live state. Hibernation is available for accepted inbound sockets, not the outbound Twitch connection. An outbound reader should not keep otherwise-idle workspace objects awake unnecessarily.

Preserve existing bounded retention, epoch/revision snapshots, private channel filtering, hidden-view behavior, and account-switch fencing. Store authorization identity and subscription metadata needed to reconstruct connections after hibernation; revalidate membership before delivering restricted data. Cacheable UI state is not authority.

SSE can remain for individual flows during migration. Long-lived ordinary streams do not have the same DO hibernation advantage as the hibernatable WebSocket API.

Queues are for durable background work. Their delivery is at least once and ordering is not guaranteed. Use immutable operation/event IDs, explicit retry ownership, and persisted progress. Do not put a generic queue between every chat event and its live UI, or treat queue arrival order as Twitch event order. Draw/stop/reset commands must account for any accepted-but-unprocessed input and retain visible gap/backlog semantics.

The expanded product needs a general automation engine, but not an always-running process per rule. Start with bounded workspace-owned run records and a persisted due-work scheduler. Queues can wake/reconcile replay-safe work; they never blindly replay Twitch/OBS effects. Workflows remain an option for later long-lived orchestration, not an authorization owner or automatic retry layer around ambiguous writes.

## Unified automation architecture

### Alternatives and recommendation

| Approach                                                                 | Advantage                                                  | Trade-off / decision                                                                                    |
| ------------------------------------------------------------------------ | ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| Dashboard plus wrappers around existing bots                             | Faster automation breadth through existing engines         | Different ownership/configuration models and compatibility work; user chose a new unified model instead |
| Run everything on the desktop                                            | Direct native effects and broad local scripting            | Shared authority/collection depends on a device; violates the independent-backend requirement           |
| Run everything in ordinary Workers                                       | Hosted availability and one runtime                        | Does not supply a secure arbitrary-code boundary or direct local OBS/audio/hardware access              |
| Cloud-owned definitions/runs + isolated scripts + paired native executor | Unified collaboration without making the streamer a server | **Recommended.** More orchestration/security work; effects are not a cross-system transaction           |

The Workspace DO owns immutable published definitions, approval/capability manifests, bounded trigger indexes, run/step records, due work and receipts. It intentionally serializes that workspace's state transitions, not all users' work. Do not add a DO per run initially or send every chat message through a global automation queue.

Existing collectors remain authoritative for their own event eligibility/order/generation rules. A normalized event is offered to bounded matching; one logical source event plus published rule version plus trigger identity creates at most one admitted run. Match/run/step limits, maximum wait/run duration, retention and trace-size limits must be fixed and tested before enabling broad intake. Exhaustion is visible, not silently dropped.

Persist the next due deadline rather than leaving a JavaScript timer alive. One DO alarm is shared by due run work and other workspace maintenance; its scheduler selects the earliest durable deadline and performs bounded batches. Alarms are not a promise of subsecond animation timing. Timing-sensitive native sequences belong to an explicitly claimed, bounded device plan with defined cancellation/expiry semantics.

### Publication, identities and authority

1. A member with configure permission saves a validated draft against its revision.
2. A reviewer authorized to grant the declared effects approves the immutable version and script content hashes. Initially require owner approval for scripts and native effects.
3. Publication pins the action/resource/device/account manifest. Editing effect-bearing content creates a new version and invalidates its approval.
4. Manual starts resolve the initiating session; event starts come only from verified ingestion. Viewer IDs/event text never become execution authority.
5. A run has a workspace automation principal, separate from its initiator, rule approver, collector account and action's executing account. That principal is only a scoped reference to approval, not a Twitch identity or a universal owner credential.
6. Before each step, recheck current membership/approval/resource state, rule enablement, bounds and deadline. Manual chat/moderation retains the acting user's own identity; any background or broadcaster-bound action requires an explicitly selected, approved grant with fresh actual role/scopes. No implicit broadcaster fallback.

Configure, review/publish, invoke, inspect traces, cancel, and use a paired device are distinct permissions. Invoking a rule does not grant editing its code, changing its execution account, or reading its private inputs. Published definitions cannot contain session/Twitch/OBS secrets.

### Script sandbox

Use **Cloudflare Dynamic Workers as the candidate script adapter**. Current primary docs support runtime-isolated user code, `globalOutbound: null`, and lower CPU/subrequest limits on Workers Paid. Start with a bounded JS module and schema-approved JSON input/output; TS authoring can compile to a version-pinned JS artifact through a separate validated build seam.

- No OAuth/session/OBS credentials, arbitrary bindings, financial storage, actor-private moderation lanes, filesystem access, or unrestricted network.
- Scripts transform permitted values or propose typed actions. The trusted host validates output size/schema and checks every proposal against the approved manifest and current authority before dispatch.
- Use stable workspace/script-version identity and immutable code, not a new sandbox identity per invocation. Treat isolate globals as untrusted; they are not authoritative application state or a cross-tenant/session cache.
- Do not let scripts choose giveaway/call winners or money precision. Those stay with their owning domain services and receipts.
- Infinite loops, oversized output, invalid imports and denied network calls produce explicit failures without subsequent effects. Platform exceptions are classified at the adapter boundary.
- Scripts must never run through `eval`, `node:vm`, generic Electron IPC, or an unrestricted native bridge. Node's own docs explicitly state `node:vm` is not a security mechanism.

Workers for Platforms is an alternative if later users deploy independent applications with their own bindings; it is not required for the first script transform. Validate Dynamic Workers account availability, isolation, cancellation, quotas and cost before enabling user code. An unavailable sandbox disables scripting visibly; it never falls back to unsafe local execution.

### Typed first-slice contracts

The first published rule selects a permitted hunt widget target, optionally transforms bounded data, and requests one paired widget visibility action. The following are proposed schemas/types, not existing exports. IDs are distinct parsed values; JSON numbers are finite, and domain money still parses through the existing exact-money schemas.

```ts
type AutomationValue =
  | null
  | boolean
  | number
  | string
  | readonly AutomationValue[]
  | { readonly [key: string]: AutomationValue };

type AutomationAction =
  | { readonly kind: "widget.select-hunt"; readonly huntId: HuntId }
  | {
      readonly kind: "device.widget-visibility";
      readonly deviceId: DesktopDeviceId;
      readonly widgetId: WidgetId;
      readonly visible: boolean;
    };

type AutomationNode =
  | {
      readonly kind: "action";
      readonly id: AutomationNodeId;
      readonly action: AutomationAction;
      readonly next: AutomationNodeId | null;
    }
  | {
      readonly kind: "script";
      readonly id: AutomationNodeId;
      readonly scriptVersionId: ScriptVersionId;
      readonly next: AutomationNodeId | null;
    }
  | {
      readonly kind: "delay";
      readonly id: AutomationNodeId;
      readonly delayMs: number;
      readonly next: AutomationNodeId | null;
    }
  | {
      readonly kind: "condition";
      readonly id: AutomationNodeId;
      readonly variable: AutomationVariableName;
      readonly equals: null | boolean | number | string;
      readonly whenTrue: AutomationNodeId | null;
      readonly whenFalse: AutomationNodeId | null;
    };

type AutomationRunState =
  | { readonly kind: "ready"; readonly next: AutomationNodeId }
  | { readonly kind: "waiting-until"; readonly resumeAt: number; readonly next: AutomationNodeId }
  | {
      readonly kind: "dispatching";
      readonly stepId: AutomationStepId;
      readonly attemptId: EffectAttemptId;
    }
  | {
      readonly kind: "awaiting-outcome";
      readonly stepId: AutomationStepId;
      readonly attemptId: EffectAttemptId;
    }
  | { readonly kind: "completed" }
  | { readonly kind: "failed"; readonly stepId: AutomationStepId; readonly failure: LedgerFailure }
  | { readonly kind: "cancelled" }
  | {
      readonly kind: "outcome-unknown";
      readonly stepId: AutomationStepId;
      readonly attemptId: EffectAttemptId;
    };

type ScriptOutput = {
  readonly variables: Readonly<Record<string, AutomationValue>>;
  readonly proposedActions: readonly AutomationAction[];
};

type ScriptSandboxPort = {
  evaluate(
    input: {
      readonly workspaceId: StreamerWorkspaceId;
      readonly scriptVersionId: ScriptVersionId;
      readonly contentHash: ScriptContentHash;
      readonly values: AutomationValue;
      readonly cpuBudgetMs: number;
      readonly outputBudgetBytes: number;
    },
    signal: AbortSignal,
  ): Promise<LedgerResult<ScriptOutput>>;
};
```

A published definition records workspace/definition/version IDs, entry node, bounded node set, trigger schema, declared variables, script hashes, approval revision and allowed effect targets/accounts. Parsing checks unique/reachable nodes, valid references, variable/output schemas and an acyclic first-slice graph; loops/parallel composition are later explicit bounded constructs. The editor and script SDK share action schemas, but a valid action shape is never proof of permission.

Boundary code parses drafts, start parameters, incoming events, script output, runtime-hop payloads and persisted run rows with Zod. Native/provider adapters return typed confirmed/rejected/unknown outcomes. Extend owning failure/response schemas for invalid definitions, revoked authority, script budget/output failures and unavailable effects; preserve the repository's explicit result convention and actionable step-specific messages.

| Proposed entrypoint                      | Input → outcome                                                                                                                                 |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| Save/review/publish workspace automation | Session-derived actor + expected definition/membership revision + parsed graph/manifest → draft or immutable approved version                   |
| Start manual run                         | Authorized actor + published version + operation ID + declared parameter values → one authorized run receipt                                    |
| Accept normalized event                  | Verified source assignment + logical source event ID + original order/generation metadata → bounded deduplicated rule matching                  |
| Inspect/cancel run                       | Current authorized workspace actor + run ID/revision → scoped trace or cancellation of unclaimed work                                           |
| Simulate definition                      | Authorized reader + redacted/synthetic input + definition version → simulated trace/action proposals, with no live dispatcher or native channel |

### Execution trace and uncertain effects

```text
Mod invokes published "Show hunt" automation
  → Worker parses declared inputs and resolves actual session
  → Workspace DO authorizes invocation, finds matching receipt, pins version/input
  → persist run and next step
  → optional isolated script → bounded parsed values/action proposals
  → reauthorize each step and current target revisions; claim effect attempt
  → owning widget/hunt service commits cloud mutation + step receipt together
  → next device step uses current pairing/permission claim
  → desktop journals claim → local OBS operation → confirmed/rejected/unknown receipt
  → both authorized apps show trace and what remains committed

Duplicate event / restart / scheduled wake
  → recover pinned run, current approval and saved step outcomes
  → resume only undispatched or replay-safe transitions
  → interrupted dispatched effect becomes unknown; do not create a replacement attempt

Disable/revoke/cancel
  → commit current approval/run/grant revision
  → new starts and affected unclaimed/waiting steps stop
  → already claimed effects retain their actual outcome, not a fictional rollback
```

Cloud mutations and external Twitch/OBS/audio effects are separate boundaries. A failed OBS step does not undo a saved widget target; the trace must say which changes remain. Claim/attempt records precede external I/O. Do not automatically reclaim an expired lease and resend an effect whose dispatch may have happened. Read-only reconciliation may establish current state where possible; otherwise show uncertainty and require a deliberate new operation.

Workflows apply automatic step retries by default. Any later Workflow/Queue wrapper must respect the saved attempt state and explicitly prevent ambiguous external-effect re-execution; typed unknown outcomes halt the affected run. Durable scheduling is not an exactly-once delivery guarantee.

Automation adapters must preserve actual feature invariants, including rules currently enforced only by UI. For example, calls require closure before Spin in `src/client/twitch/calls/game-call-pool.tsx:120-130`, while `GameCallRules.draw` does not currently enforce that collection state. Add the owning server/domain guard before exposing a draw action, rather than letting automation bypass it. This plan does not change the rule or implement that fix.

Broad audience, native integration and cross-platform protocols will get their own typed contracts when their supported-use-case tranche is selected. They are product roadmap areas here, not invented generic APIs or a promised plugin runtime.

## Rainbet and imports: the largest storage adaptation

D1 is SQLite-based, but it is not a remote `bun:sqlite` file. Its APIs, transactional boundaries, query limits, and report costs differ.

Current published constraints relevant to this project:

- Workers have 128 MB of memory per isolate, shared by concurrent invocations in that isolate.
- A paid D1 database has a 10 GB limit; SQL statements have bounded parameters and row size.
- D1 batches are transactional, but they do not create an arbitrary long-lived JavaScript transaction around multiple awaited operations. A conditional update affecting zero rows does not automatically roll back unrelated statements in a batch.
- SQLite-backed DOs also have per-object storage and row-size limits. Large hunt/pool state should use suitably bounded or normalized rows rather than assuming an unlimited JSON blob.

The existing 20-MiB/200,000-row import path needs a real spike. Proposed flow:

1. Stream original CSV bytes into a private R2 object, retaining checksum, destination owner, and verified actor.
2. Parse and validate in bounded work units; persist preview/progress without exposing partially imported bets.
3. Stage the proposed result against an explicit owner revision and exact owner-wide balances.
4. At confirmation, recheck authorization and the current revision/merge invariants. Publish a complete valid result atomically, or report a conflict requiring recomputation.
5. Refresh reports only after publication; clean up abandoned staging objects with an explicit retention policy.

A versioned staging/publication scheme is a candidate, not an implemented D1 transaction guarantee. Prove it through the current stale/equal-revision conflict and monetary-range cases before selecting the final schema. If D1 makes these invariants impractical, evaluate a dedicated ledger-owner DO rather than weakening atomic imports.

Report endpoints must avoid loading every bet into an isolate for every request. Use indexed queries, bounded aggregation, explicit report revisions, and appropriately cached projections. Preserve exact money, completed-bet accounting, aggregate payout/stake RTP, exported date semantics, and existing FX rules.

Start with a small number of D1 databases and owner-scoped queries. Tenant sharding becomes a deliberate capacity boundary as the product grows; the 10 GB database limit is not an unlimited all-user archive.

## Widgets and future alerts

The public widget Worker verifies a narrow source capability and asks the workspace for its render projection. A mod updating a hunt and its target commits both in that workspace before clients receive a new revision. The source page runs in OBS's browser, independently of the desktop UI.

For alerts: verified event → durable activity/eligibility record → presentation queue → selected overlay output. Keep the alert ID and playback attempt separate from the originating Twitch event ID. Define expiry and uncertain acknowledgment behavior before enabling retries; exactly-once sound playback across crashes cannot be guaranteed merely by adding Queues.

R2 stores user-uploaded media and installers. Keep public assets, private imports, and private exports in distinct access scopes. The streamer's desktop supplies the local OBS integration; Cloudflare remains the shared application's backend.

### Widget editing versus controlling the streamer's OBS

These are distinct operations in the same desktop application:

- **Change widget appearance, update hunt data, or manage a source link:** save authorized cloud state. An existing OBS Browser Source fetches the updated projection. The streamer's desktop app does not need to be running for this path, though OBS and its network connection must be available to display it.
- **Create/remove an OBS browser source, set its URL, or toggle a scene item:** send a named device action through Cloudflare to the streamer's paired desktop. That desktop executes the permitted obs-websocket request locally and reports the result.

The moderator's app does not need the streamer's OBS password or a direct network connection to the streamer's computer. The streamer desktop initiates an authenticated outbound cloud connection and separately connects to local OBS. Store OBS credentials only on that paired device.

```text
Moderator desktop requests a permitted source change
  → Worker resolves the mod's session
  → Workspace DO checks current grant, target device, and action policy
  → persist operation ID, immutable action, expiry, pairing/permission revision
  → authenticated outbound device channel delivers the command
  → desktop parses it and claims execution against current cloud authority
  → journal the claim before executing the named local OBS operation
  → execution outcome recorded and shown in both desktop apps
```

Actual OBS control requires the paired streamer desktop and OBS to be running. When the device is unavailable, show that status and reject new immediate-control requests. A disconnect after dispatch can produce an uncertain outcome; do not automatically replay it later. Reconnection must reject expired/revoked commands, and multiple paired computers require an explicit active OBS target.

Device permissions are separate from hunt/widget permissions. The bridge exposes an allowlisted action set, not arbitrary native execution or unrestricted raw OBS requests.

For the first device slice, support **setting the visibility of one owner-paired widget scene item**, not a generic scene editor. Further source creation, URL assignment, and removal are separate allowlisted operations with their own grants and tests. A source URL must resolve from an authorized widget instance; a mod cannot supply an arbitrary local file or executable URL.

Execution claims serialize with grant removal and unpairing inside the workspace. A command not yet claimed is rejected after revocation/expiry. An already claimed or completed OBS operation cannot be guaranteed canceled by later revocation; record that outcome honestly. A crash between OBS execution and receipt persistence is uncertain, not permission to replay. Operation IDs bind workspace, actor, device, and immutable action; receipt recovery also requires current authorization.

## Proposed code boundaries and execution traces

Keep current client/domain/API/adapters/storage layers. Add Cloudflare composition points rather than copying features into a second implementation.

| Existing seam                                          | Cloudflare implementation                                                                          |
| ------------------------------------------------------ | -------------------------------------------------------------------------------------------------- |
| `src/server/local-server.ts` startup                   | New Worker entrypoint; no filesystem listener or personal-database open during import              |
| `src/api/ledger-api.ts` injected dependencies          | Hono Worker composition with app identity and resource scope; no blanket three-profile gate        |
| `src/server/twitch-runtime.ts` process-owned lifecycle | Account/workspace DO ownership, durable desired state, alarms, webhook registration/reconciliation |
| `src/storage/local-ledger.ts` Bun connection           | Feature-specific D1 and DO-SQLite adapters; domain modules do not receive raw bindings             |
| `src/client/http/ledger-client.ts` and chat delivery   | Shared validated HTTP client plus platform/session and realtime adapters                           |
| Public hunt API/overlay projection                     | Dedicated Worker route surface and assets; read-only capability remains the boundary               |

Proposed RPC shapes, with IDs/commands/receipts parsed by the owning domain schemas:

```ts
type StreamerWorkspacePort = {
  applyHuntCommand(input: {
    readonly actor: VerifiedActor;
    readonly operationId: OperationId;
    readonly expectedMembershipRevision: number;
    readonly huntId: HuntId;
    readonly expectedHuntRevision: number;
    readonly command: BonusHuntCommand;
  }): Promise<LedgerResult<HuntCommandReceipt>>;

  acceptTwitchEvent(input: VerifiedTwitchEvent): Promise<LedgerResult<EventReceipt>>;
};
```

These are design sketches, not existing exported types. The HTTP/WebSocket boundary derives `VerifiedActor` from the application session, never from a client-selected ID. The owning DO checks current membership/resource state; `expectedMembershipRevision` is a stale-client fence, not proof of permission. Webhook verification resolves `VerifiedTwitchEvent` through the stored subscription assignment.

The first OBS bridge contract is deliberately narrow:

```ts
type ObsWidgetAction = {
  readonly kind: "set-widget-visibility";
  readonly widgetId: WidgetId;
  readonly visible: boolean;
};

type ObsDeviceCommand = {
  readonly operationId: OperationId;
  readonly workspaceId: StreamerWorkspaceId;
  readonly actorId: ActorId;
  readonly deviceId: DesktopDeviceId;
  readonly membershipRevision: number;
  readonly pairingRevision: number;
  readonly expiresAt: number;
  readonly action: ObsWidgetAction;
};

type ClaimedObsDeviceCommand = ObsDeviceCommand & {
  readonly executionClaimId: ExecutionClaimId;
};

type ObsDeviceOutcome =
  | { readonly kind: "completed"; readonly operationId: OperationId }
  | {
      readonly kind: "rejected";
      readonly operationId: OperationId;
      readonly reason:
        "expired" | "revoked" | "unsupported" | "obs-unavailable" | "source-unavailable";
    }
  | { readonly kind: "outcome-unknown"; readonly operationId: OperationId };

type ObsDevicePort = {
  execute(command: ClaimedObsDeviceCommand, signal: AbortSignal): Promise<ObsDeviceOutcome>;
};
```

IDs above are distinct schema-parsed values, not interchangeable strings; `expiresAt` is a validated Unix-millisecond deadline. Reuse Zod and the current `ok/value` versus `ok/error` result convention. Model invalid input, unauthenticated access, denied grants, revision/payload conflicts, unavailable devices, and uncertain effects as typed failures/outcomes; extend shared response schemas rather than collapsing them into a generic request failure. Reparse runtime-hop payloads and persisted rows before invoking services. An execution-claim type is not itself authentication: the paired device obtains and validates its claim over the authenticated cloud channel.

| Boundary                        | Parsed input → output / side effect                                                                                  |
| ------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| Desktop renderer → main/preload | Named app operation + expected account/workspace generation → parsed DTO or structured failure; no credential export |
| Desktop login → hosted session  | Bound login attempt + one-use redemption proof → installation-scoped session; cancel expires pending state           |
| App API → Workspace DO          | Session-derived actor + resource/operation/revision + domain command → authorized receipt and revision notification  |
| Workspace DO → paired desktop   | Registered immutable `ObsDeviceCommand` → current-authority execution claim → `ObsDeviceOutcome`                     |
| Desktop → local OBS             | Claimed allowlisted action + owner-paired source binding → parsed obs-websocket response or uncertain outcome        |
| Public widget → projection      | Revocable source capability → render DTO only, without dashboard identity or financial/private moderation data       |

```text
Desktop sign-in
  → main creates bound login attempt and opens trusted external login URL
  → hosted Twitch exchange validates actual identity
  → initiating installation redeems one-use app-session handoff
  → main keeps credential and supplies parsed DTOs to shared React UI

Mod edits hunt
  → Worker parses request and resolves app actor
  → Workspace DO validates grant + resource/revision
  → authorized matching receipt recovers a lost response before stale-revision rejection
  → resolve catalogue/FX outside transaction; recheck current grant and hunt revision
  → one DO-SQLite transaction saves hunt, widget target, receipt, revision
  → authorized desktop/browser updates and public widget projection

Actor refreshes Twitch grant
  → Account DO claims current grant revision
  → Twitch HTTP exchange outside transaction
  → compare current revision before persisting rotated grant
  → revoke/re-auth result propagated explicitly

Background job retries
  → queue consumer parses operation ID and immutable input reference
  → owning service finds progress/receipt
  → apply only the missing safe transition
  → persist result before acknowledging delivery

Owner removes mod/device access
  → Workspace DO commits membership/pairing revision
  → existing delivery reauthorizes/closes; pending claims reject
  → desktop/browser clears restricted views and old workspace resources
  → already claimed/completed side effects retain truthful audit outcomes
```

### Files to add/change during implementation

| Proposed area                                                              | Responsibility                                                                                                              |
| -------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `src/worker/` and `src/durable-objects/`                                   | Worker composition, workspace/account object classes, alarms, authenticated/public delivery                                 |
| `src/desktop/`                                                             | Main/preload entrypoints, packaged renderer bootstrap, session transport, windows/tray, local device bridge                 |
| `src/domain/workspaces/` and `src/api/workspaces/`                         | `StreamerWorkspace` membership, invitations, authorization, command/receipt APIs                                            |
| `src/domain/obs/` and `src/adapters/obs/`                                  | Typed device commands/outcomes and allowlisted local obs-websocket translation                                              |
| `src/domain/automation/`, `src/api/automation/`, `src/storage/automation/` | Separate definition, run, action and scheduler modules; approval, parsing, run/step receipts and current-authority dispatch |
| `src/client/automation/` and `src/adapters/automation/`                    | Shared visual/script editor, simulation/run trace, and isolated script adapter; no feature-wide catch-all/barrel            |
| `src/storage/workspaces/`, `src/storage/hunts/`, `src/storage/ledger/`     | Feature-owned DO/D1 adapters and schema/version ownership                                                                   |
| `src/client/workspaces/` and existing `src/client/app/`                    | Workspace selector, team settings, scoped navigation and stale-device/connection state                                      |
| `src/client/http/` and existing chat delivery/controller files             | Validated browser/desktop transports, session-generation fencing and bounded realtime                                       |
| `scripts/desktop/` and adjacent integration tests                          | Packaging, two-installation smoke checks and real Cloudflare-runtime verification                                           |

Adapt the existing hunt schema/service/storage, Twitch identity/auth ports, API identity gate, and public overlay projection at those seams. Do not copy working features into desktop-only services or delete the local entrypoint before a controlled cutover. Worker bindings, DO/D1 migrations, and desktop packaging configuration are implementation deliverables, not changes made by this plan.

## Cloudflare Containers assessment

Containers can run Bun, but the current Containers FAQ states that **all container disk is ephemeral**. Therefore placing the existing authoritative SQLite database in a Container is not the equivalent of Railway's persistent-volume proposal.

Containers are useful for an isolated incompatible reader or resource-intensive task after persistence is externalized. An R2 FUSE mount is not established as a safe substitute for SQLite's WAL/locking requirements. With a runtime migration acceptable, favor native Workers/DO/D1 boundaries rather than keeping the entire server in a Container.

## Pricing and operations

Official pricing checked 2026-09-29. USD, before tax; account allowances may also be consumed by other projects.

| Component     | Current published baseline                                                                               |
| ------------- | -------------------------------------------------------------------------------------------------------- |
| Workers Paid  | $5/account/month minimum; includes 10 million requests and 30 million CPU-ms                             |
| Static Assets | Ordinary direct asset requests free; dynamic Worker execution is metered                                 |
| D1            | Includes 25 billion rows read, 50 million rows written, and 5 GB storage/month; overages apply           |
| DO compute    | Includes 1 million requests and 400,000 GB-s/month; request and duration overages apply                  |
| DO SQLite     | Includes SQL read/write allowances and 5 GB-month; additional storage $0.20/GB-month                     |
| Queues        | Includes 1 million operations/month; typically three operations per successfully delivered small message |
| R2 Standard   | Includes 10 GB-month and specified operation allowances; additional storage $0.015/GB-month              |

**$5 is the platform minimum, not a promised application bill.** Continuously active account readers, frequent events, chat retention, and imports can consume the allowances.

Illustration: three DOs continuously non-hibernating for 30 days consume 995,328 GB-s using the pricing page's 128-MB allocation calculation. After the 400,000 included GB-s, current million-GB-s rounding produces $12.50 duration overage: **$17.50 including the $5 platform minimum**, before request/CPU/storage/queue/R2 overages. Hibernating objects can cost less; more always-active objects cost more.

The earlier **$10–40/month tentative allowance covered the small-team companion workload**, not this expanded automation platform. Do not carry it forward as a budget for broad event matching, scripts, retained run traces, media/TTS, additional platforms or public-product scale. Re-estimate from measured workload; domain registration, signing and external CI also remain separate.

Dynamic Workers add daily unique-worker/code-version charges alongside request and startup/execution CPU usage. Stable tenant/script-version identity avoids per-invocation creation charges but does not remove usage costs. Script/run quotas, event fan-out, storage retention and integration/media bills become product controls; verify them before setting pricing or a production spending limit.

Operations to implement:

- Separate staging bindings, databases, object namespaces, buckets, secrets, and Twitch subscriptions.
- Explicit schema/API versioning; client compatibility across desktop releases and rolling Worker/DO versions.
- Token validation and subscription reconciliation independent of open clients.
- Visible collection gaps, queue age, failed jobs, permission failures, and rejected stale commands.
- D1 Time Travel and DO point-in-time recovery, plus application-level exports to private R2. Recovery across different stores is not one global transaction; reconcile projection/outbox generations after restore.
- R2 is same-provider storage in this design. It provides export retention/portability, not an independent-provider backup.

## Migration and proof plan

Implement vertical slices, not a wholesale backend rewrite followed by a desktop wrapper. Effort is relative: L is a focused cross-cutting slice; XL needs several such slices. The overall transition is XL; calendar estimates follow measured spikes.

| Milestone | Deliverable                                          | Effort             | Depends on                                           | Exit criterion                                                                                                                                                                                                                                                                                                 |
| --------- | ---------------------------------------------------- | ------------------ | ---------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1         | Identity + shared-desktop hunt/widget tracer bullet  | XL                 | —                                                    | Two instances of the same packaged app use distinct test identities; owner invites mod; authorized hunt edits update both clients and OBS's hosted widget; one receipt survives a lost response and DO restart; unrelated workspace/financial access and revoked grants reject                                 |
| 2         | Paired local OBS bridge + delegated device action    | XL                 | 1                                                    | Streamer pairs authenticated local OBS; permitted mod sets one paired widget's visibility; wrong workspace/device and expired/revoked commands reject; actions execute only after a valid claim; disconnect/crash never automatically replays an uncertain write                                               |
| 3         | Versioned visual automation + durable run trace      | XL                 | 1–2                                                  | Mod invokes published Show hunt rule through typed actions; condition/delay and manual plus one normalized event trigger work; duplicate input/restart recovers the same run; revocation stops unclaimed work; trace records partial/uncertain outcomes                                                        |
| 4         | Sandboxed scripts + first general widget/alert slice | XL                 | 3 + sandbox/alert policy gates                       | One bounded script transform uses the same action policy; hostile code/egress/output limits cannot produce effects; simulation has no live dispatcher; second widget and one synthetic/manual alert obey selected-output/expiry/unknown policies; live provider alerts require their verified transport/scopes |
| 5         | Twitch feature parity + cloud-owned collection       | XL                 | 1; core automation for exposing new rule actions     | Transport/scope matrix verified for enrolled and unrelated watched channels; actor-private feeds stay private; collection continues with both apps closed; replay, permanent bans, delayed events, idle eviction/reconnect, and revocation retain current semantics                                            |
| 6         | Financial/import/report adapter                      | XL                 | 1 + explicit data-owner approval before real uploads | Synthetic large CSV publication is atomic under conflict/retry/restart; exact totals and owner-wide bounds match fixtures; representative reports/imports fit measured Workers/D1 budgets; legacy ownership remains unchanged                                                                                  |
| 7         | Team alpha packaging + controlled cutover            | XL                 | 1–6 + release gates below                            | Same Windows/Linux app supports streamer/mod collaboration and the first visual/script automation; workspace switching, tray/popouts, secret storage, compatibility, release authenticity and restore pass; old/new collectors never compete; production cutover separately approved                           |
| 8         | Broader tool/integration coverage                    | Multiple XL slices | 7 + owner-prioritized supported-use-case matrix      | Add supported triggers/actions, audience tools, native integrations and platforms by tested workflow; onboarding, simulation/debugging and resource policies stay unified; do not claim parity solely from action counts                                                                                       |
| 9         | Public-product readiness                             | XL                 | Selected milestone-8 coverage + operational approval | Self-service enrollment, quotas/retention, tenant isolation, key/grant lifecycle, release/support matrix, recovery and sustainable usage pricing pass                                                                                                                                                          |

Keep existing `bun:test` domain coverage. Add integration coverage that exercises actual `workerd`, D1, DO storage/restarts, alarms, and queue redelivery; ordinary Bun tests alone cannot validate Cloudflare lifecycle guarantees. Use synthetic state until each boundary passes.

**First product demonstration = milestones 1 + 2:** two desktop installations; streamer connects OBS; lead mod joins, updates a hunt/widget, and performs one permitted OBS source action. Prove denied access and disconnect behavior in the same demonstration. Browser access uses the same contracts, but is not a substitute for the moderator desktop acceptance test.

**First automation demonstration = milestones 1–4:** the same mod launches a reviewed visual rule, sees its durable step trace, and uses a bounded script transform without credentials or direct native access. Rule edits require renewed approval; a disconnect cannot silently replay OBS/audio/Twitch effects.

Twitch and financial feasibility work may proceed independently once the identity boundary works. Run transport, D1 import/report, script isolation and event/run fan-out checks early, before bulk porting or final schema/runtime commitments. A failed gate changes that adapter/topology; it does not weaken the financial, Twitch or native-authorization invariants.

Broader/public coverage is part of the product ambition, not a condition for calling the first collaboration slice useful. Exact milestone-8 tranches need their own bounded acceptance criteria; this document does not claim a complete clone of every existing tool's integrations.

### Vertical red-green-refactor verification

For each row below, add one failing behavior test through the public API or real seam, implement the minimal path, verify, then deepen. No module mocks or tests that bypass membership/command parsing.

1. **Installation identity:** only the initiating installation redeems a one-use login; cancel/logout/account switch cannot deliver results into an old private view.
2. **Invitation and scope:** the intended verified mod accepts once; an unrelated actor/workspace cannot obtain hunt, financial, private moderation, or device access.
3. **Shared hunt receipt:** one mod edit changes both desktop snapshots and the widget; conflict preserves input; authorized lost-response retry returns the same receipt, including after DO restart.
4. **Desktop boundary:** untrusted content/frame cannot invoke native operations or read secrets; unavailable Linux protected storage is explicit; popouts do not duplicate sessions/bridges.
5. **Delegated OBS action:** current grant plus correct device pairing permits one visibility action; workspace mismatch, stale membership, revoked pairing, and expired/unclaimed commands reject.
6. **Uncertain effects:** disconnect before dispatch is unavailable; loss after claim/execution is uncertain; restart/reconnect and receipt polling never automatically rerun OBS/Twitch writes.
7. **Independent Twitch runtime:** clients close without stopping collection; webhook/socket replay deduplicates, delayed moderation retains exact ordering/identity, and lifecycle interruptions surface gaps.
8. **Atomic financial import:** concurrent revision changes, conflicting rows, owner-wide money overflow, worker restart, and queue redelivery reveal either prior committed history or the complete valid publication, never partial imported history.
9. **Release/cutover:** packaged Windows/Linux apps plus real OBS pass shared workflows; source capability rotation isolates public rendering; restore and single collector ownership are rehearsed before separately authorized production migration.
10. **Automation publication/run:** immutable approved graph, duplicate manual/event start, conditional/delayed resume, edited script hashes, canceled/revoked steps and run/trace access exercise the real workspace boundary. Verify a confirmed earlier cloud step remains visible when a later native step fails.
11. **Script/simulation isolation:** denied network and binding access, CPU/output exhaustion, invalid/prohibited action proposals and cross-workspace targets never dispatch effects. Dry-run event replay cannot reach the live provider/device dispatcher; winners/money stay domain-owned.

Measure CPU/RAM, foreground input latency, OBS render/dropped frames, DO duration, and storage/query work using representative synthetic chat/import workloads. Set pass/fail budgets with the team before declaring the desktop shell or hosting allowance validated.

The backend adaptation remains substantial. Most React components, schemas, money rules, hunt transitions, and feature semantics remain reusable. The broader ambition additionally requires a genuinely new automation/editor/sandbox/presentation system. Runtime composition, storage transactions, imports/reports, OAuth state, connection lifecycle and long-term integration maintenance are separate major workstreams.

## Validation gates and remaining decisions

The shared desktop/Cloudflare direction is the planning baseline. These narrower decisions are not silently approved:

| Gate/risk                           | Required decision or mitigation                                                                                                                                                       | Owner                       | Blocks                                         |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------- | ---------------------------------------------- |
| Desktop footprint/security          | Packaged Electron workload alongside OBS; agree performance budgets; change shell if it cannot meet them                                                                              | Maintainer + team           | Shell commitment and release                   |
| Desktop session handoff             | Review installation proof, one-use redemption, cancellation, credential storage, and current-account fencing                                                                          | Maintainer                  | Real-user desktop authentication               |
| Tool defaults and native delegation | Approve role presets, source-link privileges, paired-device policies, and first allowlisted OBS operations; finance stays independent                                                 | Streamer owners             | Enabled team permissions                       |
| Real financial data location/access | Obtain affected owners' approval; review legacy owner/grant mapping and retention                                                                                                     | Data owners + product owner | Real-data upload/cutover                       |
| D1 import/report behavior           | Prove publication and query budgets; use a dedicated ledger-owner DO if needed rather than weaken atomicity                                                                           | Maintainer                  | Financial adapter/cutover                      |
| Twitch transport/lifecycle          | Verify every subscription's identity/scopes, connection budget, idle recovery and private feed routing; Container only if an identified native compatibility gap remains              | Maintainer                  | Collection migration                           |
| OBS uncertainty/revocation          | Current-authority claim, local journal, visible unavailable/unknown states, no ambiguous replay; already claimed effects are not guaranteed cancelable                                | Maintainer                  | Delegated device release                       |
| Linux distribution and updates      | Select supported package/environment matrix; test Wayland/X11, keyring/tray behavior, update authenticity and version compatibility                                                   | Maintainer + team           | Team release; public support promise           |
| Hosted recovery/cost                | Rehearse cross-store restore, collector authority transfer, and staging load; operator approves deployment and spend separately                                                       | Product owner + maintainer  | Production cutover                             |
| Automation authority and quotas     | Approve publish/review/invoke/cancel policies, executing-account manifests, run/match/step/wait bounds and trace retention; test disable/revocation during waits                      | Product owner + maintainer  | Milestones 3–4                                 |
| Script sandbox                      | Prove Dynamic Workers isolation, account availability, denied egress/bindings, output/CPU limits, cancellation and per-version cost; never fall back to desktop eval                  | Maintainer                  | Script enablement                              |
| Local timing/offline automation     | Measure cloud round-trip versus direct local effect budgets; separately define any owner-local hotkey/timing lane without allowing offline shared writes or stale moderator authority | Product owner + maintainer  | Native automation breadth / performance claims |
| Alert playback policy               | Define selected output owner, expiry and uncertain acknowledgment behavior                                                                                                            | Product owner               | Milestone 4 alert slice                        |
| Broad feature/platform coverage     | Prioritize representative supported workflows, identify provider/API limitations and release tranches, and validate quality before claiming superiority                               | Product owner + team        | Milestones 8–9                                 |

Plan edits are documentation-only. No dependencies, application code, databases, production listeners, cloud resources, commits, or pushes change here.

## Primary sources

- [Workers Static Assets](https://developers.cloudflare.com/workers/static-assets/)
- [Hono on Cloudflare Workers](https://hono.dev/docs/getting-started/cloudflare-workers)
- [Workers limits](https://developers.cloudflare.com/workers/platform/limits/)
- [Workers pricing](https://developers.cloudflare.com/workers/platform/pricing/)
- [Durable Object SQLite transactions and recovery](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/)
- [Durable Object WebSockets and hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
- [Durable Object lifecycle and outbound connections](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/)
- [Durable Object limits](https://developers.cloudflare.com/durable-objects/platform/limits/)
- [Durable Object billing and rounding](https://developers.cloudflare.com/durable-objects/platform/pricing/)
- [D1 batches and sessions](https://developers.cloudflare.com/d1/worker-api/d1-database/)
- [D1 limits](https://developers.cloudflare.com/d1/platform/limits/)
- [D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)
- [D1 Time Travel and exports](https://developers.cloudflare.com/d1/reference/time-travel/)
- [Queues delivery guarantees](https://developers.cloudflare.com/queues/reference/delivery-guarantees/)
- [Queues ordering](https://developers.cloudflare.com/queues/reference/how-queues-works/)
- [Queues pricing](https://developers.cloudflare.com/queues/platform/pricing/)
- [R2 pricing](https://developers.cloudflare.com/r2/pricing/)
- [Containers persistence and lifecycle FAQ](https://developers.cloudflare.com/containers/faq/)
- [Twitch chat-message authorization](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#channelchatmessage)
- [Twitch private AutoMod events](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#automodmessagehold)
- [Twitch suspicious-user event authorization](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#channelsuspicious_usermessage)
- [Twitch webhook verification and acknowledgment](https://dev.twitch.tv/docs/eventsub/handling-webhook-events/)
- [Electron security and renderer/native boundaries](https://www.electronjs.org/docs/latest/tutorial/security)
- [Electron protected credential storage and Linux fallback](https://www.electronjs.org/docs/latest/api/safe-storage)
- [obs-websocket authentication and protocol](https://github.com/obsproject/obs-websocket)
- [Dynamic Workers isolated runtime](https://developers.cloudflare.com/dynamic-workers/)
- [Dynamic Workers network/binding isolation](https://developers.cloudflare.com/dynamic-workers/usage/egress-control/)
- [Dynamic Workers CPU/subrequest budgets](https://developers.cloudflare.com/dynamic-workers/usage/limits/)
- [Dynamic Workers daily identity/code-version billing](https://developers.cloudflare.com/dynamic-workers/pricing/)
- [Workers for Platforms isolation alternative](https://developers.cloudflare.com/cloudflare-for-platforms/workers-for-platforms/reference/worker-isolation/)
- [Workflows sleeping and default automatic retries](https://developers.cloudflare.com/workflows/build/sleeping-and-retrying/)
- [Node VM is not a security mechanism](https://nodejs.org/api/vm.html#vm-executing-javascript)
- [Streamer.bot automation and private remote Decks](https://streamer.bot/features)
- [StreamElements Ground Control streamer/mod desktop features](https://support.streamelements.com/hc/en-us/articles/22154503415314-Ground-Control)
- [Firebot effects and audience tools](https://firebot.app/)
- [Mix It Up automation/integration coverage](https://mixitupapp.com/features)
- [Chatterino specialist chat features](https://chatterino.com/)
