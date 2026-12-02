# Twitch development connection

## Current implementation

The dashboard now displays Twitch's official chat-only iframe instead of the custom message list
and composer. The channel selector reuses the account-wide monitored-channel list (up to 12), with
Add/Remove under Saved channels. The selected channel is remembered per Ledger Twitch account on
this device. Full-page chat and the pinned desktop sidebar share the same workspace; a native
Twitch popout link is always available when the channel's actual Twitch username is resolved.
Unresolved usernames are never guessed from Ledger profile names.

The iframe uses `https://www.twitch.tv/embed/<login>/chat`, the dashboard's current hostname as
`parent` (without its port), and dark mode. It contains no Ledger session or OAuth credentials.
Twitch controls its login, emotes, badges, message sending and message-level actions. Its signed-in
Twitch account can differ from the account connected to Ledger. Ledger sign-out/disconnect does
not sign out of Twitch's own browser session. Browser privacy/storage settings can affect embedded
login; use Open chat on Twitch if needed. Twitch requires HTTPS outside local development; the
documented Tailscale HTTPS origin below is suitable. Live Twitch login still needs manual verification.

Only the selected chat iframe mounts. Once opened, it stays mounted across section navigation,
sidebar pin/unpin, Calls view changes and backgrounding the browser tab. Hidden layouts use CSS,
not iframe removal, so Twitch retains its document, pending draft and per-page send confirmation.
Ledger SSE/private polling still pause while hidden. Twitch/the browser can throttle hidden frames;
Ledger's server collectors remain independent.
Channel switching updates the existing iframe's `src`, not its React key/browsing context. Storage
access can be frame-scoped and preserved across same-origin navigation; replacing the iframe would
discard that active access. This does not guarantee that Twitch/browser grants survive a full refresh.
Changing the Twitch channel or fully refreshing/closing the browser page still loads a new Twitch
document and can reset its draft, scroll and embedded-send confirmation. That confirmation is owned
by Twitch and cannot be suppressed or stored by Ledger.

The native iframe needs its own foreground stacking layer (`position: relative; z-index: 1`). Without
it, Chromium/Helium can report the outer iframe as fully visible while reporting the cross-origin
Twitch `body` as obscured. Twitch then disables owner/moderator typing. The pinned sidebar also reserves
an 8px resize gutter outside the iframe; even a transparent resize control overlapping chat triggers
the protection. Browser coverage checks hit-testing and actual IntersectionObserver v2 visibility in
both documents, full-page and docked, without overriding Twitch's checks.
Custom chat tabs/splits, search, highlights and composer controls are no
longer exposed. Existing customization and logs are not erased or migrated.

Ledger's Authorization Code connection, encrypted grants, token maintenance, EventSub readers,
optional private server logs, moderation tools, game calls and giveaways remain separate from the
iframe. Settings retains account actions plus opt-in logging/retention/delete controls, and saved
logs remain searchable with observed deletion redaction. The single browser SSE owner still carries
pool revisions; it does not render chat messages. Calls and giveaway collection remain server-owned
when another chat is selected or the browser is hidden/closed. Pool access never grants Twitch
broadcaster/moderator powers in someone else's channel. Message-to-call shortcuts from the former
custom renderer are unavailable inside Twitch's cross-origin iframe.

`test:browser:twitch` stubs only Twitch's remote iframe document; it verifies channel switching,
parent/fallback URLs, sidebar/mobile layout, Ledger account isolation, logs and collector behavior
without real Twitch login or writes, including a popup handoff while Ledger is backgrounded. This does
not verify Twitch cookies or browser privacy restrictions: if the native login still loops, allow
Twitch's third-party cookies/storage for this dashboard only, or use Open chat on Twitch. Do not copy
Ledger OAuth tokens into the iframe or disable browser privacy protection globally.

Helium blocks third-party cookies by default. For a site-only diagnostic, open
`chrome://settings/cookies`, keep **Block third-party cookies** selected, and add only the dashboard's
hostname under **Sites allowed to use third-party cookies**. This permits third-party cookies on that
dashboard, including Twitch; it is broader than a Twitch-only storage grant but does not relax other
sites. Remove the exception after the test if it does not help. The settings labels were checked in a
fresh Helium profile, not the user's private browser profile. Successful synthetic iframe checks do
not prove real Twitch authentication or sending works with Helium's privacy filters.

