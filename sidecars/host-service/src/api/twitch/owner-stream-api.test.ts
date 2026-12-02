import { expect, it } from "bun:test";
import { Hono } from "hono";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  TwitchStream,
  createOwnerStream,
  twitchStreamCategoriesSchema,
  twitchStreamReceiptSchema,
  twitchStreamSnapshotSchema,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type {
  TwitchStreamCommand,
  TwitchStreamPoll,
  TwitchStreamSource,
} from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import {
  createOwnerStreamLive,
  twitchStreamRereadMs,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import type {
  TwitchStreamEvent,
  TwitchStreamEventState,
} from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createOwnerStreamApi } from "./owner-stream-api";

const ownerId = twitchUserIdSchema.parse("1001");
const owner: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    actor: LedgerActor.owner,
    login: "sampleviewer",
    scopes: TwitchStream.requestedScopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: [...TwitchStream.requestedScopes],
    expiresAt: 2_000_000_000_000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
const unavailable = () => LedgerResult.error<never>("request_failed", "Not in this test.");

function fixture(actor: LedgerActor) {
  const acts: TwitchStreamCommand[] = [];
  const stream = createOwnerStream({
    source: {
      channel: async () =>
        LedgerResult.ok({
          login: "sampleviewer",
          name: "SampleViewer",
          info: {
            title: "Saturday bonus hunt",
            category: null,
            tags: [],
            language: "en",
            labels: [],
            brandedContent: false,
          },
          offlineImageUrl: null,
        }),
      live: async () => LedgerResult.ok({ kind: "offline" }),
      followers: async () => LedgerResult.ok(10),
      subscribers: async () => unavailable(),
      poll: async () => LedgerResult.ok(null),
      prediction: async () => LedgerResult.ok(null),
      ads: async () => unavailable(),
      goals: async () => LedgerResult.ok([]),
      categories: async () => LedgerResult.ok([{ id: "498566", name: "Slots" }]),
      act: async (_account, command) => {
        acts.push(command);
        return LedgerResult.ok({ message: "Marker added at 0:10:00.", url: null });
      },
    },
    account: async () => LedgerResult.ok(owner),
    now: () => Date.parse("2026-11-10T12:00:00Z"),
  });
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route("/api/stream", createOwnerStreamApi(stream));
  return { app, acts };
}

const post = (body: string) => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body,
});

it("serves the owner's snapshot, category search and actions", async () => {
  const f = fixture(LedgerActor.owner);
  const snapshot = twitchStreamSnapshotSchema.parse(
    await (await f.app.request("/api/stream")).json(),
  );
  expect(snapshot).toMatchObject({
    login: "sampleviewer",
    broadcast: { kind: "ready", value: { kind: "offline" } },
    ads: { kind: "unavailable" },
  });
  expect(
    twitchStreamCategoriesSchema.parse(
      await (await f.app.request("/api/stream/categories?query=slots")).json(),
    ),
  ).toEqual({ categories: [{ id: "498566", name: "Slots" }] });
  const receipt = await f.app.request(
    "/api/stream/actions",
    post(JSON.stringify({ kind: "marker", description: "Max win" })),
  );
  expect(twitchStreamReceiptSchema.parse(await receipt.json()).message).toBe(
    "Marker added at 0:10:00.",
  );
  expect(f.acts).toEqual([{ kind: "marker", description: "Max win" }]);
});

it("rejects invalid forms without contacting Twitch", async () => {
  const f = fixture(LedgerActor.owner);
  for (const body of [
    JSON.stringify({ kind: "poll", title: "One choice", choices: ["Only"], durationSeconds: 60 }),
    JSON.stringify({ kind: "commercial", lengthSeconds: 240 }),
    JSON.stringify({ kind: "raid", login: "not a login" }),
    JSON.stringify({ kind: "clip", broadcaster_id: "2002" }),
    "not json",
  ]) {
    const response = await f.app.request("/api/stream/actions", post(body));
    expect(response.status).toBe(400);
  }
  expect(f.acts).toEqual([]);
});

