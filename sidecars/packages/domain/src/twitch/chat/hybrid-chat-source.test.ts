import { expect, it } from "bun:test";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { chatEventSubBudget, planChatReaders } from "./chat-reader-plan";
import type { ChatReaderLayout } from "./chat-reader-plan";
import { createHybridChatSource } from "./hybrid-chat-source";
import type {
  TwitchChatEvent,
  TwitchChatIncoming,
  TwitchChatSourceInput,
  TwitchChatSource,
  TwitchChatState,
} from "./twitch-chat";

const id = (value: string) => twitchUserIdSchema.parse(value);
const ids = (count: number, from = 2000) =>
  Array.from({ length: count }, (_, index) => id(String(from + index)));

it("pins own and joined channels to EventSub and fills the rest of the budget earliest-added first", () => {
  const pinned = [id("1001"), id("4004")];
  const added = ids(60);
  const routes = planChatReaders({ pinned, added }, new Set());
  const eventSub = [...routes].filter(([, route]) => route === "eventsub").map(([key]) => key);
  expect(eventSub).toEqual([...pinned, ...added.slice(0, chatEventSubBudget.channels - 2)]);
  expect(routes.get(added.at(-1) ?? id("0"))).toBe("irc");
  // The budget keeps headroom under Twitch's 300 subscriptions per socket.
  expect(chatEventSubBudget.channels * chatEventSubBudget.subscriptionsPerChannel).toBe(280);
  expect(chatEventSubBudget.socketChannels).toBe(60);
  // A refused channel gives its place to the next one.
  const refused = planChatReaders({ pinned, added }, new Set([added[0] ?? id("0")]));
  expect(refused.get(added[0] ?? id("0"))).toBe("irc");
  expect(refused.get(added[chatEventSubBudget.channels - 2] ?? id("0"))).toBe("eventsub");
});

type Fake = {
  input: TwitchChatSourceInput | null;
  channels: TwitchUserId[];
  updates: number;
};

/** A source that records its channel list; the test reports states and events for it. */
function fakeSource() {
  const fake: Fake = { input: null, channels: [], updates: 0 };
  return {
    fake,
    source: {
      connect(input: TwitchChatSourceInput) {
        fake.input = input;
        fake.channels = [...input.channels];
        return {
          update(channels) {
            fake.updates++;
            fake.channels = [...channels];
          },
          close() {
            fake.input = null;
          },
        };
      },
    } satisfies TwitchChatSource,
  };
}

const message = (messageId: string, channel: TwitchUserId): TwitchChatEvent => {
  const incoming: TwitchChatIncoming = {
    id: messageId,
    channelId: channel,
    userId: id("3003"),
    name: "Viewer",
    login: "viewer",
    text: "hi",
    color: null,
    badges: [],
    parts: [{ kind: "text", text: "hi" }],
    reply: null,
    source: null,
  };
  return { kind: "message", message: incoming };
};

function fixture(pinned: readonly TwitchUserId[], added: readonly TwitchUserId[]) {
  const eventSub = fakeSource();
  const irc = fakeSource();
  let layout: ChatReaderLayout = { pinned, added };
  const hybrid = createHybridChatSource(eventSub.source, irc.source, (channels) => ({
    pinned: layout.pinned.filter((channel) => channels.includes(channel)),
    added: layout.added.filter((channel) => channels.includes(channel)),
  }));
  const states: [string, TwitchChatState][] = [];
  const events: TwitchChatEvent[] = [];
  const connection = hybrid.connect({
    userId: id("1001"),
    channels: [...pinned, ...added],
    account: async () => LedgerResult.error("access_denied", "unused"),
    onEvent: (event) => events.push(event),
    onState: (channel, state) => states.push([channel, state]),
  });
  return {
    hybrid,
    eventSub: eventSub.fake,
    irc: irc.fake,
    states,
    events,
    connection,
    relayout(next: ChatReaderLayout) {
      layout = next;
      connection.update([...next.pinned, ...next.added]);
    },
  };
}

it("splits channels between EventSub and IRC and reports each route", () => {
  const added = ids(chatEventSubBudget.channels + 3);
  const chat = fixture([id("1001")], added);
  expect(chat.eventSub.channels).toHaveLength(chatEventSubBudget.channels);
  expect(chat.irc.channels).toEqual(added.slice(-4));
  const routes = chat.hybrid.routes([id("1001"), ...added]);
  expect(routes.get(id("1001"))).toBe("eventsub");
  expect(routes.get(added.at(-1) ?? id("0"))).toBe("irc");
  // Each route's states and events reach chat for its own channels only.
  const last = added.at(-1) ?? id("0");
  chat.irc.input?.onState(last, "live");
  chat.eventSub.input?.onState(last, "gap");
  chat.irc.input?.onEvent(message("m1", last));
  expect(chat.states).toEqual([[last, "live"]]);
  expect(chat.events).toHaveLength(1);
});

