import { expect, it } from "bun:test";
import { LedgerActor } from "../../ledger-profile";
import { LedgerResult } from "../../ledger-result";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import {
  TwitchWhispers,
  createOwnerWhispers,
  createTwitchWhisperLog,
  twitchWhisperInboxSchema,
  twitchWhisperSendSchema,
} from "./twitch-whispers";
import type {
  TwitchWhisperEventState,
  TwitchWhisperMessage,
  TwitchWhisperReceived,
  TwitchWhisperSource,
  TwitchWhisperUser,
} from "./twitch-whispers";

const ownerId = twitchUserIdSchema.parse("1001");
const fan: TwitchWhisperUser = {
  userId: twitchUserIdSchema.parse("2002"),
  login: "slotfan",
  name: "SlotFan",
};

function account(
  scopes: readonly string[],
  userId: TwitchUserId = ownerId,
): TwitchAuthorizedAccount {
  return {
    identity: {
      userId,
      actor: LedgerActor.owner,
      login: "sampleviewer",
      scopes,
      expiresInSeconds: 3600,
    },
    tokens: { accessToken: "owner-token", refreshToken: "unused" },
    account: {
      userId,
      login: "sampleviewer",
      scopes: [...scopes],
      expiresAt: 2_000_000_000_000,
      validatedAt: 0,
      revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
      tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
    },
  };
}

type Listener = {
  readonly userId: TwitchUserId;
  readonly onState: (state: TwitchWhisperEventState) => void;
  readonly onWhisper: (whisper: TwitchWhisperReceived) => void;
  closed: boolean;
};

function harness(options: { scopes?: readonly string[]; signedIn?: boolean } = {}) {
  let clock = Date.parse("2026-11-10T12:00:00Z");
  let scopes = options.scopes ?? TwitchWhispers.requestedScopes;
  let owner = ownerId;
  let signedIn = options.signedIn ?? true;
  const listeners: Listener[] = [];
  const sent: { to: TwitchUserId; text: string }[] = [];
  let sendResult: LedgerResult<void> = LedgerResult.ok(undefined);
  const users = new Map<string, TwitchWhisperUser>([
    ["slotfan", fan],
    [
      "newviewer",
      { userId: twitchUserIdSchema.parse("3003"), login: "newviewer", name: "NewViewer" },
    ],
    ["sampleviewer", { userId: ownerId, login: "sampleviewer", name: "SampleViewer" }],
  ]);
  const lookups: string[] = [];
  const source: TwitchWhisperSource = {
    async user(_account, login) {
      lookups.push(login);
      const user = users.get(login);
      return user
        ? LedgerResult.ok(user)
        : LedgerResult.error("not_found", `No Twitch user is called ${login}.`);
    },
    async send(_account, to, text) {
      sent.push({ to, text });
      return sendResult;
    },
  };
  let ids = 0;
  const whispers = createOwnerWhispers({
    account: async () =>
      signedIn
        ? LedgerResult.ok(account(scopes, owner))
        : LedgerResult.error("access_denied", "Sign in with Twitch as this install's owner."),
    events: {
      connect(input) {
        const listener: Listener = {
          userId: input.userId,
          onState: input.onState,
          onWhisper: input.onWhisper,
          closed: false,
        };
        listeners.push(listener);
        input.onState({ kind: "connecting" });
        return {
          async close() {
            listener.closed = true;
          },
        };
      },
    },
    source,
    now: () => clock,
    id: () => `id-${++ids}`,
  });
  const live = () => {
    const listener = listeners.findLast((entry) => !entry.closed);
    if (!listener) throw new Error("no receiver attached");
    return listener;
  };
  let whisperIds = 0;
  const receive = (text: string, from: TwitchWhisperUser = fan) =>
    live().onWhisper({
      id: `w-${++whisperIds}`,
      from,
      to: live().userId,
      text,
      at: new Date(clock).toISOString(),
    });
  return {
    whispers,
    listeners,
    sent,
    lookups,
    live,
    receive,
    advance: (ms: number) => (clock += ms),
    setScopes: (next: readonly string[]) => (scopes = next),
    setOwner: (next: TwitchUserId) => (owner = next),
    setSignedIn: (next: boolean) => (signedIn = next),
    failSends: (result: LedgerResult<void>) => (sendResult = result),
  };
}