it("refuses members, and reports a service without Twitch sign-in", async () => {
  const member = fixture(LedgerActor.member(twitchUserIdSchema.parse("303"), ["calls"]));
  expect((await member.app.request("/api/stream")).status).toBe(403);
  expect(
    (await member.app.request("/api/stream/actions", post(JSON.stringify({ kind: "clip" }))))
      .status,
  ).toBe(403);
  expect(member.acts).toEqual([]);

  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route("/api/stream", createOwnerStreamApi(null));
  expect((await app.request("/api/stream")).status).toBe(503);
});

type Event = { readonly event: string; readonly data: string };

/** Reads SSE events from `reader` until `done` holds for what arrived, or `ms` passes. */
async function read(
  reader: ReadableStreamDefaultReader<Uint8Array>,
  done: (events: readonly Event[]) => boolean,
  ms = 2000,
): Promise<Event[]> {
  const found: Event[] = [];
  const decoder = new TextDecoder();
  const deadline = performance.now() + ms;
  let text = "";
  while (!done(found) && performance.now() < deadline) {
    const timer = Promise.withResolvers<null>();
    const timeout = setTimeout(() => timer.resolve(null), deadline - performance.now());
    const chunk = await Promise.race([reader.read(), timer.promise]);
    clearTimeout(timeout);
    if (!chunk || chunk.done) break;
    text += decoder.decode(chunk.value, { stream: true });
    let end = text.indexOf("\n\n");
    while (end >= 0) {
      const block = text.slice(0, end);
      text = text.slice(end + 2);
      found.push({
        event: /^event: (.*)$/m.exec(block)?.[1] ?? "",
        data: /^data: (.*)$/m.exec(block)?.[1] ?? "",
      });
      end = text.indexOf("\n\n");
    }
  }
  return found;
}
const snapshots = (events: readonly Event[]) =>
  events
    .filter((event) => event.event === "snapshot")
    .map((event) => twitchStreamSnapshotSchema.parse(JSON.parse(event.data)));

const liveNow = () => Date.parse("2026-11-10T12:00:00Z");

function liveFixture(signedIn = true) {
  let followers = 10;
  const connections: {
    onEvent: (event: TwitchStreamEvent) => void;
    onState: (state: TwitchStreamEventState) => void;
  }[] = [];
  const source: TwitchStreamSource = {
    channel: async () =>
      LedgerResult.ok({
        login: "sampleviewer",
        name: "SampleViewer",
        info: {
          title: "Saturday bonus hunt",
          category: null,
          tags: [],
          language: "en",
          labels: [],
          brandedContent: false,
        },
        offlineImageUrl: null,
      }),
    live: async () => LedgerResult.ok({ kind: "offline" }),
    followers: async () => LedgerResult.ok(followers),
    subscribers: async () => unavailable(),
    poll: async () => LedgerResult.ok(null),
    prediction: async () => LedgerResult.ok(null),
    ads: async () => unavailable(),
    goals: async () => LedgerResult.ok([]),
    categories: async () => LedgerResult.ok([]),
    act: async () => LedgerResult.ok({ message: "Done.", url: null }),
  };
  const account = async () =>
    signedIn
      ? LedgerResult.ok(owner)
      : LedgerResult.error<TwitchAuthorizedAccount>(
          "access_denied",
          "Sign in with Twitch before opening the stream manager.",
        );
  const stream = createOwnerStream({ source, account, now: liveNow });
  const live = createOwnerStreamLive({
    stream,
    source,
    account,
    now: liveNow,
    events: {
      connect(input) {
        connections.push({ onEvent: input.onEvent, onState: input.onState });
        return { close: async () => undefined };
      },
    },
    // Re-reads run at once; the slower timers never fire during a test.
    schedule(ms, task) {
      const timer = setTimeout(task, ms === twitchStreamRereadMs ? 1 : 3_600_000);
      return () => clearTimeout(timer);
    },
  });
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route(
    "/api/stream",
    createOwnerStreamApi(stream, live, { frameMs: 100, heartbeatMs: 60_000 }),
  );
  const session = () => {
    const connection = connections.at(-1);
    if (!connection) throw new Error("EventSub not connected");
    return connection;
  };
  return {
    app,
    live,
    session,
    setFollowers: (count: number) => {
      followers = count;
    },
  };
}

