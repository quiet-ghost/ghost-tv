import { expect, it } from "bun:test";
import { createLocalLedger } from "../../local-ledger";
import { GameCallMatcher } from "@ghost-stream/domain/twitch/calls/game-call-matcher.ts";
import { GameCallRules } from "@ghost-stream/domain/twitch/calls/game-call-rules.ts";
import { twitchEventTimeSchema } from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import type {
  GameCallPool,
  GameCallSubmission,
  GameCallReceipt,
} from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { GameCatalogInventory } from "@ghost-stream/domain/catalog/game-catalog.ts";
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

function value<T>(result: LedgerResult<T>): T {
  if (!result.ok) throw new Error(result.error.message);
  return result.value;
}
const channel = twitchUserIdSchema.parse("101");
const otherChannel = twitchUserIdSchema.parse("202");
const viewer = twitchUserIdSchema.parse("303");
const operator = twitchUserIdSchema.parse("404");
const at = (second: number) =>
  twitchEventTimeSchema.parse(`2026-09-23T10:00:${String(second).padStart(2, "0")}Z`);
const inventory: GameCatalogInventory = {
  items: [
    {
      slug: "fixture-wanted",
      game: {
        key: "wanted",
        source: "catalog",
        title: "Wanted",
        provider: "Fixture",
        imageUrl: null,
      },
    },
    {
      slug: "fixture-other",
      game: {
        key: "other",
        source: "catalog",
        title: "Other",
        provider: "Fixture",
        imageUrl: null,
      },
    },
  ],
  refreshedAt: null,
};
const catalog = GameCallMatcher.index(inventory);
const expected = (pool: GameCallPool) => ({ roundId: pool.roundId, revision: pool.revision });
function call(pool: GameCallPool, text: string, second: number, user = viewer): GameCallSubmission {
  return {
    roundId: pool.roundId,
    generation: pool.generation,
    submitted: text,
    match: GameCallMatcher.match(text, pool, catalog),
    message: {
      kind: "message",
      channelId: pool.channelId,
      sourceChannelId: pool.channelId,
      viewerId: user,
      name: `Viewer ${user}`,
      text: `!${text}`,
      order: { at: at(second), id: `message-${user}-${second}` },
    },
  };
}

it("accepts ambiguous names without guessing a provider, normalizes aliases, and ignores reserved commands", () => {
  const ambiguous = GameCallMatcher.index({
    items: [
      {
        slug: "one-wanted",
        game: { key: "one", source: "catalog", title: "Wanted", provider: "One", imageUrl: null },
      },
      {
        slug: "two-wanted",
        game: { key: "two", source: "catalog", title: "Wanted", provider: "Two", imageUrl: null },
      },
    ],
    refreshedAt: null,
  });
  const pool = GameCallRules.create(channel, crypto.randomUUID(), at(0));
  expect(GameCallMatcher.match("ＷＡＮＴＥＤ", pool, ambiguous)).toMatchObject({
    kind: "matched",
    game: { kind: "custom", key: "custom:wanted" },
  });
  const chosen = ambiguous.bySlug.get("one-wanted");
  if (!chosen) throw new Error("Missing fixture game");
  const aliased = value(GameCallRules.alias(pool, "wanted", chosen));
  expect(GameCallMatcher.match("ＷＡＮＴＥＤ", aliased, ambiguous)).toEqual({
    kind: "matched",
    game: chosen,
  });
  for (const text of [
    "ordinary chat",
    "!!wanted",
    "!discord link",
    "!ｄｉｓｃｏｒｄ",
    "!",
    `!${"x".repeat(121)}`,
    "!\u200b",
  ])
    expect(GameCallMatcher.command(text)).toBeNull();
  expect(GameCallMatcher.custom("\u200b").ok).toBe(false);
});

it("keeps one accepted call, preserves it during review, and rejects late calls and approvals", () => {
  const db = createLocalLedger(":memory:");
  try {
    let pool = value(db.calls.ensure(channel, crypto.randomUUID(), at(0)));
    pool = value(
      db.calls.change(
        channel,
        expected(pool),
        { kind: "start" },
        catalog,
        at(1),
        crypto.randomUUID(),
      ),
    );
    value(db.calls.ingest(call(pool, "Wanted", 2), catalog));
    pool = value(db.calls.read(channel));
    // Existing stored review proposals still honor their ordering fence after automatic calls are enabled.
    value(
      db.calls.ingest(
        { ...call(pool, "mystery", 3), match: { kind: "unmatched", candidates: [] } },
        catalog,
      ),
    );
    pool = value(db.calls.read(channel));
    expect(pool.viewers[0]?.accepted?.game.title).toBe("Wanted");
    expect(pool.viewers[0]?.pending?.submitted).toBe("mystery");
    const pending = pool.viewers[0]?.pending;
    if (!pending) throw new Error("Missing proposal");
    value(db.calls.ingest(call(pool, "Other", 4), catalog));
    expect(value(db.calls.ingest(call(pool, "Wanted", 2), catalog))).toMatchObject({
      kind: "ignored",
      reason: "stale",
    });
    const current = value(db.calls.read(channel));
    const stale = db.calls.change(
      channel,
      expected(current),
      {
        kind: "review",
        viewerId: viewer,
        proposalId: pending.id,
        game: value(GameCallMatcher.custom("Mystery")),
        saveAlias: true,
      },
      catalog,
      at(5),
      crypto.randomUUID(),
    );
    expect(stale.ok).toBe(false);
    expect(value(db.calls.read(channel)).viewers[0]?.accepted?.game.title).toBe("Other");
  } finally {
    db.close();
  }
});

