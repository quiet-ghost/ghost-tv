import type { TwitchUserId } from "../auth/twitch-identity";
import { planChatReaders } from "./chat-reader-plan";
import type { ChatReaderLayout, ChatReaderRoute } from "./chat-reader-plan";
import type {
  TwitchChatConnection,
  TwitchChatEvent,
  TwitchChatSource,
  TwitchChatState,
} from "./twitch-chat";

/** A chat source that reads each channel over EventSub or IRC, and says which. */
export type HybridChatSource = TwitchChatSource & {
  /**
   * How each of `channels` is read: the route whose state and moderation chat shows now, or, before the reader holds a
   * channel, the route it would take.
   */
  routes(channels: readonly TwitchUserId[]): ReadonlyMap<TwitchUserId, ChatReaderRoute>;
};

/** One channel: the route chat follows (`primary`), the one the plan wants (`target`), and each route's last state. */
type Entry = {
  primary: ChatReaderRoute;
  target: ChatReaderRoute;
  readonly states: Map<ChatReaderRoute, TwitchChatState>;
};

const routes: readonly ChatReaderRoute[] = ["eventsub", "irc"];

/**
 * Reads pinned channels and the earliest-added channels within the chat socket's budget over EventSub
 * (`planChatReaders`), the other added channels over IRC. A channel EventSub refuses moves to IRC and stays there until
 * removed or the reader restarts.
 *
 * Moving a channel that is live (a removal promoting the earliest-added IRC channel, or a joined workspace taking an
 * EventSub place) is make-before-break: the new route joins while the old one keeps the channel, and the old one
 * leaves only once the new one is live, so nothing is missed. Meanwhile both routes deliver messages (the chat service
 * drops the repeated IDs) but only the old route's state and moderation reach chat, so no moderation line repeats.
 */
export function createHybridChatSource(
  eventSub: TwitchChatSource,
  irc: TwitchChatSource,
  layout: (channels: readonly TwitchUserId[]) => ChatReaderLayout,
): HybridChatSource {
  let current: ReadonlyMap<TwitchUserId, Entry> | null = null;
  return {
    routes(channels) {
      const known = current;
      const planned = planChatReaders(layout(channels), new Set());
      return new Map(
        channels.map((channel) => [
          channel,
          known?.get(channel)?.primary ?? planned.get(channel) ?? "eventsub",
        ]),
      );
    },
    connect(input) {
      let active = true;
      let wanted: readonly TwitchUserId[] = input.channels;
      const refused = new Set<TwitchUserId>();
      const entries = new Map<TwitchUserId, Entry>();
      current = entries;
      const members = new Map<ChatReaderRoute, ReadonlySet<TwitchUserId>>(
        routes.map((route) => [route, new Set()]),
      );
      const connections = new Map<ChatReaderRoute, TwitchChatConnection>();

      const plan = () => {
        const given = layout(wanted);
        const listed = new Set([...given.pinned, ...given.added]);
        // Anything the layout leaves out is read as an added channel, last, rather than dropped.
        return planChatReaders(
          {
            pinned: given.pinned,
            added: [...given.added, ...wanted.filter((id) => !listed.has(id))],
          },
          refused,
        );
      };
      const follow = (channel: TwitchUserId, entry: Entry, route: ChatReaderRoute) => {
        entry.primary = route;
        if (active) input.onState(channel, entry.states.get(route) ?? "connecting");
      };
      /** Brings entries in line with the plan and each route's channel list in line with the entries. */
      const sync = () => {
        const planned = plan();
        for (const channel of entries.keys()) if (!planned.has(channel)) entries.delete(channel);
        for (const channel of refused) if (!planned.has(channel)) refused.delete(channel);
        for (const [channel, target] of planned) {
          const entry = entries.get(channel);
          if (!entry) {
            entries.set(channel, { primary: target, target, states: new Map() });
            continue;
          }
          entry.target = target;
          // Only a live channel is worth keeping on its old route while the new one joins.
          if (
            entry.primary !== target &&
            (entry.states.get(entry.primary) !== "live" || entry.states.get(target) === "live")
          )
            follow(channel, entry, target);
        }
        for (const route of routes) {
          const next = new Set<TwitchUserId>();
          for (const [channel, entry] of entries)
            if (entry.primary === route || entry.target === route) next.add(channel);
            else entry.states.delete(route);
          const before = members.get(route);
          if (before && before.size === next.size && [...next].every((id) => before.has(id)))
            continue;
          members.set(route, next);
          connections.get(route)?.update([...next]);
        }
      };
      const onState =
        (route: ChatReaderRoute) => (channel: TwitchUserId, state: TwitchChatState) => {
          const entry = entries.get(channel);
          if (!active || !entry || !members.get(route)?.has(channel)) return;
          entry.states.set(route, state);
          if (route === entry.primary) input.onState(channel, state);
          else if (route === entry.target && state === "live") {
            follow(channel, entry, route);
            sync();
          }
        };
      const onEvent = (route: ChatReaderRoute) => (event: TwitchChatEvent) => {
        const channel = event.kind === "message" ? event.message.channelId : event.channelId;
        const entry = entries.get(channel);
        if (!active || !entry) return;
        if (route === entry.primary || (event.kind === "message" && route === entry.target))
          input.onEvent(event);
      };

      sync();
      const open = (route: ChatReaderRoute, source: TwitchChatSource) =>
        source.connect({
          ...input,
          channels: [...(members.get(route) ?? [])],
          onEvent: onEvent(route),
          onState: onState(route),
          onRefused: (channel) => {
            if (!active || route !== "eventsub" || !entries.has(channel)) return;
            refused.add(channel);
            sync();
          },
        });
      connections.set("eventsub", open("eventsub", eventSub));
      connections.set("irc", open("irc", irc));
      // Refusals while connecting changed the lists before both connections existed.
      for (const route of routes) connections.get(route)?.update([...(members.get(route) ?? [])]);
      return {
        update(channels) {
          if (!active) return;
          wanted = channels;
          sync();
        },
        close() {
          active = false;
          if (current === entries) current = null;
          for (const connection of connections.values()) connection.close();
        },
      };
    },
  };
}
