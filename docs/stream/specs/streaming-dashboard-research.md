# Streaming dashboard research

Date: 2026-09-28. Status: research complete; proposed direction for discussion.

Giveaway follow-up: [confirmed first-release rules](giveaway-rules.md) supersede the proposed close-before-roll/frozen-pool workflow below. Entries remain open until explicit keyword reset, with one pending winner at a time.

## Recommendation

Evolve the existing Bun/React/SQLite application into a streaming dashboard. Group the financial and slot tools under **Rainbet**, add a Twitch **Dashboard** and **Giveaways**, and develop the existing browser chat toward Chatterino-quality interactions.

Actual Chatterino has no supported browser build or embeddable web component. Its application license is MIT, so the primary obstacle is its native C++/Qt architecture. A WebAssembly port is a separate engineering project with additional Qt licensing obligations; remote desktop would deliver the actual application but fit poorly with an integrated browser UI.

Most everyday Stream Manager tools have public Twitch APIs. Full Creator Dashboard parity is not available: historical creator analytics, revenue, encoder health, and some first-party controls are not equivalent public API features.

## Confirmed scope

- Twitch first.
- Existing private users now, with room for invited streamers later.
- Investigate actual Chatterino first; use a Chatterino-quality browser experience if embedding is impractical.
- Combine Nightbot's quick giveaway workflow with Kicklet's persistent giveaway/loyalty features.
- A new product name and domain will follow; neither is selected yet.

## 1. Product structure

Suggested navigation:

```text
Dashboard
  Live workspace: stream preview, stream info, activity, quick actions, chat
Chat
  Full-page chat, saved views, moderation
Giveaways
  Active giveaways, winners/history, templates, loyalty, giveaway overlay
Rainbet ▸
  Overview, Games, History, Currencies, Comparison
  Bonus hunts, Game picker, Ante prices, Game calls
  Imports, Account, Bonus hunt widget
Settings
  Connected accounts, application preferences, channel access
```

Rainbet **Account** remains financial reporting/settings. Product settings get a separate home. Existing game-call tools remain accessible beside chat even when their navigation entry lives under Rainbet.

Use a channel selector for streaming tools and a separately labeled profile selector for Rainbet. Viewing Member A's ledger must not silently change the Twitch identity sending messages or the channel being managed.

For the first dashboard, use resizable panels and a few saved layouts. A fully arbitrary docking/layout editor can follow after the panels work. Suggested wide layout: activity on the left, stream preview and quick actions in the center, chat on the right. Mobile uses stacked panels or focused views rather than compressed desktop columns.

The current app already has lazy views, a retained chat workspace, a resizable chat sidebar, a shared theme, server-side Twitch collection, and an isolated OBS listener. These are useful foundations for this shift; see the repository map below.

### Repository map and immediate integration constraints

Paths are relative to the repository root; line numbers refer to this research snapshot.

| Area                   | Evidence                                                                                            | Implication                                                                                                                                                                                         |
| ---------------------- | --------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Navigation             | `src/client/app/dashboard-views.ts:57–85`                                                           | Flat leaf definitions already own labels, icons and lazy loaders. Add grouping to desktop/mobile consumers while retaining existing leaf IDs.                                                       |
| Initial view           | `src/client/app/use-dashboard-workspace.tsx:27–35,63–66`                                            | Only `?view=chat` is recognized; other navigation is page-memory state. Preserve that callback link. Full URL routing/back-button support is a separate enhancement.                                |
| Report gating          | `src/client/app/use-dashboard-reports.ts:24–41`; `src/client/app/rainbet-dashboard.tsx:119–144`     | New views currently inherit Rainbet fetching/layout through exclusion lists. Use explicit feature/view classification so Dashboard and Giveaways do not fetch FX or show empty-import prompts.      |
| One chat workspace     | `src/client/app/dashboard-chat-dock.tsx:7–50`; `src/client/twitch/chat/use-connected-chat.ts:29–49` | Keep one controller and mounted workspace while integrating dashboard panels/channel selection. Do not mount an independent second chat.                                                            |
| Existing chat controls | `src/client/twitch/chat/twitch-chat-view.ts:5–15,46–85`                                             | Literal text/user filters, mention/reply/keyword highlights, display controls already exist. Preferences currently live in page memory.                                                             |
| Twitch composition     | `src/server/twitch-runtime.ts:68–122`                                                               | Three upstream reader systems already exist: account chat, owner call collection, actor-private moderation.                                                                                         |
| Private identities     | `src/domain/twitch/auth/twitch-identity.ts:23–47`; `src/storage/ledger-schema.ts:32–50`             | Fixed Ledger-profile bindings, global Ghost/Member B pool authority, one Twitch account per profile. Future membership is real identity work.                                                          |
| Draw persistence       | `src/storage/twitch/calls/local-game-call-pools.ts:146–186`                                         | Useful transactional operation-ID/receipt precedent.                                                                                                                                                |
| Resource retention     | `src/client/http/ledger-client.ts:83–88,158–162`                                                    | Retained results distinguish endpoint and `profile`, not arbitrary channel query parameters. New channel/actor resources need explicit identity isolation, such as channel-keyed paths/controllers. |

