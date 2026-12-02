import type { Database, SQLQueryBindings } from "bun:sqlite";
import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { chatWorkspaceLimits } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { ChatWorkspaceStore } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { ChatLogSize } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import type { ChatLogStore, ChatLogStatus } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import { ChatLogging } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { ChatLogging as Policy } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { ChatLogTextQuery } from "./chat-log-fts";

const stateRow = z.object({
  generation: z.number().int(),
  messages: z.number().int(),
  bytes: z.number().int(),
  gaps: z.number().int(),
  last_gap_at: z.string().nullable(),
  blocked: z.number().int(),
});
const countRow = z.object({ count: z.number().int().nonnegative() });
const idRow = z.object({ id: z.number().int().positive() });
const oldestRow = z.object({ oldest: z.string().nullable() });
const logRow = z.object({ id: z.number().int().positive(), payload: z.string() });
const actorRow = z.object({ actor_id: twitchUserIdSchema });
/** Stored message texts are bounded by the message schema; a row larger than this is not chat. */
const maxRowBytes = 64 * 1024;
/** How long a free-space reading is used before the volume is measured again. */
const diskEvery = 60_000;
/**
 * Prefixed to filters that do not name the actor, so SQLite can use the indexes that lead with `actor_id` (there are
 * few actors) instead of scanning every saved row.
 */
const anyActor = "actor_id IN (SELECT actor_id FROM twitch_chat_log_state)";

/** Free bytes on the volume holding the database, or null when unknown. */
export type ChatLogDisk = () => number | null;

// Bun rolls transactions back on exceptions; typed failures are restored at this adapter boundary.
class ChatLogRollback extends Error {
  constructor(readonly failure: LedgerFailure) {
    super(failure.message);
  }
}
function saved<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    if (error instanceof ChatLogRollback)
      return LedgerResult.error(error.failure.code, error.failure.message);
    console.error("chat_log_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Saved chat logs are unavailable. Check the server and retry; live chat can continue.",
    );
  }
}

/**
 * Archive bounds, replay tombstones, redaction and counters share SQLite transactions. The full-text index
 * (`twitch_chat_logs_fts`, external content) is written beside every insert and before every delete in the same
 * transaction (`remove`), and the per-actor counters move with them, so no path leaves the index or the sizes stale.
 */
