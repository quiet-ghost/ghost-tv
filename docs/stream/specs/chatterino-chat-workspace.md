# Chatterino-style chat workspace

Status: implemented and automatically verified. Decisions confirmed 2026-09-28.

## Direction

- Dense Chatterino-first interface with tabs, independently resizable splits, highlights/mentions, search and keyboard navigation.
- Any Twitch channel can be monitored; application enrollment remains the current private users and each operator's own Twitch account.
- Preferences, rules, favorites and commands follow the account. Pane layouts stay on the device.
- Searchable logs are opt-in with bounded retention. Capture is server-side and independent of browser visibility.

## Ownership and invariants

```text
Verified Twitch account
  → monitored channel set (bounded and account-wide)
  → one upstream public-chat reader
  → one browser SSE/store per workspace
  → device tabs/split tree
  → pane-specific composer, filter, scroll and measurements

Account preferences
  → revision-checked SQLite document
  → shared rule evaluator + chat-scoped theme
  → all visible panes + one notification controller

Public chat ingestion
  → bounded live buffers
  → optional bounded archive queue
  → actor/channel-scoped SQLite search
```

Closing a pane changes its device layout. Removing a monitored channel stops account-wide monitoring. Separate actions prevent one device's layout changes from silently interrupting another device.

Chat access is independent of `canManagePool()`. Configured-channel game calls and giveaways keep their existing policies. Moderation still requires a fresh actual Twitch role and the acting account's scopes; reading a channel grants no moderation rights.

Historical results never impersonate retained live messages for manual calls. OAuth tokens and private moderation queues never enter layouts, preferences, ordinary logs or public overlays.

## Contracts

```ts
type ChatChannel = {
  userId: TwitchUserId;
  login: string | null; // Configured aliases can precede public metadata resolution.
  name: string;
};

type ChatPreferencesRecord = {
  revision: number;
  preferences: ChatPreferences;
};

type ChatWorkspace = {
  channels: readonly ChatChannel[];
  settings: ChatPreferencesRecord;
};

type ChatPaneSource = { kind: "channel"; channelId: TwitchUserId } | { kind: "mentions" };

type ChatSplit =
  | { kind: "pane"; id: string; source: ChatPaneSource; filter: string }
  | {
      kind: "split";
      id: string;
      axis: "horizontal" | "vertical";
      ratio: number;
      first: ChatSplit;
      second: ChatSplit;
    };
```

Untrusted preferences, local layouts, query text, channel names and stored rows are parsed at their boundaries. User regexes use RE2JS with bounded pattern/program sizes and matching-cache budgets. Native backtracking regex execution is not used for saved patterns.

## Integration seams

- New actor-owned chat workspace persistence/policy separates monitored channels from private profile bindings.
- Chat source gains channel reconciliation. Unchanged channels retain their buffers; removed subscription callbacks are fenced.
- SSE channel membership changes coordinate browser workspace reload/reconnection. Empty watched sets still receive session checks.
- Authenticated self-only workspace/settings/channel/log routes derive actor identity from the session; request actor/profile overrides reject.
- Message rendering gains pane-specific view keys. Channel unread accounting remains independent of filtered panes and historical searches.
- Shared metadata/rule/notification ownership prevents per-split duplication of upstream readers or sounds.
- Logs are captured at ingress, with observed deletions/clears applied before projection. Capture gaps and retention limits stay visible; receipt-time logs are not a claim of provider replay or complete historical coverage.

## Delivery and verification

1. Preferences and rule model: bounds, defaults, safe expressions, ignore/highlight precedence.
2. Actor-owned channels/preferences: arbitrary-channel reads/sends, own-token metadata, separate configured-feature authority, concurrent settings conflicts.
3. One workspace with independent panes/tabs: same-channel scroll/draft isolation, local-layout reload, one SSE and notifier, hidden-pane cleanup.
4. Dense UI/customization: themes/fonts, completion cycling, per-pane search/highlights, user context, keyboard focus and accessible resizing.
5. Optional archive: opt-in, bounded retention, actor isolation, ordered queue/deletion processing, purge fencing, restart and failure visibility.
6. Browser and load checks: desktop/mobile layouts, real transport fixture, logging enabled, bounded rows/measurements/heap, existing moderation/calls/giveaway regressions.

Desktop-only integrations (OS-global shortcuts, Streamlink execution, automatic OBS detection) have no direct browser equivalent. Browser popouts and local layout persistence use browser capabilities. Twitch-only privileged data still follows documented API role/scope limits.

## Implemented controls and limits

