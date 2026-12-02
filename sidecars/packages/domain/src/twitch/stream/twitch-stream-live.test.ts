import { expect, it } from "bun:test";
import { LedgerActor } from "../../ledger-profile";
import { LedgerResult } from "../../ledger-result";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { TwitchStream, createOwnerStream } from "./twitch-stream";
import type {
  TwitchStreamLive as Live,
  TwitchStreamPoll,
  TwitchStreamPrediction,
  TwitchStreamSnapshot,
  TwitchStreamSource,
} from "./twitch-stream";
import {
  TwitchStreamUpdates,
  createOwnerStreamLive,
  twitchStreamLingerMs,
  twitchStreamRereadMs,
  twitchStreamTickMs,
} from "./twitch-stream-live";
import type {
  TwitchStreamEvent,
  TwitchStreamEventState,
  TwitchStreamLiveState,
  TwitchStreamSubscription,
} from "./twitch-stream-live";
import type { TwitchStreamActivity } from "./twitch-stream-activity";
import { TwitchStreamGoals } from "./twitch-stream-goals";
import type { TwitchStreamGoal } from "./twitch-stream-goals";
import { createOwnerRewards } from "./twitch-stream-rewards";
import type { OwnerRewards, TwitchRedemption } from "./twitch-stream-rewards";

const ownerId = twitchUserIdSchema.parse("1001");
const start = Date.parse("2026-11-10T12:00:00Z");

function account(scopes: readonly string[], revision = "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d") {
  return {
    identity: {
      userId: ownerId,
      actor: LedgerActor.owner,
      login: "sampleviewer",
      scopes,
      expiresInSeconds: 3600,
    },
    tokens: { accessToken: "owner-token", refreshToken: "unused" },
    account: {
      userId: ownerId,
      login: "sampleviewer",
      scopes: [...scopes],
      expiresAt: 2_000_000_000_000,
      validatedAt: 0,
      revision,
      tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
    },
  } satisfies TwitchAuthorizedAccount;
}

const poll = (votes: readonly number[], status: TwitchStreamPoll["status"] = "ACTIVE") =>
  ({
    id: "poll-1",
    title: "Which bonus first?",
    status,
    choices: votes.map((count, index) => ({
      id: `choice-${index}`,
      title: `Choice ${index}`,
      votes: count,
    })),
    durationSeconds: 120,
    startedAt: "2026-11-10T11:59:00.000Z",
    endedAt: status === "ACTIVE" ? null : "2026-11-10T12:01:00.000Z",
  }) satisfies TwitchStreamPoll;

const prediction = (
  status: TwitchStreamPrediction["status"],
  windowSeconds = 300,
): TwitchStreamPrediction => ({
  id: "prediction-1",
  title: "Does the bonus pay 100x?",
  status,
  winningOutcomeId: status === "RESOLVED" ? "outcome-0" : null,
  outcomes: [
    { id: "outcome-0", title: "Yes", color: "BLUE", users: 3, points: 900 },
    { id: "outcome-1", title: "No", color: "PINK", users: 5, points: 1500 },
  ],
  windowSeconds,
  createdAt: "2026-11-10T11:58:00.000Z",
  lockedAt: status === "LOCKED" ? "2026-11-10T12:03:00.000Z" : null,
  endedAt: status === "RESOLVED" ? "2026-11-10T12:05:00.000Z" : null,
});

const base: TwitchStreamSnapshot = {
  channelId: ownerId,
  login: "sampleviewer",
  name: "SampleViewer",
  info: {
    title: "Saturday bonus hunt",
    category: { id: "498566", name: "Slots" },
    tags: ["English"],
    language: "en",
    labels: ["Gambling"],
    brandedContent: false,
  },
  broadcast: { kind: "ready", value: { kind: "offline" } },
  followers: { kind: "ready", value: 10 },
  subscribers: { kind: "ready", value: { total: 2, points: 2 } },
  poll: { kind: "ready", value: null },
  prediction: { kind: "ready", value: null },
  ads: {
    kind: "ready",
    value: {
      nextAdAt: null,
      lastAdAt: null,
      durationSeconds: 90,
      prerollFreeSeconds: 0,
      snoozeCount: 3,
      snoozeRefreshAt: null,
    },
  },
  missingScopes: [],
  activity: [],
  goals: { kind: "ready", value: [] },
  session: null,
  offlineImageUrl: null,
  rewards: { kind: "loading" },
  fetchedAt: "2026-11-10T12:00:00.000Z",
};

