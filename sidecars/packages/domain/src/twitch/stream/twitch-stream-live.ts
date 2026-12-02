import { z } from "zod";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { twitchStreamActivitySchema } from "./twitch-stream-activity";
import { twitchRedemptionEventSchema } from "./twitch-stream-rewards";
import {
  TwitchStreamGoals,
  twitchStreamGoalLimit,
  twitchStreamGoalSchema,
} from "./twitch-stream-goals";
import type { TwitchStreamGoal } from "./twitch-stream-goals";
import {
  TwitchStream,
  twitchStreamCategorySchema,
  twitchStreamLabelSchema,
  twitchStreamPollSchema,
  twitchStreamPredictionSchema,
} from "./twitch-stream";
import type {
  OwnerStream,
  TwitchStreamPoll,
  TwitchStreamPrediction,
  TwitchStreamSnapshot,
  TwitchStreamSource,
} from "./twitch-stream";

const moment = z.iso.datetime({ offset: true });

/** One EventSub notification about the owner's own channel, already read from Twitch's payload. */
export const twitchStreamEventSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("poll"),
    phase: z.enum(["begin", "progress", "end"]),
    /** Twitch's message timestamp, which orders progress updates. */
    at: moment,
    poll: twitchStreamPollSchema,
  }),
  z.object({
    kind: z.literal("prediction"),
    phase: z.enum(["begin", "progress", "lock", "end"]),
    at: moment,
    prediction: twitchStreamPredictionSchema,
  }),
  z.object({ kind: z.literal("online"), at: moment }),
  z.object({ kind: z.literal("offline"), at: moment }),
  z.object({
    kind: z.literal("update"),
    at: moment,
    title: z.string().max(1000),
    language: z.string().max(30),
    category: twitchStreamCategorySchema.nullable(),
    labels: z.array(twitchStreamLabelSchema).max(6),
  }),
  z.object({ kind: z.literal("follow"), at: moment }),
  z.object({
    kind: z.literal("ad_break"),
    at: moment,
    startedAt: moment,
    durationSeconds: z.number().int().nonnegative(),
  }),
  z.object({ kind: z.literal("subscribe"), at: moment }),
  /**
   * Something for the activity feed; a follow or a new sub also sends its `follow` or `subscribe` event. `amount` is
   * the gift subs, bits or raiders it brought (1 otherwise), for the broadcast's counts.
   */
  z.object({
    kind: z.literal("activity"),
    at: moment,
    activity: twitchStreamActivitySchema,
    amount: z.number().int().nonnegative(),
  }),
  /** A creator goal began, moved or ended (achieved or not); an ended goal leaves the list. */
  z.object({
    kind: z.literal("goal"),
    phase: z.enum(["begin", "progress", "end"]),
    at: moment,
    goal: twitchStreamGoalSchema,
  }),
  /** A channel point redemption added or changed; the reward queue follows it (`OwnerRewards.apply`). */
  twitchRedemptionEventSchema,
  /** Twitch reported a change in a form this version cannot read; the snapshot is read again instead. */
  z.object({ kind: z.literal("reread"), at: moment }),
]);
export type TwitchStreamEvent = z.infer<typeof twitchStreamEventSchema>;

/**
 * Who a subscription's condition names: the owner's channel; for `channel.follow` the owner also as the moderator
 * reading followers; for `channel.raid` the owner's channel as the one raided.
 */
export type TwitchStreamCondition = "broadcaster" | "broadcaster_moderator" | "raid_target";

/** An EventSub subscription the stream manager makes, and the permissions any one of which allows it. */
export type TwitchStreamSubscription = {
  readonly type: string;
  readonly version: "1" | "2";
  readonly condition: TwitchStreamCondition;
  readonly scopes: readonly string[];
};

const subscription = (
  type: string,
  version: "1" | "2",
  scopes: readonly string[],
  condition: TwitchStreamCondition = "broadcaster",
): TwitchStreamSubscription => ({ type, version, condition, scopes });
const polls = TwitchStream.readScopes.poll;
const predictions = TwitchStream.readScopes.prediction;
const subscribers = TwitchStream.readScopes.subscribers;
const goalScopes = TwitchStream.readScopes.goals;

