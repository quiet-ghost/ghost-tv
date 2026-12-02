import { expect, it } from "bun:test";
import { Database } from "bun:sqlite";
import { createLocalLedger } from "../../local-ledger";
import { giveawayInputSchema } from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import type {
  GiveawayPool,
  GiveawayCommand,
} from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import {
  twitchChannelEventSchema,
  twitchEventTimeSchema,
} from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const channel = twitchUserIdSchema.parse("101");
const at = (seconds: number) =>
  twitchEventTimeSchema.parse(
    new Date(Date.parse("2026-09-28T12:00:00Z") + seconds * 1000).toISOString(),
  );
const unwrap = <T>(result: LedgerResult<T>): T => {
  if (!result.ok) throw new Error(result.error.message);
  return result.value;
};
const input = (pool: GiveawayPool, command: GiveawayCommand) =>
  giveawayInputSchema.parse({
    operationId: crypto.randomUUID(),
    expected: {
      revision: pool.revision,
      poolId: pool.collection.kind === "active" ? pool.collection.poolId : null,
    },
    command,
  });

it("claims only the winner's new original-channel chat after the roll, then allows another prize", () => {
  const db = createLocalLedger(":memory:");
  try {
    const store = db.giveaways;
    unwrap(
      store.apply(
        channel,
        channel,
        input(unwrap(store.ensure(channel)), { kind: "start", keyword: "!join", botLogins: [] }),
        at(0),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const pool = unwrap(store.read(channel));
    if (!pool || pool.collection.kind !== "active") throw new Error("Missing pool");
    unwrap(store.ingest(channel, pool.collection.poolId, message("900", "!join", 1)));
    unwrap(store.ingest(channel, pool.collection.poolId, message("901", "!join", 2)));
    unwrap(
      store.apply(
        channel,
        channel,
        input(pool, { kind: "draw" }),
        at(10),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    unwrap(
      store.ingest(channel, pool.collection.poolId, message("900", "sent before the roll", 9)),
    );
    unwrap(
      store.ingest(channel, pool.collection.poolId, {
        ...message("900", "other channel", 11),
        sourceChannelId: twitchUserIdSchema.parse("999"),
      }),
    );
    expect(unwrap(store.snapshot(channel, 1, 1)).latest?.outcome.kind).toBe("pending");
    const claim = message("900", "I am here", 12);
    unwrap(store.ingest(channel, pool.collection.poolId, claim));
    unwrap(store.ingest(channel, pool.collection.poolId, claim));
    const claimed = unwrap(store.snapshot(channel, 1, 1));
    expect(claimed.latest?.outcome).toEqual({
      kind: "claimed",
      at: at(12),
      messageId: claim.order.id,
    });
    expect(claimed.latest?.messages.map((entry) => entry.text)).toEqual(["I am here"]);
    unwrap(
      store.apply(
        channel,
        channel,
        input(claimed.pool, { kind: "draw" }),
        at(13),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    expect(unwrap(store.snapshot(channel, 1, 1)).latest?.winner.userId).toBe(
      twitchUserIdSchema.parse("901"),
    );
  } finally {
    db.close();
  }
});
const message = (viewerId: string, text: string, seconds: number, id = crypto.randomUUID()) =>
  twitchChannelEventSchema.options[0].parse({
    kind: "message",
    channelId: channel,
    sourceChannelId: channel,
    viewerId,
    name: `Viewer${viewerId}`,
    text,
    order: { at: at(seconds), id },
  });

it("keeps keyword entries live through draws and rerolls, with equal distinct-user odds and durable operation receipts", () => {
  const db = createLocalLedger(":memory:");
  try {
    const store = db.giveaways;
    const initial = unwrap(store.ensure(channel));
    unwrap(
      store.apply(
        channel,
        channel,
        input(initial, { kind: "start", keyword: "!join", botLogins: [] }),
        at(0),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const pool = unwrap(store.read(channel));
    if (!pool || pool.collection.kind !== "active") throw new Error("Missing active pool");
    for (const event of [
      message("900", " !JOIN ", 1),
      message("900", "!join", 2),
      message("901", "!join", 3),
    ])
      unwrap(store.ingest(channel, pool.collection.poolId, event));
    const roll = input(pool, { kind: "draw" });
    const first = unwrap(
      store.apply(channel, channel, roll, at(4), crypto.randomUUID(), [], () => 0),
    );
    expect(first.effect.kind).toBe("drawn");
    unwrap(store.ingest(channel, pool.collection.poolId, message("902", "!join", 5)));
    expect(unwrap(store.snapshot(channel, 1, 1)).entryTotal).toBe(3);
    expect(unwrap(store.snapshot(channel, 1, 1)).latest?.winner.userId).toBe(
      twitchUserIdSchema.parse("900"),
    );
    expect(
      unwrap(store.apply(channel, channel, roll, at(6), crypto.randomUUID(), [], () => 2)),
    ).toEqual(first);
    const current = unwrap(store.read(channel));
    if (!current) throw new Error("Missing pool");
    unwrap(
      store.apply(
        channel,
        channel,
        input(current, { kind: "reroll" }),
        at(7),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const snapshot = unwrap(store.snapshot(channel, 1, 1));
    expect(snapshot.latest?.winner.userId).toBe(twitchUserIdSchema.parse("901"));
    expect(snapshot.drawTotal).toBe(2);
    expect(snapshot.eligibleCount).toBe(1);
    expect(snapshot.pool.collection.kind).toBe("active");
  } finally {
    db.close();
  }
});

it("excludes broadcasters and configured bots and requires a post-unban entry while fencing late bans", () => {
  const db = createLocalLedger(":memory:");
  try {
    const store = db.giveaways;
    unwrap(
      store.apply(
        channel,
        channel,
        input(unwrap(store.ensure(channel)), {
          kind: "start",
          keyword: "!join",
          botLogins: ["fixturebot"],
        }),
        at(0),
        crypto.randomUUID(),
        [{ userId: twitchUserIdSchema.parse("777"), login: "fixturebot" }],
        () => 0,
      ),
    );
    const pool = unwrap(store.read(channel));
    if (!pool || pool.collection.kind !== "active") throw new Error("Missing pool");
    for (const id of ["101", "777", "900"])
      unwrap(store.ingest(channel, pool.collection.poolId, message(id, "!join", 1)));
    expect(unwrap(store.snapshot(channel, 1, 1)).entryTotal).toBe(1);
    const moderate = (action: "ban" | "unban", seconds: number) =>
      unwrap(
        store.ingest(
          channel,
          pool.collection.kind === "active" ? pool.collection.poolId : "",
          twitchChannelEventSchema.parse({
            kind: "moderation",
            channelId: channel,
            viewerId: "900",
            name: "Viewer900",
            action,
            order: { at: at(seconds), id: crypto.randomUUID() },
          }),
        ),
      );
    moderate("ban", 2);
    expect(unwrap(store.snapshot(channel, 1, 1)).eligibleCount).toBe(0);
    moderate("unban", 3);
    expect(unwrap(store.snapshot(channel, 1, 1)).eligibleCount).toBe(0);
    unwrap(store.ingest(channel, pool.collection.poolId, message("900", "!join", 4)));
    moderate("ban", 2);
    expect(unwrap(store.snapshot(channel, 1, 1)).eligibleCount).toBe(1);
    unwrap(
      store.apply(
        channel,
        channel,
        input(pool, { kind: "draw" }),
        at(5),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    moderate("ban", 6);
    unwrap(store.ingest(channel, pool.collection.poolId, message("900", "claim", 7)));
    expect(unwrap(store.snapshot(channel, 1, 1)).latest?.outcome.kind).toBe("disqualified");
  } finally {
    db.close();
  }
});

it("retains history and receipts across reset and new connections while rejecting queued old-pool messages", () => {
  const directory = mkdtempSync(join(tmpdir(), "ledger-giveaway-"));
  const filename = join(directory, "fixture.sqlite");
  const first = createLocalLedger(filename);
  const second = createLocalLedger(filename);
  try {
    const store = first.giveaways;
    unwrap(
      store.apply(
        channel,
        channel,
        input(unwrap(store.ensure(channel)), { kind: "start", keyword: "!join", botLogins: [] }),
        at(0),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const pool = unwrap(store.read(channel));
    if (!pool || pool.collection.kind !== "active") throw new Error("Missing pool");
    const oldPoolId = pool.collection.poolId;
    unwrap(store.ingest(channel, oldPoolId, message("900", "!join", 1)));
    const roll = input(pool, { kind: "draw" });
    const receipt = unwrap(
      store.apply(channel, channel, roll, at(2), crypto.randomUUID(), [], () => 0),
    );
    expect(unwrap(second.giveaways.snapshot(channel, 1, 1)).latest?.winner.userId).toBe(
      twitchUserIdSchema.parse("900"),
    );
    const drawn = unwrap(store.snapshot(channel, 1, 1));
    unwrap(
      second.giveaways.apply(
        channel,
        channel,
        input(drawn.pool, { kind: "reset" }),
        at(3),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    expect(unwrap(store.read(channel))?.collection.kind).toBe("stopped");
    const reset = unwrap(store.snapshot(channel, 1, 1));
    expect(reset.entryTotal).toBe(0);
    expect(reset.history[0]?.outcome.kind).toBe("reset");
    expect(
      unwrap(store.apply(channel, channel, roll, at(4), crypto.randomUUID(), [], () => 1)),
    ).toEqual(receipt);
    unwrap(
      store.apply(
        channel,
        channel,
        input(reset.pool, { kind: "start", keyword: "hello", botLogins: [] }),
        at(5),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const next = unwrap(store.read(channel));
    if (!next || next.collection.kind !== "active") throw new Error("Missing new pool");
    unwrap(store.ingest(channel, oldPoolId, message("901", "hello", 6)));
    unwrap(store.ingest(channel, next.collection.poolId, message("902", "hello", 4)));
    unwrap(store.ingest(channel, next.collection.poolId, message("900", "HELLO", 6)));
    expect(unwrap(store.snapshot(channel, 1, 1)).eligibleCount).toBe(1);
    expect(unwrap(store.snapshot(channel, 1, 1)).drawTotal).toBe(1);
  } finally {
    first.close();
    second.close();
    rmSync(directory, { recursive: true, force: true });
  }
});

it("claims announcement dispatch once and marks interrupted dispatch unconfirmed after recovery", () => {
  const db = createLocalLedger(":memory:");
  try {
    const store = db.giveaways;
    const command = input(unwrap(store.ensure(channel)), {
      kind: "start",
      keyword: "!join",
      botLogins: [],
    });
    unwrap(store.apply(channel, channel, command, at(0), crypto.randomUUID(), [], () => 0));
    expect(unwrap(store.claimAnnouncement(channel, command.operationId))).toContain("Type !join");
    expect(unwrap(store.claimAnnouncement(channel, command.operationId))).toBeNull();
    unwrap(store.recoverAnnouncements());
    expect(unwrap(store.operation(channel, channel, command))?.announcement.kind).toBe("unknown");
    expect(unwrap(store.claimAnnouncement(channel, command.operationId))).toBeNull();
  } finally {
    db.close();
  }
});

it("does not draw from unverified eligibility when the bounded ban ledger is full", () => {
  const db = createLocalLedger(":memory:");
  try {
    const store = db.giveaways;
    unwrap(
      store.apply(
        channel,
        channel,
        input(unwrap(store.ensure(channel)), { kind: "start", keyword: "!join", botLogins: [] }),
        at(0),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const pool = unwrap(store.read(channel));
    if (!pool || pool.collection.kind !== "active") throw new Error("Missing pool");
    unwrap(store.ingest(channel, pool.collection.poolId, message("900", "!join", 1)));
    for (let index = 0; index < 5001; index++) {
      const event = twitchChannelEventSchema.parse({
        kind: "moderation",
        channelId: channel,
        viewerId: String(10000 + index),
        name: "BannedViewer",
        action: "ban",
        order: { at: at(2), id: `ban-${index}` },
      });
      unwrap(store.ingest(channel, pool.collection.poolId, event));
    }
    const snapshot = unwrap(store.snapshot(channel, 1, 1));
    expect(snapshot.eligibleCount).toBe(0);
    expect(snapshot.pool.moderation).toBe("capacity_exceeded");
    expect(
      store.apply(
        channel,
        channel,
        input(snapshot.pool, { kind: "draw" }),
        at(3),
        crypto.randomUUID(),
        [],
        () => 0,
      ).ok,
    ).toBe(false);
  } finally {
    db.close();
  }
});

it("reads pools saved before moderation state was added without losing entries, winners or claim handling", () => {
  const directory = mkdtempSync(join(tmpdir(), "ledger-giveaway-upgrade-"));
  const filename = join(directory, "fixture.sqlite");
  const db = createLocalLedger(filename);
  const legacy = new Database(filename, { strict: true });
  try {
    const store = db.giveaways;
    unwrap(
      store.apply(
        channel,
        channel,
        input(unwrap(store.ensure(channel)), { kind: "start", keyword: "!join", botLogins: [] }),
        at(0),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const active = unwrap(store.read(channel));
    if (!active || active.collection.kind !== "active") throw new Error("Missing active pool");
    unwrap(store.ingest(channel, active.collection.poolId, message("900", "!join", 1)));
    unwrap(store.ingest(channel, active.collection.poolId, message("901", "!join", 2)));
    unwrap(
      store.apply(
        channel,
        channel,
        input(active, { kind: "draw" }),
        at(3),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    legacy
      .query(
        "UPDATE giveaway_pools SET payload = json_remove(payload, '$.moderation') WHERE channel_id = ?",
      )
      .run(channel);

    const loaded = store.ensure(channel);
    expect(loaded.ok).toBe(true);
    expect(unwrap(store.active())).toHaveLength(1);
    expect(unwrap(store.read(channel))?.moderation).toBe("tracking");
    const snapshot = unwrap(store.snapshot(channel, 1, 1));
    expect(snapshot.entryTotal).toBe(2);
    expect(snapshot.eligibleCount).toBe(1);
    expect(snapshot.drawTotal).toBe(1);
    expect(snapshot.latest?.winner.userId).toBe(twitchUserIdSchema.parse("900"));
    unwrap(
      store.ingest(channel, active.collection.poolId, message("900", "Claim after upgrade", 4)),
    );
    expect(unwrap(store.snapshot(channel, 1, 1)).latest?.outcome.kind).toBe("claimed");
  } finally {
    legacy.close();
    db.close();
    rmSync(directory, { recursive: true, force: true });
  }
});

it("keeps legacy pools with a full ban ledger ineligible instead of assuming complete tracking", () => {
  const directory = mkdtempSync(join(tmpdir(), "ledger-giveaway-upgrade-full-"));
  const filename = join(directory, "fixture.sqlite");
  const db = createLocalLedger(filename);
  const legacy = new Database(filename, { strict: true });
  try {
    const store = db.giveaways;
    unwrap(
      store.apply(
        channel,
        channel,
        input(unwrap(store.ensure(channel)), { kind: "start", keyword: "!join", botLogins: [] }),
        at(0),
        crypto.randomUUID(),
        [],
        () => 0,
      ),
    );
    const pool = unwrap(store.read(channel));
    if (!pool || pool.collection.kind !== "active") throw new Error("Missing active pool");
    unwrap(store.ingest(channel, pool.collection.poolId, message("900", "!join", 1)));
    legacy
      .query(`WITH RECURSIVE viewers(id) AS (
      SELECT 10000 UNION ALL SELECT id + 1 FROM viewers WHERE id < 14999
    ) INSERT INTO giveaway_moderation (channel_id, user_id, action, at, event_id)
      SELECT ?, CAST(id AS TEXT), 'ban', ?, 'fixture-ban-' || id FROM viewers`)
      .run(channel, at(2));
    legacy
      .query(
        "UPDATE giveaway_pools SET payload = json_remove(payload, '$.moderation') WHERE channel_id = ?",
      )
      .run(channel);

    const snapshot = unwrap(store.snapshot(channel, 1, 1));
    expect(snapshot.pool.moderation).toBe("capacity_exceeded");
    expect(snapshot.entryTotal).toBe(1);
    expect(snapshot.eligibleCount).toBe(0);
    expect(unwrap(store.active())[0]?.moderation).toBe("capacity_exceeded");
    expect(
      store.apply(
        channel,
        channel,
        input(snapshot.pool, { kind: "draw" }),
        at(3),
        crypto.randomUUID(),
        [],
        () => 0,
      ).ok,
    ).toBe(false);
  } finally {
    legacy.close();
    db.close();
    rmSync(directory, { recursive: true, force: true });
  }
});
