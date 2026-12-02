import { expect, it } from "bun:test";
import type { GameCatalogSource } from "@ghost-stream/domain/catalog/game-catalog.ts";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import {
  createHostEvents,
  hostEventSnapshotSchema,
} from "@ghost-stream/domain/host/host-events.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { gameCallSnapshotSchema } from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLedgerApi } from "../api/ledger-api";
import { createLocalLedger } from "../storage/local-ledger";
import { createHostEventSources } from "./host-event-sources";
import { createOwnerTwitchRuntime } from "./owner-twitch-runtime";
import { z } from "zod";
import { hostOwnerScopes } from "@ghost-stream/domain/host/host-sign-in.ts";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { TwitchStreamUpdates } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import {
  createEventSubSession,
  EventSubSessions,
} from "../adapters/twitch/eventsub/eventsub-session";
import { EventSubSessionCount } from "../adapters/twitch/eventsub/eventsub-session-count";
import type { EventSubSessionLog } from "../adapters/twitch/eventsub/eventsub-session-count";
import { createTwitchStreamEvents } from "../adapters/twitch/stream/twitch-stream-events";
import { ownerEventSubTarget } from "./owner-eventsub";
import { createTwitchStreamSessionLog } from "@ghost-stream/domain/twitch/stream/twitch-stream-session.ts";
import type {
  TwitchChatEvent,
  TwitchChatState,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";

const ownerId = twitchUserIdSchema.parse("1001");
const modId = twitchUserIdSchema.parse("2002");
const viewerId = twitchUserIdSchema.parse("3003");
const now = () => new Date("2026-11-10T12:00:00Z");

async function fixture(catalogSource: GameCatalogSource | null = null) {
  const database = createLocalLedger(":memory:");
  database.hostOwner.claim({
    userId: ownerId,
    login: "sampleviewer",
    revision: crypto.randomUUID(),
    scopes: [],
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  const pair = (userId: TwitchUserId, login: string, grants: ToolGrant[]) => {
    const added = database.hostMembers.add({
      userId,
      login,
      grants: ToolGrants.normalize(grants),
      revision: 0,
      pairedAt: now().toISOString(),
    });
    if (!added.ok) throw new Error(added.error.message);
  };
  pair(modId, "crewmod", ["giveaways", "calls"]);
  pair(viewerId, "crewviewer", ["giveaways"]);
  const roleChecks: { userId: string; freshnessMs: number }[] = [];
  const roster = HostRoster.fromStores(database.hostOwner, database.hostMembers);
  const runtime = await createOwnerTwitchRuntime({
    clientId: "public-client",
    // Reads never need the owner's token; a token request fails loudly.
    token: {
      account: async () => LedgerResult.error("access_denied", "No owner token in this test."),
      ownerId: () => LedgerResult.ok(ownerId),
    },
    roles: {
      role: async (actor, freshnessMs) => {
        if (actor.role === "owner") return LedgerResult.ok("broadcaster");
        roleChecks.push({ userId: actor.userId, freshnessMs });
        return LedgerResult.ok(actor.userId === modId ? "moderator" : "viewer");
      },
    },
    roster,
    hostOwner: database.hostOwner,
    hostMembers: database.hostMembers,
    giveawayStore: database.giveaways,
    callStore: database.calls,
    catalogStore: database.ledger.catalog,
    catalog: createGameCatalogService(database.ledger.catalog, catalogSource, now),
    hostWorkspaces: database.hostWorkspaces,
    chatWorkspaceStore: database.chatWorkspace,
    chatLogStore: database.chatLogs,
    now,
  });
  const actors = new Map<string, LedgerActor>([
    ["owner", LedgerActor.owner],
    ["mod", LedgerActor.member(modId, ToolGrants.normalize(["giveaways", "calls"]))],
    ["viewer", LedgerActor.member(viewerId, ToolGrants.normalize(["giveaways"]))],
  ]);
  const hub = createHostEvents();
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    now,
    resolveActor: async (request) => {
      const actor = actors.get(request.headers.get("X-Test-Actor") ?? "");
      return actor ? LedgerResult.ok(actor) : LedgerResult.error("access_denied", "Unknown actor.");
    },
    ownerTwitch: runtime,
    events: { hub, sources: createHostEventSources(database.ledger, { runtime, roster }) },
  });
  const get = (path: string, actor: string) =>
    app.request(path, { headers: { "X-Test-Actor": actor } });
  return { database, runtime, app, get, roleChecks };
}

it("serves the owner's giveaways and calls to the owner and to members by grant and real role", async () => {
  const f = await fixture();
  try {
    expect((await f.get(`/api/giveaways/${ownerId}`, "owner")).status).toBe(200);
    expect((await f.get(`/api/calls/${ownerId}`, "owner")).status).toBe(200);

    expect((await f.get(`/api/giveaways/${ownerId}`, "mod")).status).toBe(200);
    expect(f.roleChecks.at(-1)).toEqual({ userId: modId, freshnessMs: 60_000 });
    expect((await f.get(`/api/calls/${ownerId}`, "mod")).status).toBe(200);

    // A giveaways grant without a real moderator role is refused, and so is a missing calls grant.
    const viewer = await f.get(`/api/giveaways/${ownerId}`, "viewer");
    expect(viewer.status).toBe(403);
    expect(JSON.stringify(await viewer.json())).toContain("moderators");
    expect((await f.get(`/api/calls/${ownerId}`, "viewer")).status).toBe(403);
    // Only the owner's channel is enrolled.
    expect((await f.get(`/api/giveaways/${modId}`, "owner")).status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("refreshes the owner's call catalogue and reports the indexed size", async () => {
  const f = await fixture({
    index: async () => LedgerResult.ok(["pragmatic-gates-of-olympus", "pragmatic-sweet-bonanza"]),
    game: async () => LedgerResult.error("catalog_unavailable", "Metadata is not needed here."),
  });
  try {
    const read = async () =>
      gameCallSnapshotSchema.parse(await (await f.get(`/api/calls/${ownerId}`, "owner")).json());
    expect((await read()).catalogSize).toBe(0);
    const before = f.runtime.fingerprints().calls;
    const response = await f.app.request(`/api/calls/${ownerId}/catalog/refresh`, {
      method: "POST",
      headers: { "X-Test-Actor": "owner" },
    });
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual({ count: 2 });
    expect((await read()).catalogSize).toBe(2);
    // The size changes without a pool revision; the event stream still republishes calls.
    expect(f.runtime.fingerprints().calls).not.toBe(before);
    // Members without the calls grant cannot refresh.
    const refused = await f.app.request(`/api/calls/${ownerId}/catalog/refresh`, {
      method: "POST",
      headers: { "X-Test-Actor": "viewer" },
    });
    expect(refused.status).toBe(403);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("re-checks a member's role with Twitch for giveaway commands", async () => {
  const f = await fixture();
  try {
    const response = await f.app.request(`/api/giveaways/${ownerId}/commands`, {
      method: "POST",
      headers: { "X-Test-Actor": "mod", "Content-Type": "application/json" },
      body: JSON.stringify({
        operationId: crypto.randomUUID(),
        expected: { revision: 0, poolId: null },
        command: { kind: "start", keyword: "!join", botLogins: [] },
      }),
    });
    // The owner token is unavailable here, so the command stops before any write, after a fresh role check.
    expect(response.status).toBe(403);
    expect(f.roleChecks.map((check) => check.freshnessMs)).toContain(0);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("puts giveaways and calls on the event stream, explaining unavailable tools instead of closing", async () => {
  const f = await fixture();
  try {
    const read = async (actor: string) => {
      const response = await f.get("/api/events", actor);
      const body = response.body?.getReader();
      if (!body) throw new Error("No stream");
      let text = "";
      while (!text.includes("\n\n")) {
        const chunk = await body.read();
        if (chunk.done) break;
        text += new TextDecoder().decode(chunk.value);
      }
      await body.cancel();
      const data =
        text
          .split("\n")
          .find((line) => line.startsWith("data: "))
          ?.slice(6) ?? "{}";
      return hostEventSnapshotSchema.parse(JSON.parse(data));
    };
    const owner = await read("owner");
    expect(owner.domains.giveaways?.value.kind).toBe("available");
    expect(owner.domains.calls?.value.kind).toBe("available");
    const viewer = await read("viewer");
    expect(viewer.domains.giveaways?.value.kind).toBe("unavailable");
    expect(viewer.domains.calls).toBeUndefined();
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

it("changes the giveaway fingerprint when collector-visible state changes", async () => {
  const f = await fixture();
  try {
    const before = f.runtime.fingerprints();
    expect(f.database.giveaways.ensure(ownerId).ok).toBe(true);
    expect(f.runtime.fingerprints().giveaways).not.toBe(before.giveaways);
  } finally {
    await f.runtime.close();
    f.database.close();
  }
});

/** The owner with every scope, one counted shared EventSub session and a chat reader that holds the other. */
async function sessionFixture() {
  const database = createLocalLedger(":memory:");
  const revision = crypto.randomUUID();
  const scopes = [...hostOwnerScopes];
  database.hostOwner.claim({
    userId: ownerId,
    login: "sampleviewer",
    revision,
    scopes,
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  const account: TwitchAuthorizedAccount = {
    account: twitchAccountSchema.parse({
      userId: ownerId,
      login: "sampleviewer",
      scopes,
      expiresAt: 2_000_000_000_000,
      validatedAt: 1_900_000_000_000,
      revision: crypto.randomUUID(),
      tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
    }),
    identity: {
      userId: ownerId,
      actor: LedgerActor.owner,
      login: "sampleviewer",
      scopes,
      expiresInSeconds: 3600,
    },
    tokens: { accessToken: "owner-token", refreshToken: "unused" },
  };
  const logs: EventSubSessionLog[] = [];
  const sessions = EventSubSessionCount.create("owner", ownerEventSubTarget, (event, fields) => {
    if (event === "eventsub_sessions") logs.push(fields);
  });
  const sockets: { welcome(): void }[] = [];
  const created: string[] = [];
  const session = createEventSubSession({
    clientId: "public-client",
    fetcher: async (request) => {
      const body = z.object({ type: z.string() }).safeParse(await request.json().catch(() => null));
      if (request.method !== "POST" || !body.success) return new Response(null, { status: 204 });
      created.push(body.data.type);
      return Response.json(
        { data: [{ id: crypto.randomUUID(), status: "enabled" }] },
        { status: 202 },
      );
    },
    connectSocket: () => {
      let message: ((data: string | null) => void) | null = null;
      sockets.push({
        welcome: () =>
          message?.(
            JSON.stringify({
              metadata: {
                message_id: crypto.randomUUID(),
                message_type: "session_welcome",
                message_timestamp: "2026-11-11T12:00:00Z",
              },
              payload: { session: { id: "owner-session", keepalive_timeout_seconds: 600 } },
            }),
          ),
      });
      return {
        listen(handlers) {
          message = handlers.message;
        },
        close() {},
      };
    },
    count: { sessions, holder: "shared" },
  });
  const runtime = await createOwnerTwitchRuntime({
    clientId: "public-client",
    token: {
      account: async () => LedgerResult.ok(account),
      ownerId: () => LedgerResult.ok(ownerId),
    },
    roles: { role: async () => LedgerResult.ok("broadcaster") },
    roster: HostRoster.fromStores(database.hostOwner, database.hostMembers),
    hostOwner: database.hostOwner,
    hostMembers: database.hostMembers,
    giveawayStore: database.giveaways,
    callStore: database.calls,
    catalogStore: database.ledger.catalog,
    catalog: createGameCatalogService(database.ledger.catalog, null, now),
    hostWorkspaces: database.hostWorkspaces,
    chatWorkspaceStore: database.chatWorkspace,
    chatLogStore: database.chatLogs,
    now,
    eventSub: { session, sessions },
    // Twurple's chat listener holds one socket for the owner while it reads.
    chatSource: {
      connect: () => {
        sessions.opened("chat");
        return { update: () => undefined, close: () => sessions.closed("chat") };
      },
    },
    moderationSource: {
      role: async () => LedgerResult.ok("broadcaster"),
      moderatorOf: async () => LedgerResult.ok(false),
      settings: async () => LedgerResult.error("request_failed", "Not read in this test."),
      pinned: async () => LedgerResult.ok(null),
      shield: async () => LedgerResult.ok(false),
      unbanRequests: async () => LedgerResult.ok({ requests: [], cursor: null }),
      act: async () => LedgerResult.ok(undefined),
    },
  });
  const stream = createTwitchStreamEvents(EventSubSessions.shared(session)).connect({
    channelId: ownerId,
    subscriptions: TwitchStreamUpdates.subscriptions(scopes),
    account: async () => LedgerResult.ok(account),
    onEvent: () => undefined,
    onState: () => undefined,
  });
  /** Starts call collection, the moderation feeds and the chat reader, then welcomes the shared socket. */
  const startAll = async () => {
    const identity = runtime.identity(LedgerActor.owner);
    if (!identity.ok) throw new Error(identity.error.message);
    const pool = await runtime.calls.snapshot(identity.value, ownerId);
    if (!pool.ok) throw new Error(pool.error.message);
    const started = await runtime.calls.change(
      identity.value,
      ownerId,
      { roundId: pool.value.roundId, revision: pool.value.revision },
      { kind: "start" },
    );
    expect(started.ok).toBe(true);
    expect((await runtime.moderation.snapshot(ownerId)).ok).toBe(true);
    expect(runtime.chat.snapshot(ownerId).ok).toBe(true);
    expect(sockets).toHaveLength(1);
    sockets[0]?.welcome();
    // Collection (3), every stream manager type (23) and the three private feeds (5) on the one session.
    for (let attempt = 0; attempt < 500 && created.length < 31; attempt++) await Bun.sleep(1);
  };
  return { database, revision, runtime, session, sessions, stream, created, logs, startAll };
}

it("holds at most two EventSub sessions for the owner with collection, stream manager, moderation and chat active", async () => {
  const { database, runtime, session, sessions, stream, created, logs, startAll } =
    await sessionFixture();
  try {
    await startAll();
    expect(created).toHaveLength(31);
    expect(new Set(created).size).toBe(31);
    expect(session.status()).toEqual({ sockets: 1, consumers: 5, subscriptions: 31 });
    expect(sessions.current()).toEqual({ total: 2, holders: { shared: 1, chat: 1 } });
    expect(Math.max(...logs.map((log) => log.total))).toBeLessThanOrEqual(ownerEventSubTarget);
  } finally {
    await stream.close();
    await runtime.close();
    database.close();
  }
  expect(session.status().sockets).toBe(0);
  expect(sessions.current().total).toBe(0);
});

it("stops the chat reader, moderation feeds and collection when the owner signs out, and nothing restarts them", async () => {
  const { database, revision, runtime, session, sessions, stream, startAll } =
    await sessionFixture();
  try {
    await startAll();
    expect(session.status().consumers).toBe(5);
    expect(database.hostOwner.signOut(revision, crypto.randomUUID()).ok).toBe(true);
    runtime.signedOut(ownerId);
    for (let attempt = 0; attempt < 500 && session.status().consumers > 1; attempt++)
      await Bun.sleep(1);
    // Only the stream manager's consumer (closed by its own sign-out hook) is left; the chat socket is gone.
    expect(session.status().consumers).toBe(1);
    expect(sessions.current().holders.chat ?? 0).toBe(0);
    // Reads after signing out are refused instead of starting readers again.
    expect(runtime.chat.snapshot(ownerId).ok).toBe(false);
    expect((await runtime.moderation.snapshot(ownerId)).ok).toBe(false);
    expect(sessions.current().holders.chat ?? 0).toBe(0);
    const identity = runtime.identity(LedgerActor.owner);
    expect(identity.ok).toBe(false);
  } finally {
    await stream.close();
    await runtime.close();
    database.close();
  }
  expect(session.status().sockets).toBe(0);
});

it("starts the owner's chat reader when a broadcast begins and counts its chatters without keeping text", async () => {
  const database = createLocalLedger(":memory:");
  database.hostOwner.claim({
    userId: ownerId,
    login: "sampleviewer",
    revision: crypto.randomUUID(),
    scopes: ["user:read:chat"],
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  const session = createTwitchStreamSessionLog();
  const readers: {
    onEvent: (event: TwitchChatEvent) => void;
    onState: (channel: TwitchUserId, state: TwitchChatState) => void;
  }[] = [];
  const roster = HostRoster.fromStores(database.hostOwner, database.hostMembers);
  const runtime = await createOwnerTwitchRuntime({
    clientId: "public-client",
    token: {
      account: async () => LedgerResult.error("access_denied", "No owner token in this test."),
      ownerId: () => LedgerResult.ok(ownerId),
    },
    roles: { role: async () => LedgerResult.ok("broadcaster") },
    roster,
    hostOwner: database.hostOwner,
    hostMembers: database.hostMembers,
    giveawayStore: database.giveaways,
    callStore: database.calls,
    catalogStore: database.ledger.catalog,
    catalog: createGameCatalogService(database.ledger.catalog, null, now),
    hostWorkspaces: database.hostWorkspaces,
    chatWorkspaceStore: database.chatWorkspace,
    chatLogStore: database.chatLogs,
    now,
    streamSession: session,
    chatSource: {
      connect: (input) => {
        readers.push({ onEvent: input.onEvent, onState: input.onState });
        return { update: () => undefined, close: () => undefined };
      },
    },
  });
  const message = (id: string, userId: string): TwitchChatEvent => ({
    kind: "message",
    message: {
      id,
      channelId: ownerId,
      userId: twitchUserIdSchema.parse(userId),
      name: "Viewer",
      login: "viewer",
      text: "hello",
      color: null,
      badges: [],
      parts: [{ kind: "text", text: "hello" }],
      reply: null,
      source: null,
    },
  });
  try {
    // Nothing reads chat before the broadcast starts.
    expect(readers).toHaveLength(0);
    session.online(ownerId, now().getTime());
    expect(readers).toHaveLength(1);
    const reader = readers[0];
    if (!reader) throw new Error("no reader");
    reader.onState(ownerId, "live");
    reader.onEvent(message("m-1", "3003"));
    reader.onEvent(message("m-2", "3003"));
    reader.onEvent(message("m-3", "4004"));
    expect(session.view(ownerId, now().getTime())).toMatchObject({
      chatters: "2",
      messagesPerMinute: "3.0",
    });
    // A second broadcast reuses the running reader.
    session.offline(ownerId, now().getTime());
    session.online(ownerId, now().getTime() + 3_600_000);
    expect(readers).toHaveLength(1);
  } finally {
    await runtime.close();
    database.close();
  }
});
