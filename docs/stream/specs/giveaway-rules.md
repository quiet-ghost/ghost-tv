# Giveaway rules — first release

Date: 2026-09-28. Status: product rules confirmed through user decisions.

These decisions supersede the close-before-roll and frozen-pool proposals in [streaming dashboard research](streaming-dashboard-research.md#4-giveaways-best-of-both-products). The implementation-ready design follows these rules.

## Management access

- Application access stays limited to the existing private users.
- Within that group, the channel owner and verified moderators of that channel may manage giveaways.
- Ghost and Member B need the actual channel role; their existing game-call authority does not independently authorize giveaway management.
- Giveaway management includes setting/resetting the keyword, rolling, and rerolling.

## Keyword and entries

- The first release uses keyword entry.
- Operators choose the keyword per pool; the default is `!join`.
- Match the complete message, ignoring capitalization and surrounding whitespace.
- Each distinct Twitch user receives one entry. Repeating the keyword adds no entries or odds.
- The keyword stays active through rolls, winner claims, and subsequent prizes until an owner/mod explicitly resets it.
- People who enter after a roll can participate in later rolls from that pool.
- Each roll records the eligible participants at that moment. This draw snapshot does not freeze ongoing entry collection.

## Eligibility and odds

- Open entry: no follower or subscriber requirement.
- Exclude the broadcaster, permanently banned viewers, and explicitly configured bot accounts.
- Moderators may participate.
- A timeout alone does not disqualify a participant.
- Every eligible participant has equal odds. Subscriber/VIP/regular bonuses and tickets belong to later work.
- Everyone previously selected as a winner stays excluded until reset, including claimed and rerolled/unclaimed winners. Repeating the keyword does not restore their eligibility.

## Winners, claims, and timer

- One pending winner at a time.
- After a roll, focus the winner's chat and start an elapsed-time counter.
- The winner's first new chat message after that roll automatically claims the prize. A delayed message sent before the roll does not count.
- Use the immutable Twitch user ID to identify the winner.
- The elapsed counter stops when the winner claims or is replaced by a reroll.
- There is no automatic expiry or automatic reroll.
- An owner/mod may manually reroll an unclaimed winner. The replaced winner remains in history and is excluded from future rolls in that pool.
- Once a winner claims, the next Roll can award another prize from the same continuously growing pool.

## Reset keyword

Reset is an explicit owner/mod action:

1. Stop keyword collection and disable the keyword.
2. Clear the current entries and accumulated winner exclusions.
3. Preserve historical draws and their results.

Setting a keyword after reset starts a fresh pool. Earlier winners may enter again. Historical results remain associated with their original pool; queued events or commands from that pool must not affect the new one.

## Announcements

- Announce through the broadcaster's connected Twitch account.
- Announce keyword activation, reset/end of collection, and each selected winner, including rerolls.
- No per-entry announcements.
- Record which owner/mod initiated the operation separately from the broadcaster account sending the announcement.
- A failed or uncertain announcement does not undo a saved draw or select another winner.

## Resulting workflow

```text
Set keyword → collect entries continuously
                   │
                   └─ Roll → show winner + elapsed timer
                                ├─ winner's next new chat → claimed
                                │                            └─ Roll next prize
                                └─ manual reroll → next eligible winner

Owner/mod resets keyword → stop + clear entries/exclusions → retain history
```

## Implementation constraints carried forward from research

- Giveaways select people, independently of the game-call model that selects games.
- Route giveaway keywords before generic game-call matching so an entry cannot replace a viewer's game call.
- Collect server-side, independently of browser visibility or open tabs.
- Coordinate with existing Twitch readers to stay within EventSub connection limits.
- Persist pool state, entrant identity, exclusions, draw snapshots, and receipts. A repeated draw request returns its saved result.
- Validate current operator authority at the server boundary, including moderator-role loss.
- Preserve event identity/order and show collection gaps rather than claiming complete capture across a disconnected interval.
- Keep any reveal animation downstream of the persisted selection.

## Acceptance examples

- `!JOIN` enters once when the keyword is `!join`; `please !join` does not enter.
- A second keyword message from the same viewer does not increase their odds.
- A viewer entering while another winner awaits a claim is eligible for a subsequent roll.
- A winner's new chat message claims their prize; replayed or pre-roll messages do not.
- After a claim, another prize can be drawn without resetting the keyword or clearing entries.
- A rerolled winner cannot win again until the pool is reset, even if they submit the keyword again.
- A moderator can manage and enter; the broadcaster can manage but cannot enter.
- A private user without broadcaster/moderator status cannot manage another channel's giveaways, even if they have game-call privileges.
- Reset disables entry collection, clears current eligibility/exclusions, and retains history. Starting again does not admit queued work from the previous pool.

## Implementation choices

- One active keyword pool per configured channel. Bot exclusions are chosen when starting the pool, resolved from usernames to immutable Twitch IDs, and retained as defaults after reset.
- Normalized SQLite tables store current entrants and permanent-ban ordering fences; draw snapshots and operation/announcement receipts persist independently of reset. Operator revisions do not advance for ordinary entry traffic.
- Bounds are 5,000 entrant records, 5,000 moderation records, 50 bots, 500 queued events and 20 retained winner messages. UI pages contain 50 entries or 20 historical draws. A full moderation ledger makes eligibility/claims unavailable until reset rather than ignoring a potentially disqualifying ban.
- A pending winner becomes disqualified on an observed permanent ban. An unban alone does not restore an older entry: a keyword message sent after the unban is required. Ordered late events retain this distinction.
- Each command carries an actor-bound operation ID and expected control revision. Receipt lookup precedes revision checks. The browser retains uncertain requests in session storage for explicit recovery after reload.
- Announcements are claimed for dispatch in a transaction before contacting Twitch. Interrupted delivery becomes unconfirmed on restart and is not automatically retried. Runtime shutdown waits for in-flight giveaway commands before SQLite closes.
- Original-channel event metadata and nanosecond order are preserved. A claim must be in a strictly later millisecond than the roll, conservatively rejecting events whose order within the roll's millisecond is ambiguous.
- Shared owner EventSub readers support calls and giveaways independently. Active giveaway keywords are reserved before game-call intake and checked again before queued call writes. Restart/reconnect intervals fence old queued messages and retain visible coverage gaps.
- Private GET `/api/twitch/giveaways` discovers configured channels with actual role checks. GET `/:channelId` returns paginated state; POST `/:channelId/commands` accepts validated start/reset/draw/reroll/reconnect commands. Every channel read and command verifies the actor's actual role. Browser polling stops while hidden; server collection continues.

Verification uses synthetic grants, events, SQLite and browsers. Live channel permissions, message delivery and Shared Chat behavior still require verification with configured Twitch accounts.
