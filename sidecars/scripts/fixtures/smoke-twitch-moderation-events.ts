import { z } from "zod";
import type { ServerWebSocket } from "bun";
import { createTwitchModerationEvents } from "@ghost-stream/service/adapters/twitch/moderation/twitch-moderation-events.ts";
import { EventSubSessions } from "@ghost-stream/service/adapters/twitch/eventsub/eventsub-session.ts";
import { TwitchModeration } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const actor = twitchUserIdSchema.parse("101");
const channel = twitchUserIdSchema.parse("202");
const subscriptionSchema = z.object({
  type: z.string(),
  version: z.string(),
  condition: z.object({
    broadcaster_user_id: z.literal(channel),
    moderator_user_id: z.literal(actor),
  }),
  transport: z.object({ method: z.literal("websocket"), session_id: z.string() }),
});
const payloadSchema = z.record(z.string(), z.json());
const ready = Promise.withResolvers<void>();
const received = Promise.withResolvers<void>();
const closed = Promise.withResolvers<void>();
const groups = new Set<string>();
const events = new Set<string>();
const versions = new Map<string, string>();
let socket: ServerWebSocket<{ kind: "fixture" }> | null = null;
const send = (type: string, payload: z.infer<typeof payloadSchema>) => {
  if (!socket) throw new Error("Private fixture socket missing");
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
/** Helix is answered in-process; nothing reaches Twitch. */
const helix = async (request: Request) => {
  if (request.headers.get("Authorization") !== "Bearer fixture-ghost")
    throw new Error("Private subscription borrowed another actor");
  const body = subscriptionSchema.parse(await request.json());
  versions.set(body.type, body.version);
  return Response.json(
    {
      data: [
        {
          ...body,
          id: body.type,
          status: "enabled",
          created_at: new Date().toISOString(),
          cost: 0,
        },
      ],
      total: versions.size,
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
};
const server = Bun.serve<{ kind: "fixture" }>({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request, listener) {
    if (
      new URL(request.url).pathname === "/ws" &&
      listener.upgrade(request, { data: { kind: "fixture" } })
    )
      return;
    return new Response(null, { status: 404 });
  },
  websocket: {
    open(connection) {
      socket = connection;
      send("session_welcome", {
        session: {
          id: "private-session",
          status: "connected",
          connected_at: new Date().toISOString(),
          keepalive_timeout_seconds: 10,
          reconnect_url: null,
        },
      });
    },
    message() {
      throw new Error("Unexpected outbound private data");
    },
    close() {
      closed.resolve();
    },
  },
});
const reader = createTwitchModerationEvents(
  EventSubSessions.dedicated({
    clientId: "fixture-app",
    fetcher: helix,
    initialUrl: `ws://127.0.0.1:${server.port}/ws`,
  }),
  () => new Date().toISOString(),
  () => crypto.randomUUID(),
).connect({
  userId: actor,
  channels: [{ channelId: channel, features: ["automod", "suspicious", "activity"] }],
  account: async () =>
    LedgerResult.ok({
      identity: {
        userId: actor,
        actor: LedgerActor.owner,
        login: "ghost",
        scopes: TwitchModeration.requestedScopes,
        expiresInSeconds: 3600,
      },
      tokens: { accessToken: "fixture-ghost", refreshToken: "fixture-refresh" },
      account: {
        userId: actor,
        login: "ghost",
        scopes: [...TwitchModeration.requestedScopes],
        expiresAt: Date.now() + 3600_000,
        validatedAt: Date.now(),
        revision: crypto.randomUUID(),
        tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
      },
    }),
  onState(_channel, feature, state) {
    if (state === "live") {
      groups.add(feature);
      if (groups.size === 3) ready.resolve();
    }
    if (state === "unavailable")
      ready.reject(new Error("Private EventSub subscription unavailable"));
  },
  onEvent(event) {
    if (event.kind === "hold" && event.message.category !== "aggressive")
      received.reject(new Error("AutoMod category was not kept"));
    events.add(event.kind);
    if (events.size === 5) received.resolve();
  },
});
const notify = (type: string, event: z.infer<typeof payloadSchema>) =>
  send("notification", {
    subscription: {
      id: type,
      type,
      version: versions.get(type) ?? "1",
      status: "enabled",
      condition: { broadcaster_user_id: channel, moderator_user_id: actor },
      transport: { method: "websocket", session_id: "private-session" },
      created_at: new Date().toISOString(),
      cost: 0,
    },
    event,
  });
try {
  await ready.promise;
  if (versions.get("channel.moderate") !== "2" || versions.size !== 5)
    throw new Error("Private EventSub feature version mismatch");
  const common = {
    broadcaster_user_id: channel,
    broadcaster_user_login: "membera",
    broadcaster_user_name: "MemberA",
    user_id: "900",
    user_login: "viewer",
    user_name: "Viewer",
    moderator_user_id: actor,
    moderator_user_login: "ghost",
    moderator_user_name: "Ghost",
  };
  notify("automod.message.hold", {
    ...common,
    message_id: "held-1",
    reason: "automod",
    held_at: new Date().toISOString(),
    message: { text: "PRIVATE held", fragments: [] },
    automod: { category: "aggressive", level: 1, boundaries: [] },
    blocked_term: null,
  });
  notify("automod.message.update", {
    ...common,
    message_id: "held-1",
    reason: "automod",
    status: "approved",
    held_at: new Date().toISOString(),
    message: { text: "PRIVATE held", fragments: [] },
    automod: null,
    blocked_term: null,
  });
  notify("channel.suspicious_user.message", {
    ...common,
    low_trust_status: "restricted",
    shared_ban_channel_ids: [],
    types: ["ban_evader"],
    ban_evasion_evaluation: "likely",
    message: { message_id: "suspect-1", text: "PRIVATE restricted", fragments: [] },
  });
  notify("channel.suspicious_user.update", { ...common, low_trust_status: "none" });
  notify("channel.moderate", {
    ...common,
    source_broadcaster_user_id: channel,
    source_broadcaster_user_login: "membera",
    source_broadcaster_user_name: "MemberA",
    action: "ban",
    ban: { user_id: "900", user_login: "viewer", user_name: "Viewer", reason: "Spam" },
  });
  await received.promise;
  console.log(
    "PASS: private EventSub actor, AutoMod v2, suspicious users, moderation v2 and socket shutdown",
  );
} finally {
  reader.close();
  await closed.promise;
  await server.stop(true);
}
process.exit(0);
