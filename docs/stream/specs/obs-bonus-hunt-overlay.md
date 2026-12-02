# OBS bonus-hunt overlay

Status: **Application and public HTTPS shell verified. Actual OBS session verification pending.**

Date: 2026-09-20. Overall effort: **XL** (cross-cutting persistence, authorization, browser presentation, and hosting).

## Implementation refinements

The user subsequently requested a dedicated **Widgets** sidebar/mobile page, with appearance editable at any time. This supersedes the earlier Bonus Hunts dialog placement below. `src/client/widgets/widgets.tsx` owns source management, and a clearly labeled fictional preview is available when there is no selected hunt. Sample data is client-only and is never broadcast or stored as a hunt. Widgets defaults to verified `signedInProfileId`; the later source-management permission adds `widgetProfileIds` and an explicit **Widget owner** selector for Ghost, independently of the report's viewed profile.

The implementation also represents potentially large estimated extra-bonus counts as exact decimal text (`estimate-count`) and includes the current entry ID in the bounded game-window DTO. Setup instructions live in `specs/obs-overlay-setup.md`.

The collection refinement adds automatic lineup scrolling while collecting, a locked/highlighted window while bonuses remain unopened, and bold boxed badges beside names. `collect` returns to collection with saved payouts/FX intact and records an unopened `phase.resumeEntryId`; `start` resumes that identity after additions/reordering. Public and private previews share the renderer and refresh live. Scrolling responses include the allowlisted lineup (maximum 500), compressed in transit; the renderer keeps only the visible rows plus one animation buffer in the DOM.

The subsequent results/visibility refinement resumes scrolling after the final recorded payout and for completed or explicitly selected archived hunts. **Finish hunt** retains that board. Workspace/history **Show/Hide widget** actions update the revision-guarded target without changing the link or hunt results. Manual hidden/history selections survive ordinary edits; create/reopen selects its hunt automatically. Game search now autofocuses in a top-anchored dialog with reserved result/footer space.

The user also authorized **Ghost to manage other profiles' bonus hunts and browser sources**. Owners retain the same controls. `LedgerProfile.canManageHunts()` governs hunt reads/mutations, and `LedgerProfile.widgetProfiles()` governs source generation, copying, customization, rotation, and disabling. Credentials stay bound to the selected source owner, including Member A's `local-owner` key. Both hunt operators write the same revision-guarded owner aggregate; committed changes update that owner's source. These decisions supersede the original owner-only management rules.

`bun run overlay:setup <origin>` prepares private `data/hunt-overlay.env` without replacing existing files or printing a key. Ordinary `bun run dev` and `bun run start` automatically load that file's overlay defaults alongside the normal environment. Dev starts the dashboard, API/OBS listeners, and asset watcher together; it checks occupied ports before touching build assets or SQLite. See `specs/obs-overlay-setup.md` for commands and the owner-configured Cloudflare route.

## Summary

Give each signed-in user one persistent, read-only OBS Browser Source URL. It follows their bonus hunt automatically: create, collect games and bet sizes, start opening, save a payout, advance, and finish. Final results scroll until explicitly hidden or replaced by another selected/new hunt. Users customize a screenshot-inspired card and can copy, regenerate, or disable their link from Widgets.

Reuse the existing hunt tracker and `BonusHuntReport.build()`. Add an explicit display projection, durable source settings/credentials, a small polling renderer, and an overlay-only HTTPS surface.

This is the follow-up to `specs/bonus-hunt-tracker.md`. This document supersedes that document's draft overlay decisions, particularly its issue-once URL proposal. The user now explicitly requires copying the same URL again later.

## Confirmed product choices

- OBS source contains bonus-hunt information and hunt statistics.
- Existing manual hunt controls drive the source. Creating a hunt updates the existing URL; saving payouts advances the displayed game and updates statistics.
- One personal HTTPS source works on another computer without an interactive dashboard login in OBS.
- Automatic content updates and explicit URL regeneration are both required.
- Finished results remain visible until a new hunt takes over.
- **Previous win means latest saved result**, including zero payouts and corrections to an older result.
- First layout follows the supplied reference: dark rounded panels, summary figures, game artwork/highlights, and rows with bet sizes and payouts.
- Customization includes colors, panel opacity, text size, visible metrics/sections, and visible row count. Settings persist per user, with a preview before saving.
- Owners can copy their existing URL again later.

## Context / current state

