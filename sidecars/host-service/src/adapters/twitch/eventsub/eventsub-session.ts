import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { EventSubSessionCount } from "./eventsub-session-count";

const subscriptionsUrl = "https://api.twitch.tv/helix/eventsub/subscriptions";
/** Twitch's limit of subscriptions on one WebSocket session. */
export const eventSubSessionSubscriptionLimit = 300;

/** One subscription a consumer asks for. Condition values are user IDs; empty values are not sent. */
export type EventSubRequest = {
  readonly type: string;
  readonly version: string;
  readonly condition: Readonly<Record<string, string>>;
};

/** A notification routed to the consumer whose subscription it is. */
export type EventSubNotification = {
  /** The consumer's own subscription this notification belongs to. */
  readonly request: EventSubRequest;
  readonly messageId: string;
  /** Twitch's `message_timestamp` exactly as sent, up to nine fractional digits; consumers parse it. */
  readonly timestamp: string;
  readonly event: unknown;
  /** `subscribing` while some of the consumer's subscriptions are still being created. */
  readonly phase: "subscribing" | "live";
};

/** A consumer's view of the session; `live` lists the subscriptions Twitch would not create. */
export type EventSubConsumerState =
  | { readonly kind: "connecting" }
  | { readonly kind: "live"; readonly refused: readonly EventSubRequest[] }
  | { readonly kind: "gap" }
  | { readonly kind: "unavailable" };

export type EventSubConsumer = {
  /** For logs: `collection`, `stream`, `moderation:automod`. */
  readonly name: string;
  readonly subscriptions: readonly EventSubRequest[];
  /**
   * `all`: any subscription Twitch does not create fails this consumer, which then retries or waits as `retry` says.
   * `available`: refused subscriptions are skipped and listed in `live`; a rate limit skips the rest.
   */
  readonly require: "all" | "available";
  /** Whether a failed consumer subscribes again after a backoff; otherwise it waits for the next session. */
  readonly retry: boolean;
  /** The consumer's own access token, refreshed when `force` is set. */
  readonly token: (force: boolean) => Promise<LedgerResult<string>>;
  readonly onState: (state: EventSubConsumerState) => void;
  readonly onNotification: (notification: EventSubNotification) => void;
};

export type EventSubAttachment = {
  /**
   * The consumer's own failure (an unreadable payload): it reports `state`, its subscriptions are deleted, and it
   * subscribes again as `retry` says. Other consumers keep their subscriptions and events.
   */
  fail(state: "gap" | "unavailable"): void;
  /** Deletes this consumer's subscriptions, or closes the socket when no other consumer remains. */
  close(): Promise<void>;
};

export type EventSubSessionStatus = {
  /** Open sockets: one, briefly two while Twitch hands the session over, or none without consumers. */
  readonly sockets: number;
  readonly consumers: number;
  readonly subscriptions: number;
};

/**
 * One EventSub WebSocket session shared by several consumers that read with the same user's token. The session owns the
 * socket, keepalive and reconnects; consumers own their subscriptions, states and payload parsing. A consumer's failure
 * (a refused subscription, a revocation, an unreadable payload) deletes and re-creates only its own subscriptions.
 * Losing the socket reports a gap to every consumer and subscribes all of them again on a new session. A create whose
 * outcome is unknown (a timeout, a 5xx, an unreadable reply) is only certainly gone with its socket, so releasing it
 * restarts the session.
 */
export type EventSubSession = {
  attach(consumer: EventSubConsumer): EventSubAttachment;
  status(): EventSubSessionStatus;
};

/** The socket surface the session uses; frames that are not text arrive as `null`. */
export type EventSubSocket = {
  listen(handlers: {
    readonly message: (data: string | null) => void;
    readonly close: () => void;
    readonly error: () => void;
  }): void;
  close(): void;
};

const textFrame = z.string();
export function openWebSocket(url: string): EventSubSocket {
  const socket = new WebSocket(url);
  return {
    listen(handlers) {
      socket.addEventListener("message", (frame) => {
        const text = textFrame.safeParse(frame.data);
        handlers.message(text.success ? text.data : null);
      });
      socket.addEventListener("close", () => handlers.close());
      socket.addEventListener("error", () => handlers.error());
    },
    close: () => socket.close(),
  };
}