const inbox = async (h: ReturnType<typeof harness>) => {
  const result = await h.whispers.inbox();
  if (!result.ok) throw new Error(result.error.message);
  return twitchWhisperInboxSchema.parse(result.value);
};

it("receives the owner's whispers as one conversation per sender with unread counts", async () => {
  const h = harness();
  expect((await inbox(h)).receiving).toEqual({ kind: "connecting" });
  expect(h.listeners).toHaveLength(1);
  expect(h.listeners[0]?.userId).toBe(ownerId);
  h.live().onState({ kind: "live" });
  h.receive("hey, good luck on the hunt");
  h.receive("what slot is next?");
  const listed = await inbox(h);
  expect(listed.receiving).toEqual({ kind: "live" });
  expect(listed.unread).toBe(2);
  expect(listed.conversations).toHaveLength(1);
  expect(listed.conversations[0]?.user).toEqual(fan);
  expect(listed.conversations[0]?.last.text).toBe("what slot is next?");
  // Inbox reads attach nothing more.
  expect(h.listeners).toHaveLength(1);

  const read = await h.whispers.read(fan.userId);
  expect(read.ok && read.value.unread).toBe(0);
  expect((await inbox(h)).unread).toBe(0);
  const conversation = await h.whispers.conversation(fan.userId);
  expect(conversation.ok && conversation.value.messages.map((message) => message.text)).toEqual([
    "hey, good luck on the hunt",
    "what slot is next?",
  ]);
});

it("keeps a redelivered whisper once and ignores whispers for anyone else", async () => {
  const h = harness();
  await h.whispers.start();
  const whisper = {
    id: "w-same",
    from: fan,
    to: ownerId,
    text: "hello",
    at: "2026-11-10T12:00:00.000Z",
  };
  h.live().onWhisper(whisper);
  h.live().onWhisper(whisper);
  h.live().onWhisper({ ...whisper, id: "w-other", to: twitchUserIdSchema.parse("9999") });
  const listed = await inbox(h);
  expect(listed.unread).toBe(1);
});

const user = (id: string): TwitchWhisperUser => ({
  userId: twitchUserIdSchema.parse(id),
  login: `user${id}`,
  name: `User${id}`,
});
const received = (id: string): TwitchWhisperMessage => ({
  id,
  direction: "received",
  text: id,
  clipped: false,
  at: "2026-11-10T12:00:00.000Z",
});

it("bounds conversations, messages and message length", async () => {
  const log = createTwitchWhisperLog({ conversations: 2, messages: 3 });
  log.reset(ownerId);
  log.add(user("1"), received("a"));
  log.add(user("2"), received("b"));
  log.add(user("1"), received("c"));
  log.add(user("3"), received("d"));
  // User 2 was least recently active.
  expect(log.summaries().map((summary) => summary.user.login)).toEqual(["user3", "user1"]);
  for (const id of ["e", "f", "g"]) log.add(user("1"), received(id));
  const kept = log.conversation(twitchUserIdSchema.parse("1"));
  expect(kept?.messages.map((entry) => entry.id)).toEqual(["e", "f", "g"]);
  expect(kept?.earlier).toBe(true);
  expect(kept?.unread).toBe(5);

  const h = harness();
  await h.whispers.start();
  h.receive(`${"x".repeat(499)}😀😀`);
  const long = await h.whispers.conversation(fan.userId);
  const text = long.ok ? (long.value.messages[0]?.text ?? "") : "";
  expect(Array.from(text)).toHaveLength(500);
  expect(long.ok && long.value.messages[0]?.clipped).toBe(true);
});

it("sends by login, records the sent message and marks the conversation read", async () => {
  const h = harness();
  await h.whispers.start();
  h.receive("you there?");
  const replied = await h.whispers.send(
    twitchWhisperSendSchema.parse({ to: { kind: "user", userId: fan.userId }, text: "  yes! " }),
  );
  expect(replied.ok).toBe(true);
  if (!replied.ok) return;
  expect(replied.value.unread).toBe(0);
  expect(replied.value.messages.map((message) => [message.direction, message.text])).toEqual([
    ["received", "you there?"],
    ["sent", "yes!"],
  ]);
  expect(h.lookups).toEqual([]);
  h.advance(1000);
  const started = await h.whispers.send(
    twitchWhisperSendSchema.parse({ to: { kind: "login", login: "NewViewer" }, text: "welcome" }),
  );
  expect(started.ok && started.value.user.login).toBe("newviewer");
  expect(h.lookups).toEqual(["newviewer"]);
  expect(h.sent).toEqual([
    { to: fan.userId, text: "yes!" },
    { to: twitchUserIdSchema.parse("3003"), text: "welcome" },
  ]);
  expect((await inbox(h)).conversations.map((entry) => entry.user.login)).toEqual([
    "newviewer",
    "slotfan",
  ]);
});

