# Twitch chat and shared game calls

Date: 2026-09-23

Status: implementation started in `feature/twitchChat`. Product decisions below are user-confirmed; technical compatibility and performance remain verification work.

## Recommendation

Build a custom React chat workspace with a persistent, resizable chat rail. The existing Bun server owns Twitch EventSub WebSocket connections, performs Twitch API actions, and collects game calls. SQLite owns channel-specific pools and draw receipts. An authenticated server-sent event stream (SSE) synchronizes each browser; ordinary HTTP requests perform actions.

Use Twitch's preferred EventSub + Helix API integration. Evaluate server-only `@twurple/auth`, `@twurple/api`, and `@twurple/eventsub-ws` in the first compatibility slice. Keep Twitch-specific SDK objects behind adapters. Reuse the existing public game catalog and wheel's unbiased selection primitive.

This fits the existing React/Hono/Bun/SQLite platform. The main engineering work is account identity, reliable subscription lifecycle, emote rendering, and shared-pool concurrency. Performance must be demonstrated with chat active alongside normal Ledger workloads.

## Confirmed product decisions

- Full chat page plus persistent sidebar across Ledger navigation.
- Member A is the primary streamer; Ghost also needs an independent channel pool. The same model can support Member B's own channel.
- Ghost and Member B need access to Member A's shared list, while preserving their individual Twitch permissions.
- Streamers can enable collection and clear their list.
- Commands use `!<game name>`, including aliases such as `!wanted`.
- Prefer exact known catalogue games; accept other valid names immediately without linking.
- Draw equally among distinct eligible games. Ten callers for Wanted and one for another game means **50/50**, not 10/11 versus 1/11.
- Each viewer has one replaceable active call per channel pool.
- Updated design decision: unmatched/ambiguous calls are immediately eligible under normalized named identities. Catalogue enrichment and aliases are optional; old pending proposals remain available in Call settings.
- Channel owners, Ghost, and Member B can manage game-call pools. Member B has the same chat-workspace/pool permissions as Ghost. This does not expand unrelated Ledger import, hunt, or widget permissions, and Twitch actions still use each person's own verified Twitch authority.
- Winners remain recorded with their callers but are excluded for the current round until explicitly restored.
- Stop preserves entries. Clear starts an empty round and preserves the listening toggle. Restart resumes enabled collection and displays a collection gap.
- Recent raw chat stays bounded and memory-only; calls and roll results persist.
- Banning a viewer removes their call. Deleting their command does not remove it. Temporary timeouts do not count as bans.
- Launch moderation includes basic moderation, AutoMod review, chat modes, warnings, pins/announcements, Shield Mode, suspicious-user tools, unban requests, and moderation activity. Whispers are excluded.

## Development isolation

- Worktree: a separate feature worktree of the earlier standalone project.
- Production remains running in its existing checkout. Development uses its own dependencies, build output, database, and environment.
- Development must be reachable from localhost and the owner's Tailscale-connected phone, using separate API and Vite ports. Do not change production tunnel or Tailscale Serve routes.
- The existing worktree `.env` contains Cloudflare production settings. An isolated launch must not inherit those settings or use the production database.

Working hosting assumption: the current Ledger host remains online during collection. An open browser is unnecessary once server-side collection is enabled. Server downtime interrupts collection.

## Existing code and integration seams

| Area                                                                                         | Grounded current behavior                                                                                               | Integration implication                                                                            |
| -------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| `src/client/main.tsx`, `src/client/app/rainbet-dashboard.tsx`                                | One React root; stable shell; conditional, lazy-loaded pages unmount on navigation.                                     | Own chat runtime above page branches. Full-page and rail views consume the same store.             |
| `src/client/app/dashboard-view-state.tsx`                                                    | Page-memory preferences survive navigation through a broad context.                                                     | Store layout preferences here if appropriate; high-frequency messages need separate subscriptions. |
| `src/client/http/ledger-client.ts`, `src/client/http/ledger-resource-cache.ts`               | Validated resources; bounded page-local caches; mutation invalidation.                                                  | They do not synchronize different browsers. Chat needs explicit live updates.                      |
| `src/server/local-server.ts`                                                                 | API and OBS listeners share one Bun process and shutdown lifecycle.                                                     | Start and stop the collector here; cancel owned work before closing storage.                       |
| `src/api/ledger-api.ts`                                                                      | Shared authenticated Hono middleware; catalog service constructed inside API composition.                               | Inject a shared catalog/runtime into HTTP routes and the collector.                                |
| `src/server/local-access.ts`, `src/domain/ledger-profile.ts`                                 | Local/tailnet visitors all receive Ghost-equivalent Ledger authority. Cloudflare mode maps the three people separately. | Twitch actions require a separate authenticated individual identity, including in local mode.      |
| `src/domain/catalog/game-catalog-service.ts`, `src/adapters/catalog/rainbet-game-catalog.ts` | Global public Rainbet slot discovery using public lobby/sitemap/game metadata, with cached resolution.                  | Reuse public catalog identities and metadata. Actual current completeness has not been measured.   |
| `src/storage/catalog/local-game-catalog.ts`                                                  | Case-insensitive substring search; no game-name fuzzy matcher or game-call aliases.                                     | Add a bounded, deterministic matching policy and channel aliases.                                  |
| `src/domain/catalog/game-picker.ts`, `src/client/catalog/game-picker.tsx`                    | Unbiased random indices; fixed server outcome before animation; bounded display sample. Current spins are stateless.    | Reuse randomness/presentation, then add durable channel-scoped receipts and concurrency control.   |
| `src/storage/hunts/local-bonus-hunts.ts`                                                     | Transactional mutations with expected revisions.                                                                        | Follow this pattern for pool control and rolls. Calls are a separate domain from hunts.            |
| `scripts/browser/smoke-browser.ts`, `scripts/benchmarks/benchmark-ledger.ts`                 | Synthetic in-memory storage, injected sources, browser smoke and large-ledger benchmarks.                               | Extend these seams to test chat/navigation/collection under load.                                  |

Two concrete UI traps:

1. Chat must be excluded from report/FX/workspace loading and empty-import gating, like other reporting-independent pages.
2. `sameProfile()` in `ledger-client.ts` only compares the `profile` query parameter when retaining previous data. A new `channel` parameter needs channel-scoped retention rules so Member A's pool never appears temporarily under Ghost's channel.

## Alternatives considered

