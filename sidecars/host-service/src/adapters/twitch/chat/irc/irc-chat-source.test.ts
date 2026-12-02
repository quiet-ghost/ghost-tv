import { expect, it } from "bun:test";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type {
  TwitchChatEvent,
  TwitchChatState,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createIrcChatSource, ircChatLimits } from "./irc-chat-source";
import type { IrcSocketHandlers, IrcTimers } from "./irc-chat-source";

/** Timers on a hand-moved clock. */
function manualTimers() {
  let now = 0;
  let next = 0;
  const pending = new Map<number, { at: number; run: () => void }>();
  const timers: IrcTimers = {
    now: () => now,
    after(ms, run) {
      const id = next++;
      pending.set(id, { at: now + ms, run });
      return () => pending.delete(id);
    },
  };
  const advance = (ms: number) => {
    const until = now + ms;
    for (;;) {
      const due = [...pending.entries()]
        .filter(([, timer]) => timer.at <= until)
        .toSorted((a, b) => a[1].at - b[1].at || a[0] - b[0])[0];
      if (!due) break;
      pending.delete(due[0]);
      now = due[1].at;
      due[1].run();
    }
    now = until;
  };
  return { timers, advance };
}

type FakeSocket = {
  readonly sent: string[];
  closed: boolean;
  readonly handlers: IrcSocketHandlers;
};

/** An IRC transport that records lines and lets the test speak as Twitch. */
function fakeTwitch() {
  const sockets: FakeSocket[] = [];
  const transport = (handlers: IrcSocketHandlers) => {
    const socket: FakeSocket = { sent: [], closed: false, handlers };
    sockets.push(socket);
    return {
      send: (line: string) => socket.sent.push(line),
      close: () => {
        socket.closed = true;
      },
    };
  };
  return { sockets, transport, welcome, roomstate };
}

/** Opens the socket and welcomes the anonymous user, as Twitch does after CAP and NICK. */
function welcome(socket: FakeSocket | undefined) {
  socket?.handlers.onOpen();
  socket?.handlers.onFrame(":tmi.twitch.tv 001 justinfan12345 :Welcome, GLHF!\r\n");
}
function roomstate(socket: FakeSocket | undefined, login: string, room: string) {
  socket?.handlers.onFrame(`@room-id=${room};slow=0 :tmi.twitch.tv ROOMSTATE #${login}\r\n`);
}

const id = (value: string) => twitchUserIdSchema.parse(value);
const logins = new Map<string, string>([
  ["7001", "slotnight"],
  ["7002", "bonusbuys"],
]);

function fixture(
  channels: readonly TwitchUserId[],
  login: (channel: TwitchUserId) => string | null = (channel) =>
    logins.get(channel) ?? `c${channel}`,
) {
  const twitch = fakeTwitch();
  const clock = manualTimers();
  const states: [string, TwitchChatState][] = [];
  const events: TwitchChatEvent[] = [];
  const connection = createIrcChatSource({
    transport: twitch.transport,
    timers: clock.timers,
    login,
    nick: () => "justinfan12345",
  }).connect({
    userId: id("1001"),
    channels,
    account: async () => LedgerResult.error("access_denied", "IRC reads anonymously"),
    onEvent: (event) => events.push(event),
    onState: (channel, state) => states.push([channel, state]),
  });
  return { twitch, clock, states, events, connection };
}

const joinsOf = (sent: readonly string[]) => sent.filter((line) => line.startsWith("JOIN "));