const at = (second: number) => new Date(start + second * 1000).toISOString();
const pollEvent = (
  phase: "begin" | "progress" | "end",
  second: number,
  value: TwitchStreamPoll,
): TwitchStreamEvent => ({ kind: "poll", phase, at: at(second), poll: value });

function run(state: TwitchStreamLiveState, events: readonly TwitchStreamEvent[]) {
  let rereads = 0;
  for (const event of events) {
    const applied = TwitchStreamUpdates.apply(state, event);
    state = applied.state;
    if (applied.reread) rereads += 1;
  }
  return { state, rereads };
}
const empty = { snapshot: base, order: { poll: null, prediction: null, goals: [] } };

it("applies poll begin, progress and end in order and ignores late or older updates", () => {
  const { state } = run(empty, [
    pollEvent("begin", 1, poll([0, 0])),
    pollEvent("progress", 3, poll([2, 1])),
    // Delivered late: an older progress does not undo a newer one.
    pollEvent("progress", 2, poll([1, 0])),
    pollEvent("end", 4, { ...poll([4, 1], "COMPLETED"), durationSeconds: 60 }),
    // A progress after the end does not reopen the poll.
    pollEvent("progress", 5, poll([9, 9])),
  ]);
  const shown = state.snapshot.poll;
  expect(shown).toMatchObject({ kind: "ready", value: { status: "COMPLETED" } });
  if (shown.kind !== "ready" || !shown.value) throw new Error("no poll");
  expect(shown.value.choices.map((choice) => choice.votes)).toEqual([4, 1]);
  // The end event carries no planned duration; the one from the start stays.
  expect(shown.value.durationSeconds).toBe(120);
});

it("keeps an older poll's late end from replacing a newer poll", () => {
  const newer = { ...poll([0, 0]), id: "poll-2", startedAt: "2026-11-10T12:02:00.000Z" };
  const { state } = run(empty, [
    pollEvent("begin", 1, newer),
    pollEvent("end", 2, poll([3, 3], "TERMINATED")),
  ]);
  expect(state.snapshot.poll).toMatchObject({ value: { id: "poll-2", status: "ACTIVE" } });
});

it("moves a prediction through lock and end, keeping its window and lock time", () => {
  const { state } = run(empty, [
    { kind: "prediction", phase: "begin", at: at(1), prediction: prediction("ACTIVE") },
    { kind: "prediction", phase: "lock", at: at(2), prediction: prediction("LOCKED", 0) },
    { kind: "prediction", phase: "progress", at: at(3), prediction: prediction("ACTIVE") },
    {
      kind: "prediction",
      phase: "end",
      at: at(4),
      prediction: { ...prediction("RESOLVED", 0), lockedAt: null },
    },
  ]);
  expect(state.snapshot.prediction).toMatchObject({
    value: {
      status: "RESOLVED",
      windowSeconds: 300,
      lockedAt: "2026-11-10T12:03:00.000Z",
      winningOutcomeId: "outcome-0",
    },
  });
});

it("counts follows, follows channel updates and offline, and reads Twitch again where events say too little", () => {
  const { state, rereads } = run(
    { ...empty, snapshot: { ...base, broadcast: { kind: "ready", value: live(0) } } },
    [
      { kind: "follow", at: at(1) },
      { kind: "follow", at: at(2) },
      {
        kind: "update",
        at: at(3),
        title: "Sunday slots",
        language: "de",
        category: null,
        labels: [],
      },
      { kind: "offline", at: at(4) },
      { kind: "ad_break", at: at(5), startedAt: at(5), durationSeconds: 90 },
      { kind: "subscribe", at: at(6) },
      { kind: "online", at: at(7) },
      { kind: "reread", at: at(8) },
    ],
  );
  expect(state.snapshot).toMatchObject({
    followers: { value: 12 },
    // Tags and branded content are not in the event; they stay until Twitch is read again.
    info: { title: "Sunday slots", language: "de", category: null, tags: ["English"] },
    broadcast: { value: { kind: "offline" } },
    ads: { value: { lastAdAt: at(5) } },
  });
  expect(rereads).toBe(5);
});