| Option                            | Benefits                                                                                                                      | Costs and limits                                                                                                                                                                                 | Assessment                                                                            |
| --------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------- |
| Stock Twitch chat iframe          | Fastest stock chat surface; Twitch owns its interface.                                                                        | Cross-origin embed cannot provide our message-processing UI, custom emote renderer, or Chatterino-style extensions. Collection still needs an API connection. Requires correct `parent` domains. | Useful comparison/prototype, poor fit for the requested experience.                   |
| Custom chat with EventSub + Helix | Structured messages, supported moderation APIs, complete control of performance and layout. Twitch's recommended integration. | We own chat UI, lifecycle, capability handling, and provider integrations.                                                                                                                       | **Recommended.**                                                                      |
| Custom chat with IRC + Helix      | Established ecosystem; closer to traditional desktop chat-client transports.                                                  | IRC is active, but Twitch describes limited features and recommends EventSub. Advanced functionality still requires Helix/EventSub.                                                              | Keep as a documented alternative only if a measured EventSub limitation justifies it. |
| Embed/port Chatterino             | Excellent reference for mature UX and emote behavior.                                                                         | Native C++/Qt application, not an embeddable React component. A port adds a separate platform-sized effort.                                                                                      | Borrow interaction patterns; inspect source when needed.                              |

Chatterino's main repository uses MIT licensing; copied code requires its license notice, and dependencies/assets have their own terms. A custom React interface can reproduce useful workflows without a native-app port. [S1, S2, S10]

## Capability map: what “full chat” can mean

| Capability                                                                               | Evidence and proposed treatment                                                                                                                                                                                  |
| ---------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Read/send chat, replies, mentions, names/colors/badges                                   | Public EventSub and Helix APIs support these. Preserve message IDs and structured fragments.                                                                                                                     |
| Sub/gift/raid/announcement/cheer notices                                                 | EventSub chat notifications and message fragments provide these, with notice-specific projections.                                                                                                               |
| Native static/animated emotes                                                            | Render Twitch fragments and CDN templates. Fetch **the acting user's** usable emotes for autocomplete, including channel-specific follower emotes. Viewing an emote and being entitled to send it are different. |
| 7TV, BetterTTV, FrankerFaceZ                                                             | Separate provider integrations; codes are not identified as native Twitch emotes in Twitch payloads. Include global/channel sets, animation, and supported zero-width/modifier composition.                      |
| Delete, clear, timeout, ban/unban, warnings                                              | Public moderation endpoints with acting-user scopes and actual channel authority.                                                                                                                                |
| Slow/follower/sub/emote-only modes, announcements, shoutouts                             | Public APIs; surface the exact available actions per user/channel.                                                                                                                                               |
| Pin/unpin/update pinned messages                                                         | **Current public API supports these.** The reference marks them NEW. Determine external-update synchronization during implementation; do not assume an undocumented pin event.                                   |
| AutoMod queue, suspicious-user messages, Shield Mode, unban requests                     | Public APIs/EventSub support substantial moderator workflows. Keep their private data on capability-restricted streams.                                                                                          |
| Broadcaster controls, such as adding moderators or managing polls/predictions            | Endpoint-specific authority. A person being a moderator in Twitch's UI does not make every broadcaster-token API available through their own token.                                                              |
| Whispers                                                                                 | Separate private capability and scopes; potential later feature, never part of the channel-wide feed.                                                                                                            |
| Chatterino-style highlights, mentions pane, aliases, filters, shortcuts, pause-on-scroll | Application features we implement directly.                                                                                                                                                                      |
| Arbitrary historical chat or outage recovery                                             | No general history/replay mechanism is documented in the chosen APIs. Twitch explicitly states that WebSocket outage events are not replayed. Local buffers only contain messages actually received.             |
| Every twitch.tv feature or third-party cosmetic                                          | No blanket parity promise. Build a checked feature list; website-only flows and unverified provider features need individual research.                                                                           |

Sources: [S1, S3, S4, S5, S6, S9]. Purchases, Channel Points claiming, and other website interactions are not established by this research as supported chat-client API features.

## Proposed architecture

```text
Twitch EventSub WebSockets
    -> Twitch adapter: validate, normalize, deduplicate
    -> channel runtime
         -> bounded recent-chat buffer -> authenticated SSE -> chat store
         -> enabled game-call collector -> SQLite transaction -> pool revision

Chat store -> persistent rail / full chat workspace / mentions pane

Browser action
    -> existing Ledger access check + individual Twitch session
    -> channel/action capability check
         -> actor-bound Helix request -> explicit sent/held/dropped/error result
         -> revision-checked pool mutation -> durable receipt -> SSE notification
```

### Connection and screen lifetime

- One server-owned subscription registry, keyed by token owner, event type, and channel. Navigation never creates upstream Twitch subscriptions.
- Normally one EventSub socket per token owner, multiplexing that account's subscriptions. Twitch limits are per client-ID/user-ID pair: three active sockets, 300 subscriptions per socket, and total subscription cost 10. [S3]
- Proposed collector identity: each enrolled broadcaster explicitly authorizes their channel's collection through their own read grant. This avoids depending on whichever moderator currently has a page open.
- Human send/mod actions always use that human's authorization. A collector grant is not permission to act as the broadcaster.
- One authenticated SSE stream per browser tab multiplexes authorized chat, pool revisions, connection health, and actor-specific events. HTTP handles outgoing actions.
- Keep the rail's host mounted in the stable shell. Expand/reflow that workspace for the full-page view; preserve draft, scroll anchor, selected channel, and reply target. A different visual mount can still share state, but must not create another runtime.
- Collapsing chat stops expensive rendering while collection continues. Mobile uses a drawer or full page.
- Browsing another Ledger reporting profile does not switch the speaking Twitch account or channel.
- SSE needs heartbeats, bounded client queues, request-timeout handling, cancellation, and verification through the actual dashboard proxy. A slow browser must not block ingestion.
- On browser reconnect, load authoritative pool state and the bounded recent-chat snapshot with a sequence cursor. Establish snapshot/stream ordering so mutations cannot fall between them. On cursor loss or server restart, resnapshot and show any chat gap.
- Live streams must expire or revalidate their sessions and channel permissions. Logout, account replacement, grant revocation, or role loss closes affected streams and clears private client state.

SSE is a proposal based on one-way updates plus existing HTTP mutations. Its framing is not a dependency on Twitch's transport; Twitch-to-server remains WebSocket.

