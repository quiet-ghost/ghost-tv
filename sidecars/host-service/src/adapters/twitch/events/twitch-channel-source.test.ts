import { expect, it } from "bun:test";
import type { ServerWebSocket } from "bun";
import { z } from "zod";
import { createTwitchChannelSource } from "./twitch-channel-source";
import { EventSubSessions } from "../eventsub/eventsub-session";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchChannelEvent } from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const ownerId = twitchUserIdSchema.parse("202");
const viewerId = twitchUserIdSchema.parse("901");
const owner: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "membera",
    scopes: ["user:read:chat", "channel:moderate"],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "owner-refresh" },
  account: {
    userId: ownerId,
    login: "membera",
    scopes: ["user:read:chat", "channel:moderate"],
    expiresAt: 10000,
    validatedAt: 0,
    revision: "acbfe453-3f07-4447-8e34-eb605626d934",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
const subscriptionSchema = z.object({
  type: z.enum(["channel.chat.message", "channel.ban", "channel.unban"]),
  version: z.literal("1"),
  condition: z.object({ broadcaster_user_id: z.string(), user_id: z.string().optional() }),
  transport: z.object({ method: z.literal("websocket"), session_id: z.string() }),
});
const payloadSchema = z.record(z.string(), z.json());
type Payload = z.infer<typeof payloadSchema>;

it("preserves nanosecond ordering, distinguishes permanent bans, hands over sockets, and reconnects after real loss", async () => {
  let socket: ServerWebSocket<{ session: number }> | null = null;
  let opens = 0;
  let live = 0;
  const ready = Promise.withResolvers<void>();
  const handedOver = Promise.withResolvers<void>();
  const reconnected = Promise.withResolvers<void>();
  const received = Promise.withResolvers<void>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Collector fixture timed out")), 5000);
  const requests: z.infer<typeof subscriptionSchema>[] = [];
  const events: TwitchChannelEvent[] = [];
  const states: string[] = [];
  const send = (type: string, payload: Payload, at = "2026-09-23T10:00:01.123456789Z") => {
    if (!socket) throw new Error("No fixture socket");
    socket.send(
      JSON.stringify({
        metadata: { message_id: crypto.randomUUID(), message_type: type, message_timestamp: at },
        payload,
      }),
    );
  };
  const server = Bun.serve<{ session: number }>({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request, listener) {
      if (listener.upgrade(request, { data: { session: ++opens } })) return;
      return new Response(null, { status: 400 });
    },
    websocket: {
      open(connection) {
        socket = connection;
        send("session_welcome", {
          session: { id: `session-${connection.data.session}`, keepalive_timeout_seconds: 10 },
        });
        if (connection.data.session === 2) handedOver.resolve();
      },
      message() {
        deadline.reject(new Error("Collector sent application data upstream"));
      },
    },
  });
  const source = createTwitchChannelSource(
    EventSubSessions.dedicated({
      clientId: "fixture-app",
      fetcher: async (request) => {
        expect(request.headers.get("Authorization")).toBe("Bearer owner-token");
        const subscription = subscriptionSchema.parse(await request.json());
        expect(subscription.condition.broadcaster_user_id).toBe(ownerId);
        expect(subscription.condition.user_id).toBe(
          subscription.type === "channel.chat.message" ? ownerId : undefined,
        );
        requests.push(subscription);
        return Response.json(
          { data: [{ id: crypto.randomUUID(), status: "enabled" }] },
          { status: 202 },
        );
      },
      initialUrl: `ws://127.0.0.1:${server.port}/ws`,
    }),
  );
  const connection = source.connect({
    channelId: ownerId,
    account: async () => LedgerResult.ok(owner),
    onState(state) {
      states.push(state);
      if (state === "live") {
        live++;
        if (live === 1) ready.resolve();
        else reconnected.resolve();
      }
    },
    onEvent(event) {
      events.push(event);
      if (events.length === 3) received.resolve();
    },
  });
  const notification = (
    type: "channel.chat.message" | "channel.ban" | "channel.unban",
    event: Payload,
  ) => ({
    subscription: {
      type,
      version: "1",
      condition:
        type === "channel.chat.message"
          ? { broadcaster_user_id: ownerId, user_id: ownerId }
          : { broadcaster_user_id: ownerId },
    },
    event,
  });
  try {
    await Promise.race([ready.promise, deadline.promise]);
    send(
      "notification",
      notification("channel.chat.message", {
        broadcaster_user_id: ownerId,
        source_broadcaster_user_id: null,
        chatter_user_id: viewerId,
        chatter_user_name: "Viewer",
        message_id: "message-original",
        message: { text: "!Wanted" },
      }),
    );
    send(
      "notification",
      notification("channel.ban", {
        broadcaster_user_id: ownerId,
        user_id: viewerId,
        user_name: "Viewer",
        is_permanent: false,
        banned_at: "2026-09-23T10:00:02Z",
      }),
    );
    send(
      "notification",
      notification("channel.ban", {
        broadcaster_user_id: ownerId,
        user_id: viewerId,
        user_name: "Viewer",
        is_permanent: true,
        banned_at: "2026-09-23T10:00:03.12345678Z",
      }),
    );
    send("session_reconnect", {
      session: { reconnect_url: `ws://127.0.0.1:${server.port}/ws?handover=1` },
    });
    await Promise.race([handedOver.promise, deadline.promise]);
    send(
      "notification",
      notification("channel.unban", {
        broadcaster_user_id: ownerId,
        user_id: viewerId,
        user_name: "Viewer",
      }),
      "2026-09-23T10:00:04Z",
    );
    await Promise.race([received.promise, deadline.promise]);
    expect(events).toHaveLength(3);
    expect(events[0]?.order.at).toBe("2026-09-23T10:00:01.123456789Z");
    expect(events[1]).toMatchObject({
      kind: "moderation",
      action: "ban",
      order: { at: "2026-09-23T10:00:03.123456780Z" },
    });
    expect(events[2]).toMatchObject({ kind: "moderation", action: "unban" });
    expect(requests).toHaveLength(3);
    expect(states).not.toContain("gap");
    const disconnect = () => {
      if (!socket) throw new Error("Missing socket");
      socket.close();
    };
    disconnect();
    await Promise.race([reconnected.promise, deadline.promise]);
    expect(requests).toHaveLength(6);
    expect(states).toContain("gap");
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await server.stop(true);
  }
}, 10_000);
