import { expect, it } from "bun:test";
import { createLocalLedger } from "../../local-ledger";
import {
  ChatPreferences,
  chatLoggingSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";

it("records only opted-in actors, deduplicates, redacts saved copies, and fences purge/disable races", () => {
  const db = createLocalLedger(":memory:");
  const actor = twitchUserIdSchema.parse("101");
  const other = twitchUserIdSchema.parse("202");
  const channel = twitchUserIdSchema.parse("900");
  const now = "2026-09-28T12:00:00.000Z";
  const message = twitchChatMessageSchema.parse({
    id: "m1",
    channelId: channel,
    userId: "777",
    login: "viewer",
    name: "Viewer",
    text: "A 100% win",
    color: null,
    badges: [],
    parts: [{ kind: "text", text: "A 100% win" }],
    reply: null,
    source: null,
    receivedAt: now,
  });
  try {
    for (const user of [actor, other])
      expect(
        db.chatWorkspace.ensure(user, [{ userId: channel, login: "channel", name: "Channel" }]).ok,
      ).toBe(true);
    expect(db.chatLogs.append([{ actor, generation: 0, message }], now).ok).toBe(true);
    const empty = db.chatLogs.search(actor, { user: "", query: "" }, now);
    expect(empty.ok && empty.value.entries.length).toBe(0);
    expect(
      db.chatWorkspace.preferences(actor, 0, {
        ...ChatPreferences.defaults(),
        logging: chatLoggingSchema.parse({ kind: "on", retentionDays: 1 }),
      }).ok,
    ).toBe(true);
    expect(
      db.chatLogs.append(
        [
          { actor, generation: 1, message },
          { actor, generation: 1, message },
        ],
        now,
      ).ok,
    ).toBe(true);
    const found = db.chatLogs.search(actor, { user: "viewer", query: "100%" }, now);
    expect(found.ok && found.value.entries.length).toBe(1);
    const privateOther = db.chatLogs.search(other, { user: "", query: "" }, now);
    expect(privateOther.ok && privateOther.value.entries.length).toBe(0);
    const failedBatch = db.chatLogs.append(
      [
        { actor, generation: 1, message: { ...message, id: "partial-transaction" } },
        { actor: twitchUserIdSchema.parse("404"), generation: 1, message },
      ],
      now,
    );
    expect(failedBatch.ok).toBe(false);
    const preserved = db.chatLogs.search(actor, { user: "", query: "" }, now);
    expect(preserved.ok && preserved.value.entries.map((entry) => entry.message.id)).toEqual([
      "m1",
    ]);
    expect(
      db.chatLogs.redact({ kind: "delete", channelId: channel, messageId: "m1" }, now).ok,
    ).toBe(true);
    expect(db.chatLogs.append([{ actor, generation: 1, message }], now).ok).toBe(true);
    const deleted = db.chatLogs.search(actor, { user: "", query: "" }, now);
    expect(deleted.ok && deleted.value.entries.length).toBe(0);
    expect(db.chatLogs.clear(actor).ok).toBe(true);
    expect(
      db.chatLogs.append(
        [{ actor, generation: 1, message: { ...message, id: "queued-before-purge" } }],
        now,
      ).ok,
    ).toBe(true);
    expect(
      db.chatLogs.append(
        [{ actor, generation: 2, message: { ...message, id: "new-after-purge" } }],
        now,
      ).ok,
    ).toBe(true);
    const afterPurge = db.chatLogs.search(actor, { user: "", query: "" }, now);
    expect(afterPurge.ok && afterPurge.value.entries.map((entry) => entry.message.id)).toEqual([
      "new-after-purge",
    ]);
    expect(
      db.chatWorkspace.preferences(actor, 1, {
        ...ChatPreferences.defaults(),
        logging: chatLoggingSchema.parse({ kind: "off", retentionDays: 1 }),
      }).ok,
    ).toBe(true);
    const expired = db.chatLogs.search(actor, { user: "", query: "" }, "2026-09-30T12:00:00.000Z");
    expect(expired.ok && expired.value.entries.length).toBe(0);
  } finally {
    db.close();
  }
});