### Twitch lifecycle and operational behavior

Handle welcome/subscription deadlines, keepalive loss, Twitch-directed reconnects, ordinary disconnects, and subscription revocations as explicit states. Twitch-directed reconnects preserve subscriptions; an ordinary disconnect requires a fresh session and resubscription and may lose events. [S3]

Show `Live`, `Reconnecting — calls may be missed`, and `Reconnect Twitch account` states. Keep saved calls available through outages. Bound retries and refresh concurrency per account. Honor API rate headers and chat's separate sending limits. A successful HTTP response can still contain `is_sent: false` and a drop reason; show the real result. [S1, S4]

User-token chat sends participate in Twitch Shared Chat across the shared session; `for_source_only` is unavailable for those sends. Display source-channel attribution. Proposed call-pool policy: collect only messages originating in that pool's channel, using EventSub source fields to avoid unintentionally mixing Member A/Ghost pools. This is distinct from multiple Ledger users sharing one pool. [S4, S9]

## Identity and permissions

Maintain three independent identities:

1. **Ledger actor**: existing access to reports/imports/settings.
2. **Twitch person**: verified immutable Twitch user ID for the individual operating this browser.
3. **Twitch channel**: broadcaster ID owning a pool and its collection settings.

Each person connects their own Twitch account using server-side OAuth Authorization Code flow. OAuth state is one-use and tied to the initiating browser session. The callback verifies token user/client IDs and granted scopes, then creates an opaque, HttpOnly session. Store access/refresh tokens encrypted server-side; rotate refresh tokens atomically. Validate on startup and hourly as Twitch requires. [S7, S8]

Local mode's shared Ghost-equivalent Ledger actor cannot establish who is speaking on Twitch. Resolve the individual from the Twitch session. Do not allow a reporting-profile selector or caller-supplied `sender_id`/`moderator_id` to select another person's credentials. Account-to-Ledger-profile association, if needed for display, must be verified separately rather than assumed from that selector.

| Person in Member A's channel | Chat identity                     | Pool management               | Twitch moderation                                          |
| ------------------------ | --------------------------------- | ----------------------------- | ---------------------------------------------------------- |
| Member A                     | Member A's own linked Twitch account  | Channel owner                 | Broadcaster actions allowed by that endpoint and consent   |
| Ghost                    | Ghost's own linked Twitch account | Authorized Member A pool operator | Ghost's current Twitch moderator rights and granted scopes |
| Member B                    | Member B's own linked Twitch account | Authorized Member A pool operator | Member B's current Twitch role and granted scopes             |

Ghost's own channel has a separate pool and owner. Access to Member A's pool does not automatically grant access to Ghost's pool. Member B's actual Twitch role must be checked; pool-sharing access alone cannot grant Twitch moderation powers.

Confirmed pool policy: channel owner plus Ghost and Member B. Resolve these identities from verified server-side identity, never a reporting-profile selector. Twitch mutations always enforce actual Twitch authority independently. Moderator-only event payloads must not become visible merely because someone can view/manage calls.

### Scope groups

Request scopes when their features are enabled, using the exact current endpoint reference. [S5]

| Feature group                          | Scopes / authority                                                                                                                                                                       |
| -------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Chat client                            | `user:read:chat`, `user:write:chat`                                                                                                                                                      |
| Personal emote picker                  | `user:read:emotes`                                                                                                                                                                       |
| Discover moderator channels            | `user:read:moderated_channels`                                                                                                                                                           |
| Delete/clear/pin                       | `moderator:manage:chat_messages`                                                                                                                                                         |
| Timeout/ban/unban                      | `moderator:manage:banned_users`                                                                                                                                                          |
| Chat modes                             | `moderator:manage:chat_settings`                                                                                                                                                         |
| Announcements / shoutouts / warnings   | Corresponding `moderator:manage:announcements`, `moderator:manage:shoutouts`, `moderator:manage:warnings`                                                                                |
| AutoMod held-message handling          | `moderator:manage:automod`; settings and blocked terms have separate scopes                                                                                                              |
| Chatters / suspicious-user information | `moderator:read:chatters`, `moderator:read:suspicious_users` as needed                                                                                                                   |
| Full moderation activity feed          | `channel.moderate` v2 requires a bundle of scopes covering blocked terms, settings, unban requests, bans, messages, warnings, moderators, and VIPs; one moderation scope is insufficient |

Initial user-token WebSocket design does not require cloud-bot `user:bot`/`channel:bot` grants. A future dedicated bot/app-token design would need a separate scope/transport decision. [S2, S9]

### SDK choice

Twurple provides modular auth, Helix, and EventSub WebSocket packages. npm reported version **8.2.0**, published **2026-09-13**, for all three packages during research. Its published reference pages inspected here include version-8.0 source links, so verify newer endpoint coverage against the actual selected package. [S11]

Several Twurple calls default to the broadcaster's token. Use explicit request-scoped acting-user context, such as its documented `asUser` mechanism, inside the adapter. Add a test where Ghost acts in Member A's channel while both credentials are loaded. The request must use Ghost's credentials. [S12]

Bun compatibility, cancellation, refresh persistence, and required EventSub versions need a focused spike. SDK code stays out of browser bundles. Missing new public endpoints can use narrow typed HTTP adapters; SDK coverage does not define Twitch capability availability.

## Emotes and Chatterino-style QoL

### Emote pipeline

1. Preserve Twitch-provided fragments, badges, reply metadata, and source-channel identity.
2. Resolve native emote CDN URLs from documented formats and sizes.
3. Load and cache global/channel maps for 7TV, BetterTTV, and FrankerFaceZ independently. Tokenize ordinary text fragments against those maps without replacing authoritative native fragments.
4. Make provider code precedence explicit, including channel/global collisions. Test it against chosen Chatterino-compatible fixtures rather than assuming providers use identical semantics.
5. Compose zero-width/overlay emotes as a group with their base emote. Respect provider dimensions and animation metadata.
6. Virtualize both chat and emote-picker results. Fetch appropriately sized images for visible content, and provide a static/reduced-motion mode.
7. An unavailable provider leaves readable text and a provider-status indicator. Core chat and collection continue.

7TV EventAPI and BetterTTV's provider-specific WebSocket support can refresh maps live. Verify current protocols before implementation; the older 7TV EventAPI repository is archived and points toward the current monorepo. FFZ's v1 documentation does not establish an equivalent live-update feed. Use bounded refresh/manual reload where needed. Provider data availability does not guarantee stable contracts for every cosmetic or zero-width behavior. [S13, S14, S15]