it("keeps poll results an event delivered after a full read began", () => {
  const applied = run(empty, [pollEvent("progress", 10, poll([5, 5]))]).state;
  const stale = { ...base, poll: { kind: "ready" as const, value: poll([1, 1]) } };
  const merged = TwitchStreamUpdates.merge(stale, applied, start + 5000);
  expect(merged.poll).toMatchObject({ value: { choices: [{ votes: 5 }, { votes: 5 }] } });
  // A read that began after the event is newer.
  const fresh = TwitchStreamUpdates.merge(stale, applied, start + 20_000);
  expect(fresh.poll).toMatchObject({ value: { choices: [{ votes: 1 }, { votes: 1 }] } });
});

const types = (scopes: readonly string[]) =>
  TwitchStreamUpdates.subscriptions(scopes).map((entry) => entry.type);

it("subscribes only to what the grant allows", () => {
  expect(types(TwitchStream.requestedScopes)).toHaveLength(23);
  const none = types([]);
  expect(none).toEqual(["stream.online", "stream.offline", "channel.update", "channel.raid"]);
  // Reading polls is enough for poll events.
  expect(types(["channel:read:polls"])).toContain("channel.poll.progress");
  // Without bits or redemptions the feed has no cheers or redemptions; subscriptions bring gifts and resubs.
  const subscriber = types(["channel:read:subscriptions"]);
  expect(subscriber).toContain("channel.subscription.gift");
  expect(subscriber).toContain("channel.subscription.message");
  expect(subscriber).not.toContain("channel.cheer");
  expect(subscriber).not.toContain("channel.channel_points_custom_reward_redemption.add");
  expect(subscriber).not.toContain("channel.hype_train.begin");
  expect(
    TwitchStreamUpdates.subscriptions([]).find((entry) => entry.type === "channel.raid"),
  ).toEqual({ type: "channel.raid", version: "1", condition: "raid_target", scopes: [] });
});

function live(
  viewers: number,
): Extract<TwitchStreamSnapshot["broadcast"], { kind: "ready" }>["value"] {
  return {
    kind: "live",
    viewers,
    startedAt: "2026-11-10T11:00:00Z",
    uptimeSeconds: 3600,
    thumbnailUrl: "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-320x180.jpg",
    previewUrl: "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-640x360.jpg",
  };
}