it("fences stop/clear intervals while preserving the listening toggle and saved aliases", () => {
  const db = createLocalLedger(":memory:");
  try {
    let pool = value(db.calls.ensure(channel, crypto.randomUUID(), at(0)));
    pool = value(
      db.calls.change(
        channel,
        expected(pool),
        { kind: "start" },
        catalog,
        at(1),
        crypto.randomUUID(),
      ),
    );
    const old = call(pool, "Wanted", 2);
    value(db.calls.ingest(old, catalog));
    pool = value(db.calls.read(channel));
    const paused = value(
      db.calls.change(
        channel,
        expected(pool),
        { kind: "stop" },
        catalog,
        at(3),
        crypto.randomUUID(),
      ),
    );
    expect(paused.viewers[0]?.accepted?.game.title).toBe("Wanted");
    const resumed = value(
      db.calls.change(
        channel,
        expected(paused),
        { kind: "start" },
        catalog,
        at(4),
        crypto.randomUUID(),
      ),
    );
    expect(value(db.calls.ingest(old, catalog))).toMatchObject({
      kind: "ignored",
      reason: "inactive",
    });
    const cleared = value(
      db.calls.change(
        channel,
        expected(resumed),
        { kind: "clear" },
        catalog,
        at(5),
        crypto.randomUUID(),
      ),
    );
    expect(cleared.collection.kind).toBe("listening");
    expect(cleared.viewers).toEqual([]);
    expect(cleared.roundId).not.toBe(pool.roundId);
    expect(value(db.calls.ingest(call(cleared, "Wanted", 2), catalog))).toMatchObject({
      kind: "ignored",
      reason: "inactive",
    });
  } finally {
    db.close();
  }
});

it("draws among distinct games, saves receipts atomically, excludes winners, and deduplicates retries before conflicts", () => {
  const db = createLocalLedger(":memory:");
  try {
    let pool = value(db.calls.ensure(channel, crypto.randomUUID(), at(0)));
    pool = value(
      db.calls.change(
        channel,
        expected(pool),
        { kind: "start" },
        catalog,
        at(1),
        crypto.randomUUID(),
      ),
    );
    for (let index = 1; index <= 10; index++)
      value(
        db.calls.ingest(
          call(pool, "Wanted", 2, twitchUserIdSchema.parse(String(1000 + index))),
          catalog,
        ),
      );
    value(db.calls.ingest(call(pool, "Other", 3), catalog));
    pool = value(db.calls.read(channel));
    const operationId = crypto.randomUUID();
    const receipt = value(
      db.calls.draw(channel, expected(pool), operationId, operator, catalog, at(4), () => 0),
    );
    expect(receipt.candidates).toHaveLength(2);
    expect(receipt.candidates.map((entry) => entry.supporters).toSorted((a, b) => a - b)).toEqual([
      1, 10,
    ]);
    expect(
      value(db.calls.draw(channel, expected(pool), operationId, operator, catalog, at(5), () => 1)),
    ).toEqual(receipt);
    expect(
      db.calls.draw(channel, expected(pool), crypto.randomUUID(), operator, catalog, at(5), () => 1)
        .ok,
    ).toBe(false);
    expect(
      db.calls.draw(channel, expected(pool), operationId, viewer, catalog, at(5), () => 1).ok,
    ).toBe(false);
    const updated = value(db.calls.read(channel));
    expect(updated.excluded[0]?.key).toBe(receipt.winner.game.key);
    expect(value(db.calls.recent(channel))[0]?.operationId).toBe(operationId);
    const restored = value(
      db.calls.change(
        channel,
        expected(updated),
        { kind: "restore", gameKey: receipt.winner.game.key },
        catalog,
        at(6),
        crypto.randomUUID(),
      ),
    );
    expect(restored.excluded).toEqual([]);
    expect(GameCallRules.candidates(restored)).toHaveLength(2);
    expect(value(db.calls.ensure(otherChannel, crypto.randomUUID(), at(0))).viewers).toEqual([]);
  } finally {
    db.close();
  }
});