No per-message HTTP lookup. Refresh emote metadata by channel/provider, then render from caches. Keep game-call parsing independent of emote fetching.

### High-value interface ideas

- Channel tabs with explicit `Chatting as Ghost · #Member A · Moderator` identity.
- Resizable dock, font-size/density controls, timestamps, readable username colors.
- Username/emote tab completion, emote search, favorites/recent emotes, input history.
- Pause autoscroll on scroll/hover, unread count, jump to latest, and preserved scroll position.
- Mentions/highlights pane, keyword/user filters, optional sounds, keyboard shortcuts.
- User cards showing messages from the current retained session and available moderation actions.
- Timeout presets, reason templates, AutoMod review, restricted-user lane, moderation activity.
- Game-call badges beside matching messages, click-to-add call, unmatched review with candidate previews, reusable aliases.
- Shared draw receipt showing the chosen game and its supporting callers.
- Later: independent split panes, read-only OBS queue/winner projection, and a manual “add selected game to hunt” action.

Historical user-card search is limited to captured/retained data unless a separate history source is deliberately added. Hide private/moderator panes from any future public overlay projection.

## Game-call behavior

### Collection and matching

`Start collecting` enables acceptance for a channel round. `Stop collecting` freezes acceptance while preserving the list and chat display. `Clear list` resets that channel's pool; its relationship to the listening toggle should be explicit in the UI.

Proposed processing order:

```text
received chat message
  -> source-channel check + listening round/generation
  -> ! prefix + bounded normalized game text
  -> reserved-command exclusion (e.g. !discord / !lurk / !uptime)
  -> exact channel alias
  -> unambiguous normalized catalog match
  -> stable normalized named identity when no unique catalogue match exists
  -> atomic accepted-call replacement
```

Exact matches and configured aliases can be automatic. Fuzzy matches are suggestions, never silent game selection. Do matching against cached public catalog data; resolve detailed metadata with bounded background work. Network I/O does not run inside SQLite transactions. Maintain canonical identity when catalog entries resolve, using the existing catalog's resolved game key where available rather than treating every spelling as a new game.

The catalog is a broad public Rainbet slot inventory, not a guaranteed list of every game/provider/region. Custom approved titles cover gaps and other game types. A catalog entry does not establish that the streamer can play it in their account/region.

Updated replacement semantics: the latest valid submission replaces the viewer's active call immediately, including names absent from the catalogue. Case/spacing/punctuation variants share a normalized named identity. Preserve the submitted spelling; operators may add aliases without making catalogue work a prerequisite. Existing older review records retain their revision/ordering protections and can be accepted as typed in settings.

### Shared state and race handling

- Pools are keyed by immutable broadcaster ID, never the currently viewed Ledger profile or current moderator.
- One active accepted call per viewer/channel/round; at most one pending proposal per viewer in that round.
- Group accepted calls by canonical game identity. A game remains eligible while supported by at least one active call, subject to the chosen post-roll policy.
- Deduplicate Twitch deliveries and source-message ingestion. Duplicate events must not replace a viewer's newer call.
- Track event/submission order; late delivery cannot overwrite a newer accepted/pending choice. A delayed moderator approval checks the proposal version and newer accepted-call version before replacing anything.
- Stop/clear/new-round transitions advance a generation. Recheck state, generation, and message eligibility during commit so old lookups cannot repopulate a cleared pool or slip into a later collection interval.
- Bounded per-channel ingestion queues isolate message processing from browser rendering. Overload must surface an incomplete-collection state; do not silently claim every call was collected.
- Destructive controls, review decisions, and draws use expected revisions. A conflict refreshes the pool instead of overwriting another operator's work.
- For draws, deduplicate retries by operation ID **before** rejecting the now-stale expected revision, returning the original receipt for the same authorized request.

### Draw behavior

The server snapshots distinct eligible games, checks the revision, selects uniformly, and commits a durable receipt in the same transaction as any pool mutation. Every successful draw advances the pool revision, even if the eventual post-roll policy retains every entry. The browser animates that fixed result. Every authorized operator sees the same receipt; concurrent draws from the same revision cannot produce two independent winners.

Receipt includes channel/round, operation ID, actor, candidate snapshot, selected game, pool revision, and timestamp. Inject entropy/clock/IDs through test seams; reuse `GamePicker.randomIndex` for unbiased selection. A sampled wheel is presentation only; all eligible distinct games participate equally.

Confirmed post-roll handling: mark the selected game drawn/excluded for that round, retain its callers and receipt, and require an explicit restore to make it eligible again. Collection can continue after the atomic snapshot; arrivals afterward participate in the next draw.

## Core contract sketches

These sketches establish ownership and transition boundaries, not finalized endpoint schemas. Implementation should use the project's Zod-inferred/branded IDs and existing `LedgerResult` convention. All raw Twitch/provider/HTTP/storage payloads are parsed before domain use.

```ts
type GameCallCollection =
  | { readonly kind: "paused"; readonly generation: number }
  | {
      readonly kind: "listening";
      readonly generation: number;
      readonly openedAt: string;
    };

type GameCallGame =
  | { readonly kind: "catalog"; readonly slug: string }
  | { readonly kind: "custom"; readonly id: string; readonly title: string };

type GameCallMatch =
  | { readonly kind: "matched"; readonly game: GameCallGame }
  | {
      readonly kind: "unmatched";
      readonly submittedTitle: string;
      readonly candidateSlugs: readonly string[];
    };

type GameCallSubmission = {
  readonly channelId: string;
  readonly roundId: string;
  readonly generation: number;
  readonly messageId: string;
  readonly viewerId: string;
  readonly sentAt: string;
  readonly receivedAt: string;
  readonly match: GameCallMatch;
};

type GameCallDisposition =
  | { readonly kind: "accepted"; readonly revision: number }
  | { readonly kind: "queued_for_review"; readonly revision: number }
  | {
      readonly kind: "ignored";
      readonly reason: "duplicate" | "stale" | "collection_inactive";
    };

type GameCallDrawReceipt = {
  readonly id: string;
  readonly operationId: string;
  readonly channelId: string;
  readonly roundId: string;
  readonly actorTwitchUserId: string;
  readonly poolRevision: number;
  readonly candidates: readonly GameCallGame[];
  readonly winner: GameCallGame;
  readonly drawnAt: string;
};

type TwitchSendOutcome =
  | { readonly kind: "sent"; readonly messageId: string }
  | { readonly kind: "held"; readonly reason: string }
  | { readonly kind: "dropped"; readonly code: string; readonly message: string }
  | { readonly kind: "delivery_unknown"; readonly message: string };
```

