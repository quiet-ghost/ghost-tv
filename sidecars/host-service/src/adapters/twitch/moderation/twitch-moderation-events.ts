import { z } from "zod";
import { twitchPrivateEventSchema } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import { twitchChatModeratedSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type { TwitchChatModerated } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type {
  TwitchModerationEventSource,
  TwitchPrivateFeature,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type {
  EventSubAttachment,
  EventSubNotification,
  EventSubSessions,
} from "../eventsub/eventsub-session";

/** The subscriptions behind each private feed; `channel.moderate` v2 also reports warnings and shared-chat actions. */
const featureSubscriptions = {
  automod: [
    { type: "automod.message.hold", version: "2" },
    { type: "automod.message.update", version: "2" },
  ],
  suspicious: [
    { type: "channel.suspicious_user.message", version: "1" },
    { type: "channel.suspicious_user.update", version: "1" },
  ],
  activity: [{ type: "channel.moderate", version: "2" }],
} as const satisfies Record<TwitchPrivateFeature, readonly { type: string; version: string }[]>;

const user = z.string().max(100);
const heldEvent = z.object({
  broadcaster_user_id: z.string(),
  user_id: z.string(),
  user_name: user,
  message_id: z.string(),
  message: z.object({ text: z.string() }),
  reason: z.string(),
  automod: z.object({ category: user }).nullish(),
  held_at: z.string(),
});
const resolvedEvent = z.object({ broadcaster_user_id: z.string(), message_id: z.string() });
const suspiciousEvent = z.object({
  broadcaster_user_id: z.string(),
  user_id: z.string(),
  user_name: user,
  low_trust_status: z.string(),
  message: z.object({ message_id: z.string(), text: z.string() }),
});
const treatmentEvent = z.object({
  broadcaster_user_id: z.string(),
  user_id: z.string(),
  low_trust_status: z.string(),
});
const moderateEvent = z
  .object({
    broadcaster_user_id: z.string(),
    action: z.string(),
    moderator_user_name: z.string(),
  })
  .loose();
const targetEvent = z.object({ user_name: user });
/** Unban-request decisions carry their user under `unban_request`; every other action under its own name. */
const targetKey = (action: string) =>
  action === "approve_unban_request" || action === "deny_unban_request" ? "unban_request" : action;

const sanctioned = z.object({
  user_id: z.string(),
  user_login: z.string(),
  user_name: z.string(),
  reason: z.string().nullish(),
});
const sanctionEvent = z.object({
  broadcaster_user_id: z.string(),
  moderator_user_name: z.string(),
  action: z.string(),
  ban: sanctioned.nullish(),
  timeout: sanctioned.extend({ expires_at: z.string() }).nullish(),
});

/**
 * A timeout or ban from a `channel.moderate` event, as chat shows it beside the channel's messages (who, for how long,
 * by whom, why); `null` for every other action or an unreadable one. The timeout's length is rounded from Twitch's
 * expiry to whole seconds after `now`.
 */
export function chatSanction(
  notification: EventSubNotification,
  now: number,
): { readonly channelId: string; readonly moderated: TwitchChatModerated } | null {
  if (notification.request.type !== "channel.moderate") return null;
  const parsed = sanctionEvent.safeParse(notification.event);
  if (!parsed.success) return null;
  const { data } = parsed;
  const target = data.action === "ban" ? data.ban : data.action === "timeout" ? data.timeout : null;
  if (!target) return null;
  const head = {
    userId: target.user_id,
    login: target.user_login,
    name: target.user_name,
    moderator: data.moderator_user_name,
    reason: target.reason || null,
  };
  const expires = data.timeout ? Date.parse(data.timeout.expires_at) : Number.NaN;
  const moderated = twitchChatModeratedSchema.safeParse(
    data.action === "ban"
      ? { kind: "ban", ...head }
      : { kind: "timeout", ...head, seconds: Math.max(1, Math.round((expires - now) / 1000)) },
  );
  return moderated.success
    ? { channelId: data.broadcaster_user_id, moderated: moderated.data }
    : null;
}

/** A private event in Ledger terms, or `null` when Twitch's payload is not readable. */
function privateEvent(
  notification: EventSubNotification,
  now: () => string,
  id: () => string,
): z.input<typeof twitchPrivateEventSchema> | null {
  const { event } = notification;
  switch (notification.request.type) {
    case "automod.message.hold": {
      const held = heldEvent.safeParse(event);
      const heldAt = held.success ? new Date(held.data.held_at) : null;
      if (!held.success || !heldAt || !Number.isFinite(heldAt.getTime())) return null;
      return {
        kind: "hold",
        channelId: held.data.broadcaster_user_id,
        message: {
          id: held.data.message_id,
          userId: held.data.user_id,
          name: held.data.user_name,
          text: held.data.message.text,
          reason: held.data.reason,
          category: held.data.automod?.category ?? null,
          heldAt: heldAt.toISOString(),
        },
      };
    }
    case "automod.message.update": {
      const resolved = resolvedEvent.safeParse(event);
      return resolved.success
        ? {
            kind: "resolve",
            channelId: resolved.data.broadcaster_user_id,
            messageId: resolved.data.message_id,
          }
        : null;
    }
    case "channel.suspicious_user.message": {
      const suspicious = suspiciousEvent.safeParse(event);
      return suspicious.success
        ? {
            kind: "suspicious",
            channelId: suspicious.data.broadcaster_user_id,
            message: {
              id: suspicious.data.message.message_id,
              userId: suspicious.data.user_id,
              name: suspicious.data.user_name,
              text: suspicious.data.message.text,
              status: suspicious.data.low_trust_status,
            },
          }
        : null;
    }
    case "channel.suspicious_user.update": {
      const treatment = treatmentEvent.safeParse(event);
      return treatment.success
        ? {
            kind: "treatment",
            channelId: treatment.data.broadcaster_user_id,
            userId: treatment.data.user_id,
            status: treatment.data.low_trust_status,
          }
        : null;
    }
    case "channel.moderate": {
      const moderated = moderateEvent.safeParse(event);
      if (!moderated.success) return null;
      const target = targetEvent.safeParse(moderated.data[targetKey(moderated.data.action)]);
      return {
        kind: "activity",
        channelId: moderated.data.broadcaster_user_id,
        event: {
          id: id(),
          action: moderated.data.action,
          moderator: moderated.data.moderator_user_name,
          target: target.success ? target.data.user_name : null,
          at: now(),
        },
      };
    }
    default:
      return null;
  }
}

/**
 * AutoMod, suspicious-user messages, and moderation activity never enter the public chat reader. Each channel's feed is
 * one consumer of the actor's EventSub session, subscribed with the actor's own token as moderator: a feed Twitch
 * refuses, revokes or sends unreadably is `unavailable` until the next session or reconnect, without touching the
 * actor's other feeds or the session's other consumers.
 */
export function createTwitchModerationEvents(
  sessions: EventSubSessions,
  now: () => string,
  id: () => string,
  /** Timeouts and bans the activity feed reports, for the chat `actor` reads. */
  onSanction?: (actor: TwitchUserId, channel: TwitchUserId, moderated: TwitchChatModerated) => void,
): TwitchModerationEventSource {
  return {
    connect(input) {
      let active = true;
      const session = sessions.session();
      const attachments: EventSubAttachment[] = [];
      const feed = (channel: TwitchUserId, feature: TwitchPrivateFeature) => {
        const attachment: EventSubAttachment = session.attach({
          name: `moderation:${feature}`,
          require: "all",
          retry: false,
          subscriptions: featureSubscriptions[feature].map((subscription) => ({
            ...subscription,
            condition: { broadcaster_user_id: channel, moderator_user_id: input.userId },
          })),
          async token(force) {
            const authorized = await input.account(force);
            if (!authorized.ok) return authorized;
            // Private feeds are read only as this actor; another account's token is never borrowed.
            return authorized.value.identity.userId === input.userId
              ? LedgerResult.ok(authorized.value.tokens.accessToken)
              : LedgerResult.error(
                  "access_denied",
                  "Private moderation feeds need the moderator's own Twitch grant.",
                );
          },
          onState(state) {
            if (active) input.onState(channel, feature, state.kind);
          },
          onNotification(notification) {
            if (!active) return;
            const parsed = twitchPrivateEventSchema.safeParse(privateEvent(notification, now, id));
            if (parsed.success && parsed.data.channelId === channel) input.onEvent(parsed.data);
            else {
              attachment.fail("unavailable");
              return;
            }
            const sanction = chatSanction(notification, Date.parse(now()));
            if (sanction?.channelId === channel)
              onSanction?.(input.userId, channel, sanction.moderated);
          },
        });
        attachments.push(attachment);
      };
      for (const channel of input.channels)
        for (const feature of channel.features) feed(channel.channelId, feature);
      return {
        close() {
          active = false;
          for (const attachment of attachments) void attachment.close();
        },
      };
    },
  };
}