The first shell change can be contained in `src/client/app/`; grouping a sidebar does not require moving financial domain/storage modules. Existing **Widgets** contains the hunt overlay editor, so it belongs under Rainbet initially. Preserve restricted comparison visibility and both desktop/mobile behavior.

## 2. Twitch dashboard feasibility

Build native controls against Helix and EventSub; use the supported Twitch player for the preview. Twitch's documented embeds cover player/chat experiences, not an embeddable full Creator Dashboard. A cross-origin chat iframe also does not expose its internal UI or message stream for our custom features.

| Tool                                          | Supported approach                                                                  | Main constraints                                                                                                                                        |
| --------------------------------------------- | ----------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Stream preview                                | Official Twitch player embed                                                        | HTTPS, correct `parent` hostname, minimum 400×300 player, autoplay restrictions. It is the delivered stream, not OBS's local preview.                   |
| Live/offline, uptime, viewer count            | Get Streams plus online/offline EventSub events                                     | Viewer count is sampled; label freshness and missing data.                                                                                              |
| Title, category, language, tags, labels       | Modify Channel Information                                                          | Broadcaster grant with `channel:manage:broadcast`; token user must match broadcaster.                                                                   |
| Follows, subs, resubs, gifts, Cheers, raids   | EventSub activity feed                                                              | Follows: `moderator:read:followers`; subscriptions: `channel:read:subscriptions`; Cheers: `bits:read`. Separate resub/gift event types.                 |
| Clip creation                                 | Create Clip                                                                         | `clips:edit`, live/clippable stream, asynchronous completion.                                                                                           |
| Stream markers                                | Create Stream Marker                                                                | `channel:manage:broadcast`; broadcaster or eligible editor; live stream with VOD enabled.                                                               |
| Raid/cancel                                   | Start/Cancel Raid plus raid events                                                  | `channel:manage:raids`, broadcaster token. Starting a raid does not mean it has completed.                                                              |
| Polls                                         | Get/Create/End Poll plus EventSub                                                   | Broadcaster grant with `channel:manage:polls`; Twitch channel eligibility; one active poll.                                                             |
| Predictions                                   | Get/Create/End Prediction plus EventSub                                             | Broadcaster grant with `channel:manage:predictions`; eligibility; explicit lock/resolve/cancel lifecycle.                                               |
| Ads                                           | Get Ad Schedule, Snooze Next Ad, Start Commercial                                   | `channel:read:ads`, `channel:manage:ads`, `channel:edit:commercial`; endpoint eligibility and cooldowns.                                                |
| Channel Point reward queue                    | Rewards/redemptions APIs plus EventSub                                              | `channel:read:redemptions` / `channel:manage:redemptions`; reward ownership restrictions below.                                                         |
| Moderation                                    | Existing actor-bound moderation integration                                         | Fresh actual Twitch role and scope checks.                                                                                                              |
| Creator goals                                 | Get Creator Goals plus goal events                                                  | `channel:read:goals`; reading progress does not imply an API to create goals.                                                                           |
| Historical analytics, revenue, encoder health | Link to Twitch's relevant tools; collect clearly labeled local metrics where useful | Public APIs do not provide full Creator Dashboard/Inspector parity. Embedded-player playback stats describe that player, not the broadcaster's encoder. |

Twitch's developer guides still use Affiliate/Partner wording for some features, while current Help articles use “monetized streamers.” Gate UI by actual authorization, feature availability, and endpoint results rather than a blanket assumption about every connected channel.

### Authorization matters more than visual similarity