Construction invariants include valid/normalized IDs, bounded text/candidates, nonempty unique draw candidates, and winner membership. Custom-game matches can originate only from approved custom identities. Receipts must also persist stable display labels/identity snapshots so later catalog changes do not rewrite history.

### Boundary/API sketches

| Boundary             | Proposed contract                                                                                                                                                                                                                                              |
| -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| OAuth                | `GET /api/twitch/connect`, browser callback, `GET /api/twitch/me`, `POST /api/twitch/disconnect`; one-use state and opaque session; responses contain identity/capabilities, never tokens.                                                                     |
| Channel access       | `GET /api/twitch/channels` returns only permitted channel IDs and explicit per-action capabilities.                                                                                                                                                            |
| Chat state           | `GET /api/twitch/channels/:id/chat` returns bounded normalized fragments, connection health, and a stream cursor. Exact message DTO follows the verified capability slice.                                                                                     |
| Live updates         | `GET /api/twitch/events` emits discriminated, schema-validated `chat.batch`, deletion/clear, `pool.changed`, `draw.created`, `connection.changed`, and private capability-scoped events. Pool events carry revision/receipt identity for deduplicated refresh. |
| Send message         | `POST /api/twitch/channels/:id/messages` accepts bounded text and an optional reply message ID; server resolves speaker. Returns `LedgerResult<TwitchSendOutcome>`.                                                                                            |
| Moderation           | Action-specific typed requests bind channel/target IDs and the authenticated actor. Enumerate final actions/scopes in the capability slice rather than exposing a generic Twitch proxy.                                                                        |
| Pool controls/review | `GET /api/game-calls/:channelId`, typed mutation commands with round/expected revision/operation ID; authorized server dispatch resolves the operator. Returns a paginated/bounded snapshot or mutation receipt.                                               |
| Draw                 | `POST /api/game-calls/:channelId/draw` accepts round ID, expected revision, operation ID; returns `LedgerResult<GameCallDrawReceipt>`.                                                                                                                         |
| Collector/storage    | `ingest(submission: GameCallSubmission): Promise<LedgerResult<GameCallDisposition>>`; commit owns current-state checks, deduplication, ordering, replacement, and revision advancement.                                                                        |

Route names are proposals. Final paginated pool DTOs and moderation action unions depend on the approved feature scope and pool limits. Add narrow failure codes for authentication/scope requirements, Twitch availability/rate limits, and pool conflicts to the existing result envelope as needed. SDK exceptions become explicit adapter results. A timeout after sending to Twitch has uncertain delivery: automatic blind retries could duplicate the message/action.

### Entrypoint-to-side-effect traces

1. **Link account:** authenticated browser -> one-use OAuth state -> Twitch consent -> callback exchange/validation -> encrypted credentials + individual session -> capability projection. Denial/invalid state creates no linked session.
2. **Receive call:** EventSub adapter -> parsed channel message -> source/deduplication checks -> cached matcher -> `ingest` transaction -> committed revision -> authorized stream notification. Provider/catalog errors cannot block normal chat rendering.
3. **Review custom game:** operator session -> channel pool capability -> parsed proposal decision -> transaction checks proposal/current-call version -> approved identity and call replacement -> new revision -> all pool viewers refresh.
4. **Send/moderate:** individual session -> action/scope/channel policy -> actor-bound Twitch adapter -> Helix -> sent/held/dropped/denied/uncertain result. Never substitute broadcaster credentials after a permission failure.
5. **Draw:** operator session -> parsed operation ID/revision -> existing receipt lookup -> snapshot/select/receipt/mutation transaction -> stream receipt identity -> each browser animates the same winner.
6. **Stop/clear:** operator session -> transaction advances collection generation -> in-flight old submissions reject -> committed pool update -> streams. Server shutdown cancels intake, settles owned work, then closes SQLite.

## Performance design and acceptance targets

The following are proposed engineering targets, not measured results.

| Concern           | Design / verification target                                                                                                                                                                                                                     |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Initial dashboard | Chat UI/emote-picker code lazy-loaded. Zero Twitch SDK bytes in client bundles. Chat-disabled dashboard compared with current baseline.                                                                                                          |
| React updates     | Dedicated external chat store with consumer-level subscriptions. Incoming messages do not rerender report charts or invalidate report/FX resources.                                                                                              |
| DOM               | Variable-height virtualization; rendered rows bounded by viewport plus fixed overscan regardless of session length. Emote-picker virtualization too.                                                                                             |
| Retention         | Bound both message count and estimated bytes per channel plus aggregate cache limits. Start evaluation around 1,000 recent messages/channel; tune from profiling.                                                                                |
| Rendering         | Batch updates; avoid full-history reparsing. Hidden rail/tab suppresses row rendering and animated media work while server collection remains active.                                                                                            |
| Matching          | Cached normalized catalog/alias lookup; fuzzy suggestions run on bounded candidates. No catalog scan/network fetch for every ordinary chat message.                                                                                              |
| Storage           | Persist calls, decisions, collection settings, credentials, and receipts. Initial recommendation is memory-only bounded raw-chat history; avoid a SQLite write for every chat line.                                                              |
| Synchronization   | One app stream per tab. Coalesce pool invalidations so a burst does not refetch the full pool for every message. Reads and events have ordering/cursors.                                                                                         |
| Media             | Render appropriately sized provider CDN assets only where needed; stable dimensions; static mode; provider caches bounded independently.                                                                                                         |
| Backpressure      | Slow client disconnect/resnapshot cannot block command processing. Collector overload and Twitch outage gaps are visible.                                                                                                                        |
| Load gate         | Proposed synthetic run: two active channels, 100 messages/second combined for ten minutes, short 500/second bursts, mixed animated emotes and valid commands, concurrent Ledger navigation/report/import workload. Tune to actual stream volume. |
| Regression gate   | Compare report/navigation latency against the same-host baseline; initial target no more than 10% p95 regression and p95 local input response below 100 ms. Twitch/network delivery latency is measured separately.                              |
| Memory gate       | Recent-message/DOM counts plateau after configured limits; sustained-load heap has no unbounded trend. Include multiple browsers and hidden/reopened panes.                                                                                      |

