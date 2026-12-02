import { z } from "zod";
import type { ServerWebSocket } from "bun";
import { createTwitchEventSubSource } from "@ghost-stream/service/adapters/twitch/chat/twitch-eventsub.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

// Runs in its own subprocess: the SDK's documented Twitch CLI transport must never affect other tests or dev.
const subscriptionSchema = z.object({
  type: z.string(),
  version: z.string(),
  condition: z.object({ broadcaster_user_id: z.string(), user_id: z.string() }),
  transport: z.object({ method: z.literal("websocket"), session_id: z.string() }),
});
const userId = twitchUserIdSchema.parse("101");
const channelId = twitchUserIdSchema.parse("202");
const otherChannel = twitchUserIdSchema.parse("303");
const ready = Promise.withResolvers<void>();
const message = Promise.withResolvers<void>();
const deletion = Promise.withResolvers<void>();
const notification = Promise.withResolvers<void>();
const closed = Promise.withResolvers<void>();
const joinedOther = Promise.withResolvers<void>();
const rejoinedOther = Promise.withResolvers<void>();
const removingOther = Promise.withResolvers<void>();
const allowRemoval = Promise.withResolvers<void>();
let otherLives = 0;
let removals = 0;
let socketCount = 0;
let socket: ServerWebSocket<{ kind: "fixture" }> | null = null;
const requests: string[] = [];
function checkCreations(expected: number) {
  if (requests.length !== expected || socketCount !== 1)
    throw new Error(
      `Expected ${expected} subscriptions on one socket; received ${requests.length} subscriptions on ${socketCount} sockets`,
    );
}
async function wait(stage: string, completion: Promise<void>) {
  const deadline = Promise.withResolvers<void>();
  const timer = setTimeout(
    () =>
      deadline.reject(
        new Error(
          `EventSub fixture stalled at ${stage}: ${requests.length} creations, ${removals} removals, ${otherLives} other-channel live transitions`,
        ),
      ),
    3000,
  );
  try {
    await Promise.race([completion, deadline.promise]);
  } finally {
    clearTimeout(timer);
  }
}
const fixturePayloadSchema = z.record(z.string(), z.json());
type TwitchFixturePayload = z.infer<typeof fixturePayloadSchema>;
const send = (type: string, payload: TwitchFixturePayload) => {
  if (!socket) throw new Error("Fixture WebSocket is not connected");
  socket.send(
    JSON.stringify({
      metadata: {
        message_id: crypto.randomUUID(),
        message_type: type,
        message_timestamp: new Date().toISOString(),
      },
      payload,
    }),
  );
};
const server = Bun.serve<{ kind: "fixture" }>({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request, listener) {
    const url = new URL(request.url);
    if (url.pathname === "/ws" && listener.upgrade(request, { data: { kind: "fixture" } })) return;
    if (url.pathname === "/eventsub/subscriptions" && request.method === "DELETE") {
      removals++;
      if (removals === 1) removingOther.resolve();
      await allowRemoval.promise;
      return new Response(null, {
        status: 204,
        headers: {
          "Ratelimit-Limit": "800",
          "Ratelimit-Remaining": "799",
          "Ratelimit-Reset": String(Math.floor(Date.now() / 1000) + 60),
        },
      });
    }
    if (url.pathname !== "/eventsub/subscriptions" || request.method !== "POST")
      return new Response("Unexpected fixture route", { status: 400 });
    if (request.headers.get("Authorization") !== "Bearer fixture-ghost-token")
      throw new Error("Wrong EventSub actor token");
    const body = subscriptionSchema.parse(await request.json());
    if (
      body.condition.user_id !== userId ||
      ![channelId, otherChannel].includes(
        twitchUserIdSchema.parse(body.condition.broadcaster_user_id),
      )
    )
      throw new Error("EventSub account fallback detected");
    requests.push(body.type);
    return Response.json(
      {
        data: [
          {
            ...body,
            id:
              body.condition.broadcaster_user_id === channelId
                ? body.type
                : `${body.type}:${requests.length}`,
            status: "enabled",
            created_at: new Date().toISOString(),
            cost: 0,
          },
        ],
        total: requests.length,
        total_cost: 0,
        max_total_cost: 10,
      },
      {
        status: 202,
        headers: {
          "Ratelimit-Limit": "800",
          "Ratelimit-Remaining": "799",
          "Ratelimit-Reset": String(Math.floor(Date.now() / 1000) + 60),
        },
      },
    );
  },
  websocket: {
    open(connection) {
      socketCount++;
      socket = connection;
      send("session_welcome", {
        session: {
          id: "fixture-session",
          status: "connected",
          connected_at: new Date().toISOString(),
          keepalive_timeout_seconds: 10,
          reconnect_url: null,
        },
      });
    },
    message(_connection, _message) {
      throw new Error("EventSub must not send application messages upstream");
    },
    close() {
      closed.resolve();
    },
  },
});
process.env["TWURPLE_MOCK_API_PORT"] = String(server.port);
const reader = createTwitchEventSubSource("fixture-app").connect({
  userId,
  channels: [channelId],
  account: async () =>
    LedgerResult.ok({
      account: {
        userId,
        login: "ghost",
        scopes: ["user:read:chat"],
        expiresAt: Date.now() + 3600_000,
        validatedAt: Date.now(),
        revision: crypto.randomUUID(),
        tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
      },
      identity: {
        userId,
        actor: LedgerActor.owner,
        login: "ghost",
        scopes: ["user:read:chat"],
        expiresInSeconds: 3600,
      },
      tokens: { accessToken: "fixture-ghost-token", refreshToken: "fixture-refresh" },
    }),
  onState(channel, state) {
    if (state === "live" && channel === channelId) ready.resolve();
    if (state === "live" && channel === otherChannel) {
      otherLives++;
      if (otherLives === 1) joinedOther.resolve();
      else rejoinedOther.resolve();
    }
    if (state === "unavailable") ready.reject(new Error("SDK subscription failed"));
  },
  onEvent(event) {
    if (event.kind === "message" && event.message.notice) {
      if (
        event.message.notice.type !== "resub" ||
        event.message.text !== "12 months!" ||
        !event.message.notice.system.startsWith("Ghost subscribed")
      )
        notification.reject(new Error("Notification normalization failed"));
      else notification.resolve();
      return;
    }
    if (event.kind === "message") {
      if (
        event.message.userId !== userId ||
        event.message.parts[0]?.kind !== "emote" ||
        event.message.badges[0]?.setId !== "subscriber" ||
        event.message.badges[0]?.version !== "12"
      )
        message.reject(new Error("Message normalization failed"));
      else message.resolve();
    }
    if (event.kind === "delete" && event.messageId === "fixture-message") deletion.resolve();
  },
});
try {
  await ready.promise;
  checkCreations(5);
  send("notification", {
    subscription: {
      id: "channel.chat.message",
      type: "channel.chat.message",
      version: "1",
      status: "enabled",
      condition: { broadcaster_user_id: channelId, user_id: userId },
      transport: { method: "websocket", session_id: "fixture-session" },
      created_at: new Date().toISOString(),
      cost: 0,
    },
    event: {
      broadcaster_user_id: channelId,
      broadcaster_user_login: "membera",
      broadcaster_user_name: "MemberA",
      chatter_user_id: userId,
      chatter_user_login: "ghost",
      chatter_user_name: "Ghost",
      message_id: "fixture-message",
      message: {
        text: "Kappa",
        fragments: [
          {
            type: "emote",
            text: "Kappa",
            emote: { id: "25", emote_set_id: "0", owner_id: "0", format: ["static"] },
            mention: null,
            cheermote: null,
          },
        ],
      },
      color: "#ffffff",
      badges: [{ set_id: "subscriber", id: "12", info: "16" }],
      message_type: "text",
      cheer: null,
      reply: null,
      channel_points_custom_reward_id: null,
    },
  });
  await message.promise;
  send("notification", {
    subscription: {
      id: "channel.chat.message_delete",
      type: "channel.chat.message_delete",
      version: "1",
      status: "enabled",
      condition: { broadcaster_user_id: channelId, user_id: userId },
      transport: { method: "websocket", session_id: "fixture-session" },
      created_at: new Date().toISOString(),
      cost: 0,
    },
    event: {
      broadcaster_user_id: channelId,
      broadcaster_user_login: "membera",
      broadcaster_user_name: "MemberA",
      target_user_id: userId,
      target_user_login: "ghost",
      target_user_name: "Ghost",
      message_id: "fixture-message",
    },
  });
  await deletion.promise;
  send("notification", {
    subscription: {
      id: "channel.chat.notification",
      type: "channel.chat.notification",
      version: "1",
      status: "enabled",
      condition: { broadcaster_user_id: channelId, user_id: userId },
      transport: { method: "websocket", session_id: "fixture-session" },
      created_at: new Date().toISOString(),
      cost: 0,
    },
    event: {
      broadcaster_user_id: channelId,
      broadcaster_user_login: "membera",
      broadcaster_user_name: "MemberA",
      chatter_user_id: userId,
      chatter_user_login: "ghost",
      chatter_user_name: "Ghost",
      chatter_is_anonymous: false,
      color: "",
      badges: [],
      system_message: "Ghost subscribed at Tier 1. They've subscribed for 12 months!",
      message_id: "fixture-notice",
      message: { text: "12 months!", fragments: [{ type: "text", text: "12 months!" }] },
      notice_type: "resub",
      resub: {
        cumulative_months: 12,
        duration_months: 0,
        streak_months: null,
        sub_tier: "1000",
        is_prime: false,
        is_gift: false,
        gifter_is_anonymous: null,
        gifter_user_id: null,
        gifter_user_name: null,
        gifter_user_login: null,
      },
    },
  });
  await wait("notification", notification.promise);
  reader.update([channelId, otherChannel]);
  await wait("dynamic join", joinedOther.promise);
  checkCreations(10);
  reader.update([channelId]);
  reader.update([channelId, otherChannel]);
  await wait("dynamic leave", removingOther.promise);
  checkCreations(10);
  allowRemoval.resolve();
  await wait("dynamic rejoin", rejoinedOther.promise);
  checkCreations(15);
  if (removals !== 5) throw new Error("Dynamic rejoin did not retire every old subscription");
  console.log(
    "PASS: Twurple/Bun WebSocket, explicit actor, native emote, deletion, and notification",
  );
} finally {
  reader.close();
  await closed.promise;
  await server.stop(true);
}
// The SDK's idle rate-limit timers outlive closed sockets; this standalone fixture owns its process lifetime.
process.exit(0);
