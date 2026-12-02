import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type {
  TwitchChatSource,
  TwitchChatState,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { ircChatEvents } from "./irc-chat-events";
import { IrcMessage } from "./irc-message";

/** One IRC connection as the reader drives it; `send` takes a line without its CRLF. */
export type IrcSocket = { send(line: string): void; close(): void };
export type IrcSocketHandlers = {
  readonly onOpen: () => void;
  /** One WebSocket text frame: one or more CRLF-terminated lines. */
  readonly onFrame: (frame: string) => void;
  /** The connection closed or failed; called at most once, never after `close()`. */
  readonly onClose: () => void;
};
/** Opens a connection to Twitch IRC (tests pass a fake; nothing here contacts Twitch itself). */
export type IrcTransport = (handlers: IrcSocketHandlers) => IrcSocket;
/** Time for the reader: the current time and cancellable timers. */
export type IrcTimers = {
  now(): number;
  after(ms: number, run: () => void): () => void;
};

/**
 * Twitch IRC bounds. Joins: Twitch allows 20 join attempts per 10 seconds per user; the reader sends at most 18 so a
 * reconnect's rejoins never touch the limit. Twitch documents no per-connection channel count; the reader puts at most
 * 100 channels on one connection (a conservative choice) and opens another past that.
 */
export const ircChatLimits = {
  channelsPerConnection: 100,
  joinsPerWindow: 18,
  joinWindowMs: 10_000,
  /** A JOIN that Twitch drops (a channel that does not exist) gets no ROOMSTATE; the channel is unavailable after this. */
  joinTimeoutMs: 30_000,
  /** After this long without a line the reader sends PING, and drops the connection without an answer in `pongMs`. */
  idleMs: 60_000,
  pongMs: 10_000,
  /** Reconnect delays, by consecutive failure. */
  backoffMs: [1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 60_000],
  /** Logins of chatters seen, kept to turn `@login` into mentions. */
  knownUsers: 10_000,
} as const;

export type IrcChatSourceOptions = {
  readonly transport: IrcTransport;
  readonly timers: IrcTimers;
  /** A channel's current login, which IRC joins by; null when unknown (the channel is unavailable). */
  readonly login: (channel: TwitchUserId) => string | null;
  /** The anonymous nick for a new connection (`justinfan` and digits). */
  readonly nick?: () => string;
};

type Shard = {
  socket: IrcSocket | null;
  ready: boolean;
  readonly members: Set<TwitchUserId>;
  attempt: number;
  silence: (() => void) | null;
  retry: (() => void) | null;
};
type ChannelStatus = "waiting" | "queued" | "joining" | "joined" | "unavailable";
type Channel = {
  readonly id: TwitchUserId;
  readonly login: string;
  readonly shard: Shard;
  status: ChannelStatus;
  timeout: (() => void) | null;
};

const justinfan = () => `justinfan${10_000 + Math.floor(Math.random() * 89_999)}`;

/**
 * Read-only chat over anonymous Twitch IRC (`justinfan`): no token, no scope, never PRIVMSG; sending, moderation and
 * the rest keep their Helix/EventSub paths. A channel is `live` once its ROOMSTATE names the expected room ID, so a
 * login now owned by someone else is never read as the channel. A lost connection reports a gap for its channels and
 * reconnects with backoff (at once on Twitch's RECONNECT), rejoining through the same throttled queue.
 */
export function createIrcChatSource(options: IrcChatSourceOptions): TwitchChatSource {
  const { transport, timers } = options;
  const nick = options.nick ?? justinfan;
  return {
    connect(input) {
      let active = true;
      const channels = new Map<TwitchUserId, Channel>();
      /** Channels whose login is unknown, asked again on each update. */
      const unknown = new Set<TwitchUserId>();
      const shards: Shard[] = [];
      const queue: TwitchUserId[] = [];
      const joins: number[] = [];
      let draining: (() => void) | null = null;
      const reported = new Map<TwitchUserId, TwitchChatState>();
      const users = new Map<string, TwitchUserId>();

      const report = (channel: TwitchUserId, state: TwitchChatState) => {
        if (!active || reported.get(channel) === state) return;
        reported.set(channel, state);
        input.onState(channel, state);
      };
      const byLogin = (shard: Shard, target: string | undefined) => {
        const login = target?.replace(/^#/, "").toLowerCase();
        for (const id of shard.members) {
          const channel = channels.get(id);
          if (channel?.login === login) return channel;
        }
        return undefined;
      };
      const remember = (message: IrcMessage) => {
        const user = twitchUserIdSchema.safeParse(message.tags.get("user-id"));
        const login = (message.tags.get("login") || message.source || "").toLowerCase();
        if (!user.success || !login) return;
        users.delete(login);
        users.set(login, user.data);
        for (const oldest of users.keys()) {
          if (users.size <= ircChatLimits.knownUsers) break;
          users.delete(oldest);
        }
      };

      const drain = () => {
        draining?.();
        draining = null;
        if (!active) return;
        const now = timers.now();
        while (joins.length && (joins[0] ?? 0) <= now - ircChatLimits.joinWindowMs) joins.shift();
        while (queue.length && joins.length < ircChatLimits.joinsPerWindow) {
          const id = queue.shift();
          const channel = id && channels.get(id);
          if (!channel || channel.status !== "queued" || !channel.shard.ready) continue;
          channel.shard.socket?.send(`JOIN #${channel.login}`);
          channel.status = "joining";
          joins.push(now);
          channel.timeout = timers.after(ircChatLimits.joinTimeoutMs, () => {
            channel.timeout = null;
            if (channel.status !== "joining") return;
            channel.status = "unavailable";
            report(channel.id, "unavailable");
          });
        }
        if (queue.length)
          draining = timers.after(
            Math.max(1, (joins[0] ?? now) + ircChatLimits.joinWindowMs - now),
            drain,
          );
      };
      const enqueue = (channel: Channel) => {
        channel.status = "queued";
        queue.push(channel.id);
      };

      /** Sends PING after a quiet minute; no line within `pongMs` then means the connection is gone. */
      const alive = (shard: Shard) => {
        shard.silence?.();
        shard.silence = timers.after(ircChatLimits.idleMs, () => {
          shard.socket?.send("PING :tmi.twitch.tv");
          shard.silence = timers.after(ircChatLimits.pongMs, () => lost(shard, false));
        });
      };
      const open = (shard: Shard) => {
        shard.retry = null;
        if (!active) return;
        let socket: IrcSocket | null = null;
        socket = transport({
          onOpen: () => {
            if (shard.socket !== socket) return;
            socket?.send("CAP REQ :twitch.tv/tags twitch.tv/commands");
            socket?.send(`NICK ${nick()}`);
          },
          onFrame: (frame) => {
            if (shard.socket !== socket) return;
            for (const line of IrcMessage.lines(frame)) {
              if (shard.socket !== socket) return;
              receive(shard, line);
            }
          },
          onClose: () => {
            if (shard.socket === socket) lost(shard, false);
          },
        });
        shard.socket = socket;
        alive(shard);
      };
      /** Drops the connection and reconnects: at once on Twitch's RECONNECT, else after the backoff. */
      const lost = (shard: Shard, immediately: boolean) => {
        const socket = shard.socket;
        shard.socket = null;
        shard.ready = false;
        shard.silence?.();
        shard.silence = null;
        socket?.close();
        for (const id of shard.members) {
          const channel = channels.get(id);
          if (!channel) continue;
          channel.timeout?.();
          channel.timeout = null;
          if (channel.status === "joined") report(id, "gap");
          channel.status = "waiting";
        }
        if (!active || !shards.includes(shard)) return;
        const delay = immediately
          ? 0
          : ircChatLimits.backoffMs[Math.min(shard.attempt, ircChatLimits.backoffMs.length - 1)];
        shard.attempt++;
        console.warn("twitch_irc_reconnect", { channels: shard.members.size, delayMs: delay });
        shard.retry = timers.after(delay ?? 0, () => open(shard));
      };
      const receive = (shard: Shard, line: string) => {
        alive(shard);
        const message = IrcMessage.parse(line);
        if (!message) return;
        switch (message.command) {
          case "PING":
            shard.socket?.send(`PONG :${message.params[0] ?? "tmi.twitch.tv"}`);
            return;
          case "001":
            shard.ready = true;
            shard.attempt = 0;
            for (const id of shard.members) {
              const channel = channels.get(id);
              if (channel?.status === "waiting") enqueue(channel);
            }
            drain();
            return;
          case "RECONNECT":
            lost(shard, true);
            return;
          case "ROOMSTATE": {
            const channel = byLogin(shard, message.params[0]);
            if (!channel || channel.status !== "joining") return;
            channel.timeout?.();
            channel.timeout = null;
            if (message.tags.get("room-id") === channel.id) {
              channel.status = "joined";
              report(channel.id, "live");
            } else {
              // The login belongs to another user now; this channel cannot be read by it.
              channel.status = "unavailable";
              shard.socket?.send(`PART #${channel.login}`);
              report(channel.id, "unavailable");
            }
            return;
          }
          case "NOTICE": {
            const channel = byLogin(shard, message.params[0]);
            if (channel && message.tags.get("msg-id") === "msg_channel_suspended") {
              channel.timeout?.();
              channel.timeout = null;
              channel.status = "unavailable";
              report(channel.id, "unavailable");
            }
            return;
          }
          case "PRIVMSG":
          case "USERNOTICE":
          case "CLEARMSG":
          case "CLEARCHAT": {
            const channel = byLogin(shard, message.params[0]);
            if (!channel || channel.status !== "joined") return;
            if (message.command === "PRIVMSG" || message.command === "USERNOTICE")
              remember(message);
            const read = ircChatEvents(message, channel.id, {
              userOf: (login) => users.get(login),
              channelName: (id) => channels.get(id)?.login,
            });
            if (read.kind === "events") for (const event of read.events) input.onEvent(event);
            else if (read.kind === "unreadable") {
              // A chat line that could not be read is a visible gap, not a silent drop.
              report(channel.id, "gap");
              report(channel.id, "live");
            }
            return;
          }
          default:
            return;
        }
      };

      const add = (id: TwitchUserId) => {
        const login = options.login(id)?.toLowerCase();
        if (!login || !/^[a-z0-9_]{1,25}$/.test(login)) {
          unknown.add(id);
          report(id, "unavailable");
          return;
        }
        unknown.delete(id);
        let shard = shards.find(
          (known) => known.members.size < ircChatLimits.channelsPerConnection,
        );
        if (!shard) {
          shard = {
            socket: null,
            ready: false,
            members: new Set(),
            attempt: 0,
            silence: null,
            retry: null,
          };
          shards.push(shard);
          open(shard);
        }
        const channel: Channel = { id, login, shard, status: "waiting", timeout: null };
        channels.set(id, channel);
        shard.members.add(id);
        report(id, "connecting");
        if (shard.ready) {
          enqueue(channel);
          drain();
        }
      };
      const remove = (id: TwitchUserId) => {
        unknown.delete(id);
        reported.delete(id);
        const channel = channels.get(id);
        if (!channel) return;
        channels.delete(id);
        channel.timeout?.();
        const { shard } = channel;
        shard.members.delete(id);
        if ((channel.status === "joining" || channel.status === "joined") && shard.ready)
          shard.socket?.send(`PART #${channel.login}`);
        const queued = queue.indexOf(id);
        if (queued >= 0) queue.splice(queued, 1);
        if (shard.members.size === 0) {
          shards.splice(shards.indexOf(shard), 1);
          shard.retry?.();
          shard.silence?.();
          const socket = shard.socket;
          shard.socket = null;
          socket?.close();
        }
      };
      const update = (wanted: readonly TwitchUserId[]) => {
        if (!active) return;
        const next = new Set(wanted);
        for (const id of [...channels.keys(), ...unknown]) if (!next.has(id)) remove(id);
        for (const id of next) {
          const known = channels.get(id);
          const login = options.login(id)?.toLowerCase();
          if (known && known.login !== login) remove(id);
          if (!channels.has(id)) add(id);
        }
      };
      update(input.channels);
      return {
        update,
        close() {
          active = false;
          draining?.();
          for (const shard of shards.splice(0)) {
            shard.retry?.();
            shard.silence?.();
            const socket = shard.socket;
            shard.socket = null;
            socket?.close();
          }
          for (const channel of channels.values()) channel.timeout?.();
          channels.clear();
          queue.length = 0;
        },
      };
    },
  };
}
