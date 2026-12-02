import { GameCallMatcher } from "./game-call-matcher";
import type { GameCallMatcherSource } from "./game-call-matcher";
import type { GameCallStore } from "./game-call-store";
import type { TwitchChannelSource } from "../events/twitch-channel-source";
import type { TwitchChannelMessage } from "../events/twitch-channel-event";
import type { GameCallCollectorStatus, GameCallGapReason } from "./game-call-pool";
import type { TwitchOwnerAccounts } from "../auth/twitch-auth-service";
import type { TwitchRoster, TwitchUserId } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { enrolledChannel } from "../auth/twitch-identity";

type QueuedCall = {
  message: TwitchChannelMessage;
  submitted: string;
  generation: number;
  roundId: string;
};
type Collector = {
  queue: QueuedCall[];
  work: Promise<void> | null;
  state: GameCallCollectorStatus;
  storageFailure: string | null;
  transport:
    | { kind: "opening" }
    | { kind: "open"; close: () => Promise<void> }
    | { kind: "closed" };
};

/** Browser-independent owner collectors preserve collection intent, bound intake, and surface every dropped interval. */
export function createGameCallCollector(dependencies: {
  readonly store: GameCallStore;
  readonly matcher: GameCallMatcherSource;
  readonly auth: TwitchOwnerAccounts;
  readonly source: TwitchChannelSource;
  readonly reservedMessage?: (message: TwitchChannelMessage) => boolean;
  readonly roster: TwitchRoster;
  readonly now: () => string;
}) {
  const { store, matcher, auth, source, roster, now } = dependencies;
  const collectors = new Map<TwitchUserId, Collector>();
  const starting = new Map<TwitchUserId, Promise<LedgerResult<void>>>();
  const closing = new Set<Promise<void>>();
  let lifecycle: "running" | "closed" = "running";
  const running = () => lifecycle === "running";
  const open = (collector: Collector) => running() && collector.transport.kind !== "closed";
  const gap = (channel: TwitchUserId, collector: Collector, reason: GameCallGapReason) => {
    const result = store.gap(channel, reason, now());
    collector.storageFailure = result.ok ? null : result.error.message;
  };
  const stop = (collector: Collector) => {
    const transport = collector.transport;
    collector.transport = { kind: "closed" };
    collector.queue = [];
    if (transport.kind === "open") {
      const task = transport
        .close()
        .catch(() => {
          collector.storageFailure =
            "The game-call connection could not close cleanly. Restart the dev server before resuming collection.";
        })
        .finally(() => closing.delete(task));
      closing.add(task);
    }
  };
  const unsubscribe = auth.onRevoked((channel) => {
    const collector = collectors.get(channel);
    if (!collector) return;
    collector.state = {
      kind: "unavailable",
      message:
        "The channel owner's Twitch connection was revoked. Reconnect that account to resume collection.",
    };
    gap(channel, collector, "connection");
    stop(collector);
  });
  const pump = (channel: TwitchUserId, collector: Collector) => {
    if (collector.work) return;
    const run = async () => {
      while (open(collector) && collector.queue.length > 0) {
        const queued = collector.queue.shift();
        if (!queued) break;
        const catalog = await matcher.load();
        if (!open(collector)) return;
        if (dependencies.reservedMessage?.(queued.message)) continue;
        if (!catalog.ok) {
          gap(channel, collector, "catalog");
          continue;
        }
        const current = store.read(channel);
        if (!current.ok) {
          collector.storageFailure = current.error.message;
          continue;
        }
        const match = GameCallMatcher.match(queued.submitted, current.value, catalog.value);
        const written = store.ingest({ ...queued, match }, catalog.value);
        if (!written.ok) gap(channel, collector, "storage");
        // Yield after each command; a burst must not monopolize the shared API process.
        await new Promise<void>((resolve) => setTimeout(resolve, 0));
      }
    };
    collector.work = run()
      .catch(() => gap(channel, collector, "storage"))
      .finally(() => {
        collector.work = null;
        if (open(collector) && collector.queue.length > 0) pump(channel, collector);
      });
  };
  const start = (channel: TwitchUserId): Promise<LedgerResult<void>> => {
    const pending = starting.get(channel);
    if (pending) return pending;
    const run = async (): Promise<LedgerResult<void>> => {
      if (!running() || !enrolledChannel(roster, channel))
        return LedgerResult.error(
          "access_denied",
          "This channel cannot run a collector in the current workspace.",
        );
      const existing = collectors.get(channel);
      if (existing && existing.transport.kind !== "closed") return LedgerResult.ok(undefined);
      const owner = await auth.account(channel, false);
      if (
        !owner.ok ||
        owner.value.identity.userId !== channel ||
        !["user:read:chat", "channel:moderate"].every((scope) =>
          owner.value.identity.scopes.includes(scope),
        )
      )
        return LedgerResult.error(
          "access_denied",
          "Connect the channel owner's Twitch account with chat read and channel moderation permissions before collecting calls. Members with the calls permission can then manage the pool through their own sessions.",
        );
      if (!running())
        return LedgerResult.error(
          "request_failed",
          "The collector is shutting down. Restart the dev server before collecting calls.",
        );
      const collector: Collector = {
        queue: [],
        work: null,
        transport: { kind: "opening" },
        state: { kind: "connecting" },
        storageFailure: null,
      };
      collectors.set(channel, collector);
      try {
        const connection = source.connect({
          channelId: channel,
          account: (force) => auth.account(channel, force),
          onState(state) {
            if (lifecycle === "closed" || collector.transport.kind === "closed") return;
            if (state === "live") {
              const opened = store.openInterval(channel, now());
              if (!opened.ok) collector.storageFailure = opened.error.message;
              collector.state = { kind: "live" };
            } else if (state === "connecting") collector.state = { kind: "connecting" };
            else {
              collector.state = {
                kind: "unavailable",
                message:
                  "Twitch collection was interrupted. Reconnecting; missed calls and ban events cannot be replayed.",
              };
              gap(channel, collector, "connection");
            }
          },
          onEvent(event) {
            if (
              lifecycle === "closed" ||
              collector.transport.kind === "closed" ||
              event.channelId !== channel
            )
              return;
            if (collector.storageFailure) {
              gap(channel, collector, "storage");
              if (collector.storageFailure) return;
            }
            if (event.kind === "moderation") {
              const result = store.moderate(event);
              if (!result.ok) gap(channel, collector, "storage");
              return;
            }
            if (collector.state.kind !== "live" || event.sourceChannelId !== channel) return;
            if (dependencies.reservedMessage?.(event)) return;
            const submitted = GameCallMatcher.command(event.text);
            if (!submitted) return;
            const pool = store.read(channel);
            if (!pool.ok) {
              collector.storageFailure = pool.error.message;
              return;
            }
            if (pool.value.collection.kind !== "listening") return;
            if (collector.queue.length >= 250) {
              collector.queue = [];
              gap(channel, collector, "overload");
              return;
            }
            collector.queue.push({
              message: event,
              submitted,
              generation: pool.value.generation,
              roundId: pool.value.roundId,
            });
            pump(channel, collector);
          },
        });
        collector.transport = { kind: "open", close: () => connection.close() };
        return LedgerResult.ok(undefined);
      } catch {
        collector.transport = { kind: "closed" };
        collector.state = {
          kind: "unavailable",
          message:
            "The game-call collector could not start. Check the owner's Twitch connection and retry.",
        };
        return LedgerResult.error("request_failed", collector.state.message);
      }
    };
    const result = run().finally(() => starting.delete(channel));
    starting.set(channel, result);
    return result;
  };
  return {
    start,
    status(channel: TwitchUserId): GameCallCollectorStatus {
      const collector = collectors.get(channel);
      return collector?.storageFailure
        ? { kind: "unavailable", message: collector.storageFailure }
        : (collector?.state ?? { kind: "idle" });
    },
    async flush(channel: TwitchUserId): Promise<void> {
      await collectors.get(channel)?.work;
    },
    async resume(reason: "restart" | "account_connected"): Promise<LedgerResult<void>> {
      const pools = store.saved();
      if (!pools.ok) return pools;
      let result: LedgerResult<void> = LedgerResult.ok(undefined);
      for (const pool of pools.value) {
        if (
          !enrolledChannel(roster, pool.channelId) ||
          (pool.collection.kind === "paused" &&
            !pool.viewers.some((entry) => entry.accepted || entry.pending))
        )
          continue;
        if (reason === "restart") {
          const interrupted = store.gap(pool.channelId, "restart", now());
          if (!interrupted.ok) {
            result = interrupted;
            continue;
          }
        }
        const resumed = await start(pool.channelId);
        if (!resumed.ok) result = resumed;
      }
      return result;
    },
    async close(): Promise<void> {
      lifecycle = "closed";
      unsubscribe();
      for (const collector of collectors.values()) stop(collector);
      await Promise.all([
        ...starting.values(),
        ...closing,
        ...[...collectors.values()].flatMap((collector) =>
          collector.work ? [collector.work] : [],
        ),
      ]);
      collectors.clear();
    },
  };
}
export type GameCallCollector = ReturnType<typeof createGameCallCollector>;