Twitch's own UI may let a moderator perform an action that the corresponding Helix endpoint only accepts with a broadcaster token. For example, poll creation and title updates require the broadcaster grant. An application administrator is not automatically a Twitch broadcaster or moderator.

For broadcaster-only actions, explicitly distinguish the signed-in operator from the broadcaster whose saved grant authorizes the call. Decide which channel managers may use each capability, and record the initiating operator. Continue using the moderator's own grant for existing moderation actions.

Request additional scopes by feature group through the existing reauthorization flow. Show whether a tool needs connection, additional permissions, a Twitch role, a live stream, or channel eligibility.

## 3. Chatterino: actual embedding and licensing

### Verified upstream findings

- [Chatterino](https://github.com/Chatterino/chatterino2) is a C++/Qt desktop application with native build targets, not a JavaScript chat library.
- Its [application license is MIT](https://github.com/Chatterino/chatterino2/blob/master/LICENSE). Reuse of covered source requires preservation of the license/copyright notice; dependencies and assets have their own notices.
- The [browser extension](https://github.com/Chatterino/chatterino-browser-ext) communicates with the installed desktop application through native messaging. Its attachment/replacement behavior is not a browser-rendered Chatterino component.
- [Chatterino7](https://github.com/SevenTV/chatterino7) is another native C++ client, not a web port.
- The [OBS integration experiment](https://github.com/Nerixyz/chatterino-obs) is a native Qt dock/shared-library approach, not an OBS Browser Source or iframe.
- No supported upstream browser build or credible maintained drop-in web port was found in this pass. This is a research finding, not proof that a port is impossible.

### Options

| Option                                 | Actual Chatterino?                     | Assessment                                                                                                                                                           |
| -------------------------------------- | -------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Iframe/component import                | No available upstream product          | No drop-in path.                                                                                                                                                     |
| Browser extension/native companion     | Desktop Chatterino                     | Useful beside the dashboard; requires installation and does not supply a web component.                                                                              |
| Remote desktop streamed into a browser | Yes, running on a host                 | Technically possible. Adds per-user desktop/session management, latency, awkward clipboard/focus/accessibility, and a separate integration channel for app features. |
| Port to Qt WebAssembly                 | Potentially, after substantial changes | High-cost fork: build/dependency work, networking, OS integrations, settings, threading/dialog behavior, and browser UI constraints.                                 |
| Improve existing React chat            | No; comparable behavior                | Best fit for integrated giveaways, dashboard panels, browser/mobile support, and existing authentication.                                                            |
| Official Twitch chat iframe            | Twitch chat                            | Fast supported embed, but limited customization and feature hooks; a regression for several existing integrated capabilities.                                        |

### Qt-specific license constraint

Current Qt 6.11.2 WASM platform-plugin sources specify `LicenseRef-Qt-Commercial OR GPL-3.0-only`: [plugin entrypoint](https://code.qt.io/cgit/qt/qtbase.git/tree/src/plugins/platforms/wasm/main.cpp?h=6.11.2), [integration implementation](https://code.qt.io/cgit/qt/qtbase.git/tree/src/plugins/platforms/wasm/qwasmintegration.cpp?h=6.11.2), [build licensing](https://code.qt.io/cgit/qt/qtbase.git/tree/src/plugins/platforms/wasm/CMakeLists.txt?h=6.11.2). This is distinct from Chatterino's MIT license and the LGPL path used by many desktop Qt modules.

Qt WASM defaults to static linking. Qt 6.11 dynamic linking is a technology preview with restrictions, not a production-ready escape from component licensing. Static linking alone does not turn LGPL into GPL; the WASM plugin's own license is the relevant additional issue.

A distributed combined WASM build needs an appropriate GPL/commercial licensing approach and dependency review. Serving WASM to a small private group still delivers executable copies; “private dashboard” alone is not a reason to disregard distribution obligations. This does not automatically change the license of unrelated Bun/React services. A remote desktop service and a delivered browser binary also have different distribution facts.

**Decision recommendation:** pursue Chatterino-quality browser chat. Revisit an actual port only if maintaining a native/WASM fork becomes a product goal of its own.

### Define “Chatterino quality” as observable behavior

The project already implements native/7TV/BTTV/FFZ emotes, badge artwork, completion, replies, sent-message history, per-channel drafts, scroll retention, virtualization, unread counts, pause/follow, text/user filters, mention/reply/keyword highlights, notification sounds, and extensive moderation. The gap is not building those basics again.

Prioritize the remaining experience around:

1. Saved tabs and multiple channel splits, with independent scroll position and a shared message delivery owner.
2. A separate mentions inbox and saved highlight/filter rules extending the current timeline filters; ignored users/phrases and per-view sound controls.
3. Polish keyboard-first navigation/moderation, context menus, pause behavior, and return-to-live interactions against a concrete Chatterino comparison.
4. Search and user context with honest retention limits. A bounded live buffer is not full historical chat search; persistent history needs its own explicit design.
5. Persistent density/font/timestamp preferences and layouts per user/channel.
6. Browser popouts/OBS docks after verifying login and refresh behavior in those browser contexts.

The current chat adapter subscribes to messages, deletion, user-clear and channel-clear, not `channel.chat.notification` or a general subscriber/raid activity feed (`src/adapters/twitch/chat/twitch-eventsub.ts:78–149`). Rich event rows and activity notifications are another actual capability gap. Provider live emote-map updates and broader cosmetics need separate scope decisions.

Keep server-side event collection independent of rendering. Replacing the chat UI, including with an iframe or remote desktop, would not remove the need for giveaway collection, activity processing, and authorization on the server.

## 4. Giveaways: best of both products

### Documented product behavior

| Inspiration                                                            | Verified features                                                                                                                                                                 |
| ---------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Nightbot giveaways](https://docs.nightbot.tv/control-panel/giveaways) | Active-chat selection, keyword entries, random-number guessing, user-level eligibility, subscriber/regular luck, manual eligibility toggles, winner-focused chat/inactivity view. |
| [Kicklet giveaways](https://kicklet.app/docs/manual/giveaways)         | Active/keyword entries, inactivity timeout, point-cost entry, winner announcements, roll/reroll, entry management/export, active/archive separation.                              |
| [Kicklet points](https://kicklet.app/docs/manual/points-and-variables) | Channel-local balances, activity rewards, configurable subscriber multiplier, command/giveaway/shop costs, manual corrections.                                                    |

Kicklet documents point-cost entry; configurable multi-ticket raffles below are our proposed extension, not a claim about its exact ticket semantics. A random-number guessing contest is also a different selection mode from a uniformly random entrant draw.

### Proposed experience

**Quick giveaway:** choose prize/name, keyword or recent-chat mode, eligibility, and optional closing time. Show eligible users and exclusions. Close entries, roll, inspect the winner's messages, mark claimed/expired, or reroll. Keep history and allow an on-stream reveal.

**Advanced giveaway:** reusable templates, multiple winners, cooldowns/exclusions, optional weighted entries, custom loyalty-point costs, capped tickets, automatic closing, winner announcements, CSV export, and durable audit history.

The default draw should give each distinct eligible Twitch user equal odds. If tickets or bonuses are enabled, show the rule and effective weight explicitly. Do not silently combine subscriber, regular, and ticket multipliers. Snapshot the rules used for each draw.

### Implementation implications

- Use immutable Twitch user IDs for entries; display names and logins can change.
- Reserve and route giveaway commands before generic game-call matching. `!join` and `!giveaway` currently qualify as custom game names and can replace a viewer's call (`src/domain/twitch/calls/game-call-matcher.ts:7–51,97–115`). Configure precedence for custom keywords too.
- Store giveaways, entrants, exclusions, rules, winner receipts, claim deadlines, and revisions durably.
- Entry processing continues when all browser tabs close. A displayed chat buffer is too short-lived to be the authoritative entry list.
- Deduplicate delivery and entry commands. Freeze eligibility for each draw; retries return the same receipt rather than drawing again.
- Use unbiased server-side cryptographic selection. Animation reveals a persisted winner and cannot select or retry it.
- Define ban, timeout, unban, late-event, and disconnect handling. Surface missed-event intervals because EventSub WebSockets do not replay events lost during a disconnected interval.
- Define eligibility evidence and its cutoff. Follower/tenure checks need the permitted followers API; subscription checks need broadcaster authorization. Preserve Shared Chat source-channel metadata and decide whether cross-channel messages count.
- Preserve prior winner receipts when rerolling; record replacement relationships and the exclusion decision.
- Automatic closing and claim expiry need persisted deadlines evaluated by the server, including after restart.
- Winner announcement is separate from draw success. If Twitch's send result is ambiguous, retain the winner and show announcement status rather than redrawing or blindly retrying.

The existing game-call pool supplies useful patterns for revision checks, browser-independent collection, draw receipts, and reveal animations. Its selection model is **uniform over distinct games**, whereas a giveaway is **uniform over people or weighted tickets**. Keep those domain rules separate.

Two reuse limits matter. The call UI requires closing collection before spinning, but its domain draw does not enforce that condition (`src/domain/twitch/calls/game-call-rules.ts:404–445`); enforce giveaway cutoff on the server. Pending retry IDs currently live in React state, and history exposes only recent receipt summaries. Giveaways need receipt/history recovery after reload and lost responses, not just a disabled Roll button.

The owner collector currently bounds queued commands at 250 and viewer/order records at 500, with bounded JSON pool snapshots. Choose explicit giveaway bounds and storage appropriate to entrant counts rather than assuming those limits or the call snapshot model fit a larger raffle.

### Loyalty and Twitch Channel Points are different systems

For Kicklet-style loyalty, create a channel-local integer points ledger with explicit earn/spend/refund/adjust entries. Ticket purchase and points debit must commit atomically; duplicate requests cannot debit twice. Cancellation/refund behavior must be defined before enabling costs. Financial Rainbet wallet balances are unrelated.

Award points for observable chat participation with a cooldown, explicit awards, or clearly labeled chat-presence estimates. Twitch's Get Chatters reports users connected to chat, with update delays; it is not proof of video viewing. Do not advertise exact watchtime or reward undetected lurkers as if their viewing were verified.

Twitch's public Channel Points API manages custom rewards and redemptions, not arbitrary user balances or direct point transfers. Only the application that created a reward can retrieve its redemptions through the relevant REST endpoint or update their status. EventSub visibility is broader and does not imply that mutation permission.

Native Channel Point reward management can be a dashboard feature. Native point-funded prize drawings need separate evaluation against the [Channel Points rules](https://legal.twitch.com/en/legal/channel-points-acceptable-use-policy/), which restrict gambling redemptions and exchanges for outside value. A custom loyalty system is technically distinct, not an automatic exemption for any proposed prize/entry arrangement.

## 5. Architecture for private users now, expansion later

Keep a modular Bun/SQLite application with the existing client/domain/API/adapter/storage layers. Continuous collectors need an always-running host; changing the domain alone does not provide that uptime. A cloud-runtime migration is a separate decision.

Use these distinct ownership concepts as new features are introduced:

| Concept                       | Meaning                                                                   |
| ----------------------------- | ------------------------------------------------------------------------- |
| Application user              | Person allowed into the private dashboard.                                |
| Ledger profile                | Owner of financial records, retaining existing IDs and permissions.       |
| Connected Twitch account      | Verified Twitch identity and its encrypted grant.                         |
| Streaming channel/workspace   | Broadcaster-owned stream configuration, giveaways, activity, and loyalty. |
| Channel membership/capability | Which operator may manage a particular workspace and operation.           |

Current users can seed the initial access policy. New streaming data should be channel-scoped and avoid embedding Ghost/Member B/Member A checks throughout every service. Keep provider identity at integration boundaries and in durable external identifiers, while implementing only Twitch initially.

Today, application admission is still the Ledger access layer, and Twitch OAuth links an allowed integration account behind it. `canManagePool()` also gates chat channel availability/sending and several feature guards. Opening registration later requires separating these capabilities, the three-person profile enum, configured ID/email slots, and the account/profile uniqueness constraint. Streaming-only users should not need a financial profile; existing global overrides should not silently extend to unrelated external workspaces.

Proposed flows:

```text
Twitch event
  → existing server runtime / authenticated adapter
  → validated event with stable ID, channel, timestamp and authorization context
  → chat, activity, or giveaway service (only its permitted event subset)
  → durable feature writes where needed
  → authenticated projection/SSE
  → dashboard/chat/giveaway views

Dashboard command
  → input validation + operator/channel capability check
  → feature service
  → correctly authorized Twitch grant or local transaction
  → explicit outcome + cache/revision invalidation

Giveaway draw
  → authenticated operator + request ID + expected revision
  → eligibility snapshot + random choice + receipt in one transaction
  → browser/overlay animation of saved result
  → separately tracked optional Twitch announcement
```

Private moderation data stays actor/channel-bound; sharing infrastructure must not broaden its audience.

### EventSub connection budget

Twitch currently documents at most **3 enabled WebSocket connections per client-ID/user-ID pair**, **300 enabled subscriptions per connection**, and **10 total subscription cost**. Coordinate new activity/giveaway subscriptions with existing readers rather than adding a socket for every feature. Authorized subscriptions often have zero cost, but connection count remains a separate limit.

An owner running all three existing reader systems can already occupy that connection budget. The raw owner source in `src/adapters/twitch/calls/twitch-game-call-source.ts` is the best candidate for a small, typed channel-event integration point. Preserve nanosecond order, original channel identity, permanent-ban metadata, reconnect handling and bounded queues. Add consumers with independent lifecycle needs: ending calls must not stop an active giveaway. Keep catalog matching inside the calls consumer so generic giveaway intake does not depend on Rainbet inventory.

## 6. Domain and branding migration

Treat the hostname as deployment configuration; use stable account/channel/profile IDs for data ownership.

| Setting/code                                                          | Migration concern                                                                                                                                          |
| --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `CF_PUBLIC_ORIGIN`, `CF_ACCESS_AUD`, `CF_ACCESS_ISSUER`               | New dashboard origin; audience changes if the Access application changes, issuer if the team changes. See `src/server/server-settings.ts:12–33`.           |
| `TWITCH_REDIRECT_URI`                                                 | Exact `/api/twitch/callback`; Cloudflare mode requires its origin to equal the protected dashboard origin (`src/server/twitch-settings.ts:11–22,125–140`). |
| `HUNT_OVERLAY_PUBLIC_ORIGIN`                                          | Independent public source hostname. Existing copy-link code reconstructs URLs from this setting.                                                           |
| `TWITCH_CLIENT_ID`, `TWITCH_TOKEN_KEY`, `HUNT_OVERLAY_KEY`, `DB_PATH` | Preserve deliberately across a hostname-only move; they are not cosmetic brand settings.                                                                   |
| `index.html`, sidebar/header, README, package/log labels              | User-visible branding touchpoints.                                                                                                                         |

Do not globally replace `rainbet`. Encrypted Twitch grants use the authenticated context `rainbet-twitch`, and overlay credentials use `rainbet-hunt-overlay` (`src/adapters/twitch/auth/twitch-token-vault.ts:28–29`, `src/adapters/overlays/hunt-overlay-credentials.ts:36–37`). Changing those strings breaks decryption of existing records without a deliberate migration. Rainbet catalog identifiers/URLs and Member A's legacy `local-owner` ownership key also retain their meaning independently of the new brand.

1. Choose the dashboard origin and whether public overlay URLs also move.
2. Add the new exact OAuth callback to the existing Twitch application before switching the configured redirect URI. Retaining the same client ID avoids an unnecessary grant/reward-ownership migration.
3. Configure DNS/tunnel routing and protected application access for the new dashboard hostname. Keep dashboard and public overlay audiences distinct.
4. Update configured dashboard/overlay origins, exact-origin checks, and Twitch embed `parent` values.
5. Expect fresh browser login at the new hostname. Host-only cookies and in-flight OAuth state do not transfer between unrelated domains.
6. Preserve the database, stable owner IDs, token-encryption keys, and overlay key. A branding change is not a data-ownership change.
7. If the public overlay hostname changes, issue/copy the correctly based URLs and update OBS sources, or deliberately maintain the old overlay hostname during transition.
8. Verify login, reauthorization, refresh, mutation checks, SSE, embeds, and OBS independently before retiring old routes.

The current application expects one canonical dashboard origin, so two live dashboard hostnames are not automatically interchangeable. Keep the single active collector owner during cutover; two independent application instances consuming and mutating the same workspace require coordination, not just a second DNS route. WebSocket EventSub is outbound, so it does not itself require a new public webhook callback when the website hostname changes.

## 7. Suggested delivery order

Effort labels are directional research estimates: M = contained change, L = cross-cutting feature, XL = multi-stage work. Detailed implementation estimates follow scoped acceptance criteria.

| Stage | Deliverable                                                                               | Effort      | Validation                                                                                                 |
| ----- | ----------------------------------------------------------------------------------------- | ----------- | ---------------------------------------------------------------------------------------------------------- |
| 1     | Product shell, collapsible Rainbet navigation, distinct streaming channel/profile context | L           | Existing deep links, permissions, report state, and mounted chat survive navigation.                       |
| 2     | Read-only live dashboard: preview, stream metadata, activity, existing chat               | L           | Correct channel isolation; missed-event/reconnect states visible; connection budget respected.             |
| 3     | First write slice: edit title/category, then independent quick actions                    | L per group | Correct broadcaster grant, denied operators, missing scopes, stale/error states, ambiguous write handling. |
| 4     | Keyword giveaway end-to-end: collect, close, draw, receipt, claim/reroll history          | L–XL        | Browser closure/restart, duplicate events, concurrent operators, no duplicate draw.                        |
| 5     | Chat quality slices: mentions inbox, splits, persistent settings/layouts, popouts         | XL overall  | Independent drafts/scroll, bounded rendering, keyboard behavior, real Twitch smoke.                        |
| 6     | Active-chat mode, weighted entries, multi-winner flow, giveaway overlay                   | L–XL        | Frozen eligibility, weight semantics, retained winner history, public projection.                          |
| 7     | Loyalty ledger, capped tickets, templates and automation                                  | XL          | Atomic debit/refund, duplicate-command handling, persisted deadlines and recovery.                         |
| 8     | Rebrand/domain cutover once name/origins are chosen                                       | M–L         | Auth/refresh, embeds, existing source URLs, single collector, access protection.                           |

Stages 4 and 5 can be prioritized according to which removes the most streaming friction. New streaming access/data boundaries should be established when the first new channel-owned feature is introduced.

## 8. Decisions needed for implementation

- Which dashboard actions form the first release beyond preview/activity/title/category? Owner: product owner.
- Which operators may use each broadcaster's saved grant for stream-management actions? Owner: channel owner.
- Giveaway eligibility, bonus stacking, maximum entrants/tickets, claim timeout, and reroll/refund rules. Owner: product owner.
- Which loyalty earning model is desired, and what prizes/entry conditions will actually be offered? Owner: product/channel owner.
- Which account sends automated announcements: channel owner or a separately connected bot? Owner: channel owner.
- First chat-quality priorities and desired number of simultaneous splits. Owner: product owner.
- New brand, dashboard/overlay hostnames, and required host uptime. Owner: product owner.

## Sources and verification

Research used repository inspection and primary upstream documentation/source. Context7 was unavailable because its request quota was exhausted; direct official sources were used instead. Some Twitch Help pages returned a loading shell to direct fetch; their indexed content was used for product comparison, while endpoint/authorization claims use developer documentation.

- [Twitch Stream Manager](https://help.twitch.tv/s/article/stream-manager), [Chat and Events](https://help.twitch.tv/s/article/creator-chat-and-events).
- [Helix reference](https://dev.twitch.tv/docs/api/reference/): Modify Channel Information, Get Streams, Create Clip, Create Stream Marker, Start a Raid, ads, polls, predictions, rewards/redemptions, Get Chatters, follower/subscriber checks, goals.
- [EventSub types](https://dev.twitch.tv/docs/eventsub/eventsub-subscription-types/), [duplicate events](https://dev.twitch.tv/docs/eventsub/#handling-duplicate-events), [WebSocket limits and gaps](https://dev.twitch.tv/docs/eventsub/handling-websocket-events/).
- [Twitch embed requirements](https://dev.twitch.tv/docs/embed/), [chat embed](https://dev.twitch.tv/docs/embed/chat/), [player embed](https://dev.twitch.tv/docs/embed/video-and-clips/).
- [App registration](https://dev.twitch.tv/docs/authentication/register-app/), [OAuth authorization-code flow](https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/#authorization-code-grant-flow), [scopes](https://dev.twitch.tv/docs/authentication/scopes/).
- [Chatterino source/build](https://github.com/Chatterino/chatterino2), [license](https://github.com/Chatterino/chatterino2/blob/master/LICENSE), [dependency notices](https://github.com/Chatterino/chatterino2/tree/master/resources/licenses), [extension](https://github.com/Chatterino/chatterino-browser-ext), [native OBS discussion](https://github.com/Chatterino/chatterino2/discussions/4669).
- [Qt WASM platform documentation](https://doc.qt.io/qt-6/wasm.html), [Qt licensing](https://doc.qt.io/qt-6/licensing.html), current WASM plugin source links in section 3.
- Nightbot/Kicklet product documentation linked in section 4. Their published behavior is distinguished from proposed enhancements here.

This pass did not attempt a Chatterino port, run live Twitch mutations, or validate a new hostname. Live channel eligibility, granted scopes, and hosting configuration remain deployment-specific.