- **12 monitored channels/account**; arbitrary-channel lookup uses that actor's Helix grant. Watching is distinct from private-user admission and configured collector authority.
- **8 tabs, 6 splits/tab**, each with independent channel drafts, search, scroll anchors and measured rows. Narrow screens display the selected split. Device storage is actor-namespaced and schema/depth/size validated. Popout layouts are temporary.
- Dark/light/Rosé Pine/custom palettes, 10–24 px fonts, line height, badges/timestamps, alternating rows, separators, 0.75–2× emote sizing and reduced-motion-aware animation.
- **40 highlights, 40 ignores, 20 named filters, 30 text commands, 200 favorite emotes**. Rules support literal text, whole words, exact usernames and RE2 regexes; ignores can hide/dim. Saved filter definitions sync, while an applied query belongs to its split. Patterns cap at 250 characters/2,000 compiled instructions; matching DFA caches cap at 64 KiB/rule.
- Search combines up to 20 terms within 500 characters: `from:`, `in:`, `badge:`, `is:highlight/mention/mod/sub`, `has:link/emote`, `regex:`, quoted phrases and `!`/`-` negation. `has:emote` refers to native Twitch fragments. Saved-log searches use literal text and exact usernames, with 50 results/page.
- Keyboard shortcuts are customizable. Defaults: Ctrl+F search, Alt+M highlights, Ctrl+Alt+T new tab, Ctrl+Alt+H/V split, Ctrl+Alt+Left/Right pane focus, Ctrl+Alt+S settings; Alt+1…8 selects tabs. Tab/Shift+Tab cycles completion; Alt+Up/Down recalls sends. Text aliases accept `{args}`, `{1}`…`{9}`, `{user}`, `{channel}` and retain the 500-character send bound.
- One account notifier handles highlights, throttled to one signal/two seconds. Audio requires a browser gesture. Desktop notifications apply while chat delivery is active and the window is unfocused; hidden documents stop browser delivery.

## Archive semantics

Logging defaults **off**, with seven-day retention selected. Retention choices are 1/7/30/90 days or forever. Saved logs are held to a **size limit the owner picks** (256 MB, 1 GB by default, 5 GB, 20 GB, or until 2 GB of the data volume is left), counted as payload + twice the text (column and full-text index) + 256 bytes per row; the oldest messages are trimmed first. There is no message-count cap. (Earlier versions capped content at 100,000 records / 128 MiB per actor.) Logging can cover every channel read or only chosen ones. Capture batches every 250 ms, with a 500-message queue. Queue/storage omissions are visible gaps.

Turning logging off preserves history until retention expiry; it invalidates queued old-policy writes. Manual purge changes a durable generation so queued inserts cannot repopulate deleted history. Disconnecting a grant stops its reader and preserves preferences/logs; startup resumes watched channels only for a currently authorized saved grant. New sessions do not inherit another actor's archive.

Observed message deletes remove matching captured content across actor copies of that channel. Observed user/channel clears remove saved matching history, with body-free replay tombstones for recent known messages. Tombstones cap at 100,000 globally; exhaustion pauses capture through the replay window rather than silently trusting missing fences. A failed redaction keeps archive reads unavailable until conservative channel-history clearing succeeds. This public SDK lane uses receipt order: it cannot recover missed messages/deletions, infer permanent bans from clears, or promise a provider-complete historical archive.

HTTP routes are session-owned: `/api/twitch/chat/workspace`, `/channels`, `/preferences`, `/logs`. Canonical-origin mutation checks and private-file/OBS isolation apply. SSE starts with a verified actor identity frame; a stale browser workspace rejects another actor's stream. Preference revision is independent of OAuth grant revision. Saved settings/logs do not cascade-delete with revocable grants.

## Verification record

- `bun run check`: lint, formatting, strict types and 208 Bun tests passed.
- Production build passed.
- Synthetic Chromium desktop/phone flows passed for chat/moderation/calls/giveaways and the new split/settings/archive workflow.
- The full Rainbet/OBS browser regression suite passed.
- Real Twurple/Bun WebSocket fixture passed add/remove/rejoin while retaining a single socket and unchanged subscriptions.
- Ten-minute logging-enabled load gate passed: 99,260 messages; input p95 **40.57 ms**; post-warmup browser heap growth **2,092,196 bytes** (~2 MiB); **zero observed long tasks**. Report p95 was **3.66 ms baseline → 3.04 ms loaded**. Sampled live rendering stayed at 25–26 rows, at most 1,000 retained/measured messages and under 417 KiB per channel.
- The load fixture injects synthetic events at chat ingestion; it does not establish a memory bound for Twurple's upstream notification-deduplication internals.
- Live Twitch verification remains separate; fixtures use synthetic accounts, tokens and messages.

Primary references: [Chatterino wiki](https://wiki.chatterino.com/), [Twitch chat](https://dev.twitch.tv/docs/chat/), [EventSub WebSockets](https://dev.twitch.tv/docs/eventsub/handling-websocket-events/).
