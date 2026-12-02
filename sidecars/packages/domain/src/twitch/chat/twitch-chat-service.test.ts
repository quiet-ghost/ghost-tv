import { expect, it } from "bun:test";
import { createTwitchChatService } from "./twitch-chat-service";
import type { TwitchChatModerationMode } from "./twitch-chat-service";
import type { TwitchChatEvent, TwitchChatIncoming, TwitchChatSource } from "./twitch-chat";
import type { TwitchChatAccess } from "./chat-workspace";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchIdentity, TwitchUserId } from "../auth/twitch-identity";
import { TwitchChat } from "./twitch-chat";
import { LedgerResult } from "../../ledger-result";
import { LedgerActor } from "../../ledger-profile";

const owner = twitchUserIdSchema.parse("1001");
const viewer = twitchUserIdSchema.parse("3003");
const identity: TwitchIdentity = {
  userId: owner,
  login: "sampleviewer",
  scopes: ["user:read:chat"],
  expiresInSeconds: 3600,
  actor: LedgerActor.owner,
};
const access: TwitchChatAccess = {
  channels: () => LedgerResult.ok([owner]),
  authorize: () => LedgerResult.ok(undefined),
  changed: () => undefined,
  onChange: () => () => undefined,
};
const incoming = (id: string): TwitchChatIncoming => ({
  id,
  channelId: owner,
  userId: viewer,
  name: "MemberA",
  login: "membera",
  text: id,
  color: null,
  badges: [],
  parts: [{ kind: "text", text: id }],
  reply: null,
  source: null,
});

/** A chat service on a fake reader that is live at once; `send` delivers events as Twitch would. */
function fixture(mode: TwitchChatModerationMode) {
  let send: ((event: TwitchChatEvent) => void) | null = null;
  const source: TwitchChatSource = {
    connect(input) {
      send = input.onEvent;
      input.onState(owner, "live");
      return { update: () => undefined, close: () => undefined };
    },
  };
  let ids = 0;
  const redacted: TwitchChatEvent[] = [];
  const service = createTwitchChatService(
    {
      account: async () => LedgerResult.error("access_denied", "unused"),
      onRevoked: () => () => {},
    },
    source,
    access,
    { now: () => "2026-11-13T12:00:00.000Z", id: () => `line-${++ids}` },
    { message: () => undefined, redact: (_, event) => redacted.push(event), gap: () => undefined },
    mode,
  );
  const snapshot = () => {
    const read = service.snapshot(identity, owner);
    if (!read.ok) throw new Error(read.error.message);
    return read.value;
  };
  snapshot();
  return { service, snapshot, send: (event: TwitchChatEvent) => send?.(event), redacted };
}

it("keeps moderated messages beside their moderation lines and redacts saved logs anyway", () => {
  const chat = fixture("keep");
  chat.send({ kind: "message", message: incoming("a") });
  chat.send({ kind: "message", message: incoming("b") });
  chat.send({ kind: "delete", channelId: owner, messageId: "a" });
  // A deletion of a message the reader never kept draws nothing.
  chat.send({ kind: "delete", channelId: owner, messageId: "gone" });
  chat.send({
    kind: "clear_user",
    channelId: owner,
    userId: viewer,
    login: "membera",
    name: "MemberA",
  });
  chat.service.moderated(owner, owner, {
    kind: "timeout",
    userId: viewer,
    login: "membera",
    name: "MemberA",
    seconds: 600,
    moderator: "SampleViewer",
    reason: null,
  });
  chat.send({ kind: "clear", channelId: owner });
  const snapshot = chat.snapshot();
  expect(snapshot.messages.map((message) => message.id)).toEqual(["a", "b"]);
  expect(snapshot.moderation?.map((line) => [line.id, line.kind])).toEqual([
    ["line-2", "delete"],
    ["line-3", "clear_user"],
    ["line-4", "timeout"],
    ["line-5", "clear"],
  ]);
  expect(chat.redacted.map((event) => event.kind)).toEqual([
    "delete",
    "delete",
    "clear_user",
    "clear",
  ]);
  // A message Twitch already deleted does not come back.
  chat.send({ kind: "message", message: incoming("gone") });
  expect(chat.snapshot().messages).toHaveLength(2);
});