`benchmark:twitch` measures Ledger/backend load and a synthetic
iframe composer, not Twitch's externally owned chat rendering or authentication performance.

## 1. Choose the connection URL

### Example development host

Phone login can be served over Tailscale Serve, for example at
`https://devbox.example.ts.net:9443/?view=chat` (substitute your machine's MagicDNS name).

Tailscale Serve forwards HTTPS 9443 to the worktree's Vite listener on 5174. The dev configuration
then uses `https://devbox.example.ts.net:9443/api/twitch/callback`; register that exact URL in the
Twitch application's OAuth Redirect URLs. Completing consent on the phone requires that
Twitch-console registration and a connected Tailscale client. Use the same HTTPS origin for desktop
Twitch login too. Keep any Serve routes the machine already has.

### Choosing URLs on another setup

The isolated development server remains available at:

- Desktop: `http://localhost:5174`
- Phone on Tailscale: `http://100.64.0.10:5174` (your machine's tailnet IP)

For **local sign-in only**, register this exact callback:

```text
http://localhost:5174/api/twitch/callback
```

For **phone sign-in**, use HTTPS on a separate Tailscale Serve port; keep any routes the host
already has. After checking/approving the new route, run on the host:

```sh
tailscale serve --bg --https=9443 http://127.0.0.1:5174
```

Then register this exact callback:

```text
https://devbox.example.ts.net:9443/api/twitch/callback
```

The Serve route is not created automatically by the app or the dev launcher. Tailscale HTTPS must
be enabled for the tailnet. This URL remains private to devices permitted by the tailnet policy;
no Funnel or production Cloudflare route is needed.

Choose one canonical connection origin. Other dev URLs remain viewable but direct sign-in/send
controls to that origin. Secure cookies are host-bound and are not shared between an IP address,
localhost, and a tailnet hostname. OAuth callback hosts are checked against local dashboard ports
or the discovered tailnet; Cloudflare mode requires its existing protected dashboard origin.

## 2. Register the development application

In the [Twitch developer console](https://dev.twitch.tv/console/apps), register a **confidential**
application using the selected callback. Twitch requires a verified, 2FA-enabled developer account.
Use a development application separate from production credentials.

No per-person IDs are configured. Only the install's owner (signed in through owner sign-in,
`/api/host/sign-in`) and paired members can link a Twitch account; any other account is refused.
The callback validates the token's app, actual user ID, expiry, and chat scopes before linking it.
The owner's channel is the only channel with calls and giveaways.

## 3. Save private settings

Create `data/twitch-chat-dev.env` inside this worktree, readable only by the host owner. Fill in
the real values privately; do not paste client secrets or keys into chat, source files, or commits.

```dotenv
TWITCH_CLIENT_ID=your_development_client_id
TWITCH_CLIENT_SECRET=your_development_client_secret
TWITCH_REDIRECT_URI=http://localhost:5174/api/twitch/callback
TWITCH_TOKEN_KEY=your_separate_64_hex_character_encryption_key
```

Use the HTTPS callback instead when enabling phone sign-in. The removed `TWITCH_GHOST_ID` key is
rejected, and the old per-member ID keys are no longer read; delete them from older files. Generate a
fresh 32-byte key, for example with
`openssl rand -hex 32`, and keep it with your private configuration. Protect the file:

```sh
chmod 600 data/twitch-chat-dev.env
```

The file accepts only these Twitch keys. It cannot override database paths, ports, Ledger access,
or overlay settings. The launcher continues to strip inherited production credentials. An absent
file leaves Chat in its setup-required state; partial/invalid configuration fails startup without
printing values.

Normal server launches can instead receive the documented Twitch variables through their own
environment, or load an explicit `TWITCH_SETTINGS_FILE`.

## 4. Restart only the development stack

Stop the `dev:worktree` process, then run from the worktree:

```sh
bun run dev:worktree
```

Production's existing processes on 3000/3001/5173 remain separate. Development owns API 3100,
Vite 5174, and `data/twitch-chat-dev.sqlite`. Database migrations apply only when that database is
opened by its server. Preserve `TWITCH_TOKEN_KEY` across restarts to recover saved grants.

Open **Chat**, then **Connect Twitch** at the configured connection origin. Each person signs in
as themselves. Cloudflare mode additionally requires the Twitch mapping to match the verified
Access person; local/tailnet mode never treats its shared Ledger administrator as a Twitch person.

## Session and connection behavior

- OAuth state expires in ten minutes and is single-use, including concurrent callbacks.
- Browser sessions last thirty days. Authenticated `/api/twitch/status` checks renew them at most
  once per day and reissue the HttpOnly cookie with the remaining stored lifetime. Regular use
  keeps the browser signed in; roughly thirty days away requires sign-in again. Background token
  maintenance and server-owned chat readers do not extend browser sessions. Only cookie digests
  are stored; logout, disconnect, expired sessions, and Twitch revocation cannot be renewed.
- Token pairs use AES-GCM, bound to the application and Twitch user. They never enter API responses.
- Saved accounts are validated on startup and every thirty minutes. Concurrent refreshes are
  shared; stale refresh writes cannot restore a disconnected account.
- **Sign out browser** removes only that browser session. **Disconnect Twitch** removes the saved
  account and its sessions, stops its reader, and attempts Twitch token revocation. A failed remote
  revocation is reported with the Twitch Settings → Connections recovery path.
- Readers start when an authenticated chat view opens and remain server-owned after navigation or
  browser closure. Reopening views shares the same reader. Raw chat history does not survive a
  server restart. Game-call state and roll receipts do survive restarts.
- Sending derives `sender_id` and the bearer token from the browser's own Twitch session. The
  channel selector is a destination, never an acting-user selector. Ambiguous send failures are
  not automatically retried; explicit Twitch drop reasons remain visible.

The former fixed twelve-hour browser session expired independently of the saved Twitch grant,
causing next-day sign-in even when silent token refresh was available. Keep the confidential
[Authorization Code flow](https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/#authorization-code-grant-flow):
its [refresh tokens](https://dev.twitch.tv/docs/authentication/refresh-tokens/) renew access without
another consent prompt and normally have no fixed expiry for confidential apps. Password changes
or app disconnection can still invalidate them. Implicit login lacks refresh tokens; device-code
login targets limited-input devices and does not solve browser-session expiry.
[Chatterino saves and reloads account credentials](https://github.com/Chatterino/chatterino2/blob/master/src/providers/twitch/TwitchAccountManager.cpp#L300-L367)
across launches rather than using this app's browser-session deadline.

No new Twitch settings or scopes are needed. Existing unexpired browser sessions renew on their
next successful status check after the server update; an already expired cookie needs one sign-in.

## Emotes and composer

### Layout and retained history

- Drag the desktop sidebar edge, or focus **Resize chat sidebar** and use arrow keys/Home/End
  (320–640 px). **Chat settings → Chat display and filters** controls font size, density, receipt
  timestamps, pause-on-hover, literal text/user filters, and mention/keyword highlighting.
- Chat rows use measured variable-height virtualization. Each account/channel retains at most
  1,000 messages or 1 MiB of serialized message data. A single message over 32 KiB is omitted with
  a visible gap. The retained window is memory-only; a paused anchor can age out.
- The compact channel selector shows unread counts. Scrolling up or the hover **Pause chat** control suspends following;
  **Jump to latest** resumes it. Per-channel drafts, reply targets and scroll anchors survive
  channel/page/sidebar changes. User cards search only retained messages, with bounded pages.
- The message input stays attached to the bottom edge. Tab inserts matching emotes/usernames inline;
  suggestions do not expand the page. The emote picker overlays the message area and closes on Escape
  or an outside click. Click a username or its hover menu for reply/user/moderation actions.
- **Calls** toggles the call view; wide full-page layouts keep chat alongside it. Sidebar/phone layouts
  switch between chat and calls. **Chat settings** holds display/account/reconnect controls; the shield
  opens a focus-trapped moderation dialog. Ordinary chat has no inline administration panels.
- One browser SSE connection multiplexes permitted channels with epoch/revision-checked deltas.
  Reopening fetches authoritative retained snapshots. Cursor loss resynchronizes; stalled writes
  time out after ten seconds. **Reconnect chat reader** resets that account's upstream reader and
  visibly resets retained history; it does not stop the independent owner collector.
- Hidden workspace/tab panes close browser delivery and unmount message/picker/private rows.
  Server readers and enabled call collectors continue. Reopening checks authorization again.
- Alt+1/2/3 selects channels; Alt+M toggles highlights. Sounds are opt-in, foreground-workspace-only,
  throttled to one per two seconds, and apply to mentions, replies and configured literal keywords.

- Global and channel 7TV, BTTV, and FFZ sets load independently. Native Twitch fragments remain
  authoritative; mentions and other literal Twitch fragments are not reinterpreted as third-party
  emotes. A viewer's personal native dictionary never upgrades another sender's plain text into a
  native emote.
- The picker fetches **the acting user's** native entitlements with `user:read:emotes`, including
  the selected channel's follower-emote context. Search results use a virtualized grid (at most
  48 mounted entries), with 64 favorites and 32 recent entries kept in page memory. Click to insert
  at the caret; Tab completes codes and @usernames. Enter sends; Shift+Enter inserts a line;
  Alt+↑/↓ recalls up to 50 sent messages per channel. **Reply** sends the original message ID.
- Channel codes override global codes. Within the same scope, precedence is 7TV → BTTV → FFZ.
  Native picker entries take precedence when the user is entitled to a colliding native code.
- 7TV zero-width and BTTV modifiers compose with a preceding emote. Standard FFZ effect flags use
  local, bounded styles. Arbitrary provider CSS, paints, and other provider-specific cosmetics
  are not executed. Orphan modifiers and failed images remain readable text.
- Animated/static variants respect **Animate emotes**, system reduced motion, hidden tabs, and
  hidden workspace panes. The renderer caps image use at 64 per message and preserves remaining
  codes as text. Native fragments do not depend on provider metadata availability.
- Metadata caches last five minutes, failures thirty seconds; manual refresh is limited to once
  per fifteen seconds per acting user/channel. Public provider caches are shared, while native
  picker data is keyed by user/channel. Metadata bodies are bounded to 8 MiB and cache retention
  to 35,000 emote records. Provider failures are shown individually and do not stop chat or calls.

## Twitch badges

Native badges retain Twitch's badge set ID **and version**. `/api/twitch/badges/:channelId` combines
global and selected-channel Helix artwork, preferring exact channel versions. Only Twitch's approved
badge CDN renders; no subscriber-tier guessing. Public artwork caches last one hour, failures thirty
seconds, with 4-MiB response and 18,000 cached-version limits. Routes require an authorized workspace
session. No new Twitch scopes or database migration are required.

## Moderation

Open the **Moderation tools** shield, or a username's **Moderation actions**. Every action uses the
acting account's own token and actual channel role; the owner's collector grant and a member's
tool grants are never a fallback.

Implemented controls:

- Delete a message, clear chat, timeout presets/custom seconds, ban/unban, and warnings.
- Slow mode, follower-only duration in minutes, subscriber/emote/unique modes, and non-mod delay.
- Announcements, pin/unpin, and pin-duration updates, including until-stream-end duration.
- AutoMod allow/deny, Shield Mode activation, paginated unban-request resolution, suspicious-user
  monitoring/restriction/removal, and recent moderation activity.

Twitch role discovery uses the acting token's `user:read:moderated_channels` grant; a broadcaster
is identified by their own immutable user/channel ID. A fresh role check is required for every
private read and action. A pool operator who is not a Twitch moderator receives no private queues.
Read-only pin/Shield/unban-request grants permit viewing but never enable their mutation controls.

AutoMod, suspicious-user events, and `channel.moderate` v2 use a separate actor-bound EventSub
reader, multiplexed across authorized channels. Private events never enter public chat SSE or the
OBS listener. Each private lane retains at most 100 entries; AutoMod resolution tombstones prevent
late holds from reopening resolved items. AutoMod decisions must reference a hold observed in that
actor/channel's live queue, because Twitch's decision endpoint has no channel parameter.

Role loss, scope changes, subscription revocation, and account disconnect clear affected private
state. Collapsing the moderation panel unmounts its client-side private state; reopening verifies
authority before showing data. **Reconnect private feeds** clears observed queues. Earlier holds
and events are not replayed. Private views refresh every two seconds; settings/pin/Shield reads
are cached for fifteen seconds with mutation and permission invalidation.

Twitch rate-limit headers stop further affected requests until the indicated retry time. No
moderation mutation is retried automatically after an uncertain result. Check the channel before
repeating it. User-token announcements affect the full session when Twitch Shared Chat is active.

### OAuth feature scopes

The exact requested list lives in `TwitchModeration.requestedScopes` in
`src/domain/twitch/moderation/twitch-moderation.ts`. Existing accounts can use **Update Twitch permissions** to
authorize newly added features. Missing consent disables the relevant controls; it does not
borrow someone else's token.

| Purpose                                     | Requested scopes                                                                                                                                                      |
| ------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Chat and owner collection                   | `user:read:chat`, `user:write:chat`, `channel:moderate`                                                                                                               |
| Personal picker and role discovery          | `user:read:emotes`, `user:read:moderated_channels`                                                                                                                    |
| Messages, pins, bans, warnings              | `moderator:manage:chat_messages`, `moderator:manage:banned_users`, `moderator:manage:warnings`                                                                        |
| Modes and announcements                     | `moderator:read:chat_settings`, `moderator:manage:chat_settings`, `moderator:manage:announcements`                                                                    |
| Advanced moderation                         | `moderator:manage:automod`, `moderator:manage:shield_mode`, `moderator:manage:unban_requests`, `moderator:read:suspicious_users`, `moderator:manage:suspicious_users` |
| Remaining moderation-activity prerequisites | `moderator:read:blocked_terms`, `moderator:read:moderators`, `moderator:read:vips`                                                                                    |

No whisper scopes are requested. Broadcaster administration such as appointing moderators or
managing polls/predictions is outside this phase.

## Game calls and rolls

The **Game calls** panel belongs to the install owner's channel. The owner and paired members with
the **calls** grant have equal pool management access; other channels have no pool.

Before collecting for a channel, its **owner must connect once** with chat read and
`channel:moderate` permissions. Reconnect an older grant if it lacks the new scope. Members
use their own sessions for pool actions; the server uses the saved owner grant only for
the independent collector. Signing out a browser does not stop it; disconnecting the owner's
account stops its feed and marks collection incomplete.

- **Start calls:** accept `!game name` commands once all collector subscriptions are ready.
- **Stop calls:** preserve entries, reject new calls, and continue ban monitoring for the saved pool.
- **Clear round:** remove calls/review entries and reset completeness while preserving the listening
  toggle, aliases, and saved roll history.
- Exact normalized names and saved aliases match automatically. Unknown or ambiguous names need
  no catalogue link: they enter immediately under a normalized custom identity. The latest valid
  call replaces that viewer's earlier call. Fuzzy/provider ambiguity never silently chooses a game.
- Review can choose a verified catalogue game or approve a custom title. Approved custom titles
  receive stable identities; optional aliases teach future calls. Reserved commands such as
  `!discord` and `!uptime` are ignored.
- **Spin wheel:** close calls first, then spin. One chance per distinct eligible game, regardless of caller count. The server
  commits a candidate snapshot, winner, callers, operator, revision, timestamp, and collection
  coverage before returning. Winners remain saved but are excluded for that round until **Restore**.
- A vertical, Price-is-Right-style drum animates the saved receipt and reveals the game and its callers.
  Reduced motion reveals it immediately. Closing/skipping the animation never rerolls. Large-pool artwork
  uses at most 24 faces; the server still draws from every eligible distinct game.
- **Retry same roll** preserves the original operation ID after an uncertain response. It returns
  the saved receipt instead of drawing again, even if the pool has since changed.
- **Add game call** in a retained-message user card opens optional catalogue/custom review. The server derives the caller
  from that authenticated retained message, labels the call operator-added, and rejects an existing
  call/order fence, ban, missing message, or foreign Shared Chat source. This does not replace an
  existing viewer choice. Saved winning callers include operator-added provenance.
- Permanent bans remove a viewer's accepted and pending calls. Timeouts and command deletion do
  not. Unban does not restore pre-ban calls. Ordering fences handle a newer post-unban call arriving
  before its delayed unban notification without making it eligible while the ban is still unresolved.
- Enabled collection resumes after restart with a visible gap. Connection loss, overload, and
  storage/catalogue failures mark incomplete collection rather than claiming all calls were captured.
  Draw receipts preserve that coverage warning even after Clear.

The collector has a separate owner-authenticated WebSocket feed because it needs the original
EventSub envelope timestamps, which the Twurple chat callback does not expose. It handles socket
handover, heartbeat loss, resubscription, and revocation. Moderator identities/reasons are not
forwarded to the pool UI. Commands from another channel's Shared Chat are excluded.

Current bounds: 500 viewer/order-fence records per round, 200 aliases, a 250-command ingestion
queue, 50 game/user rows per call-list page, 50 groups/reviews per settings page, and 10 callers per expanded group page. The UI shows the latest
10 roll summaries; complete receipts remain in SQLite. Pool changes share chat SSE and coalesce to
at most one refresh per second, with a thirty-second fallback and immediate refresh after actions.
Incoming ordinary chat causes no database write or catalogue network request.
Catalogue discovery is explicit via **Call settings → Refresh catalogue**. Unresolved/missing metadata
does not block new calls. **Call settings** also contains Clear, aliases, restores and draw history.
Older pending proposals remain accessible there with **Accept as typed**, without choosing a catalogue game.

Pool mutations use expected revisions. Concurrent changes return a conflict and refresh the view;
they are not silently retried against different candidates. Stop collection before rolling if a
rapid stream of new calls keeps changing the pool revision.

## Verification

```sh
bun run check
bun run build
CHROMIUM_PATH=/usr/bin/chromium bun run test:browser:twitch
CHROMIUM_PATH=/usr/bin/chromium bun run test:browser
CHROMIUM_PATH=/usr/bin/chromium bun run benchmark:twitch
```

Tests use in-memory/temporary SQLite, fake OAuth HTTP transport, and a real local WebSocket fixture
for the Twurple/Bun handshake, subscriptions, native emotes, deletion, and socket shutdown. A second
real WebSocket fixture verifies collector timestamps, permanent-ban filtering, handover, and
reconnection. A third verifies actor-bound AutoMod v2, suspicious-user, and moderation v2
subscriptions through Twurple on Bun. Browser tests exercise synthetic OAuth, authenticated SSE,
emote composition/completion/reduced motion, private moderation, shared review/rolls, and safe
roll retries on desktop and phone-sized viewports. Layout checks cover virtual rows, scroll anchors,
auto-follow, keyboard resizing, hidden/reopened delivery, replies, sent history, favorites and user
cards. They do not contact real Twitch accounts.

`benchmark:twitch` builds production assets, seeds 209,570 synthetic bets, then runs ten minutes of
two-channel chat at 100 messages/sec with ten-second 500/sec bursts every minute. It includes two
browser tabs, animated SVG emote fixtures, valid collector commands, report reads, navigation and
1,000-row synthetic imports. It records DOM/retention/measurement bounds, post-GC Chromium heap,
long tasks, report p95, and foreground input-to-two-animation-frame latency. Targets: input p95
below 100 ms, report p95 within 10% of a same-run idle-chat baseline, and post-warmup heap growth
below 8 MiB. `TWITCH_LOAD_SECONDS=20` is a debugging override, not full-duration acceptance.
Raw metrics are printed as JSON. This measures local synthetic processing, not Twitch/network latency.
Public global provider metadata was separately checked against live 7TV/BTTV/FFZ responses.
Live Twitch action and role verification still require configured developer credentials and the
selected network route.
