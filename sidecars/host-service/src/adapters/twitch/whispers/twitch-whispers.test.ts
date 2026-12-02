import { expect, it } from "bun:test";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type {
  TwitchWhisperEventState,
  TwitchWhisperReceived,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import type { EventSubConsumer, EventSubSession } from "../eventsub/eventsub-session";
import { createTwitchWhisperEvents } from "./twitch-whisper-events";
import { createTwitchWhisperSource } from "./twitch-whispers";

const ownerId = twitchUserIdSchema.parse("1001");
const fanId = twitchUserIdSchema.parse("2002");
const account: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: ["user:manage:whispers"],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: ["user:manage:whispers"],
    expiresAt: 2_000_000_000_000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};

/** One shared session stand-in: records the consumer and what it asked of the session. */
function sharedSession() {
  const consumers: EventSubConsumer[] = [];
  const failures: string[] = [];
  let closes = 0;
  const session: EventSubSession = {
    attach(consumer) {
      consumers.push(consumer);
      return {
        fail: (state) => failures.push(state),
        close: async () => {
          closes += 1;
        },
      };
    },
    status: () => ({ sockets: 1, consumers: consumers.length, subscriptions: consumers.length }),
  };
  return { session, consumers, failures, closes: () => closes };
}

it("attaches one whisper subscription for the owner to the shared session and reads whispers", async () => {
  const shared = sharedSession();
  const whispers: TwitchWhisperReceived[] = [];
  const states: TwitchWhisperEventState[] = [];
  const connection = createTwitchWhisperEvents({ session: () => shared.session }).connect({
    userId: ownerId,
    token: async () => LedgerResult.ok("owner-token"),
    onState: (state) => states.push(state),
    onWhisper: (whisper) => whispers.push(whisper),
  });
  const consumer = shared.consumers[0];
  if (!consumer) throw new Error("no consumer attached");
  expect(shared.consumers).toHaveLength(1);
  expect(consumer.subscriptions).toEqual([
    { type: "user.whisper.message", version: "1", condition: { user_id: ownerId } },
  ]);
  consumer.onState({ kind: "live", refused: [] });
  consumer.onState({ kind: "gap" });
  expect(states).toEqual([{ kind: "live" }, { kind: "gap" }]);
  const request = consumer.subscriptions[0];
  if (!request) throw new Error("no subscription");
  consumer.onNotification({
    request,
    messageId: "m-1",
    timestamp: "2026-11-10T12:00:01.123456789Z",
    phase: "live",
    event: {
      from_user_id: fanId,
      from_user_login: "slotfan",
      from_user_name: "SlotFan",
      to_user_id: ownerId,
      to_user_login: "sampleviewer",
      to_user_name: "SampleViewer",
      whisper_id: "w-1",
      whisper: { text: "good luck!" },
    },
  });
  expect(whispers).toEqual([
    {
      id: "w-1",
      from: { userId: fanId, login: "slotfan", name: "SlotFan" },
      to: ownerId,
      text: "good luck!",
      at: "2026-11-10T12:00:01.123Z",
    },
  ]);
  // An unreadable payload fails only this consumer, which subscribes again.
  consumer.onNotification({
    request,
    messageId: "m-2",
    timestamp: "2026-11-10T12:00:02Z",
    phase: "live",
    event: { whisper_id: "w-2" },
  });
  expect(shared.failures).toEqual(["unavailable"]);
  expect(whispers).toHaveLength(1);
  await connection.close();
  expect(shared.closes()).toBe(1);
});

/** Helix's error body. */
type HelixError = { readonly error: string; readonly status: number; readonly message: string };

function helix(status: number, body: HelixError | null = null) {
  const requests: Request[] = [];
  const source = createTwitchWhisperSource(async (request) => {
    requests.push(request);
    if (request.url.startsWith("https://api.twitch.tv/helix/users"))
      return Response.json({
        data: [{ id: fanId, login: "slotfan", display_name: "SlotFan" }],
      });
    return status === 204
      ? new Response(null, { status })
      : Response.json(body ?? { error: "x", status, message: "" }, { status });
  }, "public-client");
  return { source, requests };
}

it("sends one whisper with the owner's token and confirms only Twitch's 204", async () => {
  const h = helix(204);
  expect(await h.source.send(account, fanId, "hello")).toEqual(LedgerResult.ok(undefined));
  const request = h.requests[0];
  if (!request) throw new Error("no request");
  expect(request.method).toBe("POST");
  expect(request.url).toBe(
    "https://api.twitch.tv/helix/whispers?from_user_id=1001&to_user_id=2002",
  );
  expect(request.headers.get("Authorization")).toBe("Bearer owner-token");
  expect(request.headers.get("Client-Id")).toBe("public-client");
  expect(await request.json()).toEqual({ message: "hello" });
  expect(await h.source.user(account, "slotfan")).toEqual(
    LedgerResult.ok({ userId: fanId, login: "slotfan", name: "SlotFan" }),
  );
});

it("explains Twitch's refusals and never resends", async () => {
  const cases = [
    [
      401,
      "The user in the from_user_id query parameter must have a verified phone number.",
      "verified phone",
    ],
    [401, "Missing scope: user:manage:whispers", "Sign in again"],
    [
      403,
      "The recipient's settings prevent this sender from whispering them.",
      "does not accept whispers",
    ],
    [404, "The ID in to_user_id was not found.", "could not find"],
    [429, "", "40 different people a day"],
    [
      400,
      "The message contains words that Twitch's moderation settings block.",
      "Change the message",
    ],
    [503, "", "may or may not have arrived"],
  ] as const;
  for (const [status, message, expected] of cases) {
    const h = helix(status, { error: "x", status, message });
    const result = await h.source.send(account, fanId, "hello");
    expect(result.ok).toBe(false);
    expect(result.ok ? "" : result.error.message).toContain(expected);
    expect(h.requests).toHaveLength(1);
  }
  const failing = createTwitchWhisperSource(async () => {
    throw new Error("socket closed");
  }, "public-client");
  const interrupted = await failing.send(account, fanId, "hello");
  expect(interrupted.ok ? "" : interrupted.error.message).toContain("was not resent");
});