| Existing code                               | Relevant behavior                                                                                                                             |
| ------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/domain/hunts/bonus-hunt.ts`            | Validated JSON aggregate; collecting/opening/completed/archived phases; ordered entries; native stake/result; pinned FX; maximum 500 entries. |
| `src/domain/hunts/bonus-hunt-command.ts`    | Payout saves a result and advances to the next unopened entry, wrapping when needed. Selection/reordering can differ from result chronology.  |
| `src/domain/hunts/bonus-hunt-report.ts`     | Winnings, tracker PnL, required averages, observed averages, forecasts, and highlights.                                                       |
| `src/api/hunts/bonus-hunt-api.ts`           | Owners and Ghost manage active/history hunts; revision checks; Member B's cross-profile access remains finished-history-only.                    |
| `src/storage/hunts/local-bonus-hunts.ts`    | Transactional aggregate persistence. Hunt reads query SQLite directly; no current overlay selector or result-history pointer.                 |
| `src/client/hunts/bonus-hunts.tsx`          | Existing private management entrypoint; explicit `canEdit` capability.                                                                        |
| `src/client/hunts/bonus-hunt-workspace.tsx` | Opening desk and save-and-continue workflow.                                                                                                  |
| `src/client/http/ledger-client.ts`          | Validated dashboard responses; resource invalidation is page-local, not cross-browser synchronization.                                        |
| `src/server/local-server.ts`                | One database composed with authenticated Hono APIs and dashboard static assets.                                                               |
| `src/server/static-assets.ts`               | Dashboard SPA fallback; unsuitable as the public overlay's route policy.                                                                      |
| `specs/cloudflare-tunnel-setup.md`          | Documents hostname-wide Access login, followed by Tunnel → Vite → Bun. Actual remote configuration remains unverified.                        |

The tracker already supplies game artwork. `BonusGameArt` currently lives in the private picker module; extract the small presentation component if sharing it avoids pulling the picker into the overlay bundle.

OBS Browser Source loads an ordinary web URL and supports a transparent page. This workflow needs neither an OBS plugin nor OBS WebSocket control.

## Goals and scope

Deliver a usable owner workflow: **Widgets → Bonus hunt overlay → preview/customize → copy URL → paste into OBS**. Normal hunt actions subsequently update that source without reloading the page or changing its URL.

The first release has one combined source and one saved appearance per existing profile: Ghost, Member A, and Member B. Optional hunt statistics come from the existing report. The source is independent of imported-bet filters, dashboard navigation, and whether a dashboard tab remains open.

Scope excludes a freeform layout editor, multiple source presets, account onboarding, automatic Rainbet capture, chat controls, uploaded branding, and a hosting-platform migration.

## Reference layout and controls

The user subsequently removed the top header from the browser source and preview. Hunt title, phase, and header currency are retained internally for state/lifecycle behavior but are not rendered as a top bar.

```text
┌────────────────────────────────────────────────────────┐
│ Start cost              …     Winnings              …  │
│ Total bonuses           …     Remaining bonuses     …  │
│ Run average             …x    Required average      …x  │
├────────────────────────────────────────────────────────┤
│ Current game / bet size       Previous win / payout / x │
│ Next game                                              │
├────────────────────────────────────────────────────────┤
│ Best win + artwork           Best multiplier + artwork │
├────────────────────────────────────────────────────────┤
│ #   Game                         Bet size       Payout │
│ …   …                            …              …      │
└────────────────────────────────────────────────────────┘
```

Use the reference's hierarchy and density with the project's Rosé Pine palette. The page outside the rounded panel is transparent. The board begins with its configured metrics/sections, with no hunt-name or phase header.

Defaults:

- Six headline metrics shown above, with explicit currency and `x` units.
- Opening focus, previous result, highlights, and game list enabled.
- Four visible game rows; current row highlighted.
- Dark surface, readable light text, subtle accent, tabular numerals, stable artwork dimensions.
- Target OBS viewport: **1200 × 800**, with the source scalable inside OBS. Verify fitted rendering at 600 × 400 as well.
- Colors use validated hex values. Opacity is bounded to 0–1, text scale to 0.8–1.3, row count to 3–12. These are proposed implementation bounds, not externally imposed limits.

The renderer must fit enabled content into its viewport without cutting off monetary values. Long game names may ellipsize. Preview shows the same renderer and source dimensions. Higher row/metric counts trade text size against density; do not silently drop selected sections.

The table follows saved queue order. While collecting and overflowing the viewport, it moves continuously at one row per three seconds, without a dwell between rows. A frame-driven CSS transform handles motion; React only rebinds rows at boundaries, synchronously within that animation frame to avoid a visible jump. A changed lineup length resets to the tail so new bonuses are visible immediately. The DOM contains only `rowCount + 1` rows. Opening stops this animation and highlights the selected entry; its fixed window includes the current entry and, where available, one preceding row plus upcoming rows. Completed shows the final window. Unchanged polls do not reset scrolling. Super, 5-scatter, and custom tags use bold outlined pills beside the game name. Hunt multipliers display to two decimal places.

Both static and scrolling table bodies reserve `rowCount × 56px`, with the same compact fixed row height, two-pixel cell padding, and tighter line spacing. The empty message stays inside that reserved viewport, and the footer keeps its space even at zero bonuses. This prevents growth/rescaling while a hunt fills from zero through the saved visible-row count and into scrolling. Browser coverage compares the board's width, height, and position after each addition and checks row content at maximum text size.

**Widgets** controls remain available when there is no active hunt. Default to the verified signed-in profile; Ghost may explicitly select another source owner from server-provided `widgetProfileIds`. Changing owner discards draft/URL state. Preview edits are local until **Save appearance**; **Reset preview** restores saved settings. Label link actions **Copy link**, **Regenerate link**, and **Disable link**. Regeneration explains that OBS needs the replacement URL.

## Lifecycle and invariants

### Source selection

Persist an internal owner-scoped display target. It follows lifecycle actions automatically; it is not a user-managed broadcast queue.

| Event                                                      | Display target / source behavior                                                                                           |
| ---------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| First settings save or link generation                     | Initialize from the owner's active hunt; otherwise latest completed hunt by completion time; otherwise empty.              |
| Create hunt                                                | New collecting hunt becomes the target in the same transaction. Prior final results disappear on the next successful poll. |
| Add, edit, reorder, start, select, save payout, load rates | Display the committed state of the selected hunt. Unsaved form drafts never broadcast.                                     |
| Finish                                                     | Retain the selected hunt and final board.                                                                                  |
| Hide widget                                                | Set target to null while keeping the source credential valid. Ordinary edits preserve this choice.                         |
| Show widget                                                | Select an owned saved hunt, including completed/archived history, without reopening or editing it.                         |
| Reopen                                                     | Reopened hunt becomes the target. Existing one-active-hunt validation still applies.                                       |
| Archive selected hunt                                      | Clear the target; do not resurface an older completed hunt automatically.                                                  |
| Delete selected hunt                                       | Clear the target atomically with successful deletion.                                                                      |
| Delete other history                                       | Keep the current target.                                                                                                   |
| Change appearance                                          | Same URL receives new settings on the next successful poll.                                                                |
| Regenerate / disable                                       | Invalidate the old credential for subsequent reads; preserve hunt data and appearance.                                     |

Archive/delete clearing and automatic sharing of a reopened hunt are proposed defaults for review. They avoid unexpectedly exposing different historical data. After initialization, source reads follow the saved target rather than repeatedly falling back through history.

### Previous result

Add `lastResultEntryId: string | null` to the canonical hunt aggregate:

- New hunt starts with `null`.
- Every successful payout command sets it to that entry, including zero and corrections.
- Selection, queue reorder, settings changes, and finish preserve it.
- Validate that a non-null pointer identifies an opened entry in the same hunt.
- Persist the pointer, payout, cursor, and revision together in the existing aggregate transaction.
- Older stored aggregates parse a missing pointer as `null`. Do not guess result chronology from queue order or potentially tied timestamps. Their other data remains intact; the next saved payout establishes the pointer.

An explicit pointer is sufficient for the confirmed behavior. Full payout event history is unnecessary.

### Ownership, money, and privacy

- Default management to `LedgerProfile.defaultProfile(actor)`; authorize any selected profile with `LedgerProfile.widgetProfiles(actor)` and resolve its storage key with `LedgerProfile.ownerId()`. Member A retains `local-owner`.
- Cross-profile viewing permission does not grant link management or active-source access. Overlay credentials never become `LedgerActor` values.
- Bet size retains its existing meaning: native stake used for the multiplier. Start cost remains the full recovery target.
- Reuse exact money units, `LedgerDecimal`, and the hunt's pinned FX. Do not fetch new rates during public reads.
- Unopened and opened-zero remain distinct. Missing conversion/forecast data stays unavailable.
- Construct public DTOs explicitly. Exclude profile/actor identity, private notes, wallet/import records, forecast samples, raw FX snapshots, and credential metadata.
- Disabled display sections and deselected metric values are absent from the public projection. The endpoint exposes the configured display, not the full hunt aggregate.

## Metric definitions

Use `BonusHuntReport.build()` as the shared calculation authority; presentation does not duplicate accounting.

| Overlay label             | Existing report / meaning                                                                     |
| ------------------------- | --------------------------------------------------------------------------------------------- |
| Start cost                | `startTargetUnits`, formatted in hunt currency.                                               |
| Winnings                  | `winnings`: sum of converted opened payouts.                                                  |
| Total bonuses / Remaining | Entry count / `remaining`.                                                                    |
| Run average               | `currentAverageX`: arithmetic mean of opened native payout/stake ratios.                      |
| Required average          | `requiredX`: remaining recovery amount / sum of unopened converted stakes. Label carries `x`. |
| Best win                  | `highestWin`: highest converted payout, with that entry's artwork and native bet size.        |
| Best multiplier           | `highestMultiplier`: highest native payout/stake ratio.                                       |
| Previous win              | Entry identified by `lastResultEntryId`; native payout, currency, bet size, and multiplier.   |

Also offer existing opened count, tracker PnL, break-even amount, current average money, required average money, cumulative X, lowest X, projected winnings/PnL, and estimated additional bonuses as optional metrics/sections. Estimated metrics retain an **Estimated** label; only their derived values are public.

Run average is a descriptive bonus average, not gaming RTP. No opened results means observed averages are unavailable. No remaining bonuses means required averages show `—`, including a finished losing hunt; do not retain a misleading required multiplier from an earlier stage. Missing FX has a visible indicator while native results and multipliers remain usable.

## Alternatives and recommendation

| Choice                                              | Recommendation                            | Reason / trade-off                                                                                                                   |
| --------------------------------------------------- | ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Existing tracker versus a separate overlay tracker  | Existing persisted hunts                  | Dashboard and OBS share committed queue/results and financial definitions.                                                           |
| Polling versus SSE/WebSocket                        | Non-overlapping two-second polling        | Small current audience and bounded projection; simpler reconnect/restart behavior. Adds approximately a polling interval of latency. |
| Dashboard path exception versus isolated public app | Overlay-only listener and hostname        | Small public route surface; requires another published route.                                                                        |
| Derived timestamp/order versus last-result pointer  | Persist pointer                           | Correct with skips, reorder, equal timestamps, and payout corrections.                                                               |
| Repeated latest-history lookup versus sticky target | Persist automatic target                  | Finish stays visible; archive/delete cannot unexpectedly reveal older history.                                                       |
| Digest-only versus recoverable link secret          | Encrypted secret plus verification digest | Supports the confirmed copy-anytime requirement. Adds a durable encryption key to configuration.                                     |

## Types, schemas, and module contracts

The following are proposed contracts. Use Zod schemas as the implementation's source of truth and infer TypeScript types; these sketches are not additional handwritten runtime validators. Reuse `Currency`, `MoneyUnits`, `BonusBadge`, `BonusHunt`, and `LedgerResult`.

```ts
type HuntOverlayMetricKey =
  | "start-cost"
  | "winnings"
  | "total"
  | "remaining"
  | "run-average-x"
  | "required-x"
  | "opened"
  | "pnl"
  | "break-even"
  | "current-average"
  | "required-average"
  | "total-x"
  | "lowest-x"
  | "projected-winnings"
  | "projected-pnl"
  | "additional-bonuses";

