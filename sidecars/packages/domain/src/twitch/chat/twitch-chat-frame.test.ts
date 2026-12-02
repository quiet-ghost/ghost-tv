import { expect, it } from "bun:test";
import { TwitchChatFrame } from "./twitch-chat-frame";
import type { TwitchChatMessage, TwitchChatModeration, TwitchChatSnapshot } from "./twitch-chat";
import { twitchUserIdSchema } from "../auth/twitch-identity";

const channelId = twitchUserIdSchema.parse("101");
const message = (id: string): TwitchChatMessage => ({
  id,
  channelId,
  userId: channelId,
  name: "Ghost",
  login: "ghost",
  text: id,
  parts: [{ kind: "text", text: id }],
  badges: [],
  color: null,
  reply: null,
  source: null,
  receivedAt: "2026-09-23T12:00:00Z",
});
const first: TwitchChatSnapshot = {
  channelId,
  epoch: "0c7d80c2-ef6d-42ac-974e-76c7ccf2f702",
  revision: 1,
  receivedCount: 2,
  retainedBytes: 500,
  state: "live",
  gaps: 0,
  messages: [message("a"), message("b")],
};

it("transmits only appended/deleted rows and retains immutable row identity on the client", () => {
  const current = {
    ...first,
    revision: 3,
    receivedCount: 3,
    messages: [first.messages[1], message("c")].filter((entry) => entry !== undefined),
  };
  const frame = TwitchChatFrame.between(first, current);
  expect(frame).toMatchObject({ kind: "delta", removed: ["a"], added: [{ id: "c" }] });
  const applied = TwitchChatFrame.apply(first, frame);
  if (!applied.ok) throw new Error(applied.error.message);
  expect(applied.value).toEqual(current);
  expect(applied.value.messages[0]).toBe(first.messages[1]);
  expect(TwitchChatFrame.apply({ ...first, revision: 2 }, frame).ok).toBe(false);
});

it("uses full snapshots after reader replacement and rejects cross-channel rows", () => {
  const replaced = {
    ...first,
    epoch: crypto.randomUUID(),
    revision: 0,
    receivedCount: 0,
    retainedBytes: 0,
    messages: [],
  };
  expect(TwitchChatFrame.between(first, replaced).kind).toBe("full");
  expect(TwitchChatFrame.apply(first, TwitchChatFrame.between(first, replaced))).toEqual({
    ok: true,
    value: replaced,
  });
  expect(
    TwitchChatFrame.apply(null, {
      kind: "full",
      snapshot: {
        ...first,
        messages: [{ ...message("x"), channelId: twitchUserIdSchema.parse("202") }],
      },
    }).ok,
  ).toBe(false);
});

const line = (id: string): TwitchChatModeration => ({
  id,
  at: "2026-09-23T12:00:01.000Z",
  kind: "delete",
  messageId: "a",
});

it("sends moderation entries as their own additions and prunes, and leaves deltas without them unchanged", () => {
  const plain = TwitchChatFrame.between(first, { ...first, revision: 2 });
  expect(plain).not.toHaveProperty("moderationAdded");
  expect(plain).not.toHaveProperty("moderationRemoved");
  const kept = { ...first, moderation: [line("x")] };
  const current = { ...kept, revision: 2, moderation: [line("y")] };
  const frame = TwitchChatFrame.between(kept, current);
  expect(frame).toMatchObject({ moderationAdded: [{ id: "y" }], moderationRemoved: ["x"] });
  const applied = TwitchChatFrame.apply(kept, frame);
  if (!applied.ok) throw new Error(applied.error.message);
  expect(applied.value).toEqual(current);
  // A repeated entry ID is out of step and asks for a resynchronization.
  if (frame.kind !== "delta") throw new Error("expected a delta");
  expect(
    TwitchChatFrame.apply(kept, { ...frame, moderationAdded: [line("x")], moderationRemoved: [] })
      .ok,
  ).toBe(false);
});