export function createLocalChatLogs(
  sqlite: Database,
  workspace: ChatWorkspaceStore,
  disk: ChatLogDisk = () => null,
): ChatLogStore {
  let free: {
    readonly bytes: number | null;
    /** Every actor's stored bytes when measured; writes since then come out of the room measured. */
    readonly stored: number;
    readonly at: number;
  } | null = null;
  const stored = () =>
    z
      .object({ bytes: z.number().int() })
      .parse(
        sqlite.query("SELECT coalesce(sum(bytes), 0) AS bytes FROM twitch_chat_log_state").get(),
      ).bytes;
  /**
   * Room left for saved logs on the volume: its free bytes plus the pages SQLite freed inside the database file
   * (deleted rows do not shrink the file, but their pages are reused first), less what was saved since. Measured again
   * once a reading is a minute old (by the caller's clock) and after every trim.
   */
  const room = (at: number) => {
    const now = stored();
    if (!free || Math.abs(at - free.at) >= diskEvery) {
      const volume = disk();
      const reusable = z
        .object({ bytes: z.number().int().nonnegative() })
        .parse(
          sqlite
            .query(
              "SELECT (SELECT freelist_count FROM pragma_freelist_count) * (SELECT page_size FROM pragma_page_size) AS bytes",
            )
            .get(),
        ).bytes;
      free = { bytes: volume === null ? null : volume + reusable, stored: now, at };
    }
    return free.bytes === null ? null : free.bytes - Math.max(0, now - free.stored);
  };
  const mutate = <T>(work: () => LedgerResult<T>) =>
    saved(() =>
      sqlite
        .transaction(() => {
          const result = work();
          if (!result.ok) throw new ChatLogRollback(result.error);
          return result;
        })
        .immediate(),
    );
  const counters = (actor: TwitchUserId) => {
    const raw = sqlite.query("SELECT * FROM twitch_chat_log_state WHERE actor_id = ?").get(actor);
    return raw === null ? null : stateRow.parse(raw);
  };
  const policy = (actor: TwitchUserId): LedgerResult<Policy> => {
    const settings = workspace.read(actor);
    if (!settings.ok) return settings;
    if (!settings.value)
      return LedgerResult.error(
        "invalid_input",
        "Open the chat workspace before accessing saved logs.",
      );
    return LedgerResult.ok(settings.value.settings.preferences.logging);
  };
  const status = (actor: TwitchUserId, at: number): LedgerResult<ChatLogStatus> => {
    const current = policy(actor);
    if (!current.ok) return current;
    const state = counters(actor);
    if (state === null)
      return LedgerResult.error(
        "storage_unavailable",
        "Chat logging state is missing. Reload the workspace before changing logging.",
      );
    const oldest = oldestRow.parse(
      sqlite
        .query("SELECT min(received_at) AS oldest FROM twitch_chat_logs WHERE actor_id = ?")
        .get(actor),
    ).oldest;
    const volume = room(at);
    return LedgerResult.ok({
      policy: current.value,
      generation: state.generation,
      messages: state.messages,
      bytes: state.bytes,
      oldestAt: oldest,
      limitBytes: ChatLogSize.limitBytes(current.value.limit, state.bytes, volume),
      freeBytes: volume === null ? null : Math.max(0, volume),
      gaps: state.gaps,
      lastGapAt: state.last_gap_at,
      blocked: state.blocked !== 0,
    });
  };
  /**
   * Deletes the saved rows `where` selects (an internal SQL condition over `twitch_chat_logs`, bound to `params`): their
   * index entries first, then the counters of each actor they belonged to, then the rows.
   */
  const remove = (where: string, params: readonly SQLQueryBindings[]) => {
    sqlite
      .query(
        `INSERT INTO twitch_chat_logs_fts (twitch_chat_logs_fts, rowid, text) SELECT 'delete', id, text FROM twitch_chat_logs WHERE ${where}`,
      )
      .run(...params);
    sqlite
      .query(
        `UPDATE twitch_chat_log_state SET messages = twitch_chat_log_state.messages - gone.count,
          bytes = twitch_chat_log_state.bytes - gone.size
        FROM (SELECT actor_id, count(*) AS count, coalesce(sum(bytes), 0) AS size FROM twitch_chat_logs WHERE ${where} GROUP BY actor_id) AS gone
        WHERE twitch_chat_log_state.actor_id = gone.actor_id`,
      )
      .run(...params);
    sqlite.query(`DELETE FROM twitch_chat_logs WHERE ${where}`).run(...params);
  };
  /** Removes messages older than the retention period, then the oldest until the stored size is within the limit. */
  const trim = (actor: TwitchUserId, at: string): LedgerResult<void> => {
    const current = policy(actor);
    if (!current.ok) return current;
    const cutoff = ChatLogging.cutoff(current.value, at);
    if (cutoff !== null) remove("actor_id = ?1 AND received_at < ?2", [actor, cutoff]);
    const start = counters(actor);
    if (start === null) return LedgerResult.ok(undefined);
    // The target is fixed before trimming (under `disk`, deleting rows frees pages only inside the file), and trimming
    // goes 1% below it so the next messages do not trim again at once.
    const limit = ChatLogSize.limitBytes(current.value.limit, start.bytes, room(Date.parse(at)));
    if (start.bytes <= limit) return LedgerResult.ok(undefined);
    const target = Math.floor(limit * 0.99);
    for (;;) {
      const state = counters(actor);
      if (state === null || state.bytes <= target) break;
      // The oldest rows whose sizes cover the excess, at most a batch at a time.
      const bound = sqlite
        .query(
          `SELECT max(id) AS id FROM (
            SELECT id, bytes, sum(bytes) OVER (ORDER BY id) AS running FROM (
              SELECT id, bytes FROM twitch_chat_logs WHERE actor_id = ? ORDER BY id LIMIT ?
            )
          ) WHERE running - bytes < ?`,
        )
        .get(actor, ChatLogSize.trimBatch, state.bytes - target);
      const parsed = idRow.safeParse(bound);
      if (!parsed.success) break;
      remove("actor_id = ?1 AND id <= ?2", [actor, parsed.data.id]);
    }
    free = null;
    return LedgerResult.ok(undefined);
  };
  return {
    status: (actor) => saved(() => status(actor, Date.now())),
    append(entries, at) {
      return mutate(() => {
        const touched = new Set<TwitchUserId>();
        for (const entry of entries) {
          const current = policy(entry.actor);
          if (!current.ok) return current;
          const state = counters(entry.actor);
          if (state === null)
            return LedgerResult.error(
              "storage_unavailable",
              "Chat logging state is missing. Reload the workspace before changing logging.",
            );
          if (
            current.value.kind !== "on" ||
            state.blocked !== 0 ||
            state.generation !== entry.generation
          )
            continue;
          // Which channels an actor records is the archive's decision (`ChatArchiveChannels`), checked at flush.
          if (
            sqlite
              .query(
                "SELECT 1 FROM twitch_chat_log_deletions WHERE channel_id = ? AND message_id = ? AND expires_at > ?",
              )
              .get(entry.message.channelId, entry.message.id, at)
          )
            continue;
          const message = twitchChatMessageSchema.parse(entry.message);
          const payload = JSON.stringify(message);
          const bytes = ChatLogSize.row(payload, message.text);
          if (bytes > maxRowBytes) continue;
          const inserted = sqlite
            .query(
              "INSERT OR IGNORE INTO twitch_chat_logs (actor_id, channel_id, message_id, user_id, login, received_at, text, payload, bytes) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .run(
              entry.actor,
              message.channelId,
              message.id,
              message.userId,
              message.login,
              message.receivedAt,
              message.text,
              payload,
              bytes,
            );
          if (inserted.changes) {
            sqlite
              .query("INSERT INTO twitch_chat_logs_fts (rowid, text) VALUES (?, ?)")
              .run(inserted.lastInsertRowid, message.text);
            sqlite
              .query(
                "UPDATE twitch_chat_log_state SET messages = messages + 1, bytes = bytes + ? WHERE actor_id = ?",
              )
              .run(bytes, entry.actor);
          }
          touched.add(entry.actor);
        }
        for (const actor of touched) {
          const current = policy(actor);
          const state = counters(actor);
          if (!current.ok) return current;
          if (
            state !== null &&
            state.bytes >
              ChatLogSize.limitBytes(current.value.limit, state.bytes, room(Date.parse(at)))
          ) {
            const result = trim(actor, at);
            if (!result.ok) return result;
          }
        }
        return LedgerResult.ok(undefined);
      });
    },
    redact(event, at) {
      return mutate(() => {
        const recording = sqlite
          .query(
            "SELECT 1 FROM twitch_chat_log_state s JOIN twitch_chat_preferences p ON p.actor_id = s.actor_id WHERE s.messages > 0 OR json_extract(p.payload, '$.logging.kind') = 'on' LIMIT 1",
          )
          .get();
        if (!recording) return LedgerResult.ok(undefined);
        const expiry = new Date(Date.parse(at) + 11 * 60_000).toISOString();
        const cutoff = new Date(Date.parse(at) - 11 * 60_000).toISOString();
        if (event.kind === "delete") {
          sqlite
            .query(
              "INSERT INTO twitch_chat_log_deletions (channel_id, message_id, expires_at) VALUES (?, ?, ?) ON CONFLICT(channel_id, message_id) DO UPDATE SET expires_at = excluded.expires_at",
            )
            .run(event.channelId, event.messageId, expiry);
          remove(`${anyActor} AND channel_id = ?1 AND message_id = ?2`, [
            event.channelId,
            event.messageId,
          ]);
        } else if (event.kind === "clear_user") {
          sqlite
            .query(
              `INSERT OR REPLACE INTO twitch_chat_log_deletions SELECT channel_id, message_id, ? FROM twitch_chat_logs WHERE ${anyActor} AND channel_id = ? AND user_id = ? AND received_at >= ?`,
            )
            .run(expiry, event.channelId, event.userId, cutoff);
          remove(`${anyActor} AND channel_id = ?1 AND user_id = ?2`, [
            event.channelId,
            event.userId,
          ]);
        } else {
          sqlite
            .query(
              `INSERT OR REPLACE INTO twitch_chat_log_deletions SELECT channel_id, message_id, ? FROM twitch_chat_logs WHERE ${anyActor} AND channel_id = ? AND received_at >= ?`,
            )
            .run(expiry, event.channelId, cutoff);
          remove(`${anyActor} AND channel_id = ?1`, [event.channelId]);
        }
        sqlite.query("DELETE FROM twitch_chat_log_deletions WHERE expires_at <= ?").run(at);
        if (
          countRow.parse(
            sqlite.query("SELECT count(*) AS count FROM twitch_chat_log_deletions").get(),
          ).count >= 100000
        ) {
          sqlite
            .query("UPDATE twitch_chat_log_state SET blocked = ?, gaps = gaps + 1, last_gap_at = ?")
            .run(Date.parse(expiry), at);
          sqlite
            .query(
              "DELETE FROM twitch_chat_log_deletions WHERE rowid IN (SELECT rowid FROM twitch_chat_log_deletions ORDER BY expires_at LIMIT max(0, (SELECT count(*) FROM twitch_chat_log_deletions) - 100000))",
            )
            .run();
        }
        return LedgerResult.ok(undefined);
      });
    },
    gap(actor, at) {
      return mutate(() => {
        sqlite
          .query(
            "UPDATE twitch_chat_log_state SET gaps = gaps + 1, last_gap_at = ? WHERE actor_id = ?",
          )
          .run(at, actor);
        return LedgerResult.ok(undefined);
      });
    },
    search(actor, input, at) {
      return saved(() => {
        const current = status(actor, Date.parse(at));
        if (!current.ok) return current;
        const cutoff = ChatLogging.cutoff(current.value.policy, at);
        const text = ChatLogTextQuery.parse(input.query);
        const contains = text.contains.map(() => "AND l.text LIKE ? ESCAPE '\\'").join(" ");
        const filters = `l.actor_id = ? AND (? IS NULL OR l.received_at >= ?) AND (? IS NULL OR l.channel_id = ?)
          AND (? = '' OR l.login = ?) AND (? IS NULL OR l.id < ?) ${contains}`;
        const params: SQLQueryBindings[] = [
          actor,
          cutoff,
          cutoff,
          input.channelId ?? null,
          input.channelId ?? null,
          input.user,
          input.user,
          input.before ?? null,
          input.before ?? null,
          ...text.contains,
        ];
        // Matching words walk the index newest first (rowid order) and stop at the page; without one, the rows do.
        const rows = (
          text.match === null
            ? sqlite
                .query(
                  `SELECT l.id, l.payload FROM twitch_chat_logs l WHERE ${filters} ORDER BY l.id DESC LIMIT 51`,
                )
                .all(...params)
            : sqlite
                .query(
                  `SELECT l.id, l.payload FROM twitch_chat_logs_fts f JOIN twitch_chat_logs l ON l.id = f.rowid
                  WHERE twitch_chat_logs_fts MATCH ? AND (? IS NULL OR f.rowid < ?) AND ${filters}
                  ORDER BY f.rowid DESC LIMIT 51`,
                )
                .all(text.match, input.before ?? null, input.before ?? null, ...params)
        ).map((row) => logRow.parse(row));
        const entries = rows.slice(0, chatWorkspaceLimits.logPage).map((row) => ({
          cursor: row.id,
          message: twitchChatMessageSchema.parse(JSON.parse(row.payload)),
        }));
        return LedgerResult.ok({
          status: current.value,
          entries,
          next: rows.length > chatWorkspaceLimits.logPage ? (entries.at(-1)?.cursor ?? null) : null,
        });
      });
    },
    history(actor, channel, before, limit, at) {
      return saved(() => {
        const current = policy(actor);
        if (!current.ok) return current;
        const cutoff = ChatLogging.cutoff(current.value, at);
        // The message the client shows oldest pins the page by row; otherwise its time does.
        const pinned =
          before.messageId === null
            ? null
            : sqlite
                .query(
                  "SELECT id FROM twitch_chat_logs WHERE actor_id = ? AND channel_id = ? AND message_id = ?",
                )
                .get(actor, channel, before.messageId);
        const below = pinned === null ? null : idRow.parse(pinned).id;
        const until = below === null ? before.at : null;
        const rows = sqlite
          .query(
            `SELECT id, payload FROM twitch_chat_logs WHERE actor_id = ? AND channel_id = ?
            AND (? IS NULL OR received_at >= ?) AND (? IS NULL OR id < ?) AND (? IS NULL OR received_at < ?)
            ORDER BY id DESC LIMIT ?`,
          )
          .all(actor, channel, cutoff, cutoff, below, below, until, until, limit + 1)
          .map((row) => logRow.parse(row));
        return LedgerResult.ok({
          messages: rows
            .slice(0, limit)
            .toReversed()
            .map((row) => twitchChatMessageSchema.parse(JSON.parse(row.payload))),
          more: rows.length > limit,
        });
      });
    },
    clear(actor) {
      return mutate(() => {
        const others = sqlite
          .query("SELECT 1 FROM twitch_chat_logs WHERE actor_id != ? LIMIT 1")
          .get(actor);
        if (others === null) {
          // Nobody else keeps logs: empty the table and its index at once rather than row by row.
          sqlite.query("DELETE FROM twitch_chat_logs").run();
          sqlite
            .query("INSERT INTO twitch_chat_logs_fts (twitch_chat_logs_fts) VALUES ('delete-all')")
            .run();
        } else remove("actor_id = ?1", [actor]);
        sqlite
          .query(
            "UPDATE twitch_chat_log_state SET generation = generation + 1, messages = 0, bytes = 0 WHERE actor_id = ?",
          )
          .run(actor);
        return LedgerResult.ok(undefined);
      });
    },
    clearChannel(actor, channel) {
      return mutate(() => {
        remove("actor_id = ?1 AND channel_id = ?2", [actor, channel]);
        return LedgerResult.ok(undefined);
      });
    },
    prune(at) {
      return mutate(() => {
        for (const row of sqlite.query("SELECT actor_id FROM twitch_chat_log_state").all()) {
          const result = trim(actorRow.parse(row).actor_id, at);
          if (!result.ok) return result;
        }
        sqlite.query("DELETE FROM twitch_chat_log_deletions WHERE expires_at <= ?").run(at);
        if (
          countRow.parse(
            sqlite.query("SELECT count(*) AS count FROM twitch_chat_log_deletions").get(),
          ).count < 100000
        )
          sqlite
            .query("UPDATE twitch_chat_log_state SET blocked = 0 WHERE blocked <= ?")
            .run(Date.parse(at));
        return LedgerResult.ok(undefined);
      });
    },
  };
}