/** Every subscription, all on the owner's own channel; each costs nothing because the owner authorized it. */
export const twitchStreamSubscriptions: readonly TwitchStreamSubscription[] = [
  subscription("channel.poll.begin", "1", polls),
  subscription("channel.poll.progress", "1", polls),
  subscription("channel.poll.end", "1", polls),
  subscription("channel.prediction.begin", "1", predictions),
  subscription("channel.prediction.progress", "1", predictions),
  subscription("channel.prediction.lock", "1", predictions),
  subscription("channel.prediction.end", "1", predictions),
  subscription("stream.online", "1", []),
  subscription("stream.offline", "1", []),
  subscription("channel.update", "2", []),
  subscription("channel.follow", "2", ["moderator:read:followers"], "broadcaster_moderator"),
  subscription("channel.ad_break.begin", "1", TwitchStream.readScopes.ads),
  subscription("channel.subscribe", "1", subscribers),
  subscription("channel.subscription.gift", "1", subscribers),
  subscription("channel.subscription.message", "1", subscribers),
  subscription("channel.cheer", "1", TwitchStream.readScopes.cheers),
  subscription("channel.raid", "1", [], "raid_target"),
  subscription(
    "channel.channel_points_custom_reward_redemption.add",
    "1",
    TwitchStream.readScopes.redemptions,
  ),
  subscription(
    "channel.channel_points_custom_reward_redemption.update",
    "1",
    TwitchStream.readScopes.redemptions,
  ),
  subscription("channel.hype_train.begin", "2", TwitchStream.readScopes.hypeTrain),
  subscription("channel.goal.begin", "1", goalScopes),
  subscription("channel.goal.progress", "1", goalScopes),
  subscription("channel.goal.end", "1", goalScopes),
];

/** What the owner's EventSub session is doing; `refused` lists subscriptions Twitch would not create. */
export type TwitchStreamEventState =
  | { readonly kind: "connecting" }
  | { readonly kind: "live"; readonly refused: readonly string[] }
  | { readonly kind: "gap" }
  | { readonly kind: "unavailable" };

export type TwitchStreamEventSource = {
  connect(input: {
    readonly channelId: TwitchUserId;
    readonly subscriptions: readonly TwitchStreamSubscription[];
    readonly account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>;
    readonly onEvent: (event: TwitchStreamEvent) => void;
    readonly onState: (state: TwitchStreamEventState) => void;
  }): { close(): Promise<void> };
};

/** The latest poll or prediction event applied: later phases win, and progress only moves forward in time. */
type Mark = { readonly id: string; readonly rank: number; readonly at: number };
/** The latest event applied per goal; an ended goal ignores anything sent before or after its end. */
type GoalMark = { readonly id: string; readonly at: number; readonly ended: boolean };
export type TwitchStreamOrder = {
  readonly poll: Mark | null;
  readonly prediction: Mark | null;
  readonly goals: readonly GoalMark[];
};
/** Goal marks kept; Twitch has a handful of goals at once. */
const goalMarkLimit = 50;
const unordered: TwitchStreamOrder = { poll: null, prediction: null, goals: [] };
/** A snapshot with the order its poll and prediction events were applied in. */
export type TwitchStreamLiveState = {
  readonly snapshot: TwitchStreamSnapshot;
  readonly order: TwitchStreamOrder;
};

const pollRank = { begin: 1, progress: 1, end: 2 } as const;
const predictionRank = { begin: 1, progress: 1, lock: 2, end: 3 } as const;
const pollStatusRank = (poll: TwitchStreamPoll) => (poll.status === "ACTIVE" ? 1 : 2);
const predictionStatusRank = (prediction: TwitchStreamPrediction) =>
  prediction.status === "ACTIVE" ? 1 : prediction.status === "LOCKED" ? 2 : 3;

