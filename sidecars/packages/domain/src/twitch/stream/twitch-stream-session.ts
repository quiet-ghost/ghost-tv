import { z } from "zod";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchStreamActivityKind } from "./twitch-stream-activity";

/** Points the viewer graph keeps; past this, neighbouring points merge (keeping the higher) and spacing doubles. */
export const twitchStreamSessionSampleLimit = 600;
/** Distinct chatters counted per broadcast; past this the count reads "50,000+". */
export const twitchStreamChatterLimit = 50_000;
/** Viewer reads closer together than this (a burst of re-reads) count once on the graph. */
export const twitchStreamSampleSpacingMs = 25_000;
/** Messages per minute while live are counted over this many recent minutes. */
const chatWindowMinutes = 5;
/** A `stream.online` this close to a broadcast already followed is the same broadcast. */
const sameBroadcastMs = 120_000;

const figure = z.string().min(1).max(40);

/**
 * This broadcast so far, counted by the service since it went live (or since ghost-stream started, when `partial`).
 * Figures are already in words; `viewerGraph` (viewer counts, oldest first, evenly spaced) and `graphPeak` are only for
 * drawing. Chat is counted from the owner's own channel chat the service reads; no message text is kept.
 */
export const twitchStreamSessionSchema = z.object({
  state: z.enum(["live", "ended"]),
  startedAt: z.iso.datetime(),
  partial: z.boolean(),
  viewerGraph: z.array(z.number().nonnegative()).max(twitchStreamSessionSampleLimit),
  graphPeak: z.number().nonnegative(),
  currentViewers: figure,
  peakViewers: figure,
  averageViewers: figure,
  follows: figure,
  subscriptions: figure,
  giftSubs: figure,
  bits: figure,
  raids: figure,
  chatters: figure,
  messagesPerMinute: figure,
});
export type TwitchStreamSession = z.infer<typeof twitchStreamSessionSchema>;

/** What a Get Streams read said about the broadcast. */
export type TwitchStreamSessionRead =
  | { readonly kind: "offline" }
  | { readonly kind: "live"; readonly viewers: number; readonly startedAt: string };

/**
 * The owner's current (or last) broadcast, in memory only: viewer reads, activity and chat counted while it is live,
 * reset when a new broadcast starts. Only counts and user IDs are held, never chat text.
 */
export type TwitchStreamSessionLog = {
  /** `stream.online`: a new broadcast begins now, unless it is the one already followed. */
  online(channelId: TwitchUserId, at: number): void;
  /** `stream.offline`: the broadcast ends; its figures stay until the next one. */
  offline(channelId: TwitchUserId, at: number): void;
  /** A Get Streams read at `at`: its viewers, and a broadcast this log has not seen yet starts a new session. */
  broadcast(channelId: TwitchUserId, read: TwitchStreamSessionRead, at: number): void;
  /** A new activity item; `amount` is its gift subs, bits or raiders (1 otherwise). */
  activity(channelId: TwitchUserId, kind: TwitchStreamActivityKind, amount: number): void;
  /** A chat message in the owner's own channel by `userId`, received at `at`. */
  chat(channelId: TwitchUserId, userId: string, at: number): void;
  view(channelId: TwitchUserId, at: number): TwitchStreamSession | null;
  /** Called with the channel whenever a new broadcast starts; returns the unsubscribe. */
  onBegin(listener: (channelId: TwitchUserId) => void): () => void;
};

type Session = {
  readonly channelId: TwitchUserId;
  startedAt: number;
  /** A Get Streams read has shown this broadcast; until then `startedAt` is the online event's time. */
  confirmed: boolean;
  readonly partial: boolean;
  readonly countingFrom: number;
  state: "live" | "ended";
  endedAt: number;
  samples: number[];
  spacing: number;
  lastSampleAt: number;
  current: number | null;
  peak: number;
  viewerTotal: number;
  viewerReads: number;
  follows: number;
  subscriptions: number;
  giftSubs: number;
  bits: number;
  raids: number;
  readonly chatters: Set<string>;
  chattersOverflow: boolean;
  messages: number;
  /** Messages per minute (keyed by minutes since the epoch), recent minutes only. */
  readonly minutes: Map<number, number>;
};

const grouped = (value: number) => Math.round(value).toLocaleString("en-US");
const minuteOf = (at: number) => Math.floor(at / 60_000);

function rate(perMinute: number): string {
  return perMinute < 10 ? perMinute.toFixed(1) : grouped(perMinute);
}