it("bounds moderation lines to the newest two hundred", () => {
  const chat = fixture("keep");
  for (let index = 0; index < 250; index++) chat.send({ kind: "clear", channelId: owner });
  const lines = chat.snapshot().moderation ?? [];
  expect(lines).toHaveLength(200);
  // The reader's epoch took the first ID.
  expect(lines[0]?.id).toBe("line-52");
});

it("removes moderated messages and records nothing in remove mode", () => {
  const chat = fixture("remove");
  chat.send({ kind: "message", message: incoming("a") });
  chat.send({ kind: "message", message: incoming("b") });
  chat.send({ kind: "delete", channelId: owner, messageId: "a" });
  chat.service.moderated(owner, owner, {
    kind: "ban",
    userId: viewer,
    login: "membera",
    name: "MemberA",
    moderator: "SampleViewer",
    reason: null,
  });
  const snapshot = chat.snapshot();
  expect(snapshot.messages.map((message) => message.id)).toEqual(["b"]);
  expect(snapshot.moderation).toBeUndefined();
});

it("records a timeout once when IRC and channel.moderate both report it, keeping the fuller report", () => {
  const chat = fixture("keep");
  const who = { userId: viewer, login: "membera", name: "membera" };
  chat.send({
    kind: "moderated",
    channelId: owner,
    action: { kind: "timeout", ...who, seconds: 600, moderator: "", reason: null },
  });
  chat.send({
    kind: "moderated",
    channelId: owner,
    action: { kind: "timeout", ...who, seconds: 600, moderator: "", reason: null },
  });
  expect(chat.snapshot().moderation?.map((line) => line.kind)).toEqual(["timeout"]);
  chat.service.moderated(owner, owner, {
    kind: "timeout",
    ...who,
    seconds: 600,
    moderator: "CrewMod",
    reason: "caps",
  });
  const lines = chat.snapshot().moderation ?? [];
  expect(lines).toHaveLength(1);
  expect(lines[0]?.kind === "timeout" && lines[0].moderator).toBe("CrewMod");
  // An anonymous report after the full one adds nothing; a ban is its own action.
  chat.send({
    kind: "moderated",
    channelId: owner,
    action: { kind: "timeout", ...who, seconds: 600, moderator: "", reason: null },
  });
  chat.send({
    kind: "moderated",
    channelId: owner,
    action: { kind: "ban", ...who, moderator: "", reason: null },
  });
  expect(chat.snapshot().moderation?.map((line) => line.kind)).toEqual(["timeout", "ban"]);
});

it("bounds a reader's retained chat across channels, trimming the fullest channel first", () => {
  const channels = Array.from({ length: 70 }, (_, index) =>
    twitchUserIdSchema.parse(String(5000 + index)),
  );
  const quiet = twitchUserIdSchema.parse("4999");
  let send: ((event: TwitchChatEvent) => void) | null = null;
  const service = createTwitchChatService(
    {
      account: async () => LedgerResult.error("access_denied", "unused"),
      onRevoked: () => () => {},
    },
    {
      connect(input) {
        send = input.onEvent;
        for (const channel of input.channels) input.onState(channel, "live");
        return { update: () => undefined, close: () => undefined };
      },
    },
    { ...access, channels: () => LedgerResult.ok([quiet, ...channels]) },
    { now: () => "2026-11-13T12:00:00.000Z", id: () => crypto.randomUUID() },
  );
  service.snapshot(identity, quiet);
  const text = "x".repeat(30 * 1024);
  const deliver = (channel: TwitchUserId, messageId: string, body: string) =>
    send?.({
      kind: "message",
      message: { ...incoming(messageId), channelId: channel, text: body, parts: [] },
    });
  deliver(quiet, "quiet", "hello");
  for (const [index, channel] of channels.entries())
    for (let count = 0; count < 34; count++) deliver(channel, `m-${index}-${count}`, text);
  let total = 0;
  for (const channel of [quiet, ...channels]) {
    const read = service.snapshot(identity, channel);
    if (read.ok) total += read.value.retainedBytes;
  }
  expect(total).toBeLessThanOrEqual(TwitchChat.maxReaderBytes);
  expect(total).toBeGreaterThan(TwitchChat.maxReaderBytes - 64 * 1024);
  const kept = service.snapshot(identity, quiet);
  expect(kept.ok && kept.value.messages.map((message) => message.id)).toEqual(["quiet"]);
});
