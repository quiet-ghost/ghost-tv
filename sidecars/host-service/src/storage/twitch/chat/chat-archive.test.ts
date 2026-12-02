import { expect, it } from "bun:test";
import { createLocalLedger } from "../../local-ledger";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { z } from "zod";
import {
  ChatPreferences,
  chatLoggingSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { chatLogChannelsSchema } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { createChatArchive } from "@ghost-stream/domain/twitch/chat/chat-archive.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";

it("recovers failed deletions before exposing saved logs and drains queued messages on close", () => {
  const db = createLocalLedger(":memory:");
  const actor = twitchUserIdSchema.parse("101"),
    channel = twitchUserIdSchema.parse("202");
  const at = "2026-09-28T15:00:00.000Z";
  db.chatWorkspace.ensure(actor, [{ userId: channel, name: "Channel", login: "channel" }]);
  db.chatWorkspace.preferences(actor, 0, {
    ...ChatPreferences.defaults(),
    logging: chatLoggingSchema.parse({ kind: "on", retentionDays: 7 }),
  });
  let redactionFails = true;
  const archive = createChatArchive(
    {
      ...db.chatLogs,
      redact: (event, now) =>
        redactionFails
          ? LedgerResult.error("storage_unavailable", "Fixture deletion failure")
          : db.chatLogs.redact(event, now),
    },
    db.chatWorkspace,
    () => at,
  );
  const message = twitchChatMessageSchema.parse({
    id: "m1",
    channelId: channel,
    userId: "777",
    login: "viewer",
    name: "Viewer",
    text: "message",
    parts: [],
    badges: [],
    color: null,
    reply: null,
    source: null,
    receivedAt: at,
  });
  try {
    archive.message(actor, message);
    archive.flush();
    archive.redact(actor, { kind: "delete", channelId: channel, messageId: message.id });
    expect(archive.search(actor, { user: "", query: "" }).ok).toBe(false);
    redactionFails = false;
    archive.flush();
    const cleared = archive.search(actor, { user: "", query: "" });
    expect(cleared.ok && cleared.value.entries.length).toBe(0);
    archive.message(actor, { ...message, id: "m2" });
    archive.close();
    const drained = db.chatLogs.search(actor, { user: "", query: "" }, at);
    expect(drained.ok && drained.value.entries.map((entry) => entry.message.id)).toEqual(["m2"]);
  } finally {
    archive.close();
    db.close();
  }
});

it("drops queued messages from channels the actor stopped reading, and deletes one channel's logs on request", () => {
  const db = createLocalLedger(":memory:");
  const actor = twitchUserIdSchema.parse("101"),
    kept = twitchUserIdSchema.parse("202"),
    left = twitchUserIdSchema.parse("303");
  const at = "2026-09-28T15:00:00.000Z";
  db.chatWorkspace.ensure(actor, []);
  db.chatWorkspace.preferences(actor, 0, {
    ...ChatPreferences.defaults(),
    logging: chatLoggingSchema.parse({ kind: "on", retentionDays: 7 }),
  });
  // Channels come from the caller (the owner's own, joined and added channels), not only the watch list.
  let reading = [kept, left];
  const archive = createChatArchive(
    db.chatLogs,
    db.chatWorkspace,
    () => at,
    () => LedgerResult.ok(reading),
  );
  const message = (id: string, channelId: string) =>
    twitchChatMessageSchema.parse({
      id,
      channelId,
      userId: "777",
      login: "viewer",
      name: "Viewer",
      text: id,
      parts: [],
      badges: [],
      color: null,
      reply: null,
      source: null,
      receivedAt: at,
    });
  const ids = () => {
    const page = db.chatLogs.search(actor, { user: "", query: "" }, at);
    return page.ok ? page.value.entries.map((entry) => entry.message.id) : [];
  };
  try {
    archive.message(actor, message("a", kept));
    archive.message(actor, message("b", left));
    reading = [kept];
    archive.flush();
    expect(ids()).toEqual(["a"]);
    reading = [kept, left];
    archive.message(actor, message("c", left));
    archive.flush();
    archive.message(actor, message("d", left));
    expect(archive.clearChannel(actor, left).ok).toBe(true);
    archive.flush();
    expect(ids()).toEqual(["a"]);
    const status = db.chatLogs.status(actor);
    expect(status.ok && status.value.messages).toBe(1);
  } finally {
    archive.close();
    db.close();
  }
});

it("saves every channel but those turned off, or only the chosen ones", () => {
  const db = createLocalLedger(":memory:");
  const actor = twitchUserIdSchema.parse("101"),
    own = twitchUserIdSchema.parse("101"),
    busy = twitchUserIdSchema.parse("202"),
    quiet = twitchUserIdSchema.parse("303");
  const at = "2026-09-28T15:00:00.000Z";
  db.chatWorkspace.ensure(actor, []);
  const archive = createChatArchive(
    db.chatLogs,
    db.chatWorkspace,
    () => at,
    () => LedgerResult.ok([own, busy, quiet]),
  );
  const setPolicy = (channels: z.input<typeof chatLogChannelsSchema>) => {
    const read = db.chatWorkspace.read(actor);
    if (!read.ok || !read.value) throw new Error("workspace missing");
    const saved = db.chatWorkspace.preferences(actor, read.value.settings.revision, {
      ...read.value.settings.preferences,
      logging: chatLoggingSchema.parse({ kind: "on", retentionDays: 7, channels }),
    });
    if (!saved.ok) throw new Error(saved.error.message);
  };
  const message = (id: string, channelId: string) =>
    twitchChatMessageSchema.parse({
      id,
      channelId,
      userId: "777",
      login: "viewer",
      name: "Viewer",
      text: id,
      parts: [],
      badges: [],
      color: null,
      reply: null,
      source: null,
      receivedAt: at,
    });
  const ids = () => {
    const page = db.chatLogs.search(actor, { user: "", query: "" }, at);
    return page.ok ? page.value.entries.map((entry) => entry.message.id).toSorted() : [];
  };
  try {
    setPolicy({ kind: "all", except: [busy] });
    for (const [id, channel] of [
      ["o1", own],
      ["b1", busy],
      ["q1", quiet],
    ] as const)
      archive.message(actor, message(id, channel));
    archive.flush();
    expect(ids()).toEqual(["o1", "q1"]);
    setPolicy({ kind: "chosen", channelIds: [own] });
    for (const [id, channel] of [
      ["o2", own],
      ["b2", busy],
      ["q2", quiet],
    ] as const)
      archive.message(actor, message(id, channel));
    archive.flush();
    expect(ids()).toEqual(["o1", "o2", "q1"]);
    // The set is bounded and names each channel once.
    expect(
      chatLoggingSchema.safeParse({
        kind: "on",
        retentionDays: 7,
        channels: { kind: "chosen", channelIds: [own, own] },
      }).success,
    ).toBe(false);
    expect(
      chatLoggingSchema.safeParse({
        kind: "on",
        retentionDays: "forever",
        channels: {
          kind: "chosen",
          channelIds: Array.from({ length: 501 }, (_, index) => `${index + 1}`),
        },
      }).success,
    ).toBe(false);
  } finally {
    archive.close();
    db.close();
  }
});