it("does not move anything when the tab order changes", () => {
  const added = ids(chatEventSubBudget.channels + 2);
  const chat = fixture([id("1001")], added);
  const before = { eventSub: [...chat.eventSub.channels], irc: [...chat.irc.channels] };
  const updates = chat.eventSub.updates + chat.irc.updates;
  // The service passes the channels in tab order; the layout keeps the add order.
  chat.connection.update([id("1001"), ...added.toReversed()]);
  expect(chat.eventSub.channels).toEqual(before.eventSub);
  expect(chat.irc.channels).toEqual(before.irc);
  expect(chat.eventSub.updates + chat.irc.updates).toBe(updates);
});

it("moves a channel EventSub refuses to IRC before its refusal reaches chat", () => {
  const added = ids(3);
  const chat = fixture([id("1001")], added);
  const refused = added[1] ?? id("0");
  chat.eventSub.input?.onState(refused, "connecting");
  chat.eventSub.input?.onRefused?.(refused);
  chat.eventSub.input?.onState(refused, "unavailable");
  expect(chat.eventSub.channels).not.toContain(refused);
  expect(chat.irc.channels).toEqual([refused]);
  expect(chat.states).not.toContainEqual([refused, "unavailable"]);
  chat.irc.input?.onState(refused, "live");
  expect(chat.states.at(-1)).toEqual([refused, "live"]);
  expect(chat.hybrid.routes([refused]).get(refused)).toBe("irc");
  // A pinned channel never falls back: its refusal shows as today.
  chat.eventSub.input?.onRefused?.(id("1001"));
  chat.eventSub.input?.onState(id("1001"), "unavailable");
  expect(chat.states.at(-1)).toEqual(["1001", "unavailable"]);
  expect(chat.irc.channels).not.toContain(id("1001"));
});

it("promotes the earliest-added IRC channel when an EventSub one is removed, without dropping it meanwhile", () => {
  const added = ids(chatEventSubBudget.channels + 1);
  const chat = fixture([], added);
  const waiting = added.at(-1) ?? id("0");
  chat.irc.input?.onState(waiting, "live");
  chat.relayout({ pinned: [], added: added.slice(1) });
  // EventSub joins it while IRC keeps it.
  expect(chat.eventSub.channels).toContain(waiting);
  expect(chat.irc.channels).toEqual([waiting]);
  expect(chat.hybrid.routes([waiting]).get(waiting)).toBe("irc");
  // Both deliver messages meanwhile (chat drops repeated IDs); only IRC's moderation counts.
  chat.eventSub.input?.onEvent(message("m1", waiting));
  chat.eventSub.input?.onEvent({ kind: "clear", channelId: waiting });
  chat.irc.input?.onEvent({ kind: "clear", channelId: waiting });
  expect(chat.events.map((event) => event.kind)).toEqual(["message", "clear"]);
  chat.eventSub.input?.onState(waiting, "connecting");
  expect(chat.states.at(-1)).toEqual([waiting, "live"]);
  chat.eventSub.input?.onState(waiting, "live");
  expect(chat.irc.channels).toEqual([]);
  expect(chat.hybrid.routes([waiting]).get(waiting)).toBe("eventsub");
  // IRC is no longer heard for it.
  chat.irc.input?.onState(waiting, "gap");
  expect(chat.states.at(-1)).toEqual([waiting, "live"]);
});

it("moves a channel that is not live yet at once", () => {
  const added = ids(chatEventSubBudget.channels + 1);
  const chat = fixture([], added);
  const waiting = added.at(-1) ?? id("0");
  chat.relayout({ pinned: [], added: added.slice(1) });
  expect(chat.irc.channels).toEqual([]);
  expect(chat.states.at(-1)).toEqual([waiting, "connecting"]);
});

it("plans routes before the reader starts", () => {
  const eventSub = fakeSource();
  const irc = fakeSource();
  const added = ids(chatEventSubBudget.channels + 1);
  const hybrid = createHybridChatSource(eventSub.source, irc.source, () => ({
    pinned: [],
    added,
  }));
  const routes = hybrid.routes(added);
  expect(routes.get(added[0] ?? id("0"))).toBe("eventsub");
  expect(routes.get(added.at(-1) ?? id("0"))).toBe("irc");
});
