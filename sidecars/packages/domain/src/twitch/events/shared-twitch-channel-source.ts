import type { TwitchChannelSource } from "./twitch-channel-source";
import type { TwitchUserId } from "../auth/twitch-identity";

type Subscriber = Parameters<TwitchChannelSource["connect"]>[0];
type Feed = {
  subscribers: Set<Subscriber>;
  state: Parameters<Subscriber["onState"]>[0];
  connection: ReturnType<TwitchChannelSource["connect"]> | null;
};

/** Reference-counted owner feeds keep calls and giveaways within the same EventSub socket budget. */
export function createSharedTwitchChannelSource(source: TwitchChannelSource): TwitchChannelSource {
  const feeds = new Map<TwitchUserId, Feed>();
  return {
    connect(input) {
      let feed = feeds.get(input.channelId);
      if (feed) {
        feed.subscribers.add(input);
        input.onState(feed.state);
      } else {
        const current: Feed = {
          subscribers: new Set([input]),
          state: "connecting",
          connection: null,
        };
        feeds.set(input.channelId, current);
        try {
          current.connection = source.connect({
            channelId: input.channelId,
            account: input.account,
            onEvent(event) {
              for (const subscriber of current.subscribers) subscriber.onEvent(event);
            },
            onState(state) {
              current.state = state;
              for (const subscriber of current.subscribers) subscriber.onState(state);
            },
          });
        } catch (error) {
          feeds.delete(input.channelId);
          throw error;
        }
        feed = current;
      }
      const owned = feed;
      let closing: Promise<void> | null = null;
      return {
        close() {
          if (closing) return closing;
          owned.subscribers.delete(input);
          if (owned.subscribers.size === 0) {
            if (feeds.get(input.channelId) === owned) feeds.delete(input.channelId);
            closing = owned.connection?.close() ?? Promise.resolve();
          } else closing = Promise.resolve();
          return closing;
        },
      };
    },
  };
}