/** Where consumers attach: one shared session (the standalone owner) or a session per connection (checkout). */
export type EventSubSessions = { session(): EventSubSession };
export const EventSubSessions = {
  shared(session: EventSubSession): EventSubSessions {
    return { session: () => session };
  },
  /** Each connection gets its own session, which closes with its last consumer. */
  dedicated(options: EventSubSessionOptions): EventSubSessions {
    return { session: () => createEventSubSession(options) };
  },
} as const;

export type EventSubSessionOptions = {
  readonly clientId: string;
  readonly fetcher: (request: Request) => Promise<Response>;
  readonly connectSocket?: (url: string) => EventSubSocket;
  readonly initialUrl?: string;
  /** Counts this session's sockets under `holder`. */
  readonly count?: { readonly sessions: EventSubSessionCount; readonly holder: string };
  /** Delay before attempt `attempt` (from 0) after a failure; tests shorten it. */
  readonly backoffMs?: (attempt: number) => number;
};

const envelopeSchema = z.object({
  metadata: z.object({
    message_id: z.string().min(1).max(128),
    message_type: z.string().max(64),
    message_timestamp: z.string().min(1).max(64),
  }),
  payload: z.unknown(),
});
const welcomeSchema = z.object({
  session: z.object({
    id: z.string().min(1).max(256),
    keepalive_timeout_seconds: z.number().int().min(1).max(600),
  }),
});
const reconnectSchema = z.object({ session: z.object({ reconnect_url: z.url() }) });
const subscriptionSchema = z.object({
  id: z.string().min(1).max(128).optional(),
  type: z.string().min(1).max(100),
  version: z.string().min(1).max(10),
  // Twitch sends unset condition fields as empty strings; only non-empty text values identify a subscription.
  condition: z.record(z.string().max(100), z.unknown()).transform((condition) =>
    Object.fromEntries(
      Object.entries(condition).flatMap(([name, value]) => {
        const text = z.string().min(1).max(100).safeParse(value);
        return text.success ? [[name, text.data]] : [];
      }),
    ),
  ),
});
const notificationSchema = z.object({ subscription: subscriptionSchema, event: z.unknown() });
const revocationSchema = z.object({ subscription: subscriptionSchema });
const createdSchema = z.object({
  data: z.array(z.object({ id: z.string().min(1).max(128), status: z.literal("enabled") })).min(1),
});

/** Routing key: type, version and the non-empty condition values, which Twitch echoes on every notification. */
function routeKey(type: string, version: string, condition: Readonly<Record<string, string>>) {
  const values = Object.entries(condition)
    .flatMap(([name, value]) => (value ? [`${name}=${value}`] : []))
    .toSorted();
  return `${type}@${version}?${values.join("&")}`;
}
const requestKey = (request: EventSubRequest) =>
  routeKey(request.type, request.version, request.condition);

type Connection = {
  readonly socket: EventSubSocket;
  readonly controller: AbortController;
  phase: "welcome" | "open" | "closed";
  sessionId: string | null;
  timer: ReturnType<typeof setTimeout> | null;
  keepalive: number;
};
/** A subscription a consumer holds on the current socket; `id` is null until Twitch confirms it, or once revoked. */
type Held = { readonly request: EventSubRequest; readonly key: string; id: string | null };
type Entry = {
  readonly consumer: EventSubConsumer;
  phase: "waiting" | "subscribing" | "live" | "down" | "closed";
  /** Bumped by every reset, close or lost socket, fencing out older subscribe work. */
  generation: number;
  readonly held: Map<string, Held>;
  /** A create whose outcome is unknown; only closing the socket guarantees it is gone. */
  uncertain: boolean;
  work: Promise<void> | null;
  /** Deleting what this consumer held after a reset or close; a new holder of the same subscription waits for it. */
  releasing: Promise<void> | null;
  retry: ReturnType<typeof setTimeout> | null;
  attempts: number;
};
type Created =
  | { readonly kind: "created"; readonly id: string }
  | { readonly kind: "refused" }
  | { readonly kind: "limited" }
  | { readonly kind: "failed"; readonly uncertain: boolean };

const defaultBackoff = (attempt: number) => Math.min(30_000, 1000 * 2 ** Math.min(attempt, 5));