function figures(session: Session, at: number): TwitchStreamSession {
  let perMinute: number;
  if (session.state === "live") {
    const first = minuteOf(at) - (chatWindowMinutes - 1);
    let recent = 0;
    for (const [minute, count] of session.minutes) if (minute >= first) recent += count;
    const from = Math.max(session.countingFrom, first * 60_000);
    perMinute = recent / Math.max(1, (at - from) / 60_000);
  } else
    perMinute = session.messages / Math.max(1, (session.endedAt - session.countingFrom) / 60_000);
  return {
    state: session.state,
    startedAt: new Date(session.startedAt).toISOString(),
    partial: session.partial,
    viewerGraph: [...session.samples],
    graphPeak: session.samples.reduce((high, value) => Math.max(high, value), 0),
    currentViewers:
      session.state === "live" && session.current !== null ? grouped(session.current) : "—",
    peakViewers: session.viewerReads > 0 ? grouped(session.peak) : "—",
    averageViewers:
      session.viewerReads > 0 ? grouped(session.viewerTotal / session.viewerReads) : "—",
    follows: grouped(session.follows),
    subscriptions: grouped(session.subscriptions),
    giftSubs: grouped(session.giftSubs),
    bits: grouped(session.bits),
    raids: grouped(session.raids),
    chatters: session.chattersOverflow
      ? `${grouped(twitchStreamChatterLimit)}+`
      : grouped(session.chatters.size),
    messagesPerMinute: rate(perMinute),
  };
}

function sample(session: Session, viewers: number, at: number) {
  session.current = viewers;
  session.peak = Math.max(session.peak, viewers);
  session.viewerTotal += viewers;
  session.viewerReads += 1;
  if (session.samples.length > 0 && at - session.lastSampleAt < session.spacing) return;
  session.lastSampleAt = at;
  session.samples.push(viewers);
  if (session.samples.length <= twitchStreamSessionSampleLimit) return;
  // A long broadcast keeps its whole shape at half the resolution; each merged point keeps the higher reading.
  const merged: number[] = [];
  for (let index = 0; index < session.samples.length; index += 2)
    merged.push(
      Math.max(session.samples[index] ?? 0, session.samples[index + 1] ?? Number.NEGATIVE_INFINITY),
    );
  session.samples = merged;
  session.spacing *= 2;
}

export function createTwitchStreamSessionLog(): TwitchStreamSessionLog {
  let session: Session | null = null;
  const listeners = new Set<(channelId: TwitchUserId) => void>();

  function begin(
    channelId: TwitchUserId,
    startedAt: number,
    confirmed: boolean,
    at: number,
  ): Session {
    const started: Session = {
      channelId,
      startedAt,
      confirmed,
      partial: confirmed && at - startedAt > sameBroadcastMs,
      countingFrom: at,
      state: "live",
      endedAt: at,
      samples: [],
      spacing: twitchStreamSampleSpacingMs,
      lastSampleAt: at,
      current: null,
      peak: 0,
      viewerTotal: 0,
      viewerReads: 0,
      follows: 0,
      subscriptions: 0,
      giftSubs: 0,
      bits: 0,
      raids: 0,
      chatters: new Set(),
      chattersOverflow: false,
      messages: 0,
      minutes: new Map(),
    };
    session = started;
    for (const listener of listeners) listener(channelId);
    return started;
  }

  const live = (channelId: TwitchUserId): Session | null =>
    session && session.channelId === channelId && session.state === "live" ? session : null;

  return {
    online(channelId, at) {
      const current = live(channelId);
      if (current && Math.abs(at - current.startedAt) <= sameBroadcastMs) return;
      begin(channelId, at, false, at);
    },
    offline(channelId, at) {
      const current = live(channelId);
      if (!current) return;
      current.state = "ended";
      current.endedAt = at;
      current.current = null;
    },
    broadcast(channelId, read, at) {
      const current = session && session.channelId === channelId ? session : null;
      if (read.kind === "offline") {
        // Get Streams may not show a broadcast that has just begun; only one already seen live ends.
        if (current?.state === "live" && current.confirmed) {
          current.state = "ended";
          current.endedAt = at;
          current.current = null;
        }
        return;
      }
      const startedAt = Date.parse(read.startedAt);
      if (!Number.isFinite(startedAt)) return;
      let target: Session;
      if (current && Math.abs(current.startedAt - startedAt) <= sameBroadcastMs) {
        // An ended broadcast stays ended: Get Streams keeps showing one for a while after it stops.
        if (current.state === "ended") return;
        target = current;
      } else if (current && current.state === "live" && !current.confirmed) target = current;
      else target = begin(channelId, startedAt, true, at);
      target.startedAt = startedAt;
      target.confirmed = true;
      sample(target, read.viewers, at);
    },
    activity(channelId, kind, amount) {
      const current = live(channelId);
      if (!current) return;
      switch (kind) {
        case "follow":
          current.follows += 1;
          return;
        case "subscribe":
        case "resubscribe":
          current.subscriptions += 1;
          return;
        case "gift":
          current.giftSubs += amount;
          return;
        case "cheer":
          current.bits += amount;
          return;
        case "raid":
          current.raids += 1;
          return;
        case "redemption":
        case "hype_train":
          return;
      }
    },
    chat(channelId, userId, at) {
      const current = live(channelId);
      if (!current) return;
      current.messages += 1;
      const minute = minuteOf(at);
      current.minutes.set(minute, (current.minutes.get(minute) ?? 0) + 1);
      for (const known of current.minutes.keys())
        if (known < minute - chatWindowMinutes) current.minutes.delete(known);
      if (current.chatters.has(userId)) return;
      if (current.chatters.size < twitchStreamChatterLimit) current.chatters.add(userId);
      else current.chattersOverflow = true;
    },
    view(channelId, at) {
      return session && session.channelId === channelId ? figures(session, at) : null;
    },
    onBegin(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}