it("reports Twitch's refusal without recording or resending the whisper", async () => {
  const h = harness();
  h.failSends(
    LedgerResult.error(
      "access_denied",
      "Twitch needs a verified phone number on your account to send whispers.",
    ),
  );
  const failed = await h.whispers.send(
    twitchWhisperSendSchema.parse({ to: { kind: "login", login: "slotfan" }, text: "hi" }),
  );
  expect(failed).toEqual({
    ok: false,
    error: {
      code: "access_denied",
      message: "Twitch needs a verified phone number on your account to send whispers.",
    },
  });
  expect(h.sent).toHaveLength(1);
  expect((await inbox(h)).conversations).toEqual([]);
});

it("refuses unknown recipients, yourself and Twitch's rate limit before asking Twitch", async () => {
  const h = harness();
  const send = (to: { kind: "login"; login: string } | { kind: "user"; userId: string }) =>
    h.whispers.send(twitchWhisperSendSchema.parse({ to, text: "hi" }));
  expect(await send({ kind: "login", login: "nobody" })).toMatchObject({
    ok: false,
    error: { code: "not_found" },
  });
  expect(await send({ kind: "user", userId: "4004" })).toMatchObject({
    ok: false,
    error: { code: "not_found" },
  });
  expect(await send({ kind: "login", login: "sampleviewer" })).toMatchObject({
    ok: false,
    error: { code: "invalid_input" },
  });
  for (let index = 0; index < 3; index++)
    expect((await send({ kind: "login", login: "slotfan" })).ok).toBe(true);
  expect(await send({ kind: "login", login: "slotfan" })).toMatchObject({
    ok: false,
    error: { code: "twitch_rate_limited" },
  });
  expect(h.sent).toHaveLength(3);
  h.advance(1001);
  expect((await send({ kind: "login", login: "slotfan" })).ok).toBe(true);
});

it("without the whisper scope receives nothing, cannot send, and attaches once the grant allows it", async () => {
  const h = harness({ scopes: ["user:read:chat"] });
  const listed = await inbox(h);
  expect(listed.receiving.kind).toBe("unavailable");
  expect(listed.canSend).toBe(false);
  expect(listed.missingScopes).toEqual(["user:manage:whispers"]);
  expect(h.listeners).toHaveLength(0);
  const refused = await h.whispers.send(
    twitchWhisperSendSchema.parse({ to: { kind: "login", login: "slotfan" }, text: "hi" }),
  );
  expect(refused).toMatchObject({ ok: false, error: { code: "access_denied" } });
  expect(h.sent).toEqual([]);

  // Reading alone receives but cannot send.
  h.setScopes(["user:read:whispers"]);
  const reading = await inbox(h);
  expect(h.listeners).toHaveLength(1);
  expect(reading.canSend).toBe(false);

  h.setScopes(TwitchWhispers.requestedScopes);
  const granted = await inbox(h);
  expect(granted.canSend).toBe(true);
  expect(granted.missingScopes).toEqual([]);
  expect(h.listeners).toHaveLength(1);
});

it("starts over for another owner and reports a signed-out install", async () => {
  const h = harness({ signedIn: false });
  expect(await h.whispers.inbox()).toMatchObject({ ok: false, error: { code: "access_denied" } });
  h.setSignedIn(true);
  await h.whispers.start();
  h.receive("hello");
  const next = twitchUserIdSchema.parse("1002");
  h.setOwner(next);
  const fresh = await inbox(h);
  expect(fresh.conversations).toEqual([]);
  expect(h.listeners.map((listener) => [listener.userId, listener.closed])).toEqual([
    [ownerId, true],
    [next, false],
  ]);
  h.live().onState({ kind: "gap" });
  expect((await inbox(h)).receiving.kind).toBe("interrupted");
  await h.whispers.close();
  expect(h.listeners.every((listener) => listener.closed)).toBe(true);
});