export function createEventSubSession(options: EventSubSessionOptions): EventSubSession {
  const { clientId, fetcher, count } = options;
  const connectSocket = options.connectSocket ?? openWebSocket;
  const initialUrl = options.initialUrl ?? "wss://eventsub.wss.twitch.tv/ws";
  const backoff = options.backoffMs ?? defaultBackoff;
  let current: Connection | null = null;
  let replacement: Connection | null = null;
  let reopen: ReturnType<typeof setTimeout> | null = null;
  let attempts = 0;
  /** Bumped for every new socket (not a handover); held subscriptions belong to one epoch. */
  let epoch = 0;
  const entries = new Set<Entry>();
  const owners = new Map<string, Entry>();
  const byId = new Map<string, string>();
  const tasks = new Set<Promise<void>>();
  const track = (task: Promise<void>) => {
    const tracked = task.finally(() => tasks.delete(tracked));
    tasks.add(tracked);
    return tracked;
  };

  const retire = (connection: Connection | null) => {
    if (!connection || connection.phase === "closed") return;
    connection.phase = "closed";
    connection.controller.abort();
    if (connection.timer) clearTimeout(connection.timer);
    connection.socket.close();
    count?.sessions.closed(count.holder);
  };
  const forget = () => {
    epoch += 1;
    owners.clear();
    byId.clear();
    for (const entry of entries) {
      entry.held.clear();
      entry.uncertain = false;
      entry.generation += 1;
      if (entry.retry) clearTimeout(entry.retry);
      entry.retry = null;
    }
  };

  const failSession = (connection: Connection | null, state: "gap" | "unavailable") => {
    if (
      !connection ||
      connection.phase === "closed" ||
      (connection !== current && connection !== replacement)
    )
      return;
    retire(current);
    retire(replacement);
    current = null;
    replacement = null;
    forget();
    for (const entry of entries) {
      if (entry.phase !== "down") entry.consumer.onState({ kind: state });
      entry.phase = "waiting";
    }
    if (entries.size === 0) return;
    if (reopen) clearTimeout(reopen);
    reopen = setTimeout(() => {
      reopen = null;
      if (entries.size > 0) open(initialUrl, false);
    }, backoff(attempts++));
  };

  const heartbeat = (connection: Connection) => {
    if (connection.timer) clearTimeout(connection.timer);
    connection.timer = setTimeout(() => failSession(connection, "gap"), connection.keepalive);
  };

  const request = async (
    entry: Entry,
    signal: AbortSignal,
    method: "POST" | "DELETE",
    build: (token: string) => Request,
  ): Promise<LedgerResult<Response>> => {
    for (let attempt = 0; attempt < 2; attempt++) {
      const token = await entry.consumer.token(attempt > 0);
      if (!token.ok) return token;
      if (signal.aborted) return LedgerResult.error("request_failed", "The session closed.");
      const response = await fetcher(build(token.value));
      // A 401 creates and deletes nothing, so asking again with a refreshed token sends nothing twice.
      if (response.status === 401 && attempt === 0) {
        await response.body?.cancel();
        continue;
      }
      return LedgerResult.ok(response);
    }
    return LedgerResult.error("access_denied", `Twitch refused the ${method} twice.`);
  };

  const create = async (
    entry: Entry,
    connection: Connection,
    subscription: EventSubRequest,
  ): Promise<Created> => {
    const sessionId = connection.sessionId;
    if (!sessionId) return { kind: "failed", uncertain: false };
    const signal = AbortSignal.any([connection.controller.signal, AbortSignal.timeout(10_000)]);
    let sent = false;
    try {
      const result = await request(entry, signal, "POST", (token) => {
        sent = true;
        return new Request(subscriptionsUrl, {
          method: "POST",
          redirect: "error",
          signal,
          headers: {
            "Client-Id": clientId,
            Authorization: `Bearer ${token}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify({
            type: subscription.type,
            version: subscription.version,
            condition: subscription.condition,
            transport: { method: "websocket", session_id: sessionId },
          }),
        });
      });
      if (!result.ok)
        return result.error.code === "access_denied" && sent
          ? { kind: "refused" }
          : { kind: "failed", uncertain: false };
      const response = result.value;
      if (response.status === 429) {
        await response.body?.cancel();
        return { kind: "limited" };
      }
      if (response.status >= 500) {
        await response.body?.cancel();
        return { kind: "failed", uncertain: true };
      }
      if (!response.ok) {
        await response.body?.cancel();
        return { kind: "refused" };
      }
      const created = createdSchema.safeParse(await response.json());
      const first = created.success ? created.data.data[0] : undefined;
      return first ? { kind: "created", id: first.id } : { kind: "failed", uncertain: true };
    } catch {
      return { kind: "failed", uncertain: sent };
    }
  };

  /** Deletes one subscription; a 404 means Twitch already removed it. */
  const remove = async (entry: Entry, id: string): Promise<boolean> => {
    const signal = AbortSignal.timeout(10_000);
    try {
      const result = await request(
        entry,
        signal,
        "DELETE",
        (token) =>
          new Request(`${subscriptionsUrl}?id=${encodeURIComponent(id)}`, {
            method: "DELETE",
            redirect: "error",
            signal,
            headers: { "Client-Id": clientId, Authorization: `Bearer ${token}` },
          }),
      );
      if (!result.ok) return false;
      await result.value.body?.cancel();
      return result.value.ok || result.value.status === 404;
    } catch {
      return false;
    }
  };

  /**
   * Gives up every subscription `entry` holds once `work` settles; `false` when one may still exist on Twitch, so only
   * a new socket can clear it.
   */
  const release = async (entry: Entry, work: Promise<void> | null): Promise<boolean> => {
    const owned = epoch;
    if (work) await work;
    if (epoch !== owned) return true;
    const held = [...entry.held.values()];
    entry.held.clear();
    const uncertain = entry.uncertain;
    entry.uncertain = false;
    let removed = !uncertain;
    for (const item of held) {
      if (removed && item.id && epoch === owned) removed = await remove(entry, item.id);
    }
    if (epoch === owned)
      for (const item of held) {
        if (owners.get(item.key) === entry) owners.delete(item.key);
        if (item.id) byId.delete(item.id);
      }
    return removed || epoch !== owned;
  };

  const subscribe = async (entry: Entry, generation: number, connection: Connection) => {
    const owned = epoch;
    const valid = () =>
      entry.generation === generation &&
      entry.phase === "subscribing" &&
      current === connection &&
      connection.phase === "open";
    const { subscriptions, require } = entry.consumer;
    const refused: EventSubRequest[] = [];
    for (const [index, subscription] of subscriptions.entries()) {
      const key = requestKey(subscription);
      // A consumer that just failed or closed may still hold this subscription; Twitch would refuse a duplicate.
      for (
        let owner = owners.get(key);
        owner &&
        owner !== entry &&
        owner.releasing &&
        (owner.phase === "down" || owner.phase === "closed");
        owner = owners.get(key)
      ) {
        await owner.releasing;
        if (!valid()) return;
      }
      if (!valid()) return;
      const owner = owners.get(key);
      let outcome: Created;
      if (owner === entry) continue;
      if (owner) {
        console.warn("eventsub_subscription_conflict", {
          consumer: entry.consumer.name,
          holder: owner.consumer.name,
          type: subscription.type,
        });
        outcome = { kind: "refused" };
      } else if (owners.size >= eventSubSessionSubscriptionLimit) {
        console.warn("eventsub_session_full", {
          consumer: entry.consumer.name,
          type: subscription.type,
          limit: eventSubSessionSubscriptionLimit,
        });
        outcome = { kind: "refused" };
      } else {
        const held: Held = { request: subscription, key, id: null };
        owners.set(key, entry);
        entry.held.set(key, held);
        outcome = await create(entry, connection, subscription);
        if (outcome.kind === "created") held.id = outcome.id;
        if (!valid()) {
          // The reset or close that fenced this work releases what it holds; a lost socket took it already.
          if (outcome.kind === "failed" && outcome.uncertain && epoch === owned)
            entry.uncertain = true;
          return;
        }
        if (outcome.kind === "created") byId.set(outcome.id, key);
        else if (outcome.kind === "failed" && outcome.uncertain) entry.uncertain = true;
        else {
          entry.held.delete(key);
          owners.delete(key);
        }
      }
      if (outcome.kind === "created") continue;
      if (require === "all" || outcome.kind === "failed") {
        console.warn("eventsub_consumer_subscription_failed", {
          consumer: entry.consumer.name,
          type: subscription.type,
          outcome: outcome.kind,
        });
        reset(entry, "unavailable", generation);
        return;
      }
      if (outcome.kind === "limited") {
        // Twitch's limit applies to every later request too; the rest wait for the next attempt.
        refused.push(...subscriptions.slice(index));
        break;
      }
      refused.push(subscription);
    }
    if (!valid()) return;
    entry.phase = "live";
    entry.attempts = 0;
    attempts = 0;
    entry.consumer.onState({ kind: "live", refused });
  };

  const start = (entry: Entry) => {
    const connection = current;
    // During a handover, subscriptions wait for the new session's ID.
    if (!connection || connection.phase !== "open" || replacement || entry.phase !== "waiting")
      return;
    entry.phase = "subscribing";
    entry.generation += 1;
    const generation = entry.generation;
    const work = track(
      subscribe(entry, generation, connection).catch(() => reset(entry, "unavailable", generation)),
    ).finally(() => {
      if (entry.work === work) entry.work = null;
    });
    entry.work = work;
  };
  const startWaiting = () => {
    for (const entry of entries) start(entry);
  };

  /** Fails one consumer: it reports `state`, releases its subscriptions, then subscribes again as it asked. */
  const reset = (entry: Entry, state: "gap" | "unavailable", generation?: number) => {
    if (generation !== undefined && entry.generation !== generation) return;
    if (entry.phase !== "subscribing" && entry.phase !== "live") return;
    entry.generation += 1;
    entry.phase = "down";
    const connection = current;
    const owned = epoch;
    entry.consumer.onState({ kind: state });
    const releasing = track(
      release(entry, entry.work).then((released) => {
        if (epoch !== owned) return;
        if (!released) {
          console.warn("eventsub_release_uncertain", { consumer: entry.consumer.name });
          failSession(connection, "unavailable");
          return;
        }
        if (!entry.consumer.retry || entry.phase !== "down" || !entries.has(entry)) return;
        entry.retry = setTimeout(
          () => {
            entry.retry = null;
            if (entry.phase !== "down" || epoch !== owned) return;
            entry.phase = "waiting";
            entry.consumer.onState({ kind: "connecting" });
            start(entry);
          },
          backoff(entry.attempts++),
        );
      }),
    ).finally(() => {
      if (entry.releasing === releasing) entry.releasing = null;
    });
    entry.releasing = releasing;
  };

  const route = (subscription: z.infer<typeof subscriptionSchema>) => {
    const key =
      (subscription.id ? byId.get(subscription.id) : undefined) ??
      routeKey(subscription.type, subscription.version, subscription.condition);
    const entry = owners.get(key);
    const held = entry?.held.get(key);
    return entry && held ? { entry, held } : null;
  };

  const frame = (connection: Connection, handover: boolean, data: string | null) => {
    if (connection.phase === "closed") return;
    try {
      const parsed =
        data !== null && data.length <= 256 * 1024
          ? envelopeSchema.safeParse(JSON.parse(data))
          : null;
      if (!parsed?.success) {
        failSession(connection, "unavailable");
        return;
      }
      heartbeat(connection);
      const { metadata, payload } = parsed.data;
      switch (metadata.message_type) {
        case "session_welcome": {
          const welcome = welcomeSchema.safeParse(payload);
          if (!welcome.success || connection.phase !== "welcome") {
            failSession(connection, "unavailable");
            return;
          }
          connection.phase = "open";
          connection.sessionId = welcome.data.session.id;
          connection.keepalive = welcome.data.session.keepalive_timeout_seconds * 1100;
          heartbeat(connection);
          // A reconnect carries every subscription over to the new session.
          if (handover) {
            if (replacement !== connection || current?.phase !== "open") {
              failSession(connection, "unavailable");
              return;
            }
            const previous = current;
            current = connection;
            replacement = null;
            retire(previous);
          }
          startWaiting();
          return;
        }
        case "session_keepalive":
          return;
        case "session_reconnect": {
          const reconnect = reconnectSchema.safeParse(payload);
          const busy = [...entries].some((entry) => entry.phase === "subscribing");
          if (
            !reconnect.success ||
            replacement ||
            current !== connection ||
            connection.phase !== "open" ||
            busy
          ) {
            failSession(connection, "unavailable");
            return;
          }
          const target = new URL(reconnect.data.session.reconnect_url);
          const initial = new URL(initialUrl);
          if (
            target.origin !== initial.origin ||
            target.pathname !== initial.pathname ||
            target.username ||
            target.password
          ) {
            failSession(connection, "unavailable");
            return;
          }
          open(target.toString(), true);
          return;
        }
        case "notification": {
          const notification = notificationSchema.safeParse(payload);
          if (!notification.success) {
            failSession(connection, "unavailable");
            return;
          }
          const routed = route(notification.data.subscription);
          if (!routed) {
            console.warn("eventsub_unrouted_notification", {
              type: notification.data.subscription.type,
            });
            return;
          }
          const { entry, held } = routed;
          if (entry.phase !== "subscribing" && entry.phase !== "live") return;
          try {
            entry.consumer.onNotification({
              request: held.request,
              messageId: metadata.message_id,
              timestamp: metadata.message_timestamp,
              event: notification.data.event,
              phase: entry.phase,
            });
          } catch {
            // One consumer's unreadable payload is that consumer's failure, not the session's.
            reset(entry, "unavailable");
          }
          return;
        }
        case "revocation": {
          const revocation = revocationSchema.safeParse(payload);
          const routed = revocation.success ? route(revocation.data.subscription) : null;
          if (!routed) return;
          // Twitch already removed it (a permission was withdrawn); the consumer's other subscriptions are released.
          if (routed.held.id) byId.delete(routed.held.id);
          routed.held.id = null;
          console.warn("eventsub_subscription_revoked", {
            consumer: routed.entry.consumer.name,
            type: routed.held.request.type,
          });
          reset(routed.entry, "unavailable");
          return;
        }
        default:
          failSession(connection, "unavailable");
      }
    } catch {
      failSession(connection, "unavailable");
    }
  };

  const open = (url: string, handover: boolean) => {
    if (entries.size === 0) return;
    if (!handover) {
      forget();
      for (const entry of entries) {
        entry.phase = "waiting";
        entry.consumer.onState({ kind: "connecting" });
      }
    }
    const connection: Connection = {
      socket: connectSocket(url),
      controller: new AbortController(),
      phase: "welcome",
      sessionId: null,
      timer: null,
      keepalive: 10_000,
    };
    if (handover) replacement = connection;
    else current = connection;
    count?.sessions.opened(count.holder);
    heartbeat(connection);
    connection.socket.listen({
      message: (data) => frame(connection, handover, data),
      close: () => failSession(connection, "gap"),
      error: () => failSession(connection, "unavailable"),
    });
  };

  const shutdown = () => {
    if (reopen) clearTimeout(reopen);
    reopen = null;
    retire(current);
    retire(replacement);
    current = null;
    replacement = null;
    attempts = 0;
    forget();
  };

  return {
    attach(consumer) {
      const entry: Entry = {
        consumer,
        phase: "waiting",
        generation: 0,
        held: new Map(),
        uncertain: false,
        work: null,
        releasing: null,
        retry: null,
        attempts: 0,
      };
      entries.add(entry);
      if (!current && !reopen) open(initialUrl, false);
      else {
        consumer.onState({ kind: "connecting" });
        start(entry);
      }
      let closing: Promise<void> | null = null;
      return {
        fail(state) {
          reset(entry, state);
        },
        close() {
          if (closing) return closing;
          const work = entry.work;
          entry.phase = "closed";
          entry.generation += 1;
          if (entry.retry) clearTimeout(entry.retry);
          entry.retry = null;
          entries.delete(entry);
          if (entries.size === 0) {
            // The socket's subscriptions end with it.
            shutdown();
            closing = Promise.all(tasks).then(() => undefined);
            return closing;
          }
          const connection = current;
          const owned = epoch;
          closing = track(
            release(entry, work).then((released) => {
              if (!released && epoch === owned) failSession(connection, "unavailable");
            }),
          );
          entry.releasing = closing;
          return closing;
        },
      };
    },
    status() {
      return {
        sockets: (current ? 1 : 0) + (replacement ? 1 : 0),
        consumers: entries.size,
        subscriptions: owners.size,
      };
    },
  };
}