If synchronous SQLite writes or parsing measurably delay API/chat handling, isolate the collector's hot work in a worker or process using the same domain seams. Choose this from profiling rather than assuming the two-channel workload requires new infrastructure.

## Proposed file boundaries

| Files                                                                                                                                 | Responsibility                                                                                                           |
| ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `src/domain/twitch/chat/twitch-chat.ts`, `src/domain/twitch/auth/twitch-identity.ts`                                                  | Normalized fragments/connection state; person/channel IDs and capability policy.                                         |
| `src/domain/twitch/calls/game-call-pool.ts`, `src/domain/twitch/calls/game-call-matcher.ts`                                           | Collection transitions, accepted/pending calls, canonical matching, draw rules.                                          |
| `src/adapters/twitch-auth.ts`, `src/adapters/twitch-chat.ts`                                                                          | OAuth/refresh lifecycle and actor-bound Helix/EventSub translation.                                                      |
| `src/adapters/twitch/chat/chat-emotes.ts`                                                                                             | Provider metadata normalization; split into provider modules when needed by real protocol complexity.                    |
| `src/server/twitch-chat-runtime.ts`                                                                                                   | Subscription ownership, ingestion scheduling, buffers, lifecycle, authorized event fan-out.                              |
| `src/api/twitch-chat-api.ts`, `src/api/twitch/calls/game-call-api.ts`                                                                 | Parsed, authenticated HTTP/SSE boundaries.                                                                               |
| `src/storage/local-twitch-accounts.ts`, `src/storage/twitch/calls/local-game-call-pools.ts`                                           | Credentials/session persistence and transactional channel pools/receipts.                                                |
| `src/client/twitch/chat/twitch-chat-store.ts`, `src/client/twitch/chat/twitch-chat.tsx`, `src/client/twitch/calls/game-call-pool.tsx` | Stream store, rail/workspace, command/review/draw interface. Extract renderer/picker components as they become cohesive. |
| Existing composition, schemas, dashboard, clients, tests                                                                              | Integrate dependencies, generated migrations, navigation exclusions, channel-aware resources, and regression checks.     |

Use the existing Drizzle generation workflow when implementing persistence. Tests use `:memory:` and injected sources. Any future OBS projection belongs behind its own minimal read-only capability; the current public overlay listener is not a chat proxy.

## Delivery order and vertical test plan

### Implementation checkpoint — 2026-09-23

- Complete: isolated `dev:worktree` launcher (API 3100, Vite 5174, separate SQLite, localhost and Tailscale); configurable strict Vite port with collision checks.
- Implemented: browser-bound single-use OAuth state, individual sessions, encrypted account storage, startup/periodic validation, serialized refresh, explicit-account sends, logout/disconnect, and revocation-safe persistence. Ghost and Member B have equal chat/pool authority; real Twitch roles remain independent.
- Implemented: Twurple 8.2 EventSub adapter, authenticated SSE, bounded 1,000-message/1-MiB per-account/channel buffers, native emotes, reply/Shared Chat metadata, deletion/clear events, and visible unrecoverable connection gaps. A real local WebSocket fixture exercises the SDK on Bun without real Twitch credentials.
- Implemented: full Chat page and pinned desktop sidebar with a single mounted workspace, per-channel drafts, pause-on-scroll, and channel isolation. The feature remains available with an empty ledger.
- Live verification pending: register/configure a development Twitch application and a separate HTTPS tailnet route for phone sign-in. See [Twitch setup](twitch-chat-setup.md). Until configured, the running dev app shows setup required and sends no Twitch actions.
- Implemented: transactional per-channel game-call collection/review, aliases/custom identities, permanent-ban removal, and durable equal-odds draws. Stop/Clear fence queued work; duplicate and older calls cannot replace newer choices; receipts survive Clear/restart and deduplicate uncertain retries. Candidate snapshots retain collection coverage.
- Implemented: browser-independent owner collectors resume enabled pools after restart and report gaps/overload. A narrow owner WebSocket feed preserves EventSub envelope ordering and distinguishes bans from timeouts; Twurple's chat callback remains the rendering feed. Start requires the channel owner's saved `user:read:chat` + `channel:moderate` grant. Ghost/Member B still act through their own sessions for pool management.
- Implemented UI: start/stop/clear, review/catalogue selection/custom approval, alias management, paginated games/reviews/callers, roll/retry/restore, and recent saved winners shared across views. Pool invalidations share multiplexed chat SSE, coalesce at one second, and retain a thirty-second fallback. Retained-message operator calls preserve caller provenance and cannot replace an existing choice/order fence.
- Implemented: independent global/channel 7TV, BTTV, and FFZ metadata adapters, actor-specific native picker, deterministic code precedence, overlays/standard FFZ effects, static/reduced-motion rendering, caret insertion, and Tab completion. Provider failures remain visible with readable text fallback. Public global metadata was checked live; authenticated native entitlement reads use fixtures until app setup.
- Implemented: delete/clear, ban/timeout/unban, warnings, modes, announcements, pin/update/unpin, AutoMod decisions, Shield Mode, unban-request resolution, suspicious-user treatment, and moderation activity. Fresh actual-role checks and actor-bound tokens protect every private read/action. Separate private EventSub buffers never enter public chat or OBS. Real local WebSocket tests cover AutoMod v2, suspicious users, and moderation v2; end-to-end browser tests cover private queue handling and role-safe controls.
- Implemented: resizable sidebar, measured chat/picker virtualization, per-channel scroll/draft/reply state, unread tabs, hover/manual pause, timestamps/density/font controls, readable colors, literal filters, mentions/reply highlights and opt-in sounds, user cards, favorites/recent emotes, username completion, input history and moderation reason templates. Hidden views suspend browser delivery/rendering without stopping collection. Epoch/revision deltas replace repeated full-history transfers; reconnects resnapshot, and slow writes have a deadline.
- Integrated load harness: `bun run benchmark:twitch` uses production assets, synthetic SQLite (209,570 starting bets), two channels/tabs, animated fixtures, 100 messages/sec plus 500/sec bursts, commands, report reads/navigation and 1,000-row imports. Browser input timing explicitly foregrounds the measured tab to avoid background-frame throttling. Full-run metrics and final verification are recorded below.
- Live Twitch action/role checks still need app setup; no live moderation was performed during development. Independent split panes, OBS call projection and add-to-hunt remain later features.