function hub(scopes: readonly string[] = TwitchStream.requestedScopes, rewards?: OwnerRewards) {
  let now = start;
  let viewers = 10;
  let followers = 10;
  let broadcasting = true;
  let startedAt = "2026-11-10T11:00:00Z";
  let goals: TwitchStreamGoal[] = [];
  const reads: string[] = [];
  const liveRead = async (): Promise<LedgerResult<Live>> => {
    reads.push("live");
    return LedgerResult.ok(
      broadcasting
        ? {
            kind: "live",
            viewers,
            startedAt,
            thumbnailUrl:
              "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-320x180.jpg",
            previewUrl:
              "https://static-cdn.jtvnw.net/previews-ttv/live_user_sampleviewer-640x360.jpg",
          }
        : { kind: "offline" },
    );
  };
  const source: TwitchStreamSource = {
    channel: async () => {
      reads.push("channel");
      return LedgerResult.ok({
        login: base.login,
        name: base.name,
        info: base.info,
        offlineImageUrl: null,
      });
    },
    live: liveRead,
    followers: async () => LedgerResult.ok(followers),
    subscribers: async () => LedgerResult.ok({ total: 2, points: 2 }),
    poll: async () => LedgerResult.ok(null),
    prediction: async () => LedgerResult.ok(null),
    ads: async () => LedgerResult.error("request_failed", "Not in this test."),
    goals: async () => LedgerResult.ok(goals),
    categories: async () => LedgerResult.ok([]),
    act: async () => LedgerResult.ok({ message: "Done.", url: null }),
  };
  let grant = account(scopes);
  const streamDependencies = {
    source,
    account: async () => LedgerResult.ok(grant),
    now: () => now,
  };
  const stream = rewards
    ? createOwnerStream({ ...streamDependencies, rewards })
    : createOwnerStream(streamDependencies);
  const timers: { ms: number; run: () => void; cancelled: boolean }[] = [];
  const connections: {
    subscriptions: readonly TwitchStreamSubscription[];
    onEvent: (event: TwitchStreamEvent) => void;
    onState: (state: TwitchStreamEventState) => void;
    closed: boolean;
  }[] = [];
  const liveStream = createOwnerStreamLive({
    stream,
    source,
    account: async () => LedgerResult.ok(grant),
    now: () => now,
    events: {
      connect(input) {
        const connection = {
          subscriptions: input.subscriptions,
          onEvent: input.onEvent,
          onState: input.onState,
          closed: false,
        };
        connections.push(connection);
        return {
          async close() {
            connection.closed = true;
          },
        };
      },
    },
    schedule(ms, task) {
      const timer = { ms, run: task, cancelled: false };
      timers.push(timer);
      return () => {
        timer.cancelled = true;
      };
    },
  });
  /** Runs every pending timer of `ms`, after advancing the clock by it. */
  const elapse = async (ms: number) => {
    now += ms;
    const due = timers.filter((timer) => timer.ms === ms && !timer.cancelled);
    for (const timer of due) {
      timer.cancelled = true;
      timer.run();
    }
    await Bun.sleep(1);
  };
  const last = () => {
    const connection = connections.at(-1);
    if (!connection) throw new Error("not connected");
    return connection;
  };
  return {
    live: liveStream,
    reads,
    connections,
    last,
    elapse,
    settle: () => Bun.sleep(1),
    setViewers: (count: number) => {
      viewers = count;
    },
    setFollowers: (count: number) => {
      followers = count;
    },
    setBroadcasting: (on: boolean) => {
      broadcasting = on;
    },
    setStartedAt: (next: string) => {
      startedAt = next;
    },
    setGoals: (next: TwitchStreamGoal[]) => {
      goals = next;
    },
    stream,
    regrant: (next: readonly string[]) => {
      grant = account(next, crypto.randomUUID());
    },
  };
}

const snapshotOf = (view: { result: LedgerResult<TwitchStreamSnapshot> | null }) => {
  if (!view.result?.ok) throw new Error("no snapshot");
  return view.result.value;
};

it("publishes the first snapshot, applies events, and reads everything again after each (re)connect", async () => {
  const h = hub();
  const watcher = h.live.watch();
  await h.settle();
  const first = watcher.view();
  expect(snapshotOf(first).followers).toEqual({ kind: "ready", value: 10 });
  expect(h.last().subscriptions).toHaveLength(23);

  h.last().onState({ kind: "live", refused: [] });
  h.setFollowers(11);
  await h.elapse(twitchStreamRereadMs);
  expect(snapshotOf(watcher.view()).followers).toEqual({ kind: "ready", value: 11 });

  const before = watcher.view().revision;
  h.last().onEvent({ kind: "follow", at: at(5) });
  expect(watcher.view().revision).toBe(before + 1);
  expect(snapshotOf(watcher.view()).followers).toEqual({ kind: "ready", value: 12 });

  // The session drops; a follower arrives meanwhile, and the reconnect reads it.
  h.last().onState({ kind: "gap" });
  h.setFollowers(20);
  h.last().onState({ kind: "connecting" });
  h.last().onState({ kind: "live", refused: [] });
  await h.elapse(twitchStreamRereadMs);
  expect(snapshotOf(watcher.view()).followers).toEqual({ kind: "ready", value: 20 });
  watcher.release();
  await h.live.close();
  expect(h.last().closed).toBe(true);
});

