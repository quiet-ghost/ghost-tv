import { createEventSubSession } from "../adapters/twitch/eventsub/eventsub-session";
import type { EventSubSession } from "../adapters/twitch/eventsub/eventsub-session";
import { EventSubSessionCount } from "../adapters/twitch/eventsub/eventsub-session-count";

/**
 * The owner's EventSub WebSocket sessions: Twitch enables at most three per user and client. Collection, the stream
 * manager and moderation feeds share `session`; the chat reader's Twurple listener holds the other.
 */
export const ownerEventSubTarget = 2;
export type OwnerEventSub = {
  readonly session: EventSubSession;
  readonly sessions: EventSubSessionCount;
};

/** The owner's shared EventSub session, counted with every other session the owner's token holds. */
export function createOwnerEventSub(
  clientId: string,
  fetcher: (request: Request) => Promise<Response>,
): OwnerEventSub {
  const sessions = EventSubSessionCount.create("owner", ownerEventSubTarget);
  return {
    session: createEventSubSession({
      clientId,
      fetcher,
      count: { sessions, holder: "shared" },
    }),
    sessions,
  };
}