it("reads anonymously, joins after the welcome and is live once ROOMSTATE names the channel", () => {
  const chat = fixture([id("7001")]);
  const socket = chat.twitch.sockets[0];
  expect(chat.states).toEqual([["7001", "connecting"]]);
  chat.twitch.welcome(socket);
  expect(socket?.sent).toEqual([
    "CAP REQ :twitch.tv/tags twitch.tv/commands",
    "NICK justinfan12345",
    "JOIN #slotnight",
  ]);
  chat.twitch.roomstate(socket, "slotnight", "7001");
  expect(chat.states.at(-1)).toEqual(["7001", "live"]);
  socket?.handlers.onFrame(
    "@id=m1;room-id=7001;user-id=3003;display-name=Viewer :viewer!viewer@viewer.tmi.twitch.tv PRIVMSG #slotnight :hi\r\nPING :tmi.twitch.tv\r\n",
  );
  expect(chat.events.map((event) => event.kind)).toEqual(["message"]);
  expect(socket?.sent.at(-1)).toBe("PONG :tmi.twitch.tv");
  // The reader never authenticates, sends chat or anything but the handshake, joins and keepalive.
  expect(
    socket?.sent.every((line) => /^(CAP REQ|NICK justinfan|JOIN #|PONG :|PING :)/.test(line)),
  ).toBe(true);
});

it("turns @login into a mention once that chatter has spoken", () => {
  const chat = fixture([id("7001")]);
  const socket = chat.twitch.sockets[0];
  chat.twitch.welcome(socket);
  chat.twitch.roomstate(socket, "slotnight", "7001");
  socket?.handlers.onFrame(
    "@id=m1;room-id=7001;user-id=3003 :viewer!viewer@viewer.tmi.twitch.tv PRIVMSG #slotnight :hi\r\n@id=m2;room-id=7001;user-id=3004 :other!other@other.tmi.twitch.tv PRIVMSG #slotnight :@Viewer hey\r\n",
  );
  const last = chat.events.at(-1);
  expect(last?.kind === "message" && last.message.parts[0]).toEqual({
    kind: "mention",
    userId: id("3003"),
    text: "@Viewer",
  });
});

it("throttles joins to Twitch's rate limit", () => {
  const channels = Array.from({ length: 30 }, (_, index) => id(String(8000 + index)));
  const chat = fixture(channels);
  const socket = chat.twitch.sockets[0];
  chat.twitch.welcome(socket);
  expect(joinsOf(socket?.sent ?? [])).toHaveLength(ircChatLimits.joinsPerWindow);
  chat.clock.advance(ircChatLimits.joinWindowMs - 1);
  expect(joinsOf(socket?.sent ?? [])).toHaveLength(ircChatLimits.joinsPerWindow);
  chat.clock.advance(1);
  expect(joinsOf(socket?.sent ?? [])).toHaveLength(30);
});

it("spreads channels over connections of at most a hundred", () => {
  const channels = Array.from({ length: 150 }, (_, index) => id(String(8000 + index)));
  const chat = fixture(channels);
  expect(chat.twitch.sockets).toHaveLength(2);
  // Removing the second connection's channels closes it.
  chat.connection.update(channels.slice(0, 100));
  expect(chat.twitch.sockets[1]?.closed).toBe(true);
  expect(chat.twitch.sockets[0]?.closed).toBe(false);
});

it("reports a gap when the connection drops, reconnects with backoff and rejoins", () => {
  const chat = fixture([id("7001"), id("7002")]);
  const first = chat.twitch.sockets[0];
  chat.twitch.welcome(first);
  chat.twitch.roomstate(first, "slotnight", "7001");
  chat.twitch.roomstate(first, "bonusbuys", "7002");
  first?.handlers.onClose();
  expect(chat.states.slice(-2)).toEqual([
    ["7001", "gap"],
    ["7002", "gap"],
  ]);
  expect(chat.twitch.sockets).toHaveLength(1);
  chat.clock.advance(ircChatLimits.backoffMs[0] ?? 0);
  const second = chat.twitch.sockets[1];
  expect(second).toBeDefined();
  // A second failure in a row waits longer.
  second?.handlers.onClose();
  chat.clock.advance(ircChatLimits.backoffMs[0] ?? 0);
  expect(chat.twitch.sockets).toHaveLength(2);
  chat.clock.advance((ircChatLimits.backoffMs[1] ?? 0) - (ircChatLimits.backoffMs[0] ?? 0));
  const third = chat.twitch.sockets[2];
  chat.twitch.welcome(third);
  expect(joinsOf(third?.sent ?? [])).toEqual(["JOIN #slotnight", "JOIN #bonusbuys"]);
  chat.twitch.roomstate(third, "slotnight", "7001");
  expect(chat.states.at(-1)).toEqual(["7001", "live"]);
  // Lines from a dropped connection are ignored.
  first?.handlers.onFrame(
    "@id=old;room-id=7001;user-id=3003 :viewer!viewer@viewer.tmi.twitch.tv PRIVMSG #slotnight :late\r\n",
  );
  expect(chat.events).toHaveLength(0);
});

it("reconnects at once when Twitch asks, and when a quiet connection does not answer a PING", () => {
  const chat = fixture([id("7001")]);
  const first = chat.twitch.sockets[0];
  chat.twitch.welcome(first);
  first?.handlers.onFrame(":tmi.twitch.tv RECONNECT\r\n");
  expect(first?.closed).toBe(true);
  chat.clock.advance(0);
  const second = chat.twitch.sockets[1];
  chat.twitch.welcome(second);
  chat.clock.advance(ircChatLimits.idleMs);
  expect(second?.sent.at(-1)).toBe("PING :tmi.twitch.tv");
  chat.clock.advance(ircChatLimits.pongMs);
  expect(second?.closed).toBe(true);
  chat.clock.advance(ircChatLimits.backoffMs[0] ?? 0);
  expect(chat.twitch.sockets).toHaveLength(3);
});

it("makes a channel unavailable when its login now names another room, Twitch drops the join, or the login is unknown", () => {
  const chat = fixture([id("7001"), id("7002"), id("7003")], (channel) =>
    channel === "7003" ? null : (logins.get(channel) ?? null),
  );
  expect(chat.states).toContainEqual(["7003", "unavailable"]);
  const socket = chat.twitch.sockets[0];
  chat.twitch.welcome(socket);
  chat.twitch.roomstate(socket, "slotnight", "9999");
  expect(chat.states).toContainEqual(["7001", "unavailable"]);
  expect(socket?.sent).toContain("PART #slotnight");
  chat.clock.advance(ircChatLimits.joinTimeoutMs);
  expect(chat.states).toContainEqual(["7002", "unavailable"]);
});

it("parts a removed channel and closes once nothing is left", () => {
  const chat = fixture([id("7001"), id("7002")]);
  const socket = chat.twitch.sockets[0];
  chat.twitch.welcome(socket);
  chat.twitch.roomstate(socket, "slotnight", "7001");
  chat.connection.update([id("7002")]);
  expect(socket?.sent.at(-1)).toBe("PART #slotnight");
  chat.connection.update([]);
  expect(socket?.closed).toBe(true);
  // Closing cancels the reconnect.
  chat.clock.advance(60_000);
  expect(chat.twitch.sockets).toHaveLength(1);
});