it("shares one read among a burst of events that need Twitch", async () => {
  const h = hub();
  const watcher = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: [] });
  for (let second = 0; second < 20; second++)
    h.last().onEvent({ kind: "subscribe", at: at(second) });
  const channelReads = () => h.reads.filter((read) => read === "channel").length;
  const before = channelReads();
  await h.elapse(twitchStreamRereadMs);
  expect(channelReads()).toBe(before + 1);
  watcher.release();
  await h.live.close();
});

it("reads viewers every 30 seconds while live and watched, and refreshes uptime in between", async () => {
  const h = hub();
  const watcher = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: [] });
  await h.elapse(twitchStreamRereadMs);
  const reads = () => h.reads.filter((read) => read === "live").length;
  const before = reads();
  h.setViewers(77);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  expect(reads()).toBe(before);
  expect(snapshotOf(watcher.view()).fetchedAt).toBe(new Date(start + 21_000).toISOString());
  await h.elapse(twitchStreamTickMs);
  expect(reads()).toBe(before + 1);
  expect(snapshotOf(watcher.view()).broadcast).toMatchObject({ value: { viewers: 77 } });
  // Nobody watching: the session closes after a minute, and nothing more is read.
  watcher.release();
  await h.elapse(twitchStreamLingerMs);
  expect(h.last().closed).toBe(true);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  expect(reads()).toBe(before + 1);
});

it("falls back to full reads every 30 seconds when Twitch refuses subscriptions", async () => {
  const h = hub();
  h.setBroadcasting(false);
  const watcher = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: ["channel.poll.begin"] });
  await h.elapse(twitchStreamRereadMs);
  const channelReads = () => h.reads.filter((read) => read === "channel").length;
  const before = channelReads();
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamRereadMs);
  expect(channelReads()).toBe(before + 1);
  watcher.release();
  await h.live.close();
});

it("skips subscriptions the grant lacks, and follows a new grant after signing in again", async () => {
  const h = hub(["moderator:read:followers"]);
  const watcher = h.live.watch();
  await h.settle();
  expect(h.last().subscriptions.map((entry) => entry.type)).toEqual([
    "stream.online",
    "stream.offline",
    "channel.update",
    "channel.follow",
    "channel.raid",
  ]);
  expect(snapshotOf(watcher.view()).missingScopes).toContain("channel:manage:polls");
  expect(snapshotOf(watcher.view()).missingScopes).toContain("bits:read");
  h.regrant(TwitchStream.requestedScopes);
  h.live.changed();
  await h.elapse(twitchStreamRereadMs);
  expect(h.connections).toHaveLength(2);
  expect(h.connections[0]?.closed).toBe(true);
  expect(h.last().subscriptions).toHaveLength(23);
  watcher.release();
  await h.live.close();
});

const activity = (
  id: string,
  second: number,
  kind: TwitchStreamActivity["kind"] = "cheer",
): TwitchStreamEvent => ({
  kind: "activity",
  at: at(second),
  activity: { id, kind, at: at(second), actor: "Viewer", detail: "100 bits", message: null },
  amount: kind === "cheer" ? 100 : 1,
});

it("shows EventSub activity in every snapshot, once per message, and keeps it across reads and sessions", async () => {
  const h = hub();
  const watcher = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: [] });
  await h.elapse(twitchStreamRereadMs);
  expect(snapshotOf(watcher.view()).activity).toEqual([]);

  h.last().onEvent({ kind: "follow", at: at(1) });
  h.last().onEvent(activity("message-1", 1, "follow"));
  h.last().onEvent(activity("message-2", 2));
  expect(snapshotOf(watcher.view()).activity.map((item) => item.id)).toEqual([
    "message-2",
    "message-1",
  ]);
  // Twitch delivered a message again: nothing changes.
  const before = watcher.view().revision;
  h.last().onEvent(activity("message-2", 2));
  expect(watcher.view().revision).toBe(before);

  // A full read keeps the feed, and so does a later session after everyone left.
  h.live.changed();
  await h.elapse(twitchStreamRereadMs);
  expect(snapshotOf(watcher.view()).activity).toHaveLength(2);
  watcher.release();
  await h.elapse(twitchStreamLingerMs);
  const again = h.live.watch();
  await h.settle();
  expect(snapshotOf(again.view()).activity.map((item) => item.id)).toEqual([
    "message-2",
    "message-1",
  ]);
  again.release();
  await h.live.close();
});