/**
 * Whether an event for item `id` (rank `rank`, sent at `at`, started at `started`) replaces what is shown. A newer item
 * replaces an older one; for the same item a later phase wins, and progress replaces progress only when sent later.
 */
function accepts(
  mark: Mark | null,
  shown: { readonly id: string; readonly rank: number; readonly started: string } | null,
  event: {
    readonly id: string;
    readonly rank: number;
    readonly at: number;
    readonly started: string;
  },
): boolean {
  if (shown && shown.id !== event.id) return Date.parse(event.started) >= Date.parse(shown.started);
  const seen = mark && mark.id === event.id ? mark : null;
  const rank = Math.max(seen?.rank ?? 0, shown?.rank ?? 0);
  return (
    event.rank > rank ||
    (event.rank === rank && rank === 1 && event.at >= (seen?.at ?? Number.NEGATIVE_INFINITY))
  );
}

/** Whether an applied event is newer than what a read started at `startedAt` returned for the same item. */
const newer = (mark: Mark | null, id: string | undefined, rank: number, startedAt: number) =>
  mark !== null &&
  mark.id === id &&
  (mark.rank > rank || (mark.rank === rank && mark.at > startedAt));

/**
 * A full read started at `startedAt`, keeping a poll or prediction an event updated after the read began: Helix may
 * answer with votes or a phase that EventSub has already moved past.
 */
function merge(
  read: TwitchStreamSnapshot,
  state: TwitchStreamLiveState,
  startedAt: number,
): TwitchStreamSnapshot {
  const { snapshot, order } = state;
  const readPoll = read.poll.kind === "ready" ? read.poll.value : null;
  const readPrediction = read.prediction.kind === "ready" ? read.prediction.value : null;
  const keepPoll =
    readPoll !== null &&
    snapshot.poll.kind === "ready" &&
    snapshot.poll.value?.id === readPoll.id &&
    newer(order.poll, readPoll.id, pollStatusRank(readPoll), startedAt);
  const keepPrediction =
    readPrediction !== null &&
    snapshot.prediction.kind === "ready" &&
    snapshot.prediction.value?.id === readPrediction.id &&
    newer(order.prediction, readPrediction.id, predictionStatusRank(readPrediction), startedAt);
  return {
    ...read,
    poll: keepPoll ? snapshot.poll : read.poll,
    prediction: keepPrediction ? snapshot.prediction : read.prediction,
    goals: mergeGoals(read.goals, snapshot.goals, order.goals, startedAt),
  };
}

/** Goals from a read started at `startedAt`, with what goal events changed after it began. */
function mergeGoals(
  read: TwitchStreamSnapshot["goals"],
  shown: TwitchStreamSnapshot["goals"],
  marks: readonly GoalMark[],
  startedAt: number,
): TwitchStreamSnapshot["goals"] {
  if (read.kind !== "ready") return read;
  let goals: TwitchStreamGoal[] = read.value;
  for (const mark of marks) {
    if (mark.at <= startedAt) continue;
    const rest = goals.filter((goal) => goal.id !== mark.id);
    const kept =
      shown.kind === "ready" ? shown.value.find((goal) => goal.id === mark.id) : undefined;
    goals = mark.ended || !kept ? rest : [...rest, kept];
  }
  return { kind: "ready", value: TwitchStreamGoals.ordered(goals) };
}

/** What applying an event changed: the new state (the same object when nothing changed) and whether to read Twitch again. */
export type TwitchStreamApplied = {
  readonly state: TwitchStreamLiveState;
  readonly reread: boolean;
};

const changed = (
  snapshot: TwitchStreamSnapshot,
  order: TwitchStreamOrder,
  reread = false,
): TwitchStreamApplied => ({ state: { snapshot, order }, reread });

