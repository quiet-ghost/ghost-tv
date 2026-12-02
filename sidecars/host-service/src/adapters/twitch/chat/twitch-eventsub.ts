import { ApiClient } from "@twurple/api";
import { getRawData } from "@twurple/common";
import { EventSubWsListener } from "@twurple/eventsub-ws";
import { z } from "zod";
import {
  twitchAnnouncementColorSchema,
  twitchChatEventSchema,
  twitchChatNoticeTypeSchema,
  twitchChatReply,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type { twitchChatIncomingSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type {
  TwitchChatIncoming,
  TwitchChatNotice,
  TwitchChatSource,
  TwitchChatStyle,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { createTwurpleUserAuth } from "../auth/twurple-user-auth";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { EventSubSessionCount } from "../eventsub/eventsub-session-count";
import { chatEventSubBudget } from "@ghost-stream/domain/twitch/chat/chat-reader-plan.ts";

const messageParts = z
  .array(
    z.object({
      type: z.string(),
      text: z.string().max(4096),
      emote: z.object({ id: z.string(), format: z.array(z.string()) }).nullish(),
      mention: z.object({ user_id: twitchUserIdSchema }).nullish(),
    }),
  )
  .max(500);

type MessagePart = z.infer<typeof messageParts>[number];
const toParts = (parts: readonly MessagePart[]): TwitchChatIncoming["parts"] =>
  parts.map((part) =>
    part.type === "emote" && part.emote
      ? {
          kind: "emote" as const,
          text: part.text,
          id: part.emote.id,
          animated: part.emote.format.includes("animated"),
        }
      : part.type === "mention" && part.mention
        ? { kind: "mention" as const, userId: part.mention.user_id, text: part.text }
        : part.type === "text"
          ? { kind: "text" as const, text: part.text }
          : { kind: "literal" as const, text: part.text },
  );

/** `message_type` values other than plain text, as the message's style. */
const styles = new Map<string, TwitchChatStyle>([
  ["channel_points_highlighted", "highlighted"],
  ["channel_points_sub_only", "sub_only"],
  ["user_intro", "intro"],
  ["power_ups_message_effect", "effect"],
  ["power_ups_gigantified_emote", "gigantified"],
]);
export const chatMessageStyle = (messageType: string): TwitchChatStyle | undefined =>
  styles.get(messageType);

const badgeList = z.array(z.object({ set_id: z.string(), id: z.string() })).max(30);
/** The fields of a `channel.chat.notification` event chat reads; Twitch's own sentence is `system_message`. */
const notificationEvent = z.object({
  broadcaster_user_id: twitchUserIdSchema,
  chatter_user_id: twitchUserIdSchema,
  chatter_user_login: z.string(),
  chatter_user_name: z.string(),
  color: z.string().nullish(),
  badges: badgeList,
  system_message: z.string().max(1000),
  message_id: z.string(),
  message: z.object({ text: z.string().max(4096), fragments: messageParts }),
  notice_type: z.string(),
  announcement: z.object({ color: z.string() }).nullish(),
  sub_gift: z.object({ community_gift_id: z.string().nullish() }).nullish(),
  shared_chat_announcement: z.object({ color: z.string() }).nullish(),
  shared_chat_sub_gift: z.object({ community_gift_id: z.string().nullish() }).nullish(),
  source_broadcaster_user_id: twitchUserIdSchema.nullish(),
  source_broadcaster_user_name: z.string().nullish(),
});

/**
 * A chat notification as a chat message with its notice, or `null` for one chat leaves out: a gift that is part of a
 * community gift (the community gift's own row stands for all of them). Unreadable payloads are `undefined`.
 */
export type ChatNotificationPayload = z.input<typeof notificationEvent>;
export function chatNotification(
  raw: ChatNotificationPayload,
): TwitchChatIncoming | null | undefined {
  const parsed = notificationEvent.safeParse(raw);
  if (!parsed.success) return undefined;
  const event = parsed.data;
  const type = event.notice_type.replace(/^shared_chat_/, "");
  const gift = event.sub_gift ?? event.shared_chat_sub_gift;
  if (type === "sub_gift" && gift?.community_gift_id) return null;
  const announcement = event.announcement ?? event.shared_chat_announcement;
  const notice: TwitchChatNotice =
    type === "announcement"
      ? {
          type: "announcement",
          color: twitchAnnouncementColorSchema
            .catch("primary")
            .parse(announcement?.color.toLowerCase()),
          system: event.system_message,
        }
      : {
          type: twitchChatNoticeTypeSchema.catch("other").parse(type),
          system: event.system_message,
        };
  return {
    id: event.message_id,
    channelId: event.broadcaster_user_id,
    userId: event.chatter_user_id,
    name: event.chatter_user_name,
    login: event.chatter_user_login,
    text: event.message.text,
    color: event.color || null,
    badges: event.badges.map((badge) => ({ setId: badge.set_id, version: badge.id })),
    parts: toParts(event.message.fragments),
    reply: null,
    source: event.source_broadcaster_user_id
      ? {
          channelId: event.source_broadcaster_user_id,
          name: event.source_broadcaster_user_name ?? event.source_broadcaster_user_id,
        }
      : null,
    notice,
  };
}

/** Message, delete, clear-user, clear and notification: a channel is live once all of them are. */
const { subscriptionsPerChannel, socketChannels } = chatEventSubBudget;

/**
 * Twurple owns WebSocket reconnection; this adapter forbids implicit account fallback and redacts SDK logs. Each
 * connection holds one EventSub session (Twurple's socket for the reader's user), counted under `count.holder`. The
 * socket carries at most `chatEventSubBudget.socketChannels` channels (Twitch's 300 subscriptions); a channel past
 * that, or one whose subscription Twitch refuses, is reported with `onRefused` before its `unavailable` state.
 */
export function createTwitchEventSubSource(
  clientId: string,
  count?: { readonly sessions: EventSubSessionCount; readonly holder: string },
): TwitchChatSource {
  return {
    connect(input) {
      let active = true;
      let open = false;
      const counted = (next: boolean) => {
        if (open === next) return;
        open = next;
        if (next) count?.sessions.opened(count.holder);
        else count?.sessions.closed(count.holder);
      };
      const authProvider = createTwurpleUserAuth(
        clientId,
        input.userId,
        input.account,
        () => active,
      );
      const logger = {
        minLevel: "error",
        custom: (level: number) => console.error("twitch_eventsub_sdk_failure", { level }),
      };
      const listener = new EventSubWsListener({
        apiClient: new ApiClient({ authProvider, logger }),
        logger,
      });
      type Subscription = { readonly id: string; stop(): void };
      type Group = { ready: Set<string>; subscriptions: Subscription[]; retiring: boolean };
      const groups = new Map<(typeof input.channels)[number], Group>();
      const creating = new WeakSet<Subscription>();
      const retired = new WeakSet<Subscription>();
      let wanted = new Set(input.channels);
      const state = (value: "gap" | "revoked" | "unavailable") => {
        if (active) for (const channel of groups.keys()) input.onState(channel, value);
      };
      const subscriptions = new Map<
        string,
        { channel: (typeof input.channels)[number]; ready: Set<string>; subscription: Subscription }
      >();
      const finishRetirement = (subscription: Subscription) => {
        if (!active) return;
        const registration = subscriptions.get(subscription.id);
        if (!registration || registration.subscription !== subscription) return;
        const group = groups.get(registration.channel);
        if (!group?.retiring) return;
        retired.add(subscription);
        if (group.subscriptions.every((entry) => retired.has(entry))) {
          groups.delete(registration.channel);
          for (const entry of group.subscriptions) subscriptions.delete(entry.id);
          for (const channel of wanted) if (!groups.has(channel)) add(channel);
        }
      };
      listener.onSubscriptionActivate((subscription) => creating.add(subscription));
      listener.onSubscriptionDeleteSuccess(finishRetirement);
      listener.onSubscriptionDeleteFailure((subscription) => {
        const registration = subscriptions.get(subscription.id);
        if (active && registration && wanted.has(registration.channel))
          input.onState(registration.channel, "unavailable");
      });
      listener.onUserSocketConnect(() => counted(true));
      listener.onUserSocketDisconnect(() => {
        counted(false);
        for (const group of groups.values()) group.ready.clear();
        state("gap");
      });
      listener.onRevoke((subscription) => {
        const registration = subscriptions.get(subscription.id);
        if (active && registration?.subscription === subscription) {
          registration.ready.delete(subscription.id);
          input.onState(registration.channel, "revoked");
        }
      });
      listener.onSubscriptionCreateFailure((subscription) => {
        creating.delete(subscription);
        const registration = subscriptions.get(subscription.id);
        if (active && registration?.subscription === subscription) {
          if (groups.get(registration.channel)?.retiring) {
            finishRetirement(subscription);
            return;
          }
          registration.ready.delete(subscription.id);
          input.onRefused?.(registration.channel);
          input.onState(registration.channel, "unavailable");
        }
      });
      listener.onSubscriptionCreateSuccess((subscription) => {
        creating.delete(subscription);
        if (!active) return;
        const registration = subscriptions.get(subscription.id);
        if (registration?.subscription === subscription) {
          if (groups.get(registration.channel)?.retiring) {
            subscription.stop();
            return;
          }
          registration.ready.add(subscription.id);
          if (registration.ready.size === subscriptionsPerChannel)
            input.onState(registration.channel, "live");
        }
      });
      const emit = (event: z.input<typeof twitchChatEventSchema>) => {
        const parsed = twitchChatEventSchema.safeParse(event);
        if (active && parsed.success) input.onEvent(parsed.data);
        else if (active) state("unavailable");
      };
      const add = (channel: (typeof input.channels)[number]) => {
        if (groups.has(channel)) return;
        if (groups.size >= socketChannels) {
          input.onRefused?.(channel);
          input.onState(channel, "unavailable");
          return;
        }
        const group: Group = { ready: new Set<string>(), subscriptions: [], retiring: false };
        groups.set(channel, group);
        input.onState(channel, "connecting");
        const current = () => active && !group.retiring && groups.get(channel) === group;
        const created = [
          listener.onChannelChatMessage(channel, input.userId, (event) => {
            if (!current()) return;
            try {
              const parts = messageParts.safeParse(event.messageParts);
              if (!parts.success) {
                state("unavailable");
                return;
              }
              const message: z.input<typeof twitchChatIncomingSchema> = {
                id: event.messageId,
                channelId: event.broadcasterId,
                userId: event.chatterId,
                name: event.chatterDisplayName,
                login: event.chatterName,
                text: event.messageText,
                color: event.color,
                badges: Object.entries(event.badges).map(([setId, version]) => {
                  // Twitch's badge `info` carries cumulative subscribed months for these sets only.
                  const months =
                    setId === "subscriber" || setId === "founder"
                      ? Number(event.getBadgeInfo(setId))
                      : Number.NaN;
                  return Number.isSafeInteger(months) && months > 0
                    ? { setId, version, months }
                    : { setId, version };
                }),
                reply: event.parentMessageId
                  ? twitchChatReply({
                      messageId: event.parentMessageId,
                      userId: event.parentMessageUserId,
                      name:
                        event.parentMessageUserDisplayName ??
                        event.parentMessageUserName ??
                        "Unknown user",
                      login: event.parentMessageUserName,
                      text: event.parentMessageText,
                    })
                  : null,
                source: event.sourceBroadcasterId
                  ? {
                      channelId: event.sourceBroadcasterId,
                      name: event.sourceBroadcasterDisplayName ?? event.sourceBroadcasterId,
                    }
                  : null,
                parts: toParts(parts.data),
              };
              const style = chatMessageStyle(event.messageType);
              if (style) message.style = style;
              if (event.isCheer && event.bits > 0) message.bits = event.bits;
              if (event.rewardId) message.rewardId = event.rewardId;
              emit({ kind: "message", message });
            } catch {
              state("unavailable");
            }
          }),
          listener.onChannelChatMessageDelete(
            channel,
            input.userId,
            (event) =>
              current() &&
              emit({ kind: "delete", channelId: event.broadcasterId, messageId: event.messageId }),
          ),
          listener.onChannelChatClearUserMessages(
            channel,
            input.userId,
            (event) =>
              current() &&
              emit({
                kind: "clear_user",
                channelId: event.broadcasterId,
                userId: event.userId,
                login: event.userName,
                name: event.userDisplayName,
              }),
          ),
          listener.onChannelChatNotification(channel, input.userId, (event) => {
            if (!current()) return;
            const message = chatNotification(getRawData(event));
            if (message === undefined) state("unavailable");
            else if (message) emit({ kind: "message", message });
          }),
          listener.onChannelChatClear(
            channel,
            input.userId,
            (event) => current() && emit({ kind: "clear", channelId: event.broadcasterId }),
          ),
        ];
        group.subscriptions = created;
        for (const subscription of created)
          subscriptions.set(subscription.id, { channel, ready: group.ready, subscription });
      };
      const update = (channels: readonly (typeof input.channels)[number][]) => {
        if (!active) return;
        wanted = new Set(channels);
        for (const [channel, group] of groups)
          if (!wanted.has(channel) && !group.retiring) {
            group.retiring = true;
            for (const subscription of group.subscriptions) {
              const pending = creating.has(subscription) || group.ready.has(subscription.id);
              subscription.stop();
              if (!pending) finishRetirement(subscription);
            }
          }
        for (const channel of channels) add(channel);
      };
      update(input.channels);
      listener.start();
      return {
        update,
        close() {
          active = false;
          listener.stop();
          counted(false);
          wanted.clear();
          groups.clear();
          subscriptions.clear();
        },
      };
    },
  };
}
