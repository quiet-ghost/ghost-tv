import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  gameCallPoolSchema,
  gameCallReceiptSchema,
  gameCallReceiptSummarySchema,
} from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import type {
  GameCallPool,
  GameCallReceiptSummary,
} from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import type { GameCallStore } from "@ghost-stream/domain/twitch/calls/game-call-store.ts";
import { GameCallRules } from "@ghost-stream/domain/twitch/calls/game-call-rules.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createLocalReadCache } from "../../local-read-cache";

const poolRow = z.object({
  channel_id: z.string(),
  revision: z.number().int(),
  payload: z.string(),
});
const payloadRow = z.object({ payload: z.string() });
const missing = () =>
  LedgerResult.error<never>(
    "not_found",
    "This channel has no game-call pool yet. Open its Game calls panel first.",
  );
function decodePool(row: z.infer<typeof poolRow>): GameCallPool {
  const pool = gameCallPoolSchema.parse(JSON.parse(row.payload));
  if (row.channel_id !== pool.channelId || row.revision !== pool.revision)
    throw new Error("Game-call pool columns disagree");
  return pool;
}
function poolStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("game_call_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not read or update game calls. No partial transaction was committed. Check database availability and retry.",
    );
  }
}

/** Pool transitions and unbiased draws execute under an immediate SQLite transaction, never around network work. */
export function createLocalGameCallPools(sqlite: Database): GameCallStore {
  const cache = createLocalReadCache<GameCallPool>(sqlite, 8, 8, () => 1);
  const histories = createLocalReadCache<readonly GameCallReceiptSummary[]>(sqlite, 8, 8, () => 1);
  const read = (channelId: string) => {
    const cached = cache.get(channelId);
    if (cached) return cached;
    const raw = sqlite.query("SELECT * FROM game_call_pools WHERE channel_id = ?").get(channelId);
    if (raw === null) return null;
    const pool = decodePool(poolRow.parse(raw));
    cache.set(channelId, pool);
    return pool;
  };
  const fresh = (channelId: string) => {
    const raw = sqlite.query("SELECT * FROM game_call_pools WHERE channel_id = ?").get(channelId);
    return raw === null ? null : decodePool(poolRow.parse(raw));
  };
  const write = (pool: GameCallPool) => {
    const parsed = gameCallPoolSchema.parse(pool);
    sqlite
      .query("UPDATE game_call_pools SET revision = ?, payload = ? WHERE channel_id = ?")
      .run(parsed.revision, JSON.stringify(parsed), parsed.channelId);
  };
  const mutate = <T>(work: () => LedgerResult<T>) =>
    poolStorage(() => {
      const result = sqlite.transaction(work).immediate();
      if (result.ok) {
        cache.clear();
        histories.clear();
      }
      return result;
    });
  return {
    ensure(channelId, roundId, at) {
      return poolStorage(() => {
        const existing = read(channelId);
        if (existing) return LedgerResult.ok(existing);
        const pool = gameCallPoolSchema.parse(GameCallRules.create(channelId, roundId, at));
        sqlite
          .query(
            "INSERT OR IGNORE INTO game_call_pools (channel_id, revision, payload) VALUES (?, ?, ?)",
          )
          .run(channelId, pool.revision, JSON.stringify(pool));
        cache.clear();
        const saved = read(channelId);
        return saved ? LedgerResult.ok(saved) : missing();
      });
    },
    read: (channelId) =>
      poolStorage(() => {
        const pool = read(channelId);
        return pool ? LedgerResult.ok(pool) : missing();
      }),
    saved: () =>
      poolStorage(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT * FROM game_call_pools ORDER BY channel_id")
            .all()
            .map((row) => decodePool(poolRow.parse(row))),
        ),
      ),
    ingest: (input, catalog) =>
      mutate(() => {
        const pool = fresh(input.message.channelId);
        if (!pool) return missing();
        const result = GameCallRules.ingest(pool, input, catalog);
        if (result.pool !== pool) write(result.pool);
        return LedgerResult.ok(result.disposition);
      }),
    moderate: (event) =>
      mutate(() => {
        const pool = fresh(event.channelId);
        if (!pool) return missing();
        const updated = GameCallRules.moderate(pool, event);
        if (updated !== pool) write(updated);
        return LedgerResult.ok(undefined);
      }),
    gap: (channelId, reason, at) =>
      mutate(() => {
        const pool = fresh(channelId);
        if (!pool) return missing();
        write(GameCallRules.gap(pool, reason, at));
        return LedgerResult.ok(undefined);
      }),
    openInterval: (channelId, at) =>
      mutate(() => {
        const pool = fresh(channelId);
        if (!pool) return missing();
        if (pool.collection.kind === "listening")
          write({
            ...pool,
            revision: pool.revision + 1,
            generation: pool.generation + 1,
            collection: { kind: "listening", openedAt: at },
          });
        return LedgerResult.ok(undefined);
      }),
    change: (channelId, expected, action, catalog, at, roundId) =>
      mutate(() => {
        const pool = fresh(channelId);
        if (!pool) return missing();
        if (!GameCallRules.matches(pool, expected)) return GameCallRules.conflict();
        const result = GameCallRules.change(pool, action, catalog, at, roundId);
        if (result.ok) write(result.value);
        return result;
      }),
    draw: (channelId, expected, operationId, actorId, catalog, at, random) =>
      mutate(() => {
        const previous = sqlite
          .query("SELECT payload FROM game_call_draws WHERE channel_id = ? AND operation_id = ?")
          .get(channelId, operationId);
        if (previous !== null) {
          const receipt = gameCallReceiptSchema.parse(
            JSON.parse(payloadRow.parse(previous).payload),
          );
          return receipt.actorId === actorId &&
            receipt.roundId === expected.roundId &&
            receipt.expectedRevision === expected.revision
            ? LedgerResult.ok(receipt)
            : GameCallRules.conflict();
        }
        const pool = fresh(channelId);
        if (!pool) return missing();
        if (!GameCallRules.matches(pool, expected)) return GameCallRules.conflict();
        const result = GameCallRules.draw(pool, catalog, actorId, operationId, at, random);
        if (!result.ok) return result;
        const receipt = gameCallReceiptSchema.parse(result.value.receipt);
        const summary = gameCallReceiptSummarySchema.parse({
          ...receipt,
          candidateCount: receipt.candidates.length,
        });
        write(result.value.pool);
        sqlite
          .query(
            "INSERT INTO game_call_draws (channel_id, operation_id, drawn_at, payload, summary_payload) VALUES (?, ?, ?, ?, ?)",
          )
          .run(channelId, operationId, at, JSON.stringify(receipt), JSON.stringify(summary));
        return LedgerResult.ok(receipt);
      }),
    recent: (channelId) =>
      poolStorage(() => {
        const cached = histories.get(channelId);
        if (cached) return LedgerResult.ok(cached);
        const rows = sqlite
          .query(
            "SELECT summary_payload AS payload FROM game_call_draws WHERE channel_id = ? ORDER BY drawn_at DESC, rowid DESC LIMIT 10",
          )
          .all(channelId);
        const summaries = rows.map((row) =>
          gameCallReceiptSummarySchema.parse(JSON.parse(payloadRow.parse(row).payload)),
        );
        histories.set(channelId, summaries);
        return LedgerResult.ok(summaries);
      }),
  };
}