const goal = (current: number, id = "goal-1") =>
  TwitchStreamGoals.from({
    id,
    type: "follower",
    description: "Road to 1k",
    current,
    target: 1000,
    startedAt: "2026-11-10T10:00:00Z",
  });
const goalEvent = (
  phase: "begin" | "progress" | "end",
  second: number,
  value: TwitchStreamGoal,
): TwitchStreamEvent => ({ kind: "goal", phase, at: at(second), goal: value });
const goalsOf = (snapshot: TwitchStreamSnapshot) =>
  snapshot.goals.kind === "ready"
    ? snapshot.goals.value.map((held) => [held.id, held.current])
    : null;

it("applies goal begin and progress in time order, drops an ended goal, and ignores anything after its end", () => {
  const { state, rereads } = run(empty, [
    goalEvent("begin", 1, goal(10)),
    goalEvent("progress", 3, goal(30)),
    // Delivered late: an older progress does not undo a newer one.
    goalEvent("progress", 2, goal(20)),
    goalEvent("begin", 4, goal(0, "goal-2")),
  ]);
  expect(goalsOf(state.snapshot)).toEqual([
    ["goal-1", 30],
    ["goal-2", 0],
  ]);
  expect(rereads).toBe(0);
  const ended = run(state, [goalEvent("end", 5, goal(31)), goalEvent("progress", 6, goal(40))]);
  expect(goalsOf(ended.state.snapshot)).toEqual([["goal-2", 0]]);
  // A read that began before the end still lists the goal; the end event wins over it.
  const merged = TwitchStreamUpdates.merge(
    { ...base, goals: { kind: "ready", value: [goal(25), goal(0, "goal-2")] } },
    ended.state,
    start + 4500,
  );
  expect(goalsOf(merged)).toEqual([["goal-2", 0]]);
  // Without goals shown (not granted), a goal event reads Twitch again instead.
  const hidden = {
    ...empty,
    snapshot: { ...base, goals: { kind: "unavailable" as const, message: "No." } },
  };
  expect(run(hidden, [goalEvent("begin", 1, goal(1))]).rereads).toBe(1);
});

it("reads creator goals with the snapshot and subscribes to goal events only with the goals permission", async () => {
  expect(types(["channel:read:goals"])).toEqual([
    "stream.online",
    "stream.offline",
    "channel.update",
    "channel.raid",
    "channel.goal.begin",
    "channel.goal.progress",
    "channel.goal.end",
  ]);
  const h = hub();
  h.setGoals([goal(400)]);
  const watcher = h.live.watch();
  await h.settle();
  expect(goalsOf(snapshotOf(watcher.view()))).toEqual([["goal-1", 400]]);
  h.last().onEvent(goalEvent("progress", 1, goal(401)));
  expect(snapshotOf(watcher.view()).goals).toMatchObject({
    value: [{ progress: "401 / 1,000 followers", percent: "40%", fraction: 0.401 }],
  });
  watcher.release();
  await h.live.close();
  const without = hub(["moderator:read:followers"]);
  const view = without.live.watch();
  await without.settle();
  expect(snapshotOf(view.view()).goals.kind).toBe("unavailable");
  expect(snapshotOf(view.view()).missingScopes).toContain("channel:read:goals");
  view.release();
  await without.live.close();
});

