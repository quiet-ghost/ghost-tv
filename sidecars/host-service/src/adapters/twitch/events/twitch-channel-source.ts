import { z } from "zod";
import {
  twitchChannelEventSchema,
  twitchEventTimeSchema,
} from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import type { TwitchChannelSource } from "@ghost-stream/domain/twitch/events/twitch-channel-source.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { EventSubAttachment, EventSubSessions } from "../eventsub/eventsub-session";

const subscriptionTypes = ["channel.chat.message", "channel.ban", "channel.unban"] as const;
const requiredScopes = ["user:read:chat", "channel:moderate"];
const messageSchema = z.object({
  broadcaster_user_id: twitchUserIdSchema,
  source_broadcaster_user_id: twitchUserIdSchema.nullish(),
  chatter_user_id: twitchUserIdSchema,
  chatter_user_name: z.string().min(1).max(100),
  message_id: z.string().min(1).max(128),
  message: z.object({ text: z.string().max(4096) }),
});
const moderationSchema = z.object({
  broadcaster_user_id: twitchUserIdSchema,
  user_id: twitchUserIdSchema,
  user_name: z.string().min(1).max(100),
  is_permanent: z.boolean().optional(),
  banned_at: twitchEventTimeSchema.optional(),
});

/**
 * A narrow EventSub owner feed preserves ordering metadata and permanent-ban identity that chat callbacks cannot supply.
 * It needs every subscription: one Twitch refuses, a revocation or an unreadable payload reports `unavailable`, deletes
 * this feed's subscriptions and subscribes again after a backoff, so collectors record the gap. On a shared session
 * this never touches the other consumers' subscriptions.
 */
export function createTwitchChannelSource(sessions: EventSubSessions): TwitchChannelSource {
  return {
    connect(input) {
      const channel = input.channelId;
      const attachment: EventSubAttachment = sessions.session().attach({
        name: "collection",
        require: "all",
        retry: true,
        subscriptions: subscriptionTypes.map((type) => ({
          type,
          version: "1",
          condition:
            type === "channel.chat.message"
              ? { broadcaster_user_id: channel, user_id: channel }
              : { broadcaster_user_id: channel },
        })),
        async token(force) {
          const authorized = await input.account(force);
          if (!authorized.ok) return authorized;
          const { identity, tokens } = authorized.value;
          return identity.userId === channel &&
            requiredScopes.every((scope) => identity.scopes.includes(scope))
            ? LedgerResult.ok(tokens.accessToken)
            : LedgerResult.error(
                "access_denied",
                "Collection needs the channel owner's own grant with user:read:chat and channel:moderate.",
              );
        },
        onState: (state) => input.onState(state.kind),
        onNotification(notification) {
          const at = twitchEventTimeSchema.safeParse(notification.timestamp);
          if (!at.success) {
            attachment.fail("unavailable");
            return;
          }
          if (notification.request.type === "channel.chat.message") {
            // Messages count only once ban monitoring is subscribed too; bans are never dropped.
            if (notification.phase !== "live") return;
            const message = messageSchema.safeParse(notification.event);
            if (!message.success || message.data.broadcaster_user_id !== channel) {
              attachment.fail("unavailable");
              return;
            }
            input.onEvent(
              twitchChannelEventSchema.parse({
                kind: "message",
                channelId: channel,
                sourceChannelId: message.data.source_broadcaster_user_id ?? channel,
                viewerId: message.data.chatter_user_id,
                name: message.data.chatter_user_name,
                order: { at: at.data, id: message.data.message_id },
                text: message.data.message.text,
              }),
            );
            return;
          }
          const moderation = moderationSchema.safeParse(notification.event);
          const ban = notification.request.type === "channel.ban";
          if (
            !moderation.success ||
            moderation.data.broadcaster_user_id !== channel ||
            (ban &&
              (moderation.data.is_permanent === undefined ||
                moderation.data.banned_at === undefined))
          ) {
            attachment.fail("unavailable");
            return;
          }
          if (ban && !moderation.data.is_permanent) return;
          input.onEvent(
            twitchChannelEventSchema.parse({
              kind: "moderation",
              action: ban ? "ban" : "unban",
              channelId: channel,
              viewerId: moderation.data.user_id,
              name: moderation.data.user_name,
              order: {
                at: ban ? (moderation.data.banned_at ?? at.data) : at.data,
                id: notification.messageId,
              },
            }),
          );
        },
      });
      return { close: () => attachment.close() };
    },
  };
}