function apply(state: TwitchStreamLiveState, event: TwitchStreamEvent): TwitchStreamApplied {
  const { snapshot, order } = state;
  const at = Date.parse(event.at);
  const same = (reread: boolean): TwitchStreamApplied => ({ state, reread });
  switch (event.kind) {
    case "poll": {
      const shown = snapshot.poll.kind === "ready" ? snapshot.poll.value : null;
      const rank = pollRank[event.phase];
      if (
        !accepts(
          order.poll,
          shown && { id: shown.id, rank: pollStatusRank(shown), started: shown.startedAt },
          { id: event.poll.id, rank, at, started: event.poll.startedAt },
        )
      )
        return same(false);
      // The end event has no planned duration; the one shown since the poll began stays.
      const poll =
        event.phase === "end" && shown?.id === event.poll.id
          ? { ...event.poll, durationSeconds: shown.durationSeconds }
          : event.poll;
      return changed(
        { ...snapshot, poll: { kind: "ready", value: poll } },
        { ...order, poll: { id: event.poll.id, rank, at } },
      );
    }
    case "prediction": {
      const shown = snapshot.prediction.kind === "ready" ? snapshot.prediction.value : null;
      const rank = predictionRank[event.phase];
      if (
        !accepts(
          order.prediction,
          shown && {
            id: shown.id,
            rank: predictionStatusRank(shown),
            started: shown.createdAt,
          },
          { id: event.prediction.id, rank, at, started: event.prediction.createdAt },
        )
      )
        return same(false);
      // Lock and end events have no prediction window, and the end event no lock time; what was shown stays.
      const prediction =
        (event.phase === "lock" || event.phase === "end") && shown?.id === event.prediction.id
          ? {
              ...event.prediction,
              windowSeconds: shown.windowSeconds,
              lockedAt: event.prediction.lockedAt ?? shown.lockedAt,
            }
          : event.prediction;
      return changed(
        { ...snapshot, prediction: { kind: "ready", value: prediction } },
        { ...order, prediction: { id: event.prediction.id, rank, at } },
      );
    }
    // Going live needs viewers and a preview that only Get Streams has.
    case "online":
      return same(true);
    case "offline":
      return changed(
        { ...snapshot, broadcast: { kind: "ready", value: { kind: "offline" } } },
        order,
      );
    // The event carries no tags or branded-content flag, so Twitch is read again for those.
    case "update":
      return changed(
        {
          ...snapshot,
          info: {
            ...snapshot.info,
            title: event.title,
            language: event.language,
            category: event.category,
            labels: event.labels,
          },
        },
        order,
        true,
      );
    case "follow":
      return snapshot.followers.kind === "ready"
        ? changed(
            { ...snapshot, followers: { kind: "ready", value: snapshot.followers.value + 1 } },
            order,
          )
        : same(false);
    // The next ad's time moves after a break; Twitch is read again for it.
    case "ad_break":
      return snapshot.ads.kind === "ready"
        ? changed(
            {
              ...snapshot,
              ads: { kind: "ready", value: { ...snapshot.ads.value, lastAdAt: event.startedAt } },
            },
            order,
            true,
          )
        : same(true);
    // Subscriber points depend on tiers and gifts; Twitch's own count is read again.
    case "subscribe":
    case "reread":
      return same(true);
    // The feed lives in the owner's activity log, which every snapshot shows; see `createOwnerStreamLive`.
    case "activity":
    // The queue lives in the owner's rewards, which every snapshot shows.
    case "redemption":
      return same(false);
    case "goal": {
      // Without goals shown (not granted, or the read failed), Twitch is read again for them.
      if (snapshot.goals.kind !== "ready") return same(true);
      const { goal } = event;
      const mark = order.goals.find((held) => held.id === goal.id);
      if (mark && (mark.ended || mark.at > at)) return same(false);
      const rest = snapshot.goals.value.filter((held) => held.id !== goal.id);
      const ended = event.phase === "end";
      const value = TwitchStreamGoals.ordered(ended ? rest : [...rest, goal]);
      if (!ended && !value.includes(goal)) return same(false);
      return changed(
        { ...snapshot, goals: { kind: "ready", value: value.slice(0, twitchStreamGoalLimit) } },
        {
          ...order,
          goals: [
            ...order.goals.filter((held) => held.id !== goal.id),
            { id: goal.id, at, ended },
          ].slice(-goalMarkLimit),
        },
      );
    }
  }
}