type HuntOverlaySectionKey = "opening" | "previous-result" | "highlights" | "games";

type HuntOverlaySettings = {
  readonly colors: {
    readonly background: string;
    readonly panel: string;
    readonly text: string;
    readonly muted: string;
    readonly accent: string;
  };
  readonly opacity: number;
  readonly textScale: number;
  readonly rowCount: number;
  readonly metrics: readonly HuntOverlayMetricKey[];
  readonly sections: readonly HuntOverlaySectionKey[];
};

type HuntOverlayExpected =
  { readonly kind: "unconfigured" } | { readonly kind: "configured"; readonly revision: number };

type HuntOverlayCredential = {
  readonly digest: string;
  readonly sealed: {
    readonly version: 1;
    readonly nonce: string;
    readonly ciphertext: string;
  };
};

type HuntOverlayRecord = {
  readonly ownerId: string;
  readonly revision: number;
  readonly targetHuntId: string | null;
  readonly settings: HuntOverlaySettings;
  readonly link:
    | { readonly kind: "disabled" }
    | { readonly kind: "active"; readonly credential: HuntOverlayCredential };
};

type HuntOverlaySnapshot = {
  readonly revision: number;
  readonly settings: HuntOverlaySettings;
  readonly hunt: BonusHunt | null;
};

