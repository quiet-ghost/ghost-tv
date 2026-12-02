import { expect, it } from "bun:test";
import type { ServerWebSocket } from "bun";
import { z } from "zod";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { TwitchStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import { TwitchStreamUpdates } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import type {
  TwitchStreamEvent,
  TwitchStreamEventState,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import { createTwitchStreamEvents } from "./twitch-stream-events";
import { EventSubSessions } from "../eventsub/eventsub-session";

const ownerId = twitchUserIdSchema.parse("1001");
const owner = (accessToken: string): TwitchAuthorizedAccount => ({
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: TwitchStream.requestedScopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken, refreshToken: "owner-refresh" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: [...TwitchStream.requestedScopes],
    expiresAt: 2_000_000_000_000,
    validatedAt: 0,
    revision: "acbfe453-3f07-4447-8e34-eb605626d934",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
});
const requestSchema = z.object({
  type: z.string(),
  version: z.enum(["1", "2"]),
  condition: z.union([
    z.strictObject({
      broadcaster_user_id: z.string(),
      moderator_user_id: z.string().optional(),
    }),
    z.strictObject({ to_broadcaster_user_id: z.string() }),
  ]),
  transport: z.object({ method: z.literal("websocket"), session_id: z.string() }),
});
type Payload = z.infer<ReturnType<typeof z.json>>;

/** A local EventSub stand-in: one socket at a time, welcome on open, and `send` for notifications. */
function fixture(reply: (type: string, token: string | null) => number) {
  let socket: ServerWebSocket<{ session: number }> | null = null;
  let opens = 0;
  const requests: z.infer<typeof requestSchema>[] = [];
  const tokens: (string | null)[] = [];
  const server = Bun.serve<{ session: number }>({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request, listener) {
      if (listener.upgrade(request, { data: { session: ++opens } })) return;
      return new Response(null, { status: 400 });
    },
    websocket: {
      open(connection) {
        socket = connection;
        connection.send(
          JSON.stringify({
            metadata: {
              message_id: crypto.randomUUID(),
              message_type: "session_welcome",
              message_timestamp: "2026-11-10T12:00:00.123456789Z",
            },
            payload: {
              session: { id: `session-${connection.data.session}`, keepalive_timeout_seconds: 10 },
            },
          }),
        );
      },
      message() {},
    },
  });
  const send = (
    type: string,
    event: Payload,
    at = "2026-11-10T12:00:01.123456789Z",
    messageId: string = crypto.randomUUID(),
  ) => {
    if (!socket) throw new Error("No fixture socket");
    const request = requests.find((entry) => entry.type === type);
    socket.send(
      JSON.stringify({
        metadata: {
          message_id: messageId,
          message_type: "notification",
          message_timestamp: at,
        },
        payload: {
          // Twitch echoes the subscription's own version and condition.
          subscription: {
            type,
            version: request?.version ?? "1",
            condition: request?.condition ?? { broadcaster_user_id: ownerId },
          },
          event,
        },
      }),
    );
  };
  const source = createTwitchStreamEvents(
    EventSubSessions.dedicated({
      clientId: "fixture-app",
      fetcher: async (request) => {
        const body = requestSchema.parse(await request.json());
        requests.push(body);
        const token = request.headers.get("Authorization");
        tokens.push(token);
        const status = reply(body.type, token);
        return status === 202
          ? Response.json({ data: [{ id: crypto.randomUUID(), status: "enabled" }] }, { status })
          : Response.json({ message: "refused" }, { status });
      },
      initialUrl: `ws://127.0.0.1:${server.port}/ws`,
    }),
  );
  return { server, source, send, requests, tokens };
}

const poll = (choices: Payload, extra: Record<string, Payload>) => ({
  id: "poll-1",
  broadcaster_user_id: ownerId,
  broadcaster_user_login: "sampleviewer",
  broadcaster_user_name: "SampleViewer",
  title: "Which bonus first?",
  choices,
  bits_voting: { is_enabled: false, amount_per_vote: 0 },
  channel_points_voting: { is_enabled: false, amount_per_vote: 0 },
  started_at: "2026-11-10T12:00:00.987654321Z",
  ...extra,
});

it("subscribes once per type on the owner's channel, skips refusals, and reads Twitch's payloads", async () => {
  let forced = 0;
  const f = fixture((type, token) => {
    if (type === "channel.subscribe") return 403;
    if (type === "channel.update" && token === "Bearer stale-token") return 401;
    return 202;
  });
  const events: TwitchStreamEvent[] = [];
  const states: TwitchStreamEventState[] = [];
  const live = Promise.withResolvers<void>();
  const received = Promise.withResolvers<void>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Stream events timed out")), 5000);
  const connection = f.source.connect({
    channelId: ownerId,
    subscriptions: TwitchStreamUpdates.subscriptions(TwitchStream.requestedScopes),
    account: async (force) => {
      if (force) forced += 1;
      return LedgerResult.ok(owner(force || forced > 0 ? "owner-token" : "stale-token"));
    },
    onEvent(event) {
      events.push(event);
      if (events.length === 7) received.resolve();
    },
    onState(state) {
      states.push(state);
      if (state.kind === "live") live.resolve();
    },
  });
  try {
    await Promise.race([live.promise, deadline.promise]);
    expect(states.at(-1)).toEqual({ kind: "live", refused: ["channel.subscribe"] });
    // Every allowed type once, plus the update again after its token was refreshed.
    expect(f.requests.map((request) => request.type)).toHaveLength(24);
    expect(forced).toBe(1);
    const follow = f.requests.find((request) => request.type === "channel.follow");
    expect(follow).toMatchObject({
      version: "2",
      condition: { broadcaster_user_id: ownerId, moderator_user_id: ownerId },
    });
    expect(f.requests.every((request) => request.transport.session_id === "session-1")).toBe(true);

    f.send(
      "channel.poll.begin",
      poll(
        [
          { id: "a", title: "Wanted" },
          { id: "b", title: "Sugar" },
        ],
        { ends_at: "2026-11-10T12:02:00.987654321Z" },
      ),
    );
    f.send(
      "channel.poll.progress",
      poll(
        [
          { id: "a", title: "Wanted", votes: 3, channel_points_votes: 0, bits_votes: 0 },
          { id: "b", title: "Sugar", votes: 1, channel_points_votes: 0, bits_votes: 0 },
        ],
        { ends_at: "2026-11-10T12:02:00.987654321Z" },
      ),
      "2026-11-10T12:00:02.5Z",
    );
    f.send(
      "channel.poll.end",
      poll(
        [
          { id: "a", title: "Wanted", votes: 5 },
          { id: "b", title: "Sugar", votes: 2 },
        ],
        { status: "terminated", ended_at: "2026-11-10T12:01:00Z" },
      ),
    );
    f.send("channel.prediction.begin", {
      id: "prediction-1",
      broadcaster_user_id: ownerId,
      title: "100x?",
      outcomes: [
        { id: "yes", title: "Yes", color: "blue" },
        { id: "no", title: "No", color: "pink" },
      ],
      started_at: "2026-11-10T12:00:00Z",
      locks_at: "2026-11-10T12:05:00Z",
    });
    f.send("channel.update", {
      broadcaster_user_id: ownerId,
      title: "Sunday slots",
      language: "en",
      category_id: "498566",
      category_name: "Slots",
      content_classification_labels: ["Gambling", "SomethingNew"],
    });
    f.send("channel.ad_break.begin", {
      broadcaster_user_id: ownerId,
      duration_seconds: 90,
      started_at: "2026-11-10T12:00:05Z",
      is_automatic: false,
    });
    // A payload this version cannot read asks for a fresh read; the session stays.
    f.send("channel.poll.progress", { broadcaster_user_id: ownerId, id: "poll-1" });
    await Promise.race([received.promise, deadline.promise]);
    expect(events.map((event) => event.kind)).toEqual([
      "poll",
      "poll",
      "poll",
      "prediction",
      "update",
      "ad_break",
      "reread",
    ]);
    expect(events[0]).toMatchObject({
      phase: "begin",
      at: "2026-11-10T12:00:01.123Z",
      poll: { status: "ACTIVE", durationSeconds: 120, choices: [{ votes: 0 }, { votes: 0 }] },
    });
    expect(events[1]).toMatchObject({ phase: "progress", poll: { choices: [{ votes: 3 }, {}] } });
    expect(events[2]).toMatchObject({
      phase: "end",
      poll: { status: "TERMINATED", endedAt: "2026-11-10T12:01:00.000Z" },
    });
    expect(events[3]).toMatchObject({
      prediction: {
        status: "ACTIVE",
        windowSeconds: 300,
        outcomes: [{ color: "BLUE", users: 0 }, { color: "PINK" }],
      },
    });
    expect(events[4]).toMatchObject({ category: { id: "498566" }, labels: ["Gambling"] });
    expect(events[5]).toMatchObject({ startedAt: "2026-11-10T12:00:05.000Z", durationSeconds: 90 });
    expect(states.filter((state) => state.kind === "gap" || state.kind === "unavailable")).toEqual(
      [],
    );
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await f.server.stop(true);
  }
});

it("stops subscribing at Twitch's limit and reports the rest as refused", async () => {
  const f = fixture((type) => (type === "channel.prediction.begin" ? 429 : 202));
  const live = Promise.withResolvers<TwitchStreamEventState>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Stream events timed out")), 5000);
  const subscriptions = TwitchStreamUpdates.subscriptions(TwitchStream.requestedScopes);
  const connection = f.source.connect({
    channelId: ownerId,
    subscriptions,
    account: async () => LedgerResult.ok(owner("owner-token")),
    onEvent() {},
    onState(state) {
      if (state.kind === "live") live.resolve(state);
    },
  });
  try {
    const state = await Promise.race([live.promise, deadline.promise]);
    expect(f.requests).toHaveLength(4);
    expect(state).toEqual({
      kind: "live",
      refused: subscriptions.slice(3).map((entry) => entry.type),
    });
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await f.server.stop(true);
  }
});

const viewer = { user_id: "2002", user_login: "slotfan", user_name: "SlotFan" };
const channel = {
  broadcaster_user_id: ownerId,
  broadcaster_user_login: "sampleviewer",
  broadcaster_user_name: "SampleViewer",
};

it("turns follows, subs, gifts, resubs, cheers, raids, redemptions and hype trains into activity", async () => {
  const f = fixture(() => 202);
  const events: TwitchStreamEvent[] = [];
  const live = Promise.withResolvers<void>();
  const received = Promise.withResolvers<void>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Stream events timed out")), 5000);
  const connection = f.source.connect({
    channelId: ownerId,
    subscriptions: TwitchStreamUpdates.subscriptions(TwitchStream.requestedScopes),
    account: async () => LedgerResult.ok(owner("owner-token")),
    onEvent(event) {
      events.push(event);
      if (events.length === 13) received.resolve();
    },
    onState(state) {
      if (state.kind === "live") live.resolve();
    },
  });
  try {
    await Promise.race([live.promise, deadline.promise]);
    const raid = f.requests.find((request) => request.type === "channel.raid");
    expect(raid?.condition).toEqual({ to_broadcaster_user_id: ownerId });
    expect(f.requests.find((request) => request.type === "channel.hype_train.begin")?.version).toBe(
      "2",
    );

    f.send(
      "channel.follow",
      { ...channel, ...viewer, followed_at: "2026-11-10T12:00:01Z" },
      undefined,
      "m-follow",
    );
    f.send(
      "channel.subscribe",
      { ...channel, ...viewer, tier: "1000", is_gift: false },
      undefined,
      "m-sub",
    );
    // A gifted sub changes the count but the gifter's item already shows it.
    f.send(
      "channel.subscribe",
      { ...channel, ...viewer, tier: "1000", is_gift: true },
      undefined,
      "m-gifted",
    );
    f.send(
      "channel.subscription.gift",
      {
        ...channel,
        user_id: null,
        user_login: null,
        user_name: null,
        total: 5,
        tier: "1000",
        cumulative_total: null,
        is_anonymous: true,
      },
      undefined,
      "m-gift",
    );
    f.send(
      "channel.subscription.message",
      {
        ...channel,
        ...viewer,
        tier: "2000",
        message: { text: "  a year already!  ", emotes: [] },
        cumulative_months: 12,
        streak_months: null,
        duration_months: 1,
      },
      undefined,
      "m-resub",
    );
    f.send(
      "channel.cheer",
      { ...channel, ...viewer, is_anonymous: false, message: "Cheer500 big win", bits: 500 },
      undefined,
      "m-cheer",
    );
    f.send(
      "channel.raid",
      {
        from_broadcaster_user_id: "3003",
        from_broadcaster_user_login: "friend",
        from_broadcaster_user_name: "Friend",
        to_broadcaster_user_id: ownerId,
        to_broadcaster_user_login: "sampleviewer",
        to_broadcaster_user_name: "SampleViewer",
        viewers: 34,
      },
      undefined,
      "m-raid",
    );
    f.send(
      "channel.channel_points_custom_reward_redemption.add",
      {
        ...channel,
        ...viewer,
        id: "redemption-1",
        user_input: "",
        status: "unfulfilled",
        reward: { id: "reward-1", title: "Pick the next slot", cost: 5000, prompt: "" },
        redeemed_at: "2026-11-10T12:00:01Z",
      },
      undefined,
      "m-redeem",
    );
    f.send(
      "channel.hype_train.begin",
      {
        ...channel,
        id: "train-1",
        total: 137,
        progress: 137,
        goal: 500,
        top_contributions: [],
        level: 1,
        started_at: "2026-11-10T12:00:01Z",
        expires_at: "2026-11-10T12:05:01Z",
        is_shared_train: false,
        type: "regular",
      },
      undefined,
      "m-train",
    );
    // Twitch sent a message again: it keeps its ID, by which the activity log keeps it once.
    f.send(
      "channel.cheer",
      { ...channel, ...viewer, is_anonymous: true, user_name: null, message: "", bits: 1 },
      undefined,
      "m-cheer",
    );
    await Promise.race([received.promise, deadline.promise]);
    expect(events.map((event) => event.kind)).toEqual([
      "follow",
      "activity",
      "subscribe",
      "activity",
      // The gifted sub: a count change only.
      "subscribe",
      ...Array.from({ length: 4 }, (): TwitchStreamEvent["kind"] => "activity"),
      // A redemption also enters the reward queue.
      "redemption",
      ...Array.from({ length: 3 }, (): TwitchStreamEvent["kind"] => "activity"),
    ]);
    const items = events.flatMap((event) => (event.kind === "activity" ? [event.activity] : []));
    expect(
      items.map(({ id, kind, actor, detail, message }) => ({ id, kind, actor, detail, message })),
    ).toEqual([
      { id: "m-follow", kind: "follow", actor: "SlotFan", detail: "Followed", message: null },
      { id: "m-sub", kind: "subscribe", actor: "SlotFan", detail: "Tier 1", message: null },
      { id: "m-gift", kind: "gift", actor: null, detail: "5 gift subs · Tier 1", message: null },
      {
        id: "m-resub",
        kind: "resubscribe",
        actor: "SlotFan",
        detail: "12 months · Tier 2",
        message: "a year already!",
      },
      {
        id: "m-cheer",
        kind: "cheer",
        actor: "SlotFan",
        detail: "500 bits",
        message: "Cheer500 big win",
      },
      { id: "m-raid", kind: "raid", actor: "Friend", detail: "34 viewers", message: null },
      {
        id: "m-redeem",
        kind: "redemption",
        actor: "SlotFan",
        detail: "Pick the next slot",
        message: null,
      },
      {
        id: "m-train",
        kind: "hype_train",
        actor: null,
        detail: "Level 1 · 137 / 500",
        message: null,
      },
      { id: "m-cheer", kind: "cheer", actor: null, detail: "1 bit", message: null },
    ]);
    expect(items[0]?.at).toBe("2026-11-10T12:00:01.123Z");
    // What each item brought, for the broadcast's counts: gift subs, bits and raiders.
    expect(events.flatMap((event) => (event.kind === "activity" ? [event.amount] : []))).toEqual([
      1, 1, 5, 1, 500, 34, 1, 1, 1,
    ]);
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await f.server.stop(true);
  }
});

it("ignores a raid on another channel and reads Twitch again for an unreadable activity payload", async () => {
  const f = fixture(() => 202);
  const events: TwitchStreamEvent[] = [];
  const live = Promise.withResolvers<void>();
  const received = Promise.withResolvers<void>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Stream events timed out")), 5000);
  const connection = f.source.connect({
    channelId: ownerId,
    subscriptions: TwitchStreamUpdates.subscriptions(TwitchStream.requestedScopes),
    account: async () => LedgerResult.ok(owner("owner-token")),
    onEvent(event) {
      events.push(event);
      if (events.length === 2) received.resolve();
    },
    onState(state) {
      if (state.kind === "live") live.resolve();
    },
  });
  try {
    await Promise.race([live.promise, deadline.promise]);
    f.send("channel.raid", {
      from_broadcaster_user_name: "Friend",
      to_broadcaster_user_id: "9999",
      viewers: 3,
    });
    f.send("channel.cheer", { ...channel, bits: "lots" });
    await Promise.race([received.promise, deadline.promise]);
    expect(events.map((event) => event.kind)).toEqual(["reread", "reread"]);
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await f.server.stop(true);
  }
});

it("turns creator goal begin, progress and end into goal events, and an unreadable goal into a re-read", async () => {
  const f = fixture(() => 202);
  const events: TwitchStreamEvent[] = [];
  const live = Promise.withResolvers<void>();
  const received = Promise.withResolvers<void>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Stream events timed out")), 5000);
  const connection = f.source.connect({
    channelId: ownerId,
    subscriptions: TwitchStreamUpdates.subscriptions(["channel:read:goals"]),
    account: async () => LedgerResult.ok(owner("owner-token")),
    onEvent(event) {
      events.push(event);
      if (events.length === 4) received.resolve();
    },
    onState(state) {
      if (state.kind === "live") live.resolve();
    },
  });
  const goal = (current: number) => ({
    ...channel,
    id: "goal-1",
    type: "new_bit",
    description: "Bits for the bonus buy",
    current_amount: current,
    target_amount: 5000,
    started_at: "2026-11-10T11:00:00.5Z",
  });
  try {
    await Promise.race([live.promise, deadline.promise]);
    expect(f.requests.map((request) => request.type)).toContain("channel.goal.progress");
    f.send("channel.goal.begin", goal(0));
    f.send("channel.goal.progress", goal(1250));
    f.send("channel.goal.end", {
      ...goal(5000),
      is_achieved: true,
      ended_at: "2026-11-10T12:30:00Z",
    });
    f.send("channel.goal.progress", { ...goal(1), current_amount: -1 });
    await Promise.race([received.promise, deadline.promise]);
    expect(events.map((event) => (event.kind === "goal" ? event.phase : event.kind))).toEqual([
      "begin",
      "progress",
      "end",
      "reread",
    ]);
    expect(events[1]).toMatchObject({
      kind: "goal",
      goal: {
        id: "goal-1",
        type: "new_bit",
        label: "Bits goal",
        description: "Bits for the bonus buy",
        progress: "1,250 / 5,000 bits",
        percent: "25%",
        fraction: 0.25,
        startedAt: "2026-11-10T11:00:00.500Z",
      },
    });
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await f.server.stop(true);
  }
});

it("reads redemption adds and updates for the reward queue", async () => {
  const f = fixture(() => 202);
  const events: TwitchStreamEvent[] = [];
  const live = Promise.withResolvers<void>();
  const received = Promise.withResolvers<void>();
  const deadline = Promise.withResolvers<never>();
  const timeout = setTimeout(() => deadline.reject(new Error("Stream events timed out")), 5000);
  const connection = f.source.connect({
    channelId: ownerId,
    subscriptions: TwitchStreamUpdates.subscriptions(TwitchStream.requestedScopes),
    account: async () => LedgerResult.ok(owner("owner-token")),
    onEvent(event) {
      events.push(event);
      if (events.length === 3) received.resolve();
    },
    onState(state) {
      if (state.kind === "live") live.resolve();
    },
  });
  try {
    await Promise.race([live.promise, deadline.promise]);
    expect(
      f.requests.some(
        (request) => request.type === "channel.channel_points_custom_reward_redemption.update",
      ),
    ).toBe(true);
    const redemption = {
      ...channel,
      ...viewer,
      id: "redemption-1",
      user_input: "  Wanted Dead or a Wild ",
      reward: { id: "reward-1", title: "Pick the next slot", cost: 5000, prompt: "" },
      redeemed_at: "2026-11-10T12:00:01.5Z",
    };
    f.send("channel.channel_points_custom_reward_redemption.add", {
      ...redemption,
      status: "unfulfilled",
    });
    // An update carries no activity item, only the new status.
    f.send("channel.channel_points_custom_reward_redemption.update", {
      ...redemption,
      status: "FULFILLED",
    });
    await Promise.race([received.promise, deadline.promise]);
    expect(events.map((event) => event.kind)).toEqual(["redemption", "activity", "redemption"]);
    const [added, , updated] = events;
    expect(added).toEqual({
      kind: "redemption",
      at: "2026-11-10T12:00:01.123Z",
      status: "unfulfilled",
      redemption: {
        id: "redemption-1",
        rewardId: "reward-1",
        rewardTitle: "Pick the next slot",
        rewardCost: 5000,
        userLogin: "slotfan",
        userName: "SlotFan",
        input: "Wanted Dead or a Wild",
        redeemedAt: "2026-11-10T12:00:01.500Z",
      },
    });
    expect(updated?.kind === "redemption" ? updated.status : null).toBe("fulfilled");
  } finally {
    clearTimeout(timeout);
    await connection.close();
    await f.server.stop(true);
  }
});