### Minimal chat redesign — follow-up

- Full-height sidebar/page conversation with an attached composer. One compact channel selector;
  no duplicate channel tabs, permanent message action links, expanded completion list or account card.
  Inline Tab completion and overlay emote picker keep the composer stationary.
- Display/account controls live in Chat settings; moderation is a lazy-loaded dialog. Calls has a
  separate clean game/user list, with optional side-by-side layout on wide full pages. Clear, aliases,
  restores, older reviews and history live in Call settings.
- New valid calls enter immediately. Exact catalogue matches enrich them; unknown/ambiguous names
  use normalized custom identities. No new database schema or migration is needed.
- Native badge set/version pairs now resolve to actual global/channel Twitch artwork. Channel-specific
  subscriber/bits art overrides the same global version; untrusted URLs and cross-workspace reads reject.
- Close calls → Spin wheel shows a vertical drum, then the committed winner and callers. Animation is
  presentation only, bounded to 24 faces, respects reduced motion, and retains idempotent draw retries.
- Merge posture: master and the worktree share their base commit; the production checkout was clean.
  This follow-up uses existing React/Radix/Twurple infrastructure, adds feature-local modules/CSS and
  a small dashboard layout integration; it adds no dependency or migration and does not rewrite history.
- Production-build inspection did not reproduce the >500-kB warning. Moderation is a separate on-demand
  chunk; no warning threshold was raised. Synthetic screenshots/browser checks cover both dock and page,
  mobile layout, stationary inline completion, badge images and animated/reduced-motion winner reveals.
- Follow-up verification (2026-09-24): `bun run check` passed 172 tests plus lint/format/types; production
  build and both browser suites passed. A 65-second regression load delivered 10,540 messages including
  500/sec bursts: input p95 38.06 ms, full report p95 3.17 ms versus 3.78 ms baseline, 24–30 sampled chat
  rows, 1,000 retained messages/channel, 0.62 MB post-warmup heap growth and no observed long tasks.
  This shorter run validates the redesign; it does not replace the historical ten-minute run below.

### Prior layout/QoL/performance acceptance — 2026-09-23

The following measurements describe the preceding full-load acceptance run:

Passed on this host with Bun 1.4.2 and sandboxed Chromium 152, using production assets and synthetic
identities/data. The complete run exited successfully, including subsequent desktop/phone cleanup.

| Measurement                       | Result                                                                       |
| --------------------------------- | ---------------------------------------------------------------------------- |
| Duration and load                 | 600 seconds; 99,070 messages; two channels/tabs; 100/sec with 500/sec bursts |
| Starting Ledger history           | 209,570 bets; repeated 1,000-row imports and report/navigation work          |
| Foreground input-to-two-frame p95 | 38.75 ms (target <100 ms; includes automation overhead)                      |
| Full report HTTP p95              | 3.27 ms loaded vs 3.61 ms idle-chat baseline (9.6% lower)                    |
| Synthetic 1,000-row import p95    | 48.86 ms                                                                     |
| Sampled mounted chat rows         | 12–19 at the tested 320px viewport                                           |
| Retained channel window           | Plateau at 1,000 messages; maximum sampled payload 416,132 bytes             |
| Measured-row cache                | Maximum 959 entries; expired IDs pruned                                      |
| Post-GC browser heap              | 13.04–16.38 MB; post-warmup growth 1.66 MB (<8 MiB gate)                     |
| Browser long tasks                | One observed, 58 ms                                                          |

The load gate includes animated emote fixtures, real authenticated SSE, independent collector
commands, paired idle-chat report sampling, and a second channel tab. Separate browser checks cover
variable-height anchor restoration (within one line after remeasurement), follow after arrivals,
keyboard dock resizing, hidden/reopened delivery, reply IDs, sent history, favorites, username
completion, private queues, shared rolls and uncertain-write retry receipts. The full existing Ledger
browser suite also passed. `bun run check` covers lint, formatting, types and 166 tests.

This is local synthetic acceptance, not a live-Twitch soak. Navigation is exercised behaviorally;
its latency is not reported as an independent p95 metric. Provider WebSocket live-map refresh,
independent split panes, OBS call projection and add-to-hunt are outside this delivered phase.

Overall effort: **XL**. A strong chat/moderation client with four emote ecosystems is a substantial feature. These sizes indicate relative scope; implementation estimates should follow the first spike.

| Slice                                            | Effort | Depends on                                    | Behavior to prove through real seams                                                                                                                                                                                     |
| ------------------------------------------------ | ------ | --------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 1. Identity + one-channel chat tracer            | L      | App registration/configuration                | OAuth connects the correct person; receive/send one message; preserve drop reasons; refresh safely; validate/revoke; reconnect. Prove Twurple/Bun behavior.                                                              |
| 2. Persistent rail + full page                   | L      | 1                                             | Navigate Overview/History/Chat without reconnecting or losing draft/history/scroll. Channel switch never shows another channel's stale pool/private events. Basic badges/native emotes and deletion events work.         |
| 3. Shared call collection + review               | L      | 1–2                                           | Member A/Ghost pools isolate; Ghost/Member B share Member A's state when authorized; `!wanted` alias works; unknowns review; one replaceable call; reserved commands ignored; late events/approvals cannot overwrite newer choices. |
| 4. Shared durable roll                           | M–L    | 3                                             | Equal probability per unique game independent of caller count; same winner across browsers; concurrent requests conflict; repeated operation ID returns same receipt; restart retains receipt.                           |
| 5. Third-party emotes + daily moderation/QoL     | XL     | 2; can proceed alongside 3–4 after core seams | Native + 7TV/BTTV/FFZ animation/modifiers; provider outage; actual actor credentials; role revocation; AutoMod data isolation; keyboard/scroll behavior.                                                                 |
| 6. Integrated performance/reliability acceptance | L      | 1–5                                           | Sustained load, bounded DOM/memory, imports/navigation remain responsive, browser/tab closure does not stop collection, stream resnapshot ordering, visible upstream gaps.                                               |

Within each slice: write one failing behavior test, implement the thin path, then deepen/refactor. Use `bun:test`, actual in-memory SQLite, injected HTTP/stream/entropy seams, and existing sandboxed Chromium smoke infrastructure. No module mocks.

Critical adversarial test: while Member A and Ghost tokens both exist, a request from Ghost must neither send as Member A nor gain a broadcaster-only capability by fallback. Another: a moderator-only event must never reach a pool-only operator or future public overlay.