/** The snapshot as of `at`: its time and the uptime counted to it. */
function touch(snapshot: TwitchStreamSnapshot, at: number): TwitchStreamSnapshot {
  const broadcast =
    snapshot.broadcast.kind === "ready" && snapshot.broadcast.value.kind === "live"
      ? {
          kind: "ready" as const,
          value: {
            ...snapshot.broadcast.value,
            uptimeSeconds: Math.max(
              0,
              Math.floor((at - Date.parse(snapshot.broadcast.value.startedAt)) / 1000),
            ),
          },
        }
      : snapshot.broadcast;
  return { ...snapshot, broadcast, fetchedAt: new Date(at).toISOString() };
}

const live = (snapshot: TwitchStreamSnapshot) =>
  snapshot.broadcast.kind === "ready" && snapshot.broadcast.value.kind === "live";
const ongoing = (snapshot: TwitchStreamSnapshot) =>
  (snapshot.poll.kind === "ready" && snapshot.poll.value?.status === "ACTIVE") ||
  (snapshot.prediction.kind === "ready" &&
    (snapshot.prediction.value?.status === "ACTIVE" ||
      snapshot.prediction.value?.status === "LOCKED"));

export const TwitchStreamUpdates = {
  /** The subscriptions this grant allows; the rest are skipped and already listed in the snapshot's `missingScopes`. */
  subscriptions: (scopes: readonly string[]) =>
    twitchStreamSubscriptions.filter(
      (entry) => entry.scopes.length === 0 || entry.scopes.some((scope) => scopes.includes(scope)),
    ),
  apply,
  merge,
  touch,
} as const;

/** How often a watched stream manager is brought up to date without an event (countdowns and uptime). */
export const twitchStreamTickMs = 10_000;
/** Viewer counts have no event: Get Streams is read this often while live and watched. */
export const twitchStreamViewersMs = 30_000;
/** Bursts of events that need Twitch read again share one read after this long. */
export const twitchStreamRereadMs = 1_000;
/** The session stays open this long after the last viewer leaves, so a reconnecting window does not resubscribe. */
export const twitchStreamLingerMs = 60_000;

/** What a watcher sees: a revision that changes with every new snapshot, and the latest read (or why there is none). */
export type TwitchStreamLiveView = {
  readonly revision: number;
  readonly result: LedgerResult<TwitchStreamSnapshot> | null;
};

/** One watcher of the live stream manager: what it sees now, and how it stops watching. */
export type TwitchStreamWatcher = {
  view(): TwitchStreamLiveView;
  release(): void;
};

/** Runs `run` after `ms`; the returned function cancels it. */
export type TwitchStreamSchedule = (ms: number, run: () => void) => () => void;

const defaultSchedule: TwitchStreamSchedule = (ms, run) => {
  const timer = setTimeout(run, ms);
  return () => clearTimeout(timer);
};

/**
 * The stream manager kept current while someone watches it: one EventSub session on the owner's own channel with their
 * own grant, its events applied to the latest snapshot, viewers re-read every 30 seconds while live, and a full read
 * after every (re)connect so nothing missed in between is lost. Without a working session it falls back to a full read
 * every 30 seconds. Writes still go through `OwnerStream`, which never retries them.
 */