it("keeps receipts across Clear and restart and observes another connection's winning revision", () => {
  const directory = mkdtempSync(join(tmpdir(), "game-call-pools-"));
  const filename = join(directory, "ledger.sqlite");
  try {
    const first = createLocalLedger(filename);
    const second = createLocalLedger(filename);
    const operationId = crypto.randomUUID();
    let pool = value(first.calls.ensure(channel, crypto.randomUUID(), at(0)));
    let receipt: GameCallReceipt | null = null;
    try {
      pool = value(
        first.calls.change(
          channel,
          expected(pool),
          { kind: "start" },
          catalog,
          at(1),
          crypto.randomUUID(),
        ),
      );
      value(first.calls.ingest(call(pool, "Wanted", 2), catalog));
      value(first.calls.gap(channel, "connection", at(2)));
      pool = value(first.calls.read(channel));
      receipt = value(
        second.calls.draw(channel, expected(pool), operationId, operator, catalog, at(3), () => 0),
      );
      expect(receipt.coverage).toMatchObject({ kind: "incomplete", reason: "connection" });
      expect(
        first.calls.draw(
          channel,
          expected(pool),
          crypto.randomUUID(),
          operator,
          catalog,
          at(3),
          () => 0,
        ).ok,
      ).toBe(false);
      const latest = value(first.calls.read(channel));
      expect(latest.revision).toBe(receipt.revision);
      value(
        first.calls.change(
          channel,
          expected(latest),
          { kind: "clear" },
          catalog,
          at(4),
          crypto.randomUUID(),
        ),
      );
    } finally {
      first.close();
      second.close();
    }
    const reopened = createLocalLedger(filename);
    try {
      expect(value(reopened.calls.read(channel)).viewers).toEqual([]);
      expect(value(reopened.calls.read(channel)).collection.kind).toBe("listening");
      expect(value(reopened.calls.read(channel)).health.kind).toBe("complete");
      const replay = value(
        reopened.calls.draw(channel, expected(pool), operationId, operator, catalog, at(5), () => {
          throw new Error("Receipt retry must not consume entropy");
        }),
      );
      expect(replay).toEqual(receipt);
      expect(value(reopened.calls.recent(channel))[0]?.winner.game.title).toBe("Wanted");
    } finally {
      reopened.close();
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

it("keeps an excluded catalogue game excluded after its metadata resolves, and restores its old identity safely", () => {
  const db = createLocalLedger(":memory:");
  try {
    const unresolved = GameCallMatcher.index({
      items: [{ slug: "fixture-wanted", game: null }],
      refreshedAt: null,
    });
    let pool = value(db.calls.ensure(channel, crypto.randomUUID(), at(0)));
    pool = value(
      db.calls.change(
        channel,
        expected(pool),
        { kind: "start" },
        unresolved,
        at(1),
        crypto.randomUUID(),
      ),
    );
    const submission = call(pool, "fixture wanted", 2);
    value(
      db.calls.ingest(
        { ...submission, match: GameCallMatcher.match("fixture wanted", pool, unresolved) },
        unresolved,
      ),
    );
    pool = value(db.calls.read(channel));
    const receipt = value(
      db.calls.draw(
        channel,
        expected(pool),
        crypto.randomUUID(),
        operator,
        unresolved,
        at(3),
        () => 0,
      ),
    );
    pool = value(db.calls.read(channel));
    expect(
      db.calls.draw(channel, expected(pool), crypto.randomUUID(), operator, catalog, at(4), () => 0)
        .ok,
    ).toBe(false);
    const restored = value(
      db.calls.change(
        channel,
        expected(pool),
        { kind: "restore", gameKey: receipt.winner.game.key },
        catalog,
        at(5),
        crypto.randomUUID(),
      ),
    );
    expect(restored.excluded).toEqual([]);
    expect(GameCallRules.candidates(restored)[0]?.game.key).toBe("catalog:wanted");
  } finally {
    db.close();
  }
});

it("handles chat arriving before a delayed unban without restoring a pre-ban call", () => {
  for (const submitted of ["Other", "unknown game"]) {
    for (const banFirst of [true, false]) {
      const db = createLocalLedger(":memory:");
      try {
        let pool = value(db.calls.ensure(channel, crypto.randomUUID(), at(0)));
        pool = value(
          db.calls.change(
            channel,
            expected(pool),
            { kind: "start" },
            catalog,
            at(1),
            crypto.randomUUID(),
          ),
        );
        value(db.calls.ingest(call(pool, "Wanted", 2), catalog));
        const ban = {
          kind: "moderation",
          channelId: channel,
          viewerId: viewer,
          name: "Viewer",
          action: "ban",
          order: { at: at(3), id: "ban-event" },
        } as const;
        if (banFirst) value(db.calls.moderate(ban));
        value(db.calls.ingest(call(pool, submitted, 6), catalog));
        if (!banFirst) value(db.calls.moderate(ban));
        expect(GameCallRules.candidates(value(db.calls.read(channel)))).toEqual([]);
        value(
          db.calls.moderate({
            kind: "moderation",
            channelId: channel,
            viewerId: viewer,
            name: "Viewer",
            action: "unban",
            order: { at: at(5), id: "unban-event" },
          }),
        );
        const current = value(db.calls.read(channel)).viewers[0];
        expect(current?.accepted?.game.title).toBe(submitted);
        expect(current?.pending).toBeNull();
      } finally {
        db.close();
      }
    }
  }
});
