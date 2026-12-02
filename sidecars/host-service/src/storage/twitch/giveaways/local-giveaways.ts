import type { Database } from "bun:sqlite";
import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { GamePicker } from "@ghost-stream/domain/catalog/game-picker.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchEventTimeSchema } from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import {
  Giveaway,
  giveawayPoolSchema,
  giveawayDrawSchema,
  giveawayDrawSummarySchema,
  giveawayReceiptSchema,
  giveawayDataSchema,
  giveawayLimits,
  giveawayEntrySchema,
  giveawayModerationStateSchema,
} from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import type {
  GiveawayPool,
  GiveawayDraw,
  GiveawayInput,
  GiveawayReceipt,
} from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import type { GiveawayStore } from "@ghost-stream/domain/twitch/giveaways/giveaway-store.ts";
import { createLocalReadCache } from "../../local-read-cache";

const payloadRow = z.object({ payload: z.string() });
const poolRow = payloadRow.extend({ channel_id: twitchUserIdSchema, revision: z.number().int() });
const persistedPoolSchema = giveawayPoolSchema.extend({
  moderation: giveawayModerationStateSchema.optional(),
});
const operationRow = payloadRow.extend({
  actor_id: twitchUserIdSchema,
  request: z.string(),
  announcement: z.string(),
});
const countRow = z.object({ count: z.number().int().nonnegative() });
const conflict = () =>
  LedgerResult.error<never>(
    "giveaway_conflict",
    "This giveaway changed in another view. Refresh it before trying a new action; saved draws are preserved.",
  );
const invalid = (message: string) => LedgerResult.error<never>("invalid_input", message);
function stored<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("giveaway_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
      validation:
        error instanceof z.ZodError
          ? error.issues.map((issue) => ({ code: issue.code, path: issue.path }))
          : [],
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not read or update the giveaway. No partial transaction was committed. Check database availability and retry the same operation.",
    );
  }
}