const pollWith = (votes: number): TwitchStreamPoll => ({
  id: "poll-1",
  title: "Which bonus first?",
  status: "ACTIVE",
  choices: [
    { id: "a", title: "Wanted", votes },
    { id: "b", title: "Sugar", votes: 0 },
  ],
  durationSeconds: 120,
  startedAt: "2026-11-10T12:00:00.000Z",
  endedAt: null,
});
const progress = (second: number, votes: number): TwitchStreamEvent => ({
  kind: "poll",
  phase: second === 0 ? "begin" : "progress",
  at: new Date(Date.parse("2026-11-10T12:00:00Z") + second * 1000).toISOString(),
  poll: pollWith(votes),
});

it("streams the snapshot, then poll updates in order, coalescing bursts", async () => {
  const f = liveFixture();
  const response = await f.app.request("/api/stream/events");
  expect(response.headers.get("Content-Type")).toContain("text/event-stream");
  const reader = response.body?.getReader();
  if (!reader) throw new Error("no stream");
  try {
    const first = snapshots(await read(reader, (events) => snapshots(events).length === 1));
    expect(first[0]).toMatchObject({ poll: { kind: "ready", value: null } });

    for (let second = 0; second <= 30; second++) f.session().onEvent(progress(second, second));
    f.session().onEvent({
      kind: "poll",
      phase: "end",
      at: "2026-11-10T12:01:00.000Z",
      poll: { ...pollWith(30), status: "COMPLETED", endedAt: "2026-11-10T12:01:00.000Z" },
    });
    // A progress delivered after the end changes nothing.
    f.session().onEvent(progress(29, 99));
    const burst = snapshots(
      await read(reader, (events) =>
        snapshots(events).some(
          (snapshot) => snapshot.poll.kind === "ready" && snapshot.poll.value?.status !== "ACTIVE",
        ),
      ),
    );
    // Thirty-three events arrived at once; the stream sent their outcome, not each one.
    expect(burst.length).toBeLessThanOrEqual(2);
    expect(burst.at(-1)?.poll).toMatchObject({
      value: { status: "COMPLETED", choices: [{ votes: 30 }, { votes: 0 }] },
    });
    const quiet = await read(reader, () => false, 300);
    expect(snapshots(quiet)).toEqual([]);
  } finally {
    await reader.cancel();
    await f.live.close();
  }
});

it("reads Twitch again after EventSub reconnects, so changes made meanwhile appear", async () => {
  const f = liveFixture();
  const response = await f.app.request("/api/stream/events");
  const reader = response.body?.getReader();
  if (!reader) throw new Error("no stream");
  try {
    await read(reader, (events) => snapshots(events).length === 1);
    f.session().onState({ kind: "gap" });
    f.setFollowers(25);
    f.session().onState({ kind: "live", refused: [] });
    const next = snapshots(await read(reader, (events) => snapshots(events).length === 1));
    expect(next[0]?.followers).toEqual({ kind: "ready", value: 25 });
  } finally {
    await reader.cancel();
    await f.live.close();
  }
});

it("ends the stream with the reason when the owner is not signed in, and refuses members", async () => {
  const f = liveFixture(false);
  const response = await f.app.request("/api/stream/events");
  const reader = response.body?.getReader();
  if (!reader) throw new Error("no stream");
  try {
    const events = await read(reader, (found) =>
      found.some((event) => event.event === "unavailable"),
    );
    expect(events.find((event) => event.event === "unavailable")?.data).toBe(
      JSON.stringify({ message: "Sign in with Twitch before opening the stream manager." }),
    );
  } finally {
    await reader.cancel();
    await f.live.close();
  }
  const member = fixture(LedgerActor.member(twitchUserIdSchema.parse("303"), ["calls"]));
  expect((await member.app.request("/api/stream/events")).status).toBe(403);
});
