import { LedgerResult } from "../../ledger-result";
import type { TwitchOwnerAccounts } from "../auth/twitch-auth-service";
import type { TwitchRoster, TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChannelEvent, TwitchChannelMessage } from "../events/twitch-channel-event";
import type { TwitchChannelSource } from "../events/twitch-channel-source";
import { Giveaway, giveawayLimits } from "./giveaway";
import type { GiveawayCollectorStatus, GiveawayGap } from "./giveaway";
import type { GiveawayStore } from "./giveaway-store";
import { enrolledChannel } from "../auth/twitch-identity";

type Reader = {
  state: GiveawayCollectorStatus;
  connection: ReturnType<TwitchChannelSource["connect"]> | null;
  closed: boolean;
  queue: { poolId: string; event: TwitchChannelEvent }[];
  work: Promise<void> | null;
  storageFailure: string | null;
  ready: ReturnType<typeof Promise.withResolvers<LedgerResult<void>>>;
};

/** Saved keywords own collection lifetime; browser closure never stops intake or automatic winner claims. */
export function createGiveawayCollector({
  store,
  auth,
  source,
  roster,
  now,
}: {
  readonly store: GiveawayStore;
  readonly auth: TwitchOwnerAccounts;
  readonly source: TwitchChannelSource;
  readonly roster: TwitchRoster;
  readonly now: () => string;
}) {
  const readers = new Map<TwitchUserId, Reader>();
  const starts = new Map<TwitchUserId, Promise<LedgerResult<void>>>();
  const closing = new Set<Promise<void>>();
  let stopped = false;
  const running = (reader: Reader) => !stopped && !reader.closed;
  const recordGap = (channel: TwitchUserId, reader: Reader, reason: GiveawayGap["reason"]) => {
    const result = store.gap(channel, reason, now());
    reader.storageFailure = result.ok ? null : result.error.message;
  };
  const retire = (reader: Reader) => {
    if (reader.closed) return;
    reader.closed = true;
    reader.queue = [];
    reader.ready.resolve(
      LedgerResult.error(
        "request_failed",
        "Giveaway collection stopped before Twitch confirmed the connection. Reconnect the owner and try again.",
      ),
    );
    const task = (reader.connection?.close() ?? Promise.resolve())
      .catch(() => {
        reader.storageFailure =
          "The giveaway reader did not close cleanly. Restart the server before reconnecting.";
      })
      .finally(() => closing.delete(task));
    closing.add(task);
  };
  const unsubscribe = auth.onRevoked((channel) => {
    const reader = readers.get(channel);
    if (!reader) return;
    reader.state = {
      kind: "unavailable",
      message:
        "The channel owner's Twitch grant was revoked. Reconnect the owner to resume the saved keyword.",
    };
    recordGap(channel, reader, "connection");
    retire(reader);
  });
  const pump = (channel: TwitchUserId, reader: Reader) => {
    if (reader.work) return;
    reader.work = (async () => {
      while (running(reader) && reader.queue.length) {
        const next = reader.queue.shift();
        if (!next) break;
        const result = store.ingest(channel, next.poolId, next.event);
        if (!result.ok) recordGap(channel, reader, "storage");
        await new Promise<void>((resolve) => setTimeout(resolve, 0));
      }
    })()
      .catch(() => recordGap(channel, reader, "storage"))
      .finally(() => {
        reader.work = null;
        if (!reader.closed && !stopped && reader.queue.length) pump(channel, reader);
      });
  };
  const start = (channel: TwitchUserId): Promise<LedgerResult<void>> => {
    const pending = starts.get(channel);
    if (pending) return pending;
    const result = (async (): Promise<LedgerResult<void>> => {
      if (stopped || !enrolledChannel(roster, channel))
        return LedgerResult.error(
          "access_denied",
          "This channel cannot collect giveaways in this workspace.",
        );
      const existing = readers.get(channel);
      if (existing && !existing.closed) return LedgerResult.ok(undefined);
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
          "Connect the channel owner's Twitch account with chat read and channel moderation permissions before opening giveaway entries.",
        );
      if (stopped)
        return LedgerResult.error(
          "request_failed",
          "Giveaway collection is shutting down. Retry after the server restarts.",
        );
      const reader: Reader = {
        state: { kind: "connecting" },
        connection: null,
        closed: false,
        queue: [],
        work: null,
        storageFailure: null,
        ready: Promise.withResolvers<LedgerResult<void>>(),
      };
      readers.set(channel, reader);
      try {
        reader.connection = source.connect({
          channelId: channel,
          account: (force) => auth.account(channel, force),
          onState(state) {
            if (stopped || reader.closed) return;
            if (state !== "live" && reader.state.kind === "live")
              reader.ready = Promise.withResolvers<LedgerResult<void>>();
            if (state === "live") {
              const opened = store.openInterval(channel, now());
              reader.storageFailure = opened.ok ? null : opened.error.message;
              reader.state = { kind: "live" };
              reader.ready.resolve(opened);
            } else if (state === "connecting") reader.state = { kind: "connecting" };
            else {
              reader.queue = [];
              reader.state = {
                kind: "unavailable",
                message:
                  "Twitch collection was interrupted. Reconnecting; missed entries, claims and ban events cannot be replayed.",
              };
              recordGap(channel, reader, "connection");
            }
          },
          onEvent(event) {
            if (
              stopped ||
              reader.closed ||
              reader.state.kind !== "live" ||
              event.channelId !== channel
            )
              return;
            if (reader.storageFailure) {
              recordGap(channel, reader, "storage");
              if (reader.storageFailure) return;
            }
            const current = store.read(channel);
            if (!current.ok) {
              recordGap(channel, reader, "storage");
              return;
            }
            const pool = current.value;
            if (!pool || pool.collection.kind !== "active") return;
            if (
              event.kind === "message" &&
              (event.sourceChannelId !== channel ||
                (!Giveaway.matches(pool.collection.keyword, event.text) &&
                  pool.focus?.userId !== event.viewerId))
            )
              return;
            if (reader.queue.length >= giveawayLimits.queue) {
              reader.queue = [];
              recordGap(channel, reader, "overload");
              return;
            }
            reader.queue.push({ poolId: pool.collection.poolId, event });
            pump(channel, reader);
          },
        });
        return LedgerResult.ok(undefined);
      } catch {
        retire(reader);
        reader.state = {
          kind: "unavailable",
          message: "The giveaway collector could not start. Reconnect the channel owner and retry.",
        };
        return LedgerResult.error("request_failed", reader.state.message);
      }
    })().finally(() => starts.delete(channel));
    starts.set(channel, result);
    return result;
  };
  return {
    start,
    async ready(channel: TwitchUserId): Promise<LedgerResult<void>> {
      const started = await start(channel);
      if (!started.ok) return started;
      const reader = readers.get(channel);
      if (!reader || reader.closed)
        return LedgerResult.error(
          "request_failed",
          "Giveaway collection is unavailable. Reconnect the owner and retry.",
        );
      if (reader.state.kind === "live" && !reader.storageFailure) return LedgerResult.ok(undefined);
      const deadline = Promise.withResolvers<LedgerResult<void>>();
      const timer = setTimeout(
        () =>
          deadline.resolve(
            LedgerResult.error(
              "request_failed",
              "Twitch has not connected the giveaway collector yet. Wait for a live connection and retry; no new action was saved.",
            ),
          ),
        12_000,
      );
      try {
        return await Promise.race([reader.ready.promise, deadline.promise]);
      } finally {
        clearTimeout(timer);
      }
    },
    status(channel: TwitchUserId): GiveawayCollectorStatus {
      const reader = readers.get(channel);
      if (reader?.storageFailure) return { kind: "unavailable", message: reader.storageFailure };
      return reader?.state ?? { kind: "idle" };
    },
    reservedMessage(message: TwitchChannelMessage): boolean {
      const current = store.read(message.channelId);
      return (
        !current.ok ||
        (current.value?.collection.kind === "active" &&
          Giveaway.matches(current.value.collection.keyword, message.text))
      );
    },
    async flush(channel: TwitchUserId) {
      await readers.get(channel)?.work;
    },
    async releaseIfStopped(channel: TwitchUserId) {
      const pool = store.read(channel);
      const reader = readers.get(channel);
      if (pool.ok && pool.value?.collection.kind !== "active" && reader) {
        retire(reader);
        readers.delete(channel);
      }
      await Promise.all(closing);
    },
    async resume(reason: "restart" | "account_connected"): Promise<LedgerResult<void>> {
      const pools = store.active();
      if (!pools.ok) return pools;
      let result: LedgerResult<void> = LedgerResult.ok(undefined);
      for (const pool of pools.value) {
        if (reason === "restart") {
          const gap = store.gap(pool.channelId, "restart", now());
          if (!gap.ok) {
            result = gap;
            continue;
          }
        }
        const started = await start(pool.channelId);
        if (!started.ok) result = started;
      }
      return result;
    },
    async close() {
      stopped = true;
      unsubscribe();
      for (const reader of readers.values()) retire(reader);
      await Promise.all([
        ...starts.values(),
        ...closing,
        ...[...readers.values()].flatMap((reader) => (reader.work ? [reader.work] : [])),
      ]);
      readers.clear();
    },
  };
}
export type GiveawayCollector = ReturnType<typeof createGiveawayCollector>;
