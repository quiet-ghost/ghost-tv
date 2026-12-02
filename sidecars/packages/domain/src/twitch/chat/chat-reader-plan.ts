import { z } from "zod";
import type { TwitchUserId } from "../auth/twitch-identity";

/** How a chat channel is read: Twitch EventSub on the chat socket, or anonymous read-only Twitch IRC. */
export const chatReaderRouteSchema = z.enum(["eventsub", "irc"]);
export type ChatReaderRoute = z.infer<typeof chatReaderRouteSchema>;

/**
 * The channels a hybrid reader follows: `pinned` (the owner's own channel and joined workspaces) always use EventSub;
 * `added` are the channels the owner added, earliest-added first (not their tab order, so reordering moves nothing).
 */
export type ChatReaderLayout = {
  readonly pinned: readonly TwitchUserId[];
  readonly added: readonly TwitchUserId[];
};

/** Message, delete, clear-user, clear and notification: the EventSub subscriptions one chat channel takes. */
const subscriptionsPerChannel = 5;
/** Twitch enables at most 300 subscriptions on one EventSub WebSocket. */
const socketSubscriptions = 300;
/** What the plan fills, leaving 20 subscriptions (4 channels) for handovers between readers. */
const plannedSubscriptions = 280;

/**
 * The chat socket's EventSub budget. Chat's subscriptions authorize with the owner's own user token, so they cost 0
 * against `max_total_cost`; the 300-per-socket limit is what bounds them. The plan fills `channels` (56); the EventSub
 * reader refuses beyond `socketChannels` (60), which a reader moving a channel between routes may briefly use.
 */
export const chatEventSubBudget = {
  subscriptionsPerChannel,
  channels: Math.floor(plannedSubscriptions / subscriptionsPerChannel),
  socketChannels: Math.floor(socketSubscriptions / subscriptionsPerChannel),
} as const;

/**
 * Which route each channel takes. Pinned channels use EventSub whatever the budget. Added channels fill the rest of the
 * budget earliest-added first, skipping ones EventSub `refused`; the others are read over IRC. Removing an EventSub
 * channel therefore moves the earliest-added IRC channel onto EventSub.
 */
export function planChatReaders(
  layout: ChatReaderLayout,
  refused: ReadonlySet<TwitchUserId>,
  budget: number = chatEventSubBudget.channels,
): ReadonlyMap<TwitchUserId, ChatReaderRoute> {
  const routes = new Map<TwitchUserId, ChatReaderRoute>();
  for (const channel of layout.pinned) routes.set(channel, "eventsub");
  let used = routes.size;
  for (const channel of layout.added) {
    if (routes.has(channel)) continue;
    const eventSub = used < budget && !refused.has(channel);
    routes.set(channel, eventSub ? "eventsub" : "irc");
    if (eventSub) used++;
  }
  return routes;
}