/** Normalized entrants avoid rewriting a whole pool per message; draws and retry receipts commit atomically. */
export function createLocalGiveaways(sqlite: Database): GiveawayStore {
  const cache = createLocalReadCache<GiveawayPool>(sqlite, 8, 8, () => 1);
  const decode = (row: z.infer<typeof poolRow>): GiveawayPool => {
    const persisted = persistedPoolSchema.parse(JSON.parse(row.payload));
    if (persisted.channelId !== row.channel_id || persisted.revision !== row.revision)
      throw new Error("Giveaway pool columns disagree");
    // Pools saved before the moderation field existed retain all state. A full legacy
    // ban ledger cannot establish complete eligibility, so never default it to tracking.
    const moderation =
      persisted.moderation ??
      (countRow.parse(
        sqlite
          .query("SELECT count(*) AS count FROM giveaway_moderation WHERE channel_id = ?")
          .get(row.channel_id),
      ).count >= giveawayLimits.entrants
        ? "capacity_exceeded"
        : "tracking");
    return { ...persisted, moderation };
  };
  const fresh = (channel: string): GiveawayPool | null => {
    const raw = sqlite.query("SELECT * FROM giveaway_pools WHERE channel_id = ?").get(channel);
    if (raw === null) return null;
    return decode(poolRow.parse(raw));
  };
  const write = (pool: GiveawayPool) => {
    const value = giveawayPoolSchema.parse(pool);
    sqlite
      .query("UPDATE giveaway_pools SET revision = ?, payload = ? WHERE channel_id = ?")
      .run(value.revision, JSON.stringify(value), value.channelId);
  };
  const mutate = <T>(work: () => LedgerResult<T>) =>
    stored(() => {
      const result = sqlite.transaction(work).immediate();
      if (result.ok) cache.clear();
      return result;
    });
  const draw = (channel: string, id: string | null): GiveawayDraw | null => {
    if (!id) return null;
    const raw = sqlite
      .query("SELECT payload FROM giveaway_draws WHERE channel_id = ? AND id = ?")
      .get(channel, id);
    return raw === null
      ? null
      : giveawayDrawSchema.parse(JSON.parse(payloadRow.parse(raw).payload));
  };
  const writeDraw = (value: GiveawayDraw) => {
    const parsed = giveawayDrawSchema.parse(value);
    sqlite
      .query(
        "INSERT INTO giveaway_draws (channel_id, id, pool_id, winner_id, drawn_at, payload, summary) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(channel_id, id) DO UPDATE SET payload = excluded.payload, summary = excluded.summary",
      )
      .run(
        parsed.channelId,
        parsed.id,
        parsed.poolId,
        parsed.winner.userId,
        parsed.drawnAt,
        JSON.stringify(parsed),
        JSON.stringify(giveawayDrawSummarySchema.parse(parsed)),
      );
  };
  const participants = (pool: GiveawayPool) => {
    const poolId = pool.collection.kind === "active" ? pool.collection.poolId : "";
    return sqlite
      .query(`SELECT e.user_id AS userId, e.name, e.entered_at AS enteredAt,
      CASE WHEN m.action = 'ban' THEN 'banned'
        WHEN EXISTS (SELECT 1 FROM giveaway_draws d WHERE d.channel_id = e.channel_id AND d.pool_id = ? AND d.winner_id = e.user_id) THEN 'winner'
        WHEN m.action = 'unban' AND (e.latest_at < m.at OR (e.latest_at = m.at AND e.latest_id <= m.event_id)) THEN 'reentry_required'
        ELSE 'eligible' END AS status
      FROM giveaway_entries e LEFT JOIN giveaway_moderation m ON m.channel_id = e.channel_id AND m.user_id = e.user_id
      WHERE e.channel_id = ? ORDER BY e.user_id LIMIT ?`)
      .all(poolId, pool.channelId, giveawayLimits.entrants)
      .map((row) => {
        const entry = giveawayEntrySchema.parse(row);
        return pool.moderation === "capacity_exceeded" && entry.status === "eligible"
          ? { ...entry, status: "unverified" as const }
          : entry;
      });
  };
  const operation = (
    channel: TwitchUserId,
    actor: TwitchUserId,
    input: GiveawayInput,
  ): LedgerResult<GiveawayReceipt | null> => {
    const raw = sqlite
      .query("SELECT * FROM giveaway_operations WHERE channel_id = ? AND id = ?")
      .get(channel, input.operationId);
    if (raw === null) return LedgerResult.ok(null);
    const row = operationRow.parse(raw);
    if (row.actor_id !== actor || row.request !== JSON.stringify(input)) return conflict();
    return LedgerResult.ok(giveawayReceiptSchema.parse(JSON.parse(row.payload)));
  };
  return {
    ensure(channel) {
      return mutate(() => {
        const old = fresh(channel);
        if (old) return LedgerResult.ok(old);
        const pool: GiveawayPool = {
          channelId: channel,
          revision: 0,
          moderation: "tracking",
          collection: { kind: "stopped" },
          bots: [],
          focus: null,
          coverage: { kind: "complete" },
        };
        sqlite
          .query("INSERT INTO giveaway_pools (channel_id, revision, payload) VALUES (?, ?, ?)")
          .run(channel, 0, JSON.stringify(pool));
        return LedgerResult.ok(pool);
      });
    },
    read(channel) {
      return stored(() => {
        const known = cache.get(channel);
        if (known) return LedgerResult.ok(known);
        const pool = fresh(channel);
        if (pool) cache.set(channel, pool);
        return LedgerResult.ok(pool);
      });
    },
    active: () =>
      stored(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT * FROM giveaway_pools")
            .all()
            .map((row) => decode(poolRow.parse(row)))
            .filter((pool) => pool.collection.kind === "active"),
        ),
      ),
    operation: (channel, actor, input) => stored(() => operation(channel, actor, input)),
    apply(channel, actor, input, at, newPoolId, bots, random) {
      return mutate(() => {
        const previous = operation(channel, actor, input);
        if (!previous.ok) return previous;
        if (previous.value) return LedgerResult.ok(previous.value);
        const pool = fresh(channel);
        if (!pool || JSON.stringify(Giveaway.expected(pool)) !== JSON.stringify(input.expected))
          return conflict();
        const current = draw(channel, pool.focus?.drawId ?? null);
        const command = input.command;
        let next: GiveawayPool = { ...pool, revision: pool.revision + 1 };
        let effect: GiveawayReceipt["effect"];
        let announcement = "";
        if (command.kind === "start") {
          if (pool.collection.kind === "active")
            return invalid("Reset the active keyword before starting another pool.");
          next = {
            ...next,
            collection: {
              kind: "active",
              poolId: newPoolId,
              keyword: command.keyword,
              openedAt: at,
              acceptAfter: at,
            },
            bots: [...bots],
            focus: null,
            coverage: { kind: "complete" },
            moderation: "tracking",
          };
          effect = { kind: "started", poolId: newPoolId };
          announcement = `Giveaway entries are open! Type ${command.keyword} to enter. One entry per viewer; equal odds.`;
        } else {
          if (pool.collection.kind !== "active")
            return invalid("Set a keyword before managing this giveaway.");
          if (command.kind === "reset") {
            if (current?.outcome.kind === "pending")
              writeDraw({ ...current, outcome: { kind: "reset", at } });
            sqlite.query("DELETE FROM giveaway_entries WHERE channel_id = ?").run(channel);
            sqlite.query("DELETE FROM giveaway_moderation WHERE channel_id = ?").run(channel);
            next = {
              ...next,
              collection: { kind: "stopped" },
              focus: null,
              coverage: { kind: "complete" },
              moderation: "tracking",
            };
            effect = { kind: "reset" };
            announcement = `Giveaway keyword ${pool.collection.keyword} has been reset. Entry collection is now closed.`;
          } else if (command.kind === "reconnect") {
            effect = { kind: "reconnected", poolId: pool.collection.poolId };
          } else {
            if (command.kind === "draw" && current?.outcome.kind === "pending")
              return invalid("Wait for this winner to chat, or use Reroll to replace them.");
            if (command.kind === "reroll" && current?.outcome.kind !== "pending")
              return invalid(
                "Only a winner still awaiting a claim can be rerolled. Refresh the giveaway.",
              );
            if (pool.moderation === "capacity_exceeded")
              return invalid(
                "Giveaway ban tracking reached its capacity. Reset the keyword to establish a new pool before drawing; existing history is preserved.",
              );
            const candidates = participants(pool)
              .filter((entry) => entry.status === "eligible")
              .map(({ userId, name, enteredAt }) => ({ userId, name, enteredAt }));
            if (!candidates.length)
              return invalid(
                "No eligible entrants remain. The keyword is still open for new participants.",
              );
            const winner = candidates[GamePicker.randomIndex(candidates.length, random)];
            if (!winner)
              return invalid(
                "A winner could not be selected. Refresh and retry; no draw was saved.",
              );
            const receipt: GiveawayDraw = {
              id: input.operationId,
              channelId: channel,
              poolId: pool.collection.poolId,
              actorId: actor,
              keyword: pool.collection.keyword,
              drawnAt: at,
              candidates,
              candidateCount: candidates.length,
              winner,
              outcome: { kind: "pending" },
              coverage: pool.coverage,
              messages: [],
              lastMessage: null,
            };
            if (command.kind === "reroll" && current)
              writeDraw({
                ...current,
                outcome: { kind: "rerolled", at, replacementId: receipt.id },
              });
            writeDraw(receipt);
            next = { ...next, focus: { drawId: receipt.id, userId: receipt.winner.userId } };
            effect = { kind: "drawn", poolId: receipt.poolId, drawId: receipt.id };
            announcement = `${winner.name} won the giveaway! Send a message in this chat to claim. Entries remain open with ${pool.collection.keyword}.`;
          }
        }
        const receipt: GiveawayReceipt = {
          operationId: input.operationId,
          actorId: actor,
          at,
          effect,
          announcement: { kind: announcement ? "pending" : "none" },
        };
        write(next);
        sqlite
          .query(
            "INSERT INTO giveaway_operations (channel_id, id, actor_id, at, request, payload, announcement) VALUES (?, ?, ?, ?, ?, ?, ?)",
          )
          .run(
            channel,
            input.operationId,
            actor,
            at,
            JSON.stringify(input),
            JSON.stringify(giveawayReceiptSchema.parse(receipt)),
            announcement,
          );
        return LedgerResult.ok(receipt);
      });
    },
    ingest(channel, poolId, event) {
      return mutate(() => {
        const pool = fresh(channel);
        if (
          !pool ||
          pool.collection.kind !== "active" ||
          pool.collection.poolId !== poolId ||
          event.channelId !== channel
        )
          return LedgerResult.ok(undefined);
        if (event.kind === "moderation") {
          const fenceSchema = z.object({
            at: twitchEventTimeSchema,
            event_id: z.string(),
            action: z.enum(["ban", "unban"]),
          });
          const raw = sqlite
            .query(
              "SELECT at, event_id, action FROM giveaway_moderation WHERE channel_id = ? AND user_id = ?",
            )
            .get(channel, event.viewerId);
          const fence = raw === null ? null : fenceSchema.parse(raw);
          if (
            fence &&
            (fence.at > event.order.at ||
              (fence.at === event.order.at && fence.event_id >= event.order.id))
          )
            return LedgerResult.ok(undefined);
          if (
            !fence &&
            countRow.parse(
              sqlite
                .query("SELECT count(*) AS count FROM giveaway_moderation WHERE channel_id = ?")
                .get(channel),
            ).count >= giveawayLimits.entrants
          ) {
            write({
              ...pool,
              moderation: "capacity_exceeded",
              coverage: { kind: "gap", at: event.order.at, reason: "capacity" },
            });
            return LedgerResult.ok(undefined);
          }
          sqlite
            .query(
              "INSERT INTO giveaway_moderation (channel_id, user_id, action, at, event_id) VALUES (?, ?, ?, ?, ?) ON CONFLICT(channel_id, user_id) DO UPDATE SET action = excluded.action, at = excluded.at, event_id = excluded.event_id",
            )
            .run(channel, event.viewerId, event.action, event.order.at, event.order.id);
          const current = draw(channel, pool.focus?.drawId ?? null);
          if (
            event.action === "ban" &&
            current?.winner.userId === event.viewerId &&
            (current.outcome.kind === "pending" ||
              (current.outcome.kind === "claimed" && event.order.at <= current.outcome.at))
          ) {
            writeDraw({ ...current, outcome: { kind: "disqualified", at: event.order.at } });
            write({ ...pool, revision: pool.revision + 1 });
          }
          return LedgerResult.ok(undefined);
        }
        if (
          event.order.at < pool.collection.acceptAfter ||
          event.sourceChannelId !== channel ||
          event.viewerId === channel ||
          pool.bots.some((bot) => bot.userId === event.viewerId)
        )
          return LedgerResult.ok(undefined);
        const current =
          pool.focus?.userId === event.viewerId ? draw(channel, pool.focus.drawId) : null;
        if (
          current &&
          current.winner.userId === event.viewerId &&
          (current.outcome.kind === "pending" || current.outcome.kind === "claimed") &&
          pool.moderation === "tracking" &&
          Date.parse(event.order.at) > Date.parse(current.drawnAt) &&
          (!current.lastMessage ||
            event.order.at > current.lastMessage.at ||
            (event.order.at === current.lastMessage.at && event.order.id > current.lastMessage.id))
        ) {
          const outcome =
            current.outcome.kind === "pending"
              ? { kind: "claimed" as const, at: event.order.at, messageId: event.order.id }
              : current.outcome;
          writeDraw({
            ...current,
            outcome,
            lastMessage: event.order,
            messages: [
              ...current.messages,
              { id: event.order.id, at: event.order.at, text: event.text },
            ].slice(-giveawayLimits.messages),
          });
          if (current.outcome.kind === "pending") write({ ...pool, revision: pool.revision + 1 });
        }
        if (!Giveaway.matches(pool.collection.keyword, event.text))
          return LedgerResult.ok(undefined);
        const prior = sqlite
          .query("SELECT user_id FROM giveaway_entries WHERE channel_id = ? AND user_id = ?")
          .get(channel, event.viewerId);
        if (
          prior === null &&
          countRow.parse(
            sqlite
              .query("SELECT count(*) AS count FROM giveaway_entries WHERE channel_id = ?")
              .get(channel),
          ).count >= giveawayLimits.entrants
        ) {
          write({ ...pool, coverage: { kind: "gap", at: event.order.at, reason: "capacity" } });
          return LedgerResult.ok(undefined);
        }
        sqlite
          .query(`INSERT INTO giveaway_entries (channel_id, user_id, name, entered_at, latest_at, latest_id) VALUES (?, ?, ?, ?, ?, ?)
          ON CONFLICT(channel_id, user_id) DO UPDATE SET name = excluded.name, latest_at = excluded.latest_at, latest_id = excluded.latest_id
          WHERE excluded.latest_at > giveaway_entries.latest_at OR (excluded.latest_at = giveaway_entries.latest_at AND excluded.latest_id > giveaway_entries.latest_id)`)
          .run(channel, event.viewerId, event.name, event.order.at, event.order.at, event.order.id);
        return LedgerResult.ok(undefined);
      });
    },
    snapshot(channel, requestedPage, requestedHistory) {
      return stored(() => {
        const pool = fresh(channel);
        if (!pool) return invalid("Open the giveaway workspace first.");
        const entries = participants(pool);
        const page = Math.min(
          requestedPage,
          Math.max(1, Math.ceil(entries.length / giveawayLimits.page)),
        );
        const total = countRow.parse(
          sqlite
            .query("SELECT count(*) AS count FROM giveaway_draws WHERE channel_id = ?")
            .get(channel),
        ).count;
        const historyPage = Math.min(requestedHistory, Math.max(1, Math.ceil(total / 20)));
        const history = sqlite
          .query(
            "SELECT summary AS payload FROM giveaway_draws WHERE channel_id = ? ORDER BY drawn_at DESC, rowid DESC LIMIT 20 OFFSET ?",
          )
          .all(channel, (historyPage - 1) * 20)
          .map((row) => giveawayDrawSummarySchema.parse(JSON.parse(payloadRow.parse(row).payload)));
        const latest = draw(channel, pool.focus?.drawId ?? null);
        const announcements = sqlite
          .query(
            "SELECT payload FROM giveaway_operations WHERE channel_id = ? ORDER BY rowid DESC LIMIT 10",
          )
          .all(channel)
          .map((row) => giveawayReceiptSchema.parse(JSON.parse(payloadRow.parse(row).payload)));
        return LedgerResult.ok(
          giveawayDataSchema.parse({
            pool,
            entries: entries.slice((page - 1) * giveawayLimits.page, page * giveawayLimits.page),
            page,
            entryTotal: entries.length,
            eligibleCount: entries.filter((entry) => entry.status === "eligible").length,
            latest,
            history,
            historyPage,
            drawTotal: total,
            announcements,
          }),
        );
      });
    },
    gap(channel, reason, at) {
      return mutate(() => {
        const pool = fresh(channel);
        if (pool?.collection.kind === "active")
          write({ ...pool, coverage: { kind: "gap", at, reason } });
        return LedgerResult.ok(undefined);
      });
    },
    openInterval(channel, at) {
      return mutate(() => {
        const pool = fresh(channel);
        if (pool?.collection.kind === "active")
          write({
            ...pool,
            collection: { ...pool.collection, acceptAfter: twitchEventTimeSchema.parse(at) },
          });
        return LedgerResult.ok(undefined);
      });
    },
    claimAnnouncement(channel, operationId) {
      return mutate(() => {
        const raw = sqlite
          .query("SELECT * FROM giveaway_operations WHERE channel_id = ? AND id = ?")
          .get(channel, operationId);
        if (raw === null) return LedgerResult.ok(null);
        const row = operationRow.parse(raw);
        const receipt = giveawayReceiptSchema.parse(JSON.parse(row.payload));
        if (receipt.announcement.kind !== "pending") return LedgerResult.ok(null);
        sqlite
          .query("UPDATE giveaway_operations SET payload = ? WHERE channel_id = ? AND id = ?")
          .run(
            JSON.stringify({ ...receipt, announcement: { kind: "sending" } }),
            channel,
            operationId,
          );
        return LedgerResult.ok(row.announcement);
      });
    },
    finishAnnouncement(channel, operationId, announcement) {
      return mutate(() => {
        const raw = sqlite
          .query("SELECT payload FROM giveaway_operations WHERE channel_id = ? AND id = ?")
          .get(channel, operationId);
        if (raw === null) return invalid("The saved giveaway operation could not be found.");
        const receipt = giveawayReceiptSchema.parse(JSON.parse(payloadRow.parse(raw).payload));
        if (receipt.announcement.kind === "sending")
          sqlite
            .query("UPDATE giveaway_operations SET payload = ? WHERE channel_id = ? AND id = ?")
            .run(
              JSON.stringify(giveawayReceiptSchema.parse({ ...receipt, announcement })),
              channel,
              operationId,
            );
        return LedgerResult.ok(undefined);
      });
    },
    recoverAnnouncements() {
      return mutate(() => {
        const rows = sqlite
          .query(
            "SELECT channel_id, id, payload FROM giveaway_operations WHERE json_extract(payload, '$.announcement.kind') IN ('pending', 'sending')",
          )
          .all();
        for (const raw of rows) {
          const row = payloadRow
            .extend({ channel_id: twitchUserIdSchema, id: z.uuid() })
            .parse(raw);
          const receipt = giveawayReceiptSchema.parse(JSON.parse(row.payload));
          sqlite
            .query("UPDATE giveaway_operations SET payload = ? WHERE channel_id = ? AND id = ?")
            .run(
              JSON.stringify({
                ...receipt,
                announcement: {
                  kind: "unknown",
                  message:
                    "The server restarted before announcement delivery was confirmed. Check Twitch chat; the saved operation was not repeated.",
                },
              }),
              row.channel_id,
              row.id,
            );
        }
        return LedgerResult.ok(undefined);
      });
    },
  };
}