export function createOwnerStreamLive(dependencies: {
  readonly stream: OwnerStream;
  readonly source: TwitchStreamSource;
  readonly events: TwitchStreamEventSource;
  readonly account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>;
  readonly now: () => number;
  readonly schedule?: TwitchStreamSchedule;
}) {
  const { stream, source, events, now } = dependencies;
  const schedule = dependencies.schedule ?? defaultSchedule;
  let watchers = 0;
  let revision = 0;
  let result: LedgerResult<TwitchStreamSnapshot> | null = null;
  let order: TwitchStreamOrder = unordered;
  /** Bumped whenever the session stops, so reads and events from an older one are dropped. */
  let session = 0;
  let running = false;
  let connection: { close(): Promise<void> } | null = null;
  let connectedRevision: string | null = null;
  /** Without a live session (or with refused subscriptions), full reads stand in for events. */
  let degraded = true;
  /** `stream.online` arrived but Get Streams may not show it yet. */
  let expectLive = false;
  let ticks = 0;
  let cancelTick: (() => void) | null = null;
  let cancelLinger: (() => void) | null = null;
  let cancelReread: (() => void) | null = null;
  let rereading = false;
  let rereadAgain = false;
  const closing = new Set<Promise<void>>();

  const publish = (next: LedgerResult<TwitchStreamSnapshot>) => {
    result = next;
    revision += 1;
  };
  const current = () => (result?.ok ? result.value : null);
  const withActivity = stream.current;
  let stopRewards: (() => void) | null = null;

  function disconnect() {
    const open = connection;
    connection = null;
    connectedRevision = null;
    if (!open) return;
    const closed = open.close().finally(() => closing.delete(closed));
    closing.add(closed);
  }

  /** (Re)opens the EventSub session for the grant `account`, subscribing only to what it allows. */
  function connect(account: TwitchAuthorizedAccount) {
    disconnect();
    const owned = session;
    degraded = true;
    connectedRevision = account.account.revision;
    connection = events.connect({
      channelId: account.identity.userId,
      subscriptions: TwitchStreamUpdates.subscriptions(account.account.scopes),
      account: dependencies.account,
      onEvent(event) {
        if (owned !== session) return;
        // The queue changes on its own; its subscriber publishes the snapshot that shows it.
        if (event.kind === "redemption") {
          stream.rewards?.apply(event);
          return;
        }
        const channelId = account.identity.userId;
        // Kept even before the first snapshot, which then shows it; a redelivered message changes nothing.
        const added = event.kind === "activity" && stream.activity.add(channelId, event.activity);
        // The broadcast's counts follow the same events; a redelivered activity counts once.
        if (event.kind === "online") stream.session.online(channelId, Date.parse(event.at));
        if (event.kind === "offline") stream.session.offline(channelId, Date.parse(event.at));
        if (event.kind === "activity" && added)
          stream.session.activity(channelId, event.activity.kind, event.amount);
        const shown = current();
        if (!shown) {
          reread();
          return;
        }
        const applied = apply({ snapshot: shown, order }, event);
        if (event.kind === "online") expectLive = true;
        if (event.kind === "offline") expectLive = false;
        if (
          applied.state.snapshot !== shown ||
          added ||
          event.kind === "online" ||
          event.kind === "offline"
        ) {
          order = applied.state.order;
          publish(LedgerResult.ok(touch(withActivity(applied.state.snapshot), now())));
        }
        if (applied.reread) reread();
      },
      onState(state) {
        if (owned !== session) return;
        if (state.kind === "live") {
          degraded = state.refused.length > 0;
          if (degraded)
            console.warn("owner_stream_subscriptions_refused", { types: state.refused });
          // Anything that happened before the session was subscribed is read now, the reward queue included.
          reread();
          void stream.rewards?.resync();
        } else degraded = true;
      },
    });
  }

  /** A full read, sharing one read among bursts; a read already under way is followed by one more. */
  function reread() {
    if (!running) return;
    if (rereading) {
      rereadAgain = true;
      return;
    }
    if (cancelReread) return;
    cancelReread = schedule(twitchStreamRereadMs, () => {
      cancelReread = null;
      void readAll();
    });
  }

  async function readAll() {
    const owned = session;
    rereading = true;
    try {
      const account = await dependencies.account(false);
      if (owned !== session) return;
      // Signing in again changes the grant: the session follows it, scopes and all.
      if (account.ok && account.value.account.revision !== connectedRevision)
        connect(account.value);
      const startedAt = now();
      const read = await stream.snapshot(true);
      if (owned !== session) return;
      if (read.ok) {
        if (live(read.value)) expectLive = false;
        const shown = current();
        publish(
          LedgerResult.ok(
            withActivity(
              shown ? merge(read.value, { snapshot: shown, order }, startedAt) : read.value,
            ),
          ),
        );
      } else if (!result?.ok) publish(read);
      // A failed read keeps the last good snapshot; the next event or tick reads again.
    } finally {
      if (owned === session) {
        rereading = false;
        if (rereadAgain) {
          rereadAgain = false;
          reread();
        }
      }
    }
  }

  async function readViewers() {
    const owned = session;
    const account = await dependencies.account(false);
    if (owned !== session || !account.ok) return;
    const read = await source.live(account.value);
    const shown = current();
    if (owned !== session || !shown || !read.ok) return;
    const at = now();
    if (read.value.kind === "live") expectLive = false;
    stream.session.broadcast(account.value.identity.userId, read.value, at);
    publish(
      LedgerResult.ok({
        ...withActivity(shown),
        broadcast: TwitchStream.broadcastAt(read, at),
        fetchedAt: new Date(at).toISOString(),
      }),
    );
  }

  function tick() {
    cancelTick = schedule(twitchStreamTickMs, () => {
      tick();
      ticks += 1;
      const shown = current();
      if (!shown) {
        reread();
        return;
      }
      const due = ticks % (twitchStreamViewersMs / twitchStreamTickMs) === 0;
      if (due && degraded) {
        reread();
        void stream.rewards?.resync();
        return;
      }
      if (due && (live(shown) || expectLive)) {
        void readViewers();
        return;
      }
      // Chat counts change without an event; each tick while live shows the latest.
      if (live(shown) || ongoing(shown))
        publish(LedgerResult.ok(touch(withActivity(shown), now())));
    });
  }

  async function start() {
    running = true;
    const owned = session;
    stopRewards =
      stream.rewards?.subscribe(() => {
        const shown = current();
        if (owned === session && shown) publish(LedgerResult.ok(withActivity(shown)));
      }) ?? null;
    tick();
    const [account, first] = await Promise.all([dependencies.account(false), stream.snapshot()]);
    if (owned !== session) return;
    publish(first);
    if (account.ok) connect(account.value);
  }

  function stop() {
    session += 1;
    running = false;
    cancelTick?.();
    cancelReread?.();
    cancelTick = null;
    cancelReread = null;
    rereading = false;
    rereadAgain = false;
    stopRewards?.();
    stopRewards = null;
    // Without the session's events the queue would go stale; it is read again when next shown.
    stream.rewards?.reset();
    disconnect();
    result = null;
    order = unordered;
    expectLive = false;
    degraded = true;
    ticks = 0;
  }

  return {
    /** Starts keeping the stream manager current; `release` ends this watcher. */
    watch(): TwitchStreamWatcher {
      watchers += 1;
      cancelLinger?.();
      cancelLinger = null;
      if (!running) void start();
      else if (result && !result.ok) {
        // A failed read (signed out, Twitch down) is tried again for each new watcher, which waits for the answer.
        result = null;
        reread();
      }
      let released = false;
      return {
        view: () => ({ revision, result }),
        release() {
          if (released) return;
          released = true;
          watchers -= 1;
          if (watchers === 0)
            cancelLinger = schedule(twitchStreamLingerMs, () => {
              cancelLinger = null;
              if (watchers === 0) stop();
            });
        },
      };
    },
    /** A write may have changed the channel in ways no event reports (snoozes, raids): read it again. */
    changed() {
      reread();
    },
    /**
     * The owner signed out: the EventSub session closes, and anyone still watching reads again, which reports the
     * sign-out instead of a stale stream.
     */
    async signedOut() {
      stop();
      await Promise.all(closing);
      if (watchers > 0) void start();
    },
    async close() {
      cancelLinger?.();
      cancelLinger = null;
      stop();
      await Promise.all(closing);
    },
  };
}
export type OwnerStreamLive = ReturnType<typeof createOwnerStreamLive>;
