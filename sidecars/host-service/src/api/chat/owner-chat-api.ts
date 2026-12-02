import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import { z } from "zod";
import { ownerChatMonitorInputSchema } from "@ghost-stream/domain/host/owner-chat.ts";
import { ownerChatMonitorOrderSchema } from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import type { OwnerChatChannel } from "@ghost-stream/domain/host/owner-chat.ts";
import { chatChannelLoginSchema } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import {
  chatHistoryQuerySchema,
  chatLogQuerySchema,
} from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import {
  chatLoggingSchema,
  chatPreferencesInputSchema,
} from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchSendInputSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchChatSnapshot } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { TwitchChatFrame } from "@ghost-stream/domain/twitch/chat/twitch-chat-frame.ts";
import type { OwnerChat } from "../../server/owner-twitch-runtime";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Open chat streams per service; the desktop client needs one. */
const maxStreams = 8;
const respond = <T>(result: LedgerResult<T>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);

/**
 * Owner-only chat on this device's own service (`/api/chat`): channels, an SSE stream of chat frames (a full snapshot
 * per channel, then deltas), emotes, preferences, user cards, saved logs, history and sending. Members' chat runs on
 * their own devices, never through a host.
 */
export function createOwnerChatApi(chat: OwnerChat | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  let streams = 0;
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Chat runs with your own Twitch sign-in on your own device. Nothing was read.",
      });
    if (!chat)
      return ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Chat needs the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID).",
      });
    await next();
  });
  if (!chat) return app;
  app.get("/channels", () => respond(chat.channels()));
  app.get("/monitored", () => respond(chat.monitored()));
  app.post("/monitored", async (context) => {
    const input = ownerChatMonitorInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Enter a Twitch username of 1–25 letters, numbers or underscores. Nothing was added.",
      });
    return respond(await chat.monitor(input.data.login));
  });
  app.delete("/monitored/:channelId", (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Choose an added channel to remove. Nothing changed.",
      });
    return respond(chat.unmonitor(channel.data));
  });
  app.put("/monitored/order", async (context) => {
    const input = ownerChatMonitorOrderSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Send the added channels' IDs in their new order. Nothing moved.",
      });
    return respond(chat.reorder(input.data.channelIds));
  });
  app.get("/status", async (context) => {
    if (Object.keys(context.req.query()).length)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "The chat status takes no options. Nothing was read.",
      });
    return respond(await chat.status());
  });
  app.get("/modes/:channelId", async (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success || Object.keys(context.req.query()).length)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Chat modes take only a Twitch channel ID. Nothing was read.",
      });
    return respond(await chat.modes(channel.data));
  });
  app.get("/chatters/:channelId", async (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    const query = z
      .strictObject({ after: z.string().min(1).max(2048).optional() })
      .safeParse(context.req.query());
    if (!channel.success || !query.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Chatters take a Twitch channel ID and, for later pages, a page cursor. Nothing was read.",
      });
    return respond(await chat.chatters(channel.data, query.data.after ?? null));
  });
  app.get("/users/:login", async (context) => {
    const login = chatChannelLoginSchema.safeParse(context.req.param("login"));
    if (!login.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Enter a Twitch username of 1–25 letters, numbers or underscores. Nothing was read.",
      });
    return respond(await chat.user(login.data));
  });
  app.get("/users/:channelId/:userId/card", async (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    const user = twitchUserIdSchema.safeParse(context.req.param("userId"));
    const query = z
      .strictObject({ fresh: z.literal("1").optional() })
      .safeParse(context.req.query());
    if (!channel.success || !user.success || !query.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "A user card takes a Twitch channel ID, a user ID and optionally fresh=1. Nothing was read.",
      });
    return respond(await chat.card(channel.data, user.data, query.data.fresh === "1"));
  });
  app.get("/logs/status", () => respond(chat.logStatus()));
  app.put("/logs/policy", async (context) => {
    const policy = chatLoggingSchema.safeParse(await context.req.json().catch(() => null));
    if (!policy.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Turn saved logs on or off, keep them for 1, 7, 30 or 90 days or forever, up to 256 MB, 1 GB, 5 GB, 20 GB or until the disk is nearly full, for all channels or chosen ones (each named once). Nothing changed.",
      });
    return respond(chat.setLogging(policy.data));
  });
  app.get("/preferences", () => respond(chat.preferences()));
  app.put("/preferences", async (context) => {
    const input = chatPreferencesInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: `Chat settings were not saved: ${input.error.issues[0]?.message ?? "they are not valid"}. Nothing changed.`,
      });
    return respond(chat.savePreferences(input.data.expectedRevision, input.data.preferences));
  });
  app.get("/logs", (context) => {
    const query = chatLogQuerySchema.safeParse(context.req.query());
    if (!query.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Search saved logs by channel ID, a username of up to 25 characters and up to 300 characters of text.",
      });
    return respond(chat.logs(query.data));
  });
  app.get("/history/:channelId", async (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    const query = chatHistoryQuerySchema.safeParse(context.req.query());
    if (!channel.success || !query.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Earlier messages take a Twitch channel ID and, optionally, the oldest shown message's ID and time (beforeId, beforeAt) and a limit of 1–500. Nothing was read.",
      });
    return respond(await chat.history(channel.data, query.data));
  });
  app.delete("/logs", () => respond(chat.clearLogs({ kind: "all" })));
  app.delete("/logs/:channelId", (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Choose a channel whose saved logs to delete. Nothing was deleted.",
      });
    return respond(chat.clearLogs({ kind: "channel", channelId: channel.data }));
  });
  app.post("/messages", async (context) => {
    const input = twitchSendInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Choose a channel and write a message of 1–500 characters. Nothing was sent.",
      });
    return respond(await chat.send(input.data));
  });
  app.get("/badges/:channelId", async (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success || Object.keys(context.req.query()).length)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Badge requests take only a Twitch channel ID. Nothing was read.",
      });
    return respond(await chat.badges(channel.data));
  });
  app.get("/emotes/:channelId", async (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success || Object.keys(context.req.query()).length)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Emote requests take only a Twitch channel ID. Nothing was read.",
      });
    return respond(await chat.emotes(channel.data));
  });
  app.get("/events", (context) => {
    const query = z
      .strictObject({ channelId: twitchUserIdSchema.optional() })
      .safeParse(context.req.query());
    if (!query.success)
      return ledgerFailureResponse({ code: "invalid_input", message: "Choose a Twitch channel." });
    const first = chat.channels();
    if (!first.ok) return ledgerFailureResponse(first.error);
    if (streams >= maxStreams)
      return ledgerFailureResponse({
        code: "request_failed",
        message: "Too many chat views are open. Close one and retry.",
      });
    streams++;
    return streamSSE(
      context,
      async (stream) => {
        const previous = new Map<string, TwitchChatSnapshot>();
        let listed = "";
        let heartbeat = 0;
        try {
          while (!stream.aborted) {
            const channels = chat.channels();
            if (!channels.ok) {
              await stream.writeSSE({
                event: "unavailable",
                data: JSON.stringify({ message: channels.error.message }),
              });
              return;
            }
            const shown: readonly OwnerChatChannel[] = query.data.channelId
              ? channels.value.filter((channel) => channel.userId === query.data.channelId)
              : channels.value;
            const serialized = JSON.stringify(shown);
            if (serialized !== listed) {
              await stream.writeSSE({ event: "channels", data: serialized });
              listed = serialized;
              for (const id of previous.keys())
                if (!shown.some((channel) => channel.userId === id)) previous.delete(id);
            }
            for (const channel of shown) {
              const snapshot = chat.snapshot(channel.userId);
              if (!snapshot.ok) continue;
              const old = previous.get(channel.userId);
              if (
                old &&
                old.epoch === snapshot.value.epoch &&
                old.revision === snapshot.value.revision
              )
                continue;
              await stream.writeSSE({
                event: "chat",
                data: JSON.stringify(TwitchChatFrame.between(old ?? null, snapshot.value)),
              });
              previous.set(channel.userId, snapshot.value);
            }
            if (performance.now() >= heartbeat) {
              await stream.writeSSE({ event: "heartbeat", data: "{}" });
              heartbeat = performance.now() + 15_000;
            }
            await stream.sleep(250);
          }
        } finally {
          streams--;
        }
      },
      async () => {
        console.error("owner_chat_stream_failure");
      },
    );
  });
  return app;
}