interface HuntOverlayStore {
  read(ownerId: string): Promise<LedgerResult<HuntOverlayRecord | null>>;
  saveSettings(
    ownerId: string,
    expected: HuntOverlayExpected,
    settings: HuntOverlaySettings,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  replaceLink(
    ownerId: string,
    expected: HuntOverlayExpected,
    credential: HuntOverlayCredential,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  revokeLink(
    ownerId: string,
    expected: HuntOverlayExpected,
  ): Promise<LedgerResult<HuntOverlayRecord>>;
  readAuthorizedSnapshot(digest: string): Promise<LedgerResult<HuntOverlaySnapshot>>;
  preview(
    ownerId: string,
    settings: HuntOverlaySettings,
  ): Promise<LedgerResult<HuntOverlaySnapshot>>;
}

interface HuntOverlayCredentials {
  issue(ownerId: string): Promise<
    LedgerResult<{
      readonly secret: string;
      readonly credential: HuntOverlayCredential;
    }>
  >;
  recover(ownerId: string, credential: HuntOverlayCredential): Promise<LedgerResult<string>>;
  digest(secret: string): Promise<LedgerResult<string>>;
}
```

Schema bounds: unique metric and section arrays, known enums only, all colors `#RRGGBB`, integer row count, finite bounded opacity/scale, nonnegative integer revisions, validated UUID hunt/entry identifiers, and bounded credential encoding lengths. Reject unknown management input fields rather than accepting owner/hunt overrides.

### Public display DTO

```ts
type HuntOverlayMetricValue =
  | { readonly kind: "count"; readonly value: number }
  | { readonly kind: "money"; readonly value: string; readonly currency: Currency }
  | { readonly kind: "multiplier"; readonly value: string }
  | {
      readonly kind: "unavailable";
      readonly reason: "no-results" | "no-remaining" | "missing-rates" | "missing-forecast";
    };

type HuntOverlayEntryDetails = {
  readonly id: string;
  readonly position: number;
  readonly title: string;
  readonly provider: string;
  readonly imageUrl: string | null;
  readonly badge: BonusBadge;
  readonly currency: Currency;
  readonly stake: string;
};

type HuntOverlayOpenedEntry = HuntOverlayEntryDetails & {
  readonly result: {
    readonly kind: "opened";
    readonly payout: string;
    readonly multiplier: string;
  };
};

type HuntOverlayEntry =
  | HuntOverlayOpenedEntry
  | (HuntOverlayEntryDetails & { readonly result: { readonly kind: "unopened" } });

type HuntOverlaySection =
  | {
      readonly kind: "opening";
      readonly focus:
        | { readonly kind: "collecting" }
        | { readonly kind: "archived" }
        | {
            readonly kind: "opening";
            readonly current: HuntOverlayEntry;
            readonly next: HuntOverlayEntry | null;
          }
        | { readonly kind: "completed" };
    }
  | { readonly kind: "previous-result"; readonly entry: HuntOverlayOpenedEntry | null }
  | {
      readonly kind: "highlights";
      readonly bestWin: {
        readonly entry: HuntOverlayOpenedEntry;
        readonly amount: string;
        readonly currency: Currency;
      } | null;
      readonly bestMultiplier: HuntOverlayOpenedEntry | null;
    }
  | {
      readonly kind: "games";
      readonly offset: number;
      readonly total: number;
      readonly rows: readonly HuntOverlayEntry[];
      readonly scroll:
        | { readonly kind: "fixed" }
        | { readonly kind: "collecting"; readonly entries: readonly HuntOverlayEntry[] }
        | { readonly kind: "results"; readonly entries: readonly HuntOverlayEntry[] };
    };

type HuntOverlayState = {
  readonly revision: number;
  readonly settings: HuntOverlaySettings;
  readonly display:
    | { readonly kind: "empty" }
    | {
        readonly kind: "hunt";
        readonly huntId: string;
        readonly huntRevision: number;
        readonly title: string;
        readonly phase: "collecting" | "opening" | "completed" | "archived";
        readonly currency: Currency;
        readonly missingCurrencies: readonly Currency[];
        readonly metrics: readonly {
          readonly key: HuntOverlayMetricKey;
          readonly value: HuntOverlayMetricValue;
        }[];
        readonly sections: readonly HuntOverlaySection[];
      };
};
```

Validate that result/highlight entries are opened, row IDs belong to the projected hunt, enabled sections are unique, and counts/positions remain bounded. Money/multiplier strings use bounded decimal schemas rather than JSON floats. The fixed `rows` window is at most 12 entries; collecting also provides a display-only scrolling lineup capped at 500. The renderer shows only the configured row count plus one clipped animation buffer. Card entries may repeat visible table entries; private aggregate fields never cross this boundary. Hiding the games section omits both the window and scrolling lineup.

`HuntOverlay.project(snapshot): HuntOverlayState` owns projection, section selection, and table-window selection. It calls the existing report and uses explicit property construction. Parsing and DTO schemas live with `HuntOverlay`; SQLite and cryptography remain behind adapters.

## Persistence and transactions

Add one `hunt_overlays` row per configured owner:

- `owner_id` primary key, `revision`, nullable `target_hunt_id`.
- Validated appearance JSON.
- Nullable unique `token_digest` and nullable sealed-credential JSON; a CHECK requires both credential fields to be present or both absent.

The encrypted credential never appears in ordinary management responses. Target lookups always join on both owner and hunt ID. Parse stored settings, sealed metadata, and hunt payload before returning domain values.

Settings and credential changes use compare-and-swap. `unconfigured` means the row must not exist; it is not a wildcard that overwrites an existing configuration. Creation of the row and initial target selection are one transaction. Ordinary GET requests never create rows.

Extend existing hunt persistence transactions to follow a created/reopened active hunt, retain completed targets, and clear archived/deleted targets. Update the overlay revision only when its target changes. A failed hunt revision check must leave its target untouched. Keep this coordination in SQLite adapters sharing the existing connection; do not make separate asynchronous writes from the API after the hunt has committed.

`readAuthorizedSnapshot` checks the currently active digest and reads settings/target/hunt in one database snapshot. Do not cache credential validity. Reads of missing or revoked credentials return the same public authorization failure. A missing target caused by invalid stored references is a storage error, not a successful empty overlay.

Generate the additive table migration through `src/storage/ledger-schema.ts` and `bun run db:generate`. The nullable last-result pointer is a validated aggregate evolution with a missing-field default; no inferred historical backfill. Migration tests use synthetic databases.

## Credentials and copy-anytime behavior

URL shape:

```text
https://<approved-overlay-host>/hunt#<opaque-secret>
```

Use a cryptographically random 32-byte secret encoded as base64url. Public requests send it in `Authorization: Bearer …`; the initial HTML request contains no fragment. Store its SHA-256 verification digest and an AES-256-GCM encrypted copy. Use a fresh 12-byte nonce for each encryption and authenticated context binding the envelope version, overlay purpose, and owner. Use platform cryptography, with randomness/key dependencies injected at the adapter seam.

The separately configured encryption key persists across restarts. **Copy link** decrypts the current token through an authenticated owner/Ghost request, bound to the selected source owner's key, and reconstructs the URL using the configured public origin. Verify the recovered token matches its stored digest. A decryption failure returns a recovery error; it must not silently rotate or erase a working credential.

Regeneration prepares a new token/envelope, then atomically replaces the old credential under the expected revision. Disable clears both stored credential fields. Once committed, subsequent reads using the old token fail. A request already authorized before that commit can complete; previously displayed data cannot be recalled.

Keep credentials out of logs, analytics, error bodies, browser persistent storage, and normal settings/status responses. Link responses use `Cache-Control: no-store`. The owner-requested copy response is the intentional exception that contains the full URL. Encrypted backups need the matching encryption key to recover URLs.

## HTTP APIs and expected failures

All `/api/hunt-overlay` routes belong to the authenticated dashboard app. The verified actor authorizes the selected profile through `LedgerProfile.widgetProfiles()`; a profile selector alone grants no access. Management responses project status/settings/revision, never storage records.

| Route                                     | Parsed input                         | Response / effect                                                                    |
| ----------------------------------------- | ------------------------------------ | ------------------------------------------------------------------------------------ |
| `GET /api/hunt-overlay`                   | None                                 | Configured status/settings/revision or explicit unconfigured defaults; no write.     |
| `PUT /api/hunt-overlay/settings`          | `{ expected, settings }`             | Save appearance; return projected management state.                                  |
| `PUT /api/hunt-overlay/target`            | `{ expected, huntId: UUID or null }` | Select a saved hunt or hide the source; return management state including target ID. |
| `POST /api/hunt-overlay/preview`          | `{ settings }`                       | Read-only projection using draft appearance; return `HuntOverlayState`.              |
| `POST /api/hunt-overlay/link`             | `{ expected }`                       | Generate/regenerate; return `{ url, management }`.                                   |
| `POST /api/hunt-overlay/link/copy`        | None                                 | Recover current link; return `{ url }`; disabled/unconfigured is not-found.          |
| `DELETE /api/hunt-overlay/link`           | `{ expected }`                       | Disable current link; return management state.                                       |
| Overlay origin `GET /hunt`                | None                                 | Public renderer shell only.                                                          |
| Overlay origin `GET /state`               | Strict bearer token                  | `HuntOverlayState`, no-store. No owner/hunt selector.                                |
| Overlay origin `GET /assets/<built-file>` | Allowlisted compiled asset           | Overlay assets only; hashed immutable caching.                                       |

Use existing `LedgerResult` failures and exhaustive status mapping. Add `overlay_conflict` (409), `overlay_link_invalid` (401), and `overlay_key_unavailable` (503) where the existing codes do not express the failure. Keep malformed settings as `invalid_input`, missing managed links as `not_found`, and storage failures as `storage_unavailable`.

Examples:

- Conflict: “Overlay settings changed in another tab. Your draft is still here; reload saved settings before retrying.”
- Public invalid link: “This overlay link is unavailable. Copy the current link from Widgets.” No owner or revocation details.
- Key failure: “The saved overlay link could not be recovered. The existing link and hunt data are preserved. Restore the configured overlay encryption key or generate a replacement link.”

Do not automatically retry mutations after an ambiguous transport failure. Reload status before deciding whether to retry or copy the now-current link.

## Renderer refresh and connection states

- Fetch immediately on load; then schedule the next poll two seconds after the previous request settles. One request at a time, five-second timeout, cancellation on teardown/token change.
- Parse every response. Use `cache: "no-store"`; do not reuse the dashboard's 30-second resource cache.
- Successful responses contain hunt state and appearance together. Use overlay revision plus hunt ID/revision to detect changes; do not depend on hunt revision alone.
- Transient failures retain the last good frame with a visible **Reconnecting** indicator and last successful update time. Back off up to 15 seconds; a successful response restores the normal interval.
- Definitive invalid/revoked-token responses clear game/financial data and stop polling that token. Distinguish these from network/503 failures.
- Initial loading and an empty source show no invented values. In an OBS empty state the panel can be transparent; private preview explains how to create/select a hunt through the existing lifecycle.
- Source reload, scene reactivation, or host restart re-reads canonical state. Catch up immediately on visibility restoration, without creating overlapping requests.
- Expected healthy update latency is approximately two seconds plus request/render time. This is snapshot synchronization, not guaranteed delivery of every intermediate action between polls.

Client connection state is an explicit union: loading, live, stale-with-last-state, or invalid-link. Inject fetch/timing seams for deterministic lifecycle tests. Restrict image URLs to the existing verified HTTPS artwork hosts and use a stable fallback on absence/failure.

## Hosting, build, and runtime seams

```text
Private dashboard
  Cloudflare Access → existing dashboard origin → authenticated management/hunt APIs

OBS Browser Source
  dedicated HTTPS hostname → Cloudflare Tunnel → loopback overlay listener
    /hunt + compiled overlay assets
    /state → overlay credential → display projection

Both application listeners → existing injected SQLite storage instance
```

The public listener has an explicit route allowlist and no dashboard SPA fallback, Vite file-serving surface, local-admin resolver, or protected API mounting. Unrelated routes and write methods reject. HTML/state use no-store; overlay hashed assets can use the existing compression/cache policy. Apply no-referrer and a content policy scoped to the renderer's actual scripts/styles and verified image sources.

Proposed configuration: `HUNT_OVERLAY_PUBLIC_ORIGIN`, `HUNT_OVERLAY_PORT` (default 3001), and `HUNT_OVERLAY_KEY` (32 bytes in a documented encoding). Overlay runtime settings form a disabled/enabled union. Partial configuration fails with field-specific, value-redacted errors. Remote public origins require HTTPS; an explicit loopback origin supports local verification.

Use a separate overlay entry/build output, for example `dist/overlay`, rather than exposing the whole dashboard build tree. Build it alongside the dashboard, compress its assets, and serve only this output on the overlay listener. Extend the dev runner to build/watch these assets while preserving all-child shutdown. Register the second listener in the existing shutdown lifecycle; listener-start failure must clean up already-started listeners.

The origin computer, application, and connector must be running for remote updates. A stable URL does not provide independent hosting uptime.

Before publication, inspect actual DNS records, Tunnel routes, and Access wildcard coverage; obtain the chosen hostname and approval to publish. Route only that hostname to the overlay listener. Validate signed-out access to overlay HTML/assets/state and authenticated access to the dashboard separately. Remove the new published route/listener to withdraw this surface. This design does not establish the current live Cloudflare policy.

## Call stacks and data flow

```text
Save payout / advance
  opening form → existing command request → actor ownership + body parser
  → read parsed hunt + check revision
  → BonusHuntCommand.apply: result + cursor + lastResultEntryId
  → atomic revision-checked aggregate save
  → existing dashboard response
  → next overlay poll reads that committed aggregate

Create / reopen / finish / archive / delete
  existing owner command → parsed domain transition / deletion request
  → hunt storage transaction: guarded write + overlay target transition
  → commit together; conflict changes neither record
  → next overlay poll sees a coherent source target and hunt

Preview / save appearance
  controls → settings schema → local draft
  → authenticated preview request → owner-scoped snapshot + draft settings
  → HuntOverlay.project → DTO schema → shared renderer
  → Save: expected revision + settings → atomic persistence
  → next source poll includes the new appearance

Generate / copy / regenerate link
  manager action → authenticated actor → permitted selected profile → storage owner ID
  → issue encrypted credential / read and recover existing credential
  → guarded replacement transaction when generating
  → configured HTTPS origin + fragment secret → no-store response → clipboard
  → errors preserve current draft/data; ambiguous writes are reconciled, not replayed

Public source read
  URL fragment → strict bearer parser → digest
  → readAuthorizedSnapshot: active credential + owner-scoped target/settings/hunt
  → BonusHuntReport.build → HuntOverlay.project (selected display fields only)
  → schema-validated no-store DTO → schema-validated browser render
  → transient error: stale indicator/retry; invalid link: clear/stop
```

## Files to add / change

Names below are proposed; preserve existing module conventions during implementation.

| Area                                          | Files                                                                                                                                                                                              |
| --------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Projection/settings/DTO                       | Add `src/domain/overlays/hunt-overlay.ts`; colocated tests.                                                                                                                                        |
| Storage capability                            | Add `src/domain/overlays/hunt-overlay-store.ts`, `src/storage/overlays/local-hunt-overlays.ts`; extend `src/domain/ledger/ledger-store.ts` and `src/storage/local-ledger.ts`.                      |
| Credential capability/adapter                 | Add `src/domain/overlays/hunt-overlay-credentials.ts`, `src/adapters/overlays/hunt-overlay-credentials.ts`; real crypto tests with injected keys.                                                  |
| Canonical last result and target coordination | Change `src/domain/hunts/bonus-hunt.ts`, `src/domain/hunts/bonus-hunt-command.ts`, `src/storage/hunts/local-bonus-hunts.ts`; extend existing hunt tests.                                           |
| Schema                                        | Change `src/storage/ledger-schema.ts`; generate SQL/metadata in `migrations/`.                                                                                                                     |
| HTTP                                          | Add `src/api/overlays/hunt-overlay-api.ts`, `src/api/overlays/hunt-overlay-public-api.ts`; compose private routes in `ledger-api.ts`; extend `ledger-result.ts` and exhaustive error mappings.     |
| Owner UI                                      | Add `src/client/widgets/widgets.tsx` and client-only `hunt-overlay-preview.ts`; integrate the independent page with `rainbet-dashboard.tsx`.                                                       |
| Public renderer                               | Add `src/overlay/main.tsx`, `hunt-overlay.tsx`, `hunt-overlay-client.ts`, `hunt-overlay.css`, and an overlay HTML entry. Preview imports the presentation component without its polling bootstrap. |
| Runtime/build                                 | Add `src/server/hunt-overlay-assets.ts` and `vite.overlay.config.ts`; extend server settings/composition, build/compression/dev scripts, formatter file list, and browser-smoke setup.             |
| Setup                                         | Extend `.env.example`, `README.md`, and overlay-specific hosting instructions when implementation establishes exact setup steps.                                                                   |

The profile response provides `signedInProfileId` and `widgetProfileIds` explicitly. Widgets defaults to the signed-in profile and allows Ghost to select another permitted source owner; it does not infer permission from CSV import scope or the currently viewed report profile.

## Ordered delivery and vertical RGR test plan

Use `bun:test`, real Hono requests, in-memory SQLite, actual cryptography with test keys, and the existing isolated browser harness. Work one observable slice at a time: failing behavior → minimal implementation → passing focused check → refactor.

| Slice | Deliverable                                            | Effort / dependency                   | Observable verification                                                                                                                                                                                                    |
| ----- | ------------------------------------------------------ | ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1     | Last-result semantics and public projection            | M / none                              | Skip/reorder/correct/zero preserve correct identities; literal metrics; unavailable FX; no private fields or hidden sections in DTO.                                                                                       |
| 2     | Durable owner settings, targets, and recoverable links | L / 1                                 | Own-only management; Member A legacy owner; restart persistence; same URL copied again; rotation/disable isolation; key failure preserves active link; CAS conflicts preserve target/settings.                                 |
| 3     | Public read app plus stable source lifecycle           | M / 2                                 | Existing URL follows create → add → open → payout → finish → next hunt; archive/delete clear; reads are side-effect-free; credential rechecked every request.                                                              |
| 4     | Reference renderer and owner preview/customization     | L / 3                                 | Separate browser context updates without reload; preview drafts do not broadcast; settings save does; exact-zero previous result, long titles, artwork fallback, bounded rows, transparent background, no clipped amounts. |
| 5     | Polling failures and isolated build/runtime            | M / 4                                 | One in-flight request; timeout/backoff/cancellation; stale retains frame; revoked clears; host restart catches up; public listener rejects private paths/write routes; compressed overlay assets resolve.                  |
| 6     | Approved HTTPS route and OBS validation                | M / 5 + hostname/publication approval | Fresh signed-out browser/OBS loads all source resources; dashboard still requires Access; same link works from another machine and survives source refresh.                                                                |

Independent accounting fixture: start 1000 USD; opened A stake 1 pays 100; opened B stake 2 pays 400; unopened C stake 2. Expect winnings 500, PnL -500, remaining 1, run average 150x, required average 250x, best cash B=400, best multiplier B=200x. Correct A to zero: previous result A=0, winnings 400, run average 100x, required average 300x. Then C pays 600: winnings 1000, PnL 0, remaining 0, required average unavailable, previous result C=600. Finish retains those results; creating another hunt replaces them through the same URL.

Additional targeted cases: simultaneous settings/rotation requests; conflicting hunt deletion must not clear source; hidden active hunts cannot be selected through public query parameters; archived/deleted sources do not reveal older history; initialization uses completion time rather than history's creation-date order; missing legacy last-result field preserves the aggregate; mutations that commit but lose their response are reconciled before retry.

Verification after implementation:

```sh
bun run check
bun run build
CHROMIUM_PATH=/usr/bin/chromium bun run test:browser
bunx --bun oxfmt --check specs/obs-bonus-hunt-overlay.md
```

Browser automation checks built assets with synthetic data. A real OBS check separately confirms the installed CEF version renders transparently, survives scene changes, and reloads the configured URL correctly. Existing listeners must be checked before starting development servers.

Verified on 2026-09-20: `bun run check` passed lint, formatting, typechecking, and **103 tests**; `bun run build` passed both asset builds; the complete browser suite passed on sandboxed Chromium 152. Coverage includes final-payout result scrolling, Show/Hide from workspace and history, saved-hunt replay, automatic new-hunt selection, revision conflicts, and a reusable source URL while hidden. Delayed-response browser checks verify search autofocus and stable dialog/input/list positions on desktop and mobile. Existing coverage includes continuous motion, fixed row capacity, two-decimal multipliers, ownership boundaries, and return-to-collection. Public shell/assets and unauthenticated access rejection were previously checked through Cloudflare. Actual OBS was not exercised; refresh its browser source once to load changed renderer assets.

## Acceptance criteria

1. Each existing user can manage only their own source, copy the same URL after a server restart, and replace/disable it without altering hunt history.
2. An already-open source follows committed hunt changes and appearance saves at the next healthy polling cycle; the dashboard may be closed afterward.
3. Current game, next game, previous saved result, queue order, and headline metrics agree with the canonical tracker through skips, corrections, and zero returns.
4. Final results persist and scroll through finish/restart until manually hidden or another hunt is selected. New hunts automatically restore the source; saved history can be shown without altering its results.
5. Customization persists, draft preview is private, and the default appearance visibly follows the supplied reference.
6. Public responses contain only configured hunt-display data. An overlay credential cannot read or mutate protected ledger APIs.
7. Transient failures visibly mark stale data; invalid credentials clear it. A missing rate/result never becomes a fabricated zero.
8. Remote OBS loads without dashboard login through an approved overlay-only route, while dashboard authentication remains enforced.

## Risks and open decisions

| Item                                                                               | Treatment / owner                                                                                                                                            |
| ---------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Final appearance, archive/delete clearing, and automatic sharing of reopened hunts | Implemented with approved defaults and browser/API coverage.                                                                                                 |
| Public hostname and route                                                          | Owner configured the route; public shell/assets and unauthenticated state rejection have been checked. Actual OBS use remains a user verification step.      |
| Host-machine availability                                                          | Existing Bun/SQLite/Tunnel availability applies; verify acceptable for streaming. User owns hosting decision.                                                |
| Recoverable-token key loss                                                         | Separate persistent key; explicit recovery error; working digest-backed links are not silently replaced. Include key in private operational backup planning. |
| Read/write races                                                                   | Aggregate CAS plus atomic target coordination; source snapshot read checks credential and target together.                                                   |
| Screenshot metric ambiguity                                                        | Use existing tested definitions; label multiplier/money units, estimates, and unavailable values explicitly.                                                 |
| OBS Chromium differences                                                           | Verify actual OBS after browser smoke; use conservative CSS, local font fallback, and no dependency on OBS scripting APIs.                                   |

## Sources checked

- Local files cited above and `specs/bonus-hunt-tracker.md` (implementation status takes precedence over its historical sketches).
- [OBS Browser Source](https://obsproject.com/kb/browser-source): URL, viewport, transparent CSS, reload, and scene-lifecycle settings.
- [Cloudflare Access application paths](https://developers.cloudflare.com/cloudflare-one/access-controls/policies/app-paths/): hostname/path scope and wildcard coverage.
- [Cloudflare Tunnel published applications](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/routing-to-tunnel/): routing a public hostname to a local application.

Context7 lookup was unavailable because its quota was exhausted; official OBS and Cloudflare documentation was retrieved directly. No live Cloudflare account policy was verified for this design.
