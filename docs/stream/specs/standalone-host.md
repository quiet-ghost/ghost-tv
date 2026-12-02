# Standalone host: Rune client, local service, paired remote management

Date: 2026-11-10. Status: **current direction**. Supersedes the hosted-authority plans in
[cloudflare-streamer-platform-research-2026-09-29.md](cloudflare-streamer-platform-research-2026-09-29.md),
[streamer-desktop-transition-research-2026-09-29.md](streamer-desktop-transition-research-2026-09-29.md),
[desktop-cloud-activity-options.md](desktop-cloud-activity-options.md) and
[native-monorepo-storage-sync.md](native-monorepo-storage-sync.md). Those documents remain decision history. This
plan reverses their "streamer never hosts" decision to remove recurring hosting cost and the dependency on one
operator's always-on machine.

## Decisions

| Topic                    | Decision                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Name                     | **ghost-stream**: client `ghost-stream`, service `ghost-stream-service`, data folder `ghost-stream/`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Hosting                  | Every install runs its own local service. The person using it owns its data. No Cloudflare/Workers runtime.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| Client                   | Native [Rune](https://github.com/anomalyco/rune) application (Rust), Linux and Windows first, in this repository as a monorepo. The React dashboard keeps working until Rune reaches parity per tool, then is removed.                                                                                                                                                                                                                                                                                                                                                                        |
| Service                  | Compiled Bun binary (existing server, storage and Twitch runtime), run as a background service like OpenCode's `serve --service`.                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| Closing the window       | The service keeps running. A tray icon shows hosting status; **Stop hosting** and **Quit** are explicit.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| Remote access            | [OpenTunnel](https://github.com/anomalyco/opentunnel) SDK, following OpenCode's model (`packages/cli/src/services/remote-tunnel.ts`): hosted `opentunnel.xyz` by default, one tunnel per device with a random route. Hosting starts by itself on first launch (decided 2026-11-10, replacing the first-time consent prompt); the notice is shown beside the hosting status, and a deliberate Stop hosting is remembered across restarts. A self-hosted server is selected only through the SDK's own `OPENTUNNEL_API` environment variable, with no app setting. Tailscale access is dropped. |
| Twitch client            | GhostChat's existing **public** Twitch app for now; a dedicated `ghost-stream` public app replaces it before release by changing one configuration value. This project's confidential app (client secret, redirect flow) stays unchanged for the legacy dashboard until cutover; its secret never ships.                                                                                                                                                                                                                                                                                      |
| Token encryption key     | Stored in the OS keychain (Secret Service/libsecret on Linux, Credential Manager on Windows), not the environment or the data folder.                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Owner scopes             | One consent at first sign-in covering every owner tool (chat read/write, `channel:moderate`, moderator scopes). **Update Twitch permissions** handles later additions.                                                                                                                                                                                                                                                                                                                                                                                                                        |
| Legacy dashboard access  | Compiled service: a single-use loopback link (as OpenCode's `/auth/connect/<code>`) sets a hashed, revocable session cookie. Checkout runs (`bun run start`/`dev`) keep today's local mode until removed.                                                                                                                                                                                                                                                                                                                                                                                     |
| Invites                  | Single use, valid for 15 minutes.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| Rainbet ledger           | Optional module, off by default. Streamers who don't enable it see only the stream tools.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Widget preview           | Native Rune preview of the HTML overlay. It must be checked against the HTML renderer so the two don't drift.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Twitch auth              | One shared **public** Twitch client using the Device Code flow. The app opens the default browser at the verification URI and shows the user code in a copyable text field.                                                                                                                                                                                                                                                                                                                                                                                                                   |
| Profiles                 | No built-in Ghost/Member A/Member B profiles. The first Twitch sign-in on an install creates its **owner**.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| Pairing                  | Invite link + Twitch sign-in. The grant binds to the invitee's verified Twitch user ID.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| Permissions              | Per-tool checkboxes, stored as explicit grants.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| Twitch moderation        | Never a grant. It always uses the actor's own Twitch role and token.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| History                  | Starts fresh. Users re-import current Rainbet CSVs. Migrations are squashed into one baseline.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| Chat                     | Completely reworked native chat, plus a user-selectable "Twitch chat in browser" mode.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| OBS                      | The overlay stays HTML, served only on a loopback listener for OBS.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| Existing Cloudflare code | Removed in slice 3a (Access mode, its settings and tests). The superseded Cloudflare specs remain as decision history.                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |

## Process and listener layout

```text
Any install
├─ Rune app (Rust)                      window, tray, workspace list, native chat
│   ├─ talks to: own service (owner credential)
│   └─ talks to: paired hosts over their tunnel URLs (member session)
└─ ghost-stream-service (compiled Bun)        always running while the app or hosting is active
    ├─ owner listener   127.0.0.1:<port>   owner credential required; never routed
    ├─ remote listener  127.0.0.1:<port>   tunnel target only; paired sessions + grants required
    ├─ overlay listener 127.0.0.1:<port>   OBS browser source; public projection allowlist only
    └─ OpenTunnel route → remote listener  only while hosting
```

- OpenTunnel delivers visitor traffic from a loopback peer with a visitor-chosen `Host`
  ([trust boundary](https://github.com/anomalyco/opentunnel/blob/master/docs/trust-boundary.md)). Trust therefore
  comes from **which listener** received the request, never from its address or headers. The tunnel targets only
  the remote listener.
- The owner listener does not trust loopback either: any local process can reach it. The Rune app authenticates
  with a per-service secret written to a `0600` registration file in the app-data directory, as OpenCode's desktop
  does with its sidecar credentials.
- The existing `ACCESS_MODE=local` (loopback/tailnet visitors are administrators) must never be routed.

## Identity

### Owner bootstrap

1. First launch: the service has no owner. The app starts a Device Code request and opens
   `verification_uri` in the default browser, also showing `user_code` in a copyable field.
2. The service polls the token endpoint at `interval`, validates the token, and records that Twitch user ID as the
   install's owner and LedgerOwner.
3. Public-client constraints (Twitch docs): refresh tokens are **single use**, expire after **30 days** unused,
   access tokens last about four hours. Refresh must be serialized and the new refresh token persisted atomically
   before the old one is discarded. A lost refresh token requires a new Device Code sign-in.

### Personal Twitch tokens stay on their own device

Chat reading, sending and moderation always use the actor's own token, held by **their own** service. A paired
host never receives another person's chat or moderation token. When Ghost manages Member A's workspace, Ghost's chat
and moderation for Member A's channel come from Ghost's service, using Ghost's Twitch role. Member A's host provides only
shared state: giveaways, calls, hunts, widgets, history.

Collection that today uses the channel owner's saved grant (calls, giveaway keywords, ban monitoring) stays on the
owner's host.

### Proving a member's identity to a host

The host must learn the invitee's verified Twitch user ID without receiving a useful token:

1. The invitee's app obtains a separate, minimal-scope token by Device Code flow.
2. It presents that token once to the host's remote listener with the invite code.
3. The host calls Twitch `/oauth2/validate`, checks `client_id` and `user_id`, consumes the invite, creates the
   session, then revokes that token.

Validation gate: confirm the smallest scope set Twitch accepts for a Device Code request.

## Profiles, members and grants

- An install has exactly one **owner** (its LedgerOwner and StreamerWorkspace owner). The owner implicitly holds
  every grant and cannot be revoked.
- A **member** is a Twitch user ID with a grant set and a revision. Grants:

| Grant             | Allows                                                   | Extra requirement                                                            |
| ----------------- | -------------------------------------------------------- | ---------------------------------------------------------------------------- |
| `giveaways`       | Run, roll, claim, reset giveaways                        | Fresh check that the actor is a real channel owner/moderator (existing rule) |
| `hunts`           | Create, edit, open and record bonus hunts                | —                                                                            |
| `calls`           | Open/close calls, spin, manage aliases                   | —                                                                            |
| `widgets`         | Widget appearance and show/hide of the OBS widget target | —                                                                            |
| `history.read`    | View the owner's Rainbet history and RTP                 | —                                                                            |
| `imports`         | Preview and commit CSV imports into the owner's history  | Implies `history.read`                                                       |
| `pairings.manage` | Invite, change and revoke members                        | Can grant only grants it holds; cannot affect the owner                      |

- Grant changes are revision-checked. Revocation ends the member's sessions immediately and closes their event
  streams.
- Replaces `LedgerProfile` IDs, `canManageHunts`, `widgetProfiles`, `importable`, the Ghost/Member B override in
  `TwitchIdentity.canManagePool`, and Cloudflare Access email mapping.

## Pairing

1. A holder of `pairings.manage` creates an invite: chosen grants, single use, 128-bit random code, short expiry
   (15 minutes). Shown as a link `https://<route>.<tunnel>/invite/<code>` and a QR code.
2. The invitee opens it with the app (link handler or paste into **Workspaces → Add**), then proves their Twitch
   identity (above).
3. The host binds the grants to that Twitch user ID and issues a session: random secret, hashed at rest,
   revocable, bound to the remote listener.
4. The workspace is saved in the invitee's app. Later visits reuse the session while the host is online.

First-time hosting shows a consent notice, as `opencode pair --remote` does: the remote listener becomes reachable
from the internet, and access still requires a paired session.

## Workspaces in the client

- The workspace list contains **This device** and every paired host, each with online/offline status.
- Switching workspaces changes which service the views read and write. Each workspace has its own session.
- Several workspaces can be open at once. Hosting your own does not require closing another.
- While a host is offline, its workspace shows offline. There is no cached write path.

## Realtime

One authenticated event stream per session: `GET /api/events` (SSE).

- On connect: a snapshot of every domain the session's grants allow. After that: revisioned changes per domain
  (`giveaway`, `calls`, `hunt`, `widget-target`, `grants`, `history`).
- On reconnect: a full snapshot again, matching the existing chat SSE pattern.
- Events are filtered by the session's current grants. A grant change re-filters the stream or closes it.
- This replaces giveaway two-second polling. It adds hunt updates, which currently have no cross-client channel.
- Measured: write → event round trip through hosted OpenTunnel was about 38 ms in a spike from this machine
  (2026-11-10). OpenTunnel has no per-connection flow control yet; one slow reader can delay others on a bridge.

## Commands and receipts

Every write keeps its existing revision checks, generation fences and receipts. Hunt commands gain an acting-member
attribution and an operation ID, so a client that loses a response can recover its outcome. Ambiguous Twitch writes
are still never retried automatically.

## Chat rework

- **Native mode:** a Rune chat view fed by the actor's own service. It reuses the server-side EventSub reader,
  bounded buffers, badge/emote resolution and moderation adapters. The renderer, composer, emote picker and
  virtualization are rewritten in Rust. Bounds carry over (1,000 messages/1 MiB per channel, 32 KiB per message,
  64 images per message).
- **Browser mode:** opens Twitch's own popout chat for the selected channel in the default browser. Rune has no
  webview, so the official chat cannot be embedded in the window.
- The mode is a per-device preference.

## OBS overlay and widgets

- The overlay keeps its HTML renderer and public projection allowlist, on the loopback overlay listener. OBS on the
  streamer's machine loads it directly; it is never routed.
- Remote `widgets` grant holders change appearance and the widget target through the host's API. The streamer's
  OBS updates through the overlay's existing refresh.
- The Rune client renders widget previews natively from the same widget state the overlay uses. A parity check renders
  fixed sample states with Rune headlessly (PNG) and with the HTML overlay in Chromium, and compares them, so the two
  renderers cannot drift silently.

## Storage

- The database lives in the per-OS app-data directory, never the repository's `data/`. The new service must never
  open an existing `data/ledger.sqlite`.
- One squashed baseline migration for the new owner/member/grant model. Old databases are not migrated.
- Exact money rules are unchanged: 1/10,000 bet units, 8-place wallet decimals, payout/stake RTP over completed
  bets, owner-scoped import merging with revision conflicts. The Member A-owned `local-owner` key is retired with the
  fresh baseline.

## Client/service contract

The Rune client cannot import the TypeScript domain modules (84 client files import them today). The HTTP and SSE
contract becomes the boundary:

- Zod schemas remain the source of truth. Generate JSON Schema (`z.toJSONSchema`) and Rust types from them at build
  time. Validation gate passed (2026-11-10): `packages/contract` exports the input side (the wire format; output
  transforms are not representable) as one draft-07 document with shared definitions, naming every anonymous nested
  type by path. `crates/contract` runs typify 0.8 in `build.rs`: discriminated unions become `#[serde(tag = "kind")]`
  enums, branded IDs become regex-validated newtypes, positive integers `NonZero<u64>`, timestamps stay text.
  `bun run contract:generate` writes `crates/contract/schema/contract.json` and real-service fixtures;
  `bun run check` fails when the schema is stale; `cargo test -p ghost-stream-contract` parses the fixtures.
- Money and RTP calculations stay in the service. The client displays the service's pre-formatted values and
  exact strings; it never recomputes money.

## Packaging

- Rune app (Rust, pinned Rune `dev` revision) plus the compiled Bun service as a sidecar.
- Linux and Windows first. The Windows installer and code signing are release work.
- The compiled service must embed its migrations and the overlay assets (`bun build --compile --asset`), and must
  resolve every path from app-data or the embedded tree, not the working directory or the source tree.

Repository layout (scaffolded 2026-11-10): Bun workspaces `apps/service`, `apps/dashboard` (legacy, removed at Rune
parity), `apps/overlay`, `packages/domain`; Cargo workspace `apps/desktop` (crate and binary `ghost-stream`, Rune
pinned to one `dev` revision, Rust 1.99.1). `scripts/build/compile-service.ts` stages migrations and both web builds into
`build/service-resources/` and embeds that folder. `packages/contract` and `crates/contract` are added with the first
slice that generates Rust types; they are not empty placeholders.

## Delivery order

Each slice is test-first and ends with `bun run check` (and the relevant browser or native check).

0. **Scaffold:** monorepo layout and a headless-rendering Rune shell. Done (2026-11-10).
1. **Self-contained service binary:** embedded migrations and assets, app-data paths, a compile-and-start smoke test.
   Done (2026-11-10): `ServiceLayout`, `startLocalService()`, `bun run build:service`, `bun run test:service`.
2. **Owner bootstrap:** Device Code sign-in, single-use refresh handling, owner record, owner listener credential.
   Done (2026-11-10): `createHostSignIn` (status-driven polling, one poll at a time), `host_owner` (single row,
   revision-checked), keychain token key via `Bun.secrets`, `service.json` (0600, per-start secret), owner routes
   `/api/host/sign-in` and `/api/host/dashboard-link`, single-use `/auth/connect/<code>` dashboard sessions (in memory).
   Verified live with GhostChat's public client: all 19 owner scopes granted, sealed tokens decrypt with the keyring
   key, no plaintext tokens stored; the test token was revoked afterwards. Refreshing the owner's token is
   implemented in the adapter but not yet scheduled; it lands with the first owner-token consumer.
3. **Members and grants:** squashed baseline, grant checks replacing the fixed-profile rules, revocation.
   3a done (2026-11-10): `ToolGrants`, `LedgerActor = owner | member(grants)`, a single `owner` workspace behind the
   legacy profile-shaped API, per-route grants, `host_members` with revision-checked `/api/members`, Cloudflare mode
   removed, one squashed baseline with a pre-baseline refusal guard. 3b: Twitch identity and channel enrollment from
   the host owner and members (replacing the temporary Ghost/Member A/Member B `TwitchProfileId` bindings), calls and
   giveaways on grants.
   3b done (2026-11-10): `TwitchRoster` (`HostRoster.fromStores`, live reads) links only the owner or a paired member;
   the owner's channel is the single enrolled channel. Pools need the broadcaster or `calls`; giveaways need
   `giveaways` before the fresh Twitch role check. Revoked members lose their stored grant and sessions on the next
   check. `twitch_accounts.profile_id` dropped (migration 0001); the old `TWITCH_*_ID` keys are rejected. Owner
   sign-in moved to `/api/host/sign-in` in the ledger API, so checkout runs can use it.
4. **Remote listener and tunnel:** separate listener, OpenTunnel route, consent, invites, identity proof, sessions.
   4a done (2026-11-10): remote listener on `127.0.0.1:3091` (`GHOST_STREAM_REMOTE_PORT`), standalone only and only
   with `GHOST_STREAM_TWITCH_CLIENT_ID`. It serves `/api/pairing`, `/api/session` and the ledger API as the session's
   member (Twitch routes off, no dashboard assets, never the owner). Invites (`/api/members/invites`, 15 minutes,
   at most 20 pending, owner signed in first) store only code digests. Redeeming checks the invite before contacting
   Twitch, then validates the proof token, consumes the invite, pairs the member and opens a session in one
   transaction, and always revokes the token. An already-paired member gets another device session with unchanged
   grants. Sessions are bearer secrets stored as digests, idle-expire after 30 days, at most 8 per member, and
   cascade-delete when the member is revoked. Validation gate answered: Twitch accepts an empty scope set for the
   Device Code flow, and `/oauth2/validate` reports it.
   4b done (2026-11-10): `HostRemote` (`packages/domain/src/host/host-remote.ts`) with owner-only
   `/api/host/remote` (GET status + notice, POST `{ acceptNotice }`, DELETE). Consent, enablement and a random
   16-hex route persist in `host_remote`; the route survives stop/start so members' saved links keep working.
   `@opentunnel/client` 0.6.2 (device default profile, as OpenCode) routes only to the remote listener; hosting
   resumes on restart when enabled, retries with 5 s/15 s/1 min/5 min backoff (the SDK's own first connect gives up
   after about 10 s), and closes first on shutdown. Invite URLs are `https://<route>.<tunnel>/invite/<code>` while
   online; the remote listener answers them with a static page pointing to the app.
   Members' giveaway role checks need the owner's token (Get Moderators) because the host holds no member tokens;
   that lands with the tools that use it.
5. **Event stream:** snapshot plus revisioned changes, starting with giveaways, then hunts, calls, widget target.
   5a done (2026-11-10): `GET /api/events` in the ledger API, so each listener applies its own resolver. Domains
   `grants`, `hunt` (`{ active }`) and `widget-target` (`{ configured, targetHuntId }`); contract schemas in
   `packages/domain/src/host/host-events.ts`. Events: `snapshot` (epoch plus every domain the grants allow),
   `change` (one domain's re-read value and revision), `closed` (`revoked` or `replaced`), `unavailable`. Writers
   publish through store decorators (`PublishingStores`), only after a successful write; hunt writes publish
   `widget-target` too. A `grants` change re-resolves the session: revoked closes, changed grants re-snapshot.
   20 s heartbeats (Bun idles out at 60 s), 10 s write deadline, 8 streams per actor (oldest closed), 64 per
   listener. Reordered: Twitch-free domains first, because members' giveaways need a host-side role check.
   5b done (2026-11-10): `HostOwnerToken` validates the owner's Device Code grant, caches it, and refreshes behind
   one promise (single-use refresh tokens), saving the new pair before use; validation outages never spend the
   refresh token; hourly maintenance. `HostChannelRoles` reads a member's moderator role with the owner's token
   (Get Moderators); commands ask Twitch every time, reads accept 60 s. Standalone runs giveaways and calls on
   `OwnerTwitchRuntime` (`apps/service/src/server/owner-twitch-runtime.ts`): the owner's grant and the public
   client, no browser sessions, and legacy `TWITCH_*` settings are refused there. Actor-based `/api/giveaways/:id`
   and `/api/calls/:id` on both listeners share the legacy route modules through an injected identity resolver.
   Stream domains `giveaways` and `calls` are `available { snapshot }` or `unavailable { message }`; a 1 s
   fingerprint watcher publishes them while a stream is open (entrants do not bump the pool revision). Manual calls
   from retained chat are unavailable on the host until chat moves to members' own services (slice 8). The legacy
   dashboard keeps its browser-session routes and two-second polling until Rune replaces it.
6. **Rune shell:** tray, service supervision, workspace list, sign-in screen, one tool (giveaways) end to end.
   6a done (2026-11-10): contract crate (see Client/service contract). The client finds this device's service through
   `service.json` (same data-folder rules as `ServiceLayout`), or starts `ghost-stream-service` detached
   (`GHOST_STREAM_SERVICE` or beside the app; output to `service.log`) and restarts it when it stops answering. A
   worker thread does all blocking HTTP (ureq) and posts results with `AppHandle::update`; one thread per event
   stream parses SSE and reconnects with backoff. Screens: starting/failed, Device Code sign-in (code, Open Twitch,
   Copy code), home with hosting (consent dialog once, start/stop) and the live workspace summary. Tray: Open, Stop
   hosting, Quit; closing the window keeps the app (without a tray it quits) and the service. Quit calls the new
   owner-only `POST /api/host/shutdown`. Scenes render headless from contract fixtures; `bun run test:service` also
   drives the real binary from Rust (start, reuse, stream, shutdown). 6b: workspace list and pairing; 6c: giveaways.
   Then (2026-11-10): hosting on by default, and the client became a sidebar shell (pages shown by grant) with a
   generic `Command::Call` whose typed result returns to the page that asked. Giveaways page: start (keyword, bots),
   draw, reroll, reset, entries and history pages kept live, retry of uncertain commands with the same operation ID.
7. **Remaining tools in Rune:** hunts, calls, widgets, history/imports (native file dialog).
   Done (2026-11-10): calls, hunts (`BonusHuntView`), widgets, members, joining workspaces, and reports
   (`LedgerView`: `/api/report/view` and `/api/history/view` format every amount; the chart's float is only a
   coordinate). Reports follow-ups: hot/cold lists, the per-game timeline, native-currency totals. Imports: the
   native file chooser (XDG portal on Linux) picks the export; the worker reads its exact bytes (20 MiB cap) and
   sends them as multipart; the commit re-sends the bytes the preview checked. Account: `WalletView` (`/api/wallet/view`) formats funding totals and movements; the balance form edits the saved `WalletSettings` and sends them back typed. Stream overview: `/api/overview/:channelId` (owner-only) reads Helix with the device owner's own token; the client always sends it to its own service (`Purpose::local`), even inside a joined workspace. Home links Twitch's popout chat (browser chat mode). Slice 8 (native chat, first cut): the owner runtime reads chat with the device owner's own token and granted scopes for their channel and each joined host's channel (`OwnerChat`, owner-only `/api/chat`: channels, SSE of full/delta frames, send). The Rune Chat page keeps a bounded copy per channel, follows the shown workspace's channel, replies, and never resends an ambiguous message. Moderation: the owner runtime reuses the moderation service with the device owner's own token and fresh role in the chat channels (owner-only `/api/moderation/:channelId`); the Rune Moderation page covers chat settings, Shield Mode, pins, announcements, AutoMod, suspicious users, activity and unban requests, and chat messages offer delete, timeout and ban wherever the owner moderates. Follow-ups: emote images and badge art (shown as text now), the per-game timeline and hot/cold lists in Reports, moderating a user by name.
8. **Chat rework:** native chat, then browser mode.
   Look (2026-11-11): the client uses the dashboard's Rosé Pine palette on the Rune kit (`app/theme.rs`), Lucide-style
   icons, a grouped sidebar with the signed-in identity, one header per page, stat-card grids, and a native OBS
   overlay preview drawn from the service's formatted `HuntOverlayView` (`POST /api/hunt-overlay/preview/view`, a
   sample hunt when nothing is on stream) on Widgets and Bonus hunts. The app replaces a running service built from
   a different program (`build` in `service.json`). Next: onboarding rework.
   Then (2026-11-11): chat is one panel, on its own page or pinned beside every page; clicking a message reveals its
   actions and a user card (reason templates, custom timeout, unban, warn, pin), and the mod tools replace the
   messages (the Moderation page was removed). Every moderation control follows the snapshot's permitted actions.
   Native emotes draw as images, fetched from Twitch's emote CDN only. A device with no owner opens a Hex-style first
   run (welcome, sign-in, then hosting and history for streamers or joining for crew).
   Dashboard parity (2026-11-11): Reports add hot/cold lists, the per-game timeline (`/api/game-timeline/view`),
   native currency totals (`/api/currencies/view`) and a sortable, form-filtered game table whose order comes from
   service ranks, with CSV export (`/api/report/games/export`). Hunts add bonus edits, manual games, stake/payout
   previews (`/api/hunts/:id/preview`), lineup search and orders, the opening card's previous/next and forecast, a
   history table (`/api/hunts/history`) with show/hide widget per hunt, the recovery bar and saved rates. Calls add
   the 24-face drum (it only animates the saved receipt), the latest winner's callers and recent rolls, resume,
   catalogue search while reviewing, and catalogue refresh. Giveaways add the claim count-up timer, resume, excluded
   bots, capacity warning, the announcements list, and reroll of a pending winner only.
   Then (2026-11-11): Reports chart modes (cumulative/daily/RTP with service axes) and provider filter; Account
   movement search, balance-window paging and coverage/rates panels; the game picker (spin decided by the service)
   and ante prices (`/api/ante-prices/view`) pages; chat badge art, a resizable dock, up to 12 monitored channels and
   opt-in saved chat logs. A changed Twitch client ID (or keyring key) makes sign-in status report `reconnect`, and
   the client asks the owner to sign in again. Still open: info popovers, game art, widget colour pickers, drag-and-drop
   imports; then removing `apps/dashboard`.
9. **Packaging:** Linux and Windows installers.

## Validation gates

- Minimal Device Code scope for identity proof, and Device Code coverage of every scope the service requests.
- JSON Schema → Rust type generation for the current schemas.
- OpenTunnel under the Twitch load benchmark (100 messages/s plus 500/s bursts) with several remote members.
- Rune on Windows and on Linux Wayland compositors: tray (Linux tray is behind a Rune feature), text input, emoji and CJK
  fonts in chat.
- Twitch popout chat behaviour when opened from the app.

## Open questions

- Trademark and domain checks for the name `ghost-stream` before release.