## Setup needed before implementation verification

1. Register a Twitch developer application using a verified, 2FA-enabled account. Use a confidential server-side application and exact dashboard OAuth callback URL(s). [S16]
2. Implemented server settings: `TWITCH_CLIENT_ID`, `TWITCH_CLIENT_SECRET`, `TWITCH_REDIRECT_URI`, dedicated `TWITCH_TOKEN_KEY`, and verified `TWITCH_GHOST_ID` and per-member ID bindings. Isolated dev loads only these keys from private `data/twitch-chat-dev.env`.
3. Link Member A, Ghost, and Member B individually; identify channels using verified Twitch IDs rather than guessing from Ledger profile labels.
4. Confirm actual channel roles and initial pool-operator grants. Enable feature-specific scopes for the agreed launch surface.
5. Verify OAuth round trip and the long-lived browser stream through the real dashboard URL. EventSub WebSockets need outbound connectivity; they do not require a public EventSub webhook endpoint.

## Confirmed decisions and remaining technical risks

| Item                           | Proposed direction / decision owner                                                                                                                                  |
| ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Who can operate a pool?        | Confirmed: channel owner, Ghost, and Member B. Ghost and Member B have equal chat-workspace/pool access; Twitch authority remains individual.                              |
| Winner after drawing           | Confirmed: retain result/callers; exclude for that round until explicitly restored.                                                                                  |
| Stop, clear, restart semantics | Confirmed: Stop preserves entries; Clear starts an empty round and preserves listening state; restart resumes enabled collection with a gap indicator.               |
| Raw chat retention             | Confirmed: bounded memory-only recent history; durable calls/rolls.                                                                                                  |
| Deleted/banned callers         | Confirmed: bans remove the caller's entry; command deletion and temporary timeouts do not.                                                                           |
| Launch moderation surface      | Confirmed: all discussed moderation tools, including advanced moderation, except whispers. This makes the first usable release substantially larger than basic chat. |
| Catalog coverage/ambiguity     | Existing discovery is useful but not guaranteed complete. Aliases, review, and custom identities handle gaps; measure current inventory during implementation.       |
| Upstream outages               | EventSub cannot recover lost messages. Preserve durable pools, reconnect, and expose collection gaps.                                                                |
| Provider/API changes           | Isolate adapters and verify captured protocol fixtures. Preserve readable chat when an emote provider fails.                                                         |
| Simultaneous imports and chat  | Existing SQLite operations share Bun's runtime. Measure event-loop and report latency; isolate hot work if the regression gate fails.                                |

## Sources and verification

Official docs and public source/package metadata were inspected on 2026-09-23. Context7 lookup was unavailable because its monthly quota was exceeded; direct Twitch/provider/library sources were used instead.

- **S1:** [Twitch Chat overview, recommended transports, rate limits](https://dev.twitch.tv/docs/chat/)
- **S2:** [Chat authentication and EventSub transport/token choices](https://dev.twitch.tv/docs/chat/authenticating/)
- **S3:** [EventSub WebSocket lifecycle, limits, no outage replay](https://dev.twitch.tv/docs/eventsub/handling-websocket-events/)
- **S4:** [Send/receive chat and native emotes](https://dev.twitch.tv/docs/chat/send-receive-messages/), [Send Chat Message reference, Shared Chat semantics](https://dev.twitch.tv/docs/api/reference/#send-chat-message)
- **S5:** [OAuth scopes](https://dev.twitch.tv/docs/authentication/scopes/), [moderation guide](https://dev.twitch.tv/docs/chat/moderation/)
- **S6:** [Get pinned message](https://dev.twitch.tv/docs/api/reference/#get-pinned-chat-message), [pin](https://dev.twitch.tv/docs/api/reference/#pin-chat-message), [update](https://dev.twitch.tv/docs/api/reference/#update-pinned-chat-message), [unpin](https://dev.twitch.tv/docs/api/reference/#unpin-chat-message)
- **S7:** [Authorization Code flow](https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/#authorization-code-grant-flow), [token validation requirements](https://dev.twitch.tv/docs/authentication/validate-tokens/)
- **S8:** [Refresh-token lifecycle/concurrency](https://dev.twitch.tv/docs/authentication/refresh-tokens/)
- **S9:** [EventSub chat messages](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#channelchatmessage), [moderation v2 scopes](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/#channelmoderate-v2), [IRC migration differences](https://dev.twitch.tv/docs/chat/irc-migration/)
- **S10:** [Twitch chat embed](https://dev.twitch.tv/docs/embed/chat/), [Chatterino features](https://chatterino.com/), [Chatterino source/license](https://github.com/Chatterino/chatterino2)
- **S11:** [Twurple packages/docs](https://twurple.js.org/), [EventSub WebSocket package](https://twurple.js.org/reference/eventsub-ws/), [auth package metadata](https://registry.npmjs.org/@twurple%2fauth), [API package metadata](https://registry.npmjs.org/@twurple%2fapi), [EventSub package metadata](https://registry.npmjs.org/@twurple%2feventsub-ws)
- **S12:** [Twurple actor context](https://twurple.js.org/docs/auth/concepts/context-switching.html), [chat API default context](https://twurple.js.org/reference/api/classes/HelixChatApi.html)
- **S13:** [7TV API docs](https://7tv.app/api/docs), [EventAPI source/archive notice](https://github.com/SevenTV/EventAPI), [current monorepo](https://github.com/seventv/seventv)
- **S14:** [BetterTTV developer docs](https://betterttv.com/developers), [WebSocket docs](https://betterttv.com/developers/websocket)
- **S15:** [FrankerFaceZ developer docs](https://www.frankerfacez.com/developers)
- **S16:** [Registering a Twitch application](https://dev.twitch.tv/docs/authentication/register-app/)
- **S17:** [Twitch badge set/version matching](https://dev.twitch.tv/docs/chat/irc-migration/#badges), [global badge metadata](https://dev.twitch.tv/docs/api/reference/#get-global-chat-badges), [channel badge metadata](https://dev.twitch.tv/docs/api/reference/#get-channel-chat-badges).

Verification now includes parsed API/domain tests, real local WebSocket SDK fixtures and synthetic desktop/phone browser flows. Live OAuth with the three accounts, actual Twitch roles/entitlements and real upstream delivery remain pending developer-app configuration. Synthetic measurements do not establish real-network latency or live Twitch permissions.