it("counts this broadcast from viewer reads and activity, and starts over when the stream goes live again", async () => {
  const h = hub();
  const watcher = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: [] });
  await h.elapse(twitchStreamRereadMs);
  // ghost-stream started an hour into the broadcast: counted from now on.
  expect(snapshotOf(watcher.view()).session).toMatchObject({
    state: "live",
    startedAt: "2026-11-10T11:00:00.000Z",
    partial: true,
    currentViewers: "10",
  });
  h.last().onEvent(activity("message-1", 2));
  h.last().onEvent(activity("message-1", 2));
  h.last().onEvent(activity("message-2", 3, "follow"));
  h.setViewers(40);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  await h.elapse(twitchStreamTickMs);
  expect(snapshotOf(watcher.view()).session).toMatchObject({
    bits: "100",
    follows: "1",
    currentViewers: "40",
    peakViewers: "40",
    viewerGraph: [10, 40],
  });

  h.last().onEvent({ kind: "offline", at: at(40) });
  expect(snapshotOf(watcher.view()).session).toMatchObject({ state: "ended", bits: "100" });
  // Activity after the broadcast ended is not counted in it.
  h.last().onEvent(activity("message-3", 41));
  expect(snapshotOf(watcher.view()).session).toMatchObject({ bits: "100" });

  h.setStartedAt(at(60));
  h.last().onEvent({ kind: "online", at: at(60) });
  expect(snapshotOf(watcher.view()).session).toMatchObject({
    state: "live",
    partial: false,
    bits: "0",
    follows: "0",
    viewerGraph: [],
  });
  await h.elapse(twitchStreamRereadMs);
  expect(snapshotOf(watcher.view()).session).toMatchObject({
    startedAt: at(60),
    partial: false,
    viewerGraph: [40],
  });
  watcher.release();
  await h.live.close();
});

it("shows the reward queue in every snapshot, follows redemption events, and reads it again per session", async () => {
  let reads = 0;
  const pending: TwitchRedemption = {
    id: "r1",
    rewardId: "pick",
    rewardTitle: "Pick the next slot",
    rewardCost: 5000,
    userLogin: "slotfan",
    userName: "SlotFan",
    input: "Wanted Dead or a Wild",
    redeemedAt: at(0),
  };
  const rewards = createOwnerRewards({
    account: async () => LedgerResult.ok(account(TwitchStream.requestedScopes)),
    source: {
      rewards: async () => {
        reads += 1;
        return LedgerResult.ok([
          {
            id: "pick",
            title: "Pick the next slot",
            prompt: "",
            cost: 5000,
            backgroundColor: "#9147FF",
            enabled: true,
            paused: false,
            inStock: true,
            userInputRequired: true,
            maxPerStream: null,
            maxPerUserPerStream: null,
            globalCooldownSeconds: null,
            skipQueue: false,
          },
        ]);
      },
      redemptions: async () => LedgerResult.ok({ redemptions: [pending], cursor: null }),
      create: async () => LedgerResult.error("request_failed", "Not in this test."),
      update: async () => LedgerResult.error("request_failed", "Not in this test."),
      remove: async () => LedgerResult.error("request_failed", "Not in this test."),
      resolve: async () => LedgerResult.error("request_failed", "Not in this test."),
    },
  });
  const h = hub(TwitchStream.requestedScopes, rewards);
  const watcher = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: [] });
  await h.elapse(twitchStreamRereadMs);
  const queued = (view: ReturnType<typeof watcher.view>) => {
    const queue = snapshotOf(view).rewards;
    return queue.kind === "ready" ? queue.redemptions.map((item) => item.id) : queue.kind;
  };
  expect(queued(watcher.view())).toEqual(["r1"]);
  expect(h.last().subscriptions.map((entry) => entry.type)).toContain(
    "channel.channel_points_custom_reward_redemption.update",
  );

  const before = watcher.view().revision;
  h.last().onEvent({
    kind: "redemption",
    at: at(5),
    status: "unfulfilled",
    redemption: { ...pending, id: "r2", redeemedAt: at(5) },
  });
  expect(watcher.view().revision).toBeGreaterThan(before);
  expect(queued(watcher.view())).toEqual(["r2", "r1"]);
  h.last().onEvent({ kind: "redemption", at: at(6), status: "fulfilled", redemption: pending });
  expect(queued(watcher.view())).toEqual(["r2"]);

  // Nobody watching: the queue is forgotten, and the next session reads it from Twitch again.
  const readsBefore = reads;
  watcher.release();
  await h.elapse(twitchStreamLingerMs);
  const again = h.live.watch();
  await h.settle();
  h.last().onState({ kind: "live", refused: [] });
  await h.elapse(twitchStreamRereadMs);
  expect(reads).toBeGreaterThan(readsBefore);
  expect(queued(again.view())).toEqual(["r1"]);
  again.release();
  await h.live.close();
});
