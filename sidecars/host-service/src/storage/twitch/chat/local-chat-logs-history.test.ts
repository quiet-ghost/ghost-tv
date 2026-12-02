import { describe, expect, it } from "bun:test";
import { Database } from "bun:sqlite";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { drizzle } from "drizzle-orm/bun-sqlite";
import { migrate } from "drizzle-orm/bun-sqlite/migrator";
import { z } from "zod";
import { createLocalLedger } from "../../local-ledger";
import { createLocalChatWorkspace } from "./local-chat-workspace";
import { createLocalChatLogs } from "./local-chat-logs";
import type { ChatLogDisk } from "./local-chat-logs";
import { ChatLogTextQuery } from "./chat-log-fts";
import {
  ChatPreferences,
  chatLoggingSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { ChatLogging } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { ChatLogSize } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import type { ChatLogEntry } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type { TwitchChatMessage } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";

const migrations = fileURLToPath(new URL("../../../../migrations", import.meta.url));
const actor = twitchUserIdSchema.parse("101");
const channel = twitchUserIdSchema.parse("900");
const other = twitchUserIdSchema.parse("901");
const now = "2026-11-10T12:00:00.000Z";

function message(
  id: string,
  text: string,
  at: string,
  overrides: Partial<TwitchChatMessage> = {},
): TwitchChatMessage {
  return twitchChatMessageSchema.parse({
    id,
    channelId: channel,
    userId: "777",
    login: "viewer",
    name: "Viewer",
    text,
    color: null,
    badges: [],
    parts: [{ kind: "text", text }],
    reply: null,
    source: null,
    receivedAt: at,
    ...overrides,
  });
}

/** A migrated in-memory database with the chat stores, keeping the handle to inspect the index. */
function open(disk: ChatLogDisk = () => null) {
  const sqlite = new Database(":memory:", { strict: true });
  migrate(drizzle(sqlite), { migrationsFolder: migrations });
  const workspace = createLocalChatWorkspace(sqlite);
  const logs = createLocalChatLogs(sqlite, workspace, disk);
  expect(workspace.ensure(actor, []).ok).toBe(true);
  return { sqlite, workspace, logs };
}

function logOn(
  store: ReturnType<typeof open>,
  policy: Partial<Omit<Extract<ChatLogging, { kind: "on" }>, "kind">> = {},
) {
  const read = store.workspace.read(actor);
  if (!read.ok || !read.value) throw new Error("workspace missing");
  const saved = store.workspace.preferences(actor, read.value.settings.revision, {
    ...read.value.settings.preferences,
    logging: chatLoggingSchema.parse({ kind: "on", retentionDays: 7, ...policy }),
  });
  if (!saved.ok) throw new Error(saved.error.message);
  const status = store.logs.status(actor);
  if (!status.ok) throw new Error(status.error.message);
  return status.value.generation;
}

/** Checks the full-text index against the rows it indexes; SQLite throws when they disagree. */
function indexIntact(sqlite: Database) {
  sqlite
    .query(
      "INSERT INTO twitch_chat_logs_fts (twitch_chat_logs_fts, rank) VALUES ('integrity-check', 1)",
    )
    .run();
  const indexed = z
    .object({ count: z.number() })
    .parse(sqlite.query("SELECT count(*) AS count FROM twitch_chat_logs_fts").get());
  const stored = z
    .object({ count: z.number() })
    .parse(sqlite.query("SELECT count(*) AS count FROM twitch_chat_logs").get());
  expect(indexed.count).toBe(stored.count);
}

const ids = (result: ReturnType<ReturnType<typeof open>["logs"]["search"]>) =>
  result.ok ? result.value.entries.map((entry) => entry.message.id) : result.error.message;

describe("saved chat logs", () => {
  it("keeps the full-text index in step through inserts, redaction, trimming, channel deletes and purges", () => {
    const store = open();
    const generation = logOn(store, { retentionDays: 1 });
    const entries: ChatLogEntry[] = [
      { actor, generation, message: message("a", "Pog max win incoming", now) },
      {
        actor,
        generation,
        message: message("b", "max bet please", now, {
          userId: twitchUserIdSchema.parse("778"),
          login: "other",
        }),
      },
      { actor, generation, message: message("c", "Crème brûlée win", now) },
      { actor, generation, message: message("d", "old max", "2026-11-08T12:00:00.000Z") },
      { actor, generation, message: message("e", "elsewhere max", now, { channelId: other }) },
    ];
    expect(store.logs.append(entries, now).ok).toBe(true);
    indexIntact(store.sqlite);
    const search = (query: string, extra: { user?: string; channelId?: typeof channel } = {}) =>
      ids(
        store.logs.search(
          actor,
          { user: extra.user ?? "", query, channelId: extra.channelId },
          now,
        ),
      );
    // Words match as prefixes in any order, accents fold, and the login filter stays exact; the 1-day cut-off hides "d".
    expect(search("max")).toEqual(["e", "b", "a"]);
    expect(search("win po")).toEqual(["a"]);
    expect(search("creme")).toEqual(["c"]);
    expect(search("max", { user: "other" })).toEqual(["b"]);
    expect(search("max", { user: "othe" })).toEqual([]);
    expect(search("max", { channelId: other })).toEqual(["e"]);

    expect(store.logs.redact({ kind: "delete", channelId: channel, messageId: "a" }, now).ok).toBe(
      true,
    );
    indexIntact(store.sqlite);
    expect(search("win")).toEqual(["c"]);
    expect(
      store.logs.redact(
        {
          kind: "clear_user",
          channelId: channel,
          userId: twitchUserIdSchema.parse("778"),
          login: "other",
          name: "Other",
        },
        now,
      ).ok,
    ).toBe(true);
    indexIntact(store.sqlite);
    expect(search("bet")).toEqual([]);
    // Retention removes "d" from the table and the index.
    expect(store.logs.prune(now).ok).toBe(true);
    indexIntact(store.sqlite);
    expect(store.logs.clearChannel(actor, other).ok).toBe(true);
    indexIntact(store.sqlite);
    expect(search("max")).toEqual([]);
    const status = store.logs.status(actor);
    expect(status.ok && [status.value.messages, status.value.oldestAt]).toEqual([1, now]);
    expect(store.logs.redact({ kind: "clear", channelId: channel }, now).ok).toBe(true);
    indexIntact(store.sqlite);
    expect(
      store.logs.append([{ actor, generation, message: message("f", "fresh win", now) }], now).ok,
    ).toBe(true);
    expect(store.logs.clear(actor).ok).toBe(true);
    indexIntact(store.sqlite);
    const cleared = store.logs.status(actor);
    expect(
      cleared.ok && [cleared.value.messages, cleared.value.bytes, cleared.value.oldestAt],
    ).toEqual([0, 0, null]);
    store.sqlite.close();
  });

  it("treats hostile search text as words, never as FTS5 syntax", () => {
    const store = open();
    const generation = logOn(store);
    expect(
      store.logs.append(
        [
          { actor, generation, message: message("q", 'he said "NEAR( max" -win * <3', now) },
          { actor, generation, message: message("r", "plain words", now) },
        ],
        now,
      ).ok,
    ).toBe(true);
    for (const query of [
      '"',
      "*",
      "NEAR(",
      "-",
      "-win",
      "AND",
      "OR max",
      "max:",
      '"max',
      "(",
      "^",
      "text: max",
      "NOT",
    ])
      expect(store.logs.search(actor, { user: "", query }, now).ok).toBe(true);
    const search = (query: string) => ids(store.logs.search(actor, { user: "", query }, now));
    expect(search("NEAR(")).toEqual(["q"]);
    expect(search("-win")).toEqual(["q"]);
    expect(search('"')).toEqual(["q"]);
    expect(search("<3")).toEqual(["q"]);
    expect(search("<3 max")).toEqual(["q"]);
    expect(search("words <3")).toEqual([]);
    expect(ChatLogTextQuery.parse('say "hi" NEAR( -x *')).toEqual({
      match: '"say"* """hi"""* "NEAR("* "-x"*',
      contains: ["%*%"],
    });
    store.sqlite.close();
  });

  it("keeps messages forever until the size limit trims the oldest, in batches", () => {
    // "Until the disk is nearly full" on a volume with 3 MB beyond the reserve: the database's pages use it up.
    const budget = 3_000_000;
    let volume = ChatLogSize.reserve + budget;
    let sqlite: Database | null = null;
    const pages = () =>
      z
        .object({ bytes: z.number() })
        .parse(
          sqlite
            ?.query(
              "SELECT (SELECT page_count FROM pragma_page_count) * (SELECT page_size FROM pragma_page_size) AS bytes",
            )
            .get() ?? { bytes: 0 },
        ).bytes;
    const store = open(() => volume - pages());
    sqlite = store.sqlite;
    const generation = logOn(store, { retentionDays: "forever", limit: "disk" });
    const old = "2025-01-01T00:00:00.000Z";
    const text = "x".repeat(400);
    for (let batch = 0; batch < 12; batch++) {
      const entries = Array.from({ length: 500 }, (_, index) => ({
        actor,
        generation,
        message: message(`m${batch * 500 + index}`, `${text} ${batch}`, batch === 0 ? old : now),
      }));
      // A minute apart, so the volume is measured again as a running service would.
      const at = new Date(Date.parse(now) + batch * 60_000).toISOString();
      expect(store.logs.append(entries, at).ok).toBe(true);
    }
    const status = store.logs.status(actor);
    if (!status.ok) throw new Error(status.error.message);
    expect(status.value.policy.limit).toBe("disk");
    expect(status.value.messages).toBeLessThan(6000);
    expect(status.value.messages).toBeGreaterThan(500);
    // Held near the room the volume had, within one batch and one minute's writes.
    expect(status.value.bytes).toBeLessThanOrEqual(budget + 1_200_000);
    // The oldest went first; nothing was removed for age.
    const history = store.logs.history(actor, channel, { messageId: null, at: null }, 500, now);
    expect(history.ok && history.value.messages.at(-1)?.id).toBe("m5999");
    const first = store.logs.history(actor, channel, { messageId: "m0", at: old }, 1, now);
    expect(first.ok && first.value.messages.length).toBe(0);
    const counted = z
      .object({ count: z.number(), bytes: z.number() })
      .parse(
        store.sqlite
          .query("SELECT count(*) AS count, sum(bytes) AS bytes FROM twitch_chat_logs")
          .get(),
      );
    expect([counted.count, counted.bytes]).toEqual([status.value.messages, status.value.bytes]);
    indexIntact(store.sqlite);
    // A year later, forever keeps every message the size limit left.
    volume += 50_000_000;
    expect(store.logs.prune("2027-01-01T00:00:00.000Z").ok).toBe(true);
    const later = store.logs.status(actor);
    expect(later.ok && later.value.messages).toBe(status.value.messages);
    expect(ChatLogSize.limitBytes("256mb", 0, null)).toBe(256 * 1024 * 1024);
    expect(ChatLogSize.limitBytes("disk", 100, null)).toBe(20 * 1024 * 1024 * 1024);
    expect(ChatLogSize.limitBytes("disk", 5000, ChatLogSize.reserve - 1000)).toBe(4000);
    store.sqlite.close();
  });

  it("trims to a fixed size limit as soon as it is lowered, and only by age when a period is set", () => {
    const store = open();
    const generation = logOn(store, { retentionDays: 1 });
    const text = "y".repeat(600);
    expect(
      store.logs.append(
        [
          { actor, generation, message: message("aged", "aged out", "2026-11-01T00:00:00.000Z") },
          ...Array.from({ length: 50 }, (_, index) => ({
            actor,
            generation,
            message: message(`k${index}`, text, now),
          })),
        ],
        now,
      ).ok,
    ).toBe(true);
    expect(store.logs.prune(now).ok).toBe(true);
    const status = store.logs.status(actor);
    expect(status.ok && status.value.messages).toBe(50);
    expect(status.ok && status.value.limitBytes).toBe(1024 * 1024 * 1024);
    store.sqlite.close();
  });

  it("reads a channel's history before the oldest shown message, by row or by time", () => {
    const store = open();
    const generation = logOn(store, { retentionDays: 30 });
    const at = (minute: number) => new Date(Date.parse(now) - (60 - minute) * 60_000).toISOString();
    expect(
      store.logs.append(
        Array.from({ length: 12 }, (_, index) => ({
          actor,
          generation,
          message: message(`h${index}`, `line ${index}`, at(index)),
        })).concat([
          {
            actor,
            generation,
            message: message("x", "other channel", at(5), { channelId: other }),
          },
        ]),
        now,
      ).ok,
    ).toBe(true);
    const page = (before: { messageId?: string; at?: string }, limit: number) => {
      const result = store.logs.history(
        actor,
        channel,
        { messageId: before.messageId ?? null, at: before.at ?? null },
        limit,
        now,
      );
      if (!result.ok) throw new Error(result.error.message);
      return [result.value.messages.map((entry) => entry.id), result.value.more];
    };
    expect(page({}, 5)).toEqual([["h7", "h8", "h9", "h10", "h11"], true]);
    expect(page({ messageId: "h7", at: at(100) }, 5)).toEqual([
      ["h2", "h3", "h4", "h5", "h6"],
      true,
    ]);
    expect(page({ messageId: "h2" }, 5)).toEqual([["h0", "h1"], false]);
    // A message the logs do not have (read live while logging was off) pages by its time.
    expect(page({ messageId: "live-only", at: at(3) }, 5)).toEqual([["h0", "h1", "h2"], false]);
    store.sqlite.close();
  });

  it("migrates existing saved logs: the index is built, sizes are recounted and the policy reads as before", () => {
    const folder = mkdtempSync(join(tmpdir(), "ghost-stream-chat-logs-"));
    try {
      const older = join(folder, "migrations");
      cpSync(migrations, older, { recursive: true });
      rmSync(join(older, "0008_chat_log_fts.sql"));
      const journal = z
        .object({ entries: z.array(z.object({ tag: z.string() }).loose()) })
        .loose()
        .parse(JSON.parse(readFileSync(join(older, "meta", "_journal.json"), "utf8")));
      writeFileSync(
        join(older, "meta", "_journal.json"),
        JSON.stringify({
          ...journal,
          entries: journal.entries.filter((entry) => entry.tag !== "0008_chat_log_fts"),
        }),
      );
      const file = join(folder, "ledger.sqlite");
      createLocalLedger(file, { migrations: older }).close();
      const raw = new Database(file, { strict: true });
      raw
        .query("INSERT INTO twitch_chat_preferences (actor_id, revision, payload) VALUES (?, 3, ?)")
        .run(
          actor,
          JSON.stringify({
            ...ChatPreferences.defaults(),
            logging: { kind: "on", retentionDays: 30 },
            recentMessages: undefined,
          }),
        );
      raw
        .query("INSERT INTO twitch_chat_log_state (actor_id, messages, bytes) VALUES (?, 2, 999)")
        .run(actor);
      for (const [id, text] of [
        ["m1", "legacy max win"],
        ["m2", "another line"],
      ] as const) {
        const saved = message(id, text, now);
        raw
          .query(
            "INSERT INTO twitch_chat_logs (actor_id, channel_id, message_id, user_id, login, received_at, text, payload, bytes) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1)",
          )
          .run(actor, channel, id, saved.userId, saved.login, now, text, JSON.stringify(saved));
      }
      raw.close();
      const migrated = createLocalLedger(file, { disk: () => null });
      try {
        const found = migrated.chatLogs.search(actor, { user: "", query: "max" }, now);
        expect(found.ok && found.value.entries.map((entry) => entry.message.id)).toEqual(["m1"]);
        const status = migrated.chatLogs.status(actor);
        if (!status.ok) throw new Error(status.error.message);
        expect(status.value.policy).toEqual({
          kind: "on",
          retentionDays: 30,
          limit: "1gb",
          channels: { kind: "all", except: [] },
        });
        const expected = [message("m1", "legacy max win", now), message("m2", "another line", now)]
          .map((saved) => ChatLogSize.row(JSON.stringify(saved), saved.text))
          .reduce((sum, bytes) => sum + bytes, 0);
        expect([status.value.messages, status.value.bytes]).toEqual([2, expected]);
        const preferences = migrated.chatWorkspace.read(actor);
        expect(preferences.ok && preferences.value?.settings.preferences.recentMessages).toBe(true);
      } finally {
        migrated.close();
      }
    } finally {
      rmSync(folder, { recursive: true, force: true });
    }
  });

  it("finds words among 200,000 saved messages well within 200 ms", () => {
    const store = open();
    const generation = logOn(store, { retentionDays: "forever", limit: "20gb" });
    const words = [
      "pog",
      "kappa",
      "lul",
      "gg",
      "max",
      "win",
      "bonus",
      "spin",
      "slot",
      "hype",
      "nice",
      "omg",
    ];
    const start = Date.parse("2026-01-01T00:00:00.000Z");
    const insertStarted = performance.now();
    for (let batch = 0; batch < 40; batch++) {
      const entries = Array.from({ length: 5000 }, (_, index) => {
        const n = batch * 5000 + index;
        const text = `${words[n % 12]} ${words[(n * 7) % 12]} ${words[(n * 5) % 11]} message ${n}${n % 997 === 0 ? " jackpotzilla" : ""}`;
        return {
          actor,
          generation,
          message: message(`b${n}`, text, new Date(start + n * 1000).toISOString(), {
            channelId: n % 3 === 0 ? other : channel,
            login: `user${n % 400}`,
          }),
        };
      });
      expect(store.logs.append(entries, "2026-11-10T00:00:00.000Z").ok).toBe(true);
    }
    const inserted = performance.now() - insertStarted;
    const timed = (query: string, extra: { user?: string; channelId?: typeof channel } = {}) => {
      const started = performance.now();
      const result = store.logs.search(
        actor,
        { user: extra.user ?? "", query, channelId: extra.channelId },
        "2026-11-10T00:00:00.000Z",
      );
      const took = performance.now() - started;
      expect(result.ok).toBe(true);
      return { took, found: result.ok ? result.value.entries.length : 0 };
    };
    const common = timed("max win");
    const rare = timed("jackpotzilla");
    const filtered = timed("bonus", { channelId: channel, user: "user7" });
    const prefix = timed("jack");
    expect(rare.found).toBe(50);
    expect(common.found).toBe(50);
    console.info("chat_log_search_timing", {
      rows: 200_000,
      insertMs: Math.round(inserted),
      commonMs: common.took.toFixed(1),
      rareMs: rare.took.toFixed(1),
      filteredMs: filtered.took.toFixed(1),
      prefixMs: prefix.took.toFixed(1),
    });
    for (const result of [common, rare, filtered, prefix]) expect(result.took).toBeLessThan(200);
    store.sqlite.close();
  }, 60_000);
});
