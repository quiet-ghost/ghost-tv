import { expect, it } from "bun:test";
import { Hono } from "hono";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  TwitchWhispers,
  createOwnerWhispers,
  twitchWhisperConversationSchema,
  twitchWhisperInboxSchema,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import type {
  TwitchWhisperReceived,
  TwitchWhisperSend,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { ledgerFailureSchema } from "@ghost-stream/domain/ledger-result.ts";
import { z } from "zod";
import { createOwnerWhispersApi } from "./owner-whispers-api";

const ownerId = twitchUserIdSchema.parse("1001");
const fanId = twitchUserIdSchema.parse("2002");
const owner: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: TwitchWhispers.requestedScopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: [...TwitchWhispers.requestedScopes],
    expiresAt: 2_000_000_000_000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
const failure = z.object({ error: ledgerFailureSchema });

function fixture(actor: LedgerActor) {
  const deliver: ((whisper: TwitchWhisperReceived) => void)[] = [];
  const sent: string[] = [];
  const whispers = createOwnerWhispers({
    account: async () => LedgerResult.ok(owner),
    events: {
      connect(input) {
        deliver.push(input.onWhisper);
        input.onState({ kind: "live" });
        return { close: async () => undefined };
      },
    },
    source: {
      user: async () => LedgerResult.ok({ userId: fanId, login: "slotfan", name: "SlotFan" }),
      send: async (_account, _to, text) => {
        sent.push(text);
        return LedgerResult.ok(undefined);
      },
    },
    now: () => Date.parse("2026-11-10T12:00:00Z"),
    id: () => crypto.randomUUID(),
  });
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route(
    "/api/whispers",
    createOwnerWhispersApi(whispers, {
      frameMs: 10,
      heartbeatMs: 60_000,
      recheckMs: 60_000,
    }),
  );
  const receive = (text: string) => {
    for (const onWhisper of deliver)
      onWhisper({
        id: crypto.randomUUID(),
        from: { userId: fanId, login: "slotfan", name: "SlotFan" },
        to: ownerId,
        text,
        at: "2026-11-10T12:00:00.000Z",
      });
  };
  return { app, receive, sent };
}

const post = (body: TwitchWhisperSend) => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify(body),
});

it("serves the inbox, a conversation, sending and marking read to the owner only", async () => {
  const f = fixture(LedgerActor.owner);
  const empty = twitchWhisperInboxSchema.parse(await (await f.app.request("/api/whispers")).json());
  expect(empty.conversations).toEqual([]);
  expect(empty.receiving).toEqual({ kind: "live" });
  f.receive("hello there");
  const inbox = twitchWhisperInboxSchema.parse(await (await f.app.request("/api/whispers")).json());
  expect(inbox.unread).toBe(1);
  const conversation = twitchWhisperConversationSchema.parse(
    await (await f.app.request(`/api/whispers/${fanId}`)).json(),
  );
  expect(conversation.messages.map((message) => message.text)).toEqual(["hello there"]);
  const read = twitchWhisperConversationSchema.parse(
    await (await f.app.request(`/api/whispers/${fanId}/read`, { method: "POST" })).json(),
  );
  expect(read.unread).toBe(0);
  const sent = twitchWhisperConversationSchema.parse(
    await (
      await f.app.request(
        "/api/whispers",
        post({ to: { kind: "login", login: "slotfan" }, text: "hi!" }),
      )
    ).json(),
  );
  expect(sent.messages.at(-1)).toMatchObject({ direction: "sent", text: "hi!" });
  expect(f.sent).toEqual(["hi!"]);

  const blank = await f.app.request(
    "/api/whispers",
    post({ to: { kind: "login", login: "slotfan" }, text: "   " }),
  );
  expect(blank.status).toBe(400);
  expect(failure.parse(await blank.json()).error.message).toContain("Type a message");
  expect((await f.app.request("/api/whispers/not-a-user")).status).toBe(400);
  expect((await f.app.request("/api/whispers/4004")).status).toBe(404);
  expect(f.sent).toEqual(["hi!"]);

  const member = fixture(LedgerActor.member(twitchUserIdSchema.parse("3003"), []));
  const denied = await member.app.request("/api/whispers");
  expect(denied.status).toBe(403);
  expect(member.sent).toEqual([]);
  const missing = new Hono<{ Variables: { actor: LedgerActor } }>();
  missing.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  missing.route("/api/whispers", createOwnerWhispersApi(null));
  expect((await missing.request("/api/whispers")).status).toBe(503);
});

it("streams the inbox again whenever it changes", async () => {
  const f = fixture(LedgerActor.owner);
  const response = await f.app.request("/api/whispers/events");
  const reader = response.body?.getReader();
  if (!reader) throw new Error("no stream");
  const decoder = new TextDecoder();
  let text = "";
  const inboxes = () =>
    [...text.matchAll(/^event: inbox\ndata: (.*)$/gm)].map((match) =>
      twitchWhisperInboxSchema.parse(JSON.parse(match[1] ?? "null")),
    );
  const until = async (done: () => boolean) => {
    const deadline = performance.now() + 2000;
    while (!done() && performance.now() < deadline) {
      const chunk = await reader.read();
      if (chunk.done) break;
      text += decoder.decode(chunk.value, { stream: true });
    }
  };
  await until(() => inboxes().length === 1);
  expect(inboxes()[0]?.conversations).toEqual([]);
  f.receive("are you live?");
  await until(() => inboxes().length === 2);
  expect(inboxes()[1]?.unread).toBe(1);
  await reader.cancel();
});
