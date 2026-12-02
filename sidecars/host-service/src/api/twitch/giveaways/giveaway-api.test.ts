import { expect, it } from "bun:test";
import { Hono } from "hono";
import { createLocalLedger } from "../../../storage/local-ledger";
import { createTwitchTokenVault } from "../../../adapters/twitch/auth/twitch-token-vault";
import { createTwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import { createTwitchChatAccess } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { createGiveawayCollector } from "@ghost-stream/domain/twitch/giveaways/giveaway-collector.ts";
import { createGiveawayService } from "@ghost-stream/domain/twitch/giveaways/giveaway-service.ts";
import { createTwitchAuthApi } from "../twitch-auth-api";
import {
  giveawaySnapshotSchema,
  giveawayReceiptSchema,
} from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import {
  twitchChannelEventSchema,
  twitchEventTimeSchema,
} from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import type { TwitchChannelSource } from "@ghost-stream/domain/twitch/events/twitch-channel-source.ts";
import type { GiveawaySource } from "@ghost-stream/domain/twitch/giveaways/giveaway-source.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor as Actor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createSharedTwitchChannelSource } from "@ghost-stream/domain/twitch/events/shared-twitch-channel-source.ts";
import { createGameCallCollector } from "@ghost-stream/domain/twitch/calls/game-call-collector.ts";
import { createGameCallMatcher } from "@ghost-stream/domain/twitch/calls/game-call-matcher.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import type { TwitchRoster } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const immediateAnnouncement = () => Promise.resolve();

async function fixture() {
  const db = createLocalLedger(":memory:");
  const ghost = twitchUserIdSchema.parse("101");
  const membera = twitchUserIdSchema.parse("202");
  // MemberA streams on this install; Ghost is a paired member whose grants can change mid-test.
  let ghostGrants = ToolGrants.normalize(["calls", "giveaways"]);
  const roster: TwitchRoster = {
    actor: (userId) =>
      HostRoster.fixed({ userId: membera, login: "membera" }, [
        { userId: ghost, grants: ghostGrants },
      ]).actor(userId),
    channels: () => HostRoster.fixed({ userId: membera, login: "membera" }, []).channels(),
  };
  const vault = await createTwitchTokenVault("aa".repeat(32), "giveaway-app");
  if (!vault.ok) throw new Error(vault.error.message);
  let clock = Date.parse("2026-09-28T12:00:00Z");
  const time = () => twitchEventTimeSchema.parse(new Date(clock).toISOString());
  const auth = createTwitchAuthService({
    chatAccess: createTwitchChatAccess(db.chatWorkspace, roster),
    store: db.twitch,
    vault: vault.value,
    roster,
    connectionOrigin: "https://giveaway.test",
    now: () => clock,
    source: {
      authorizeUrl: (state) => `https://id.twitch.tv/oauth2/authorize?state=${state}`,
      exchange: async (code) => LedgerResult.ok({ accessToken: code, refreshToken: code }),
      refresh: async (code) => LedgerResult.ok({ accessToken: code, refreshToken: code }),
      validate: async (code) =>
        LedgerResult.ok({
          userId: code === "ghost" ? ghost : membera,
          login: code,
          scopes: [
            "user:read:chat",
            "user:write:chat",
            "channel:moderate",
            "user:read:moderated_channels",
          ],
          expiresInSeconds: 3600,
        }),
      revoke: async () => LedgerResult.ok(undefined),
      send: async () => LedgerResult.ok({ kind: "sent", messageId: "unused" }),
    },
  });
  const login = async (name: string) => {
    const begin = await auth.begin();
    if (!begin.ok) throw new Error(begin.error.message);
    const state = new URL(begin.value.authorizationUrl).searchParams.get("state");
    if (!state) throw new Error("Missing state");
    const result = await auth.complete(state, begin.value.cookie, name);
    if (!result.ok) throw new Error(result.error.message);
    return `__Secure-rb_twitch_session=${result.value}`;
  };
  const cookie = await login("ghost");
  await login("membera");
  const feeds: Parameters<TwitchChannelSource["connect"]>[0][] = [];
  const events = createSharedTwitchChannelSource({
    connect(input) {
      feeds.push(input);
      input.onState("live");
      return { async close() {} };
    },
  });
  const collector = createGiveawayCollector({
    store: db.giveaways,
    auth,
    roster,
    now: time,
    source: events,
  });
  let role: "moderator" | "viewer" = "viewer";
  let roleChecks = 0;
  const announcements: string[] = [];
  let beforeAnnouncement = immediateAnnouncement;
  const source: GiveawaySource = {
    role: async (account, channel) => {
      roleChecks++;
      return LedgerResult.ok(account.identity.userId === channel ? "broadcaster" : role);
    },
    bots: async () => LedgerResult.ok([]),
    announce: async (owner, channel, text) => {
      expect(owner.identity.userId).toBe(channel);
      announcements.push(text);
      await beforeAnnouncement();
      return LedgerResult.ok({ kind: "sent", messageId: `announcement-${announcements.length}` });
    },
  };
  const giveaways = createGiveawayService({
    store: db.giveaways,
    collector,
    auth,
    source,
    roster,
    now: time,
    id: () => crypto.randomUUID(),
    random: () => 0,
  });
  const app = new Hono<{ Variables: { actor: Actor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route("/api/twitch", createTwitchAuthApi({ auth, giveaways }));
  return {
    db,
    roster,
    collector,
    feeds,
    announcements,
    giveaways,
    delayAnnouncement: (run: () => Promise<void>) => {
      beforeAnnouncement = run;
    },
    membera,
    ghost,
    auth,
    events,
    time,
    mod: () => {
      role = "moderator";
    },
    grantGhost: (grants: ToolGrant[]) => {
      ghostGrants = ToolGrants.normalize(grants);
    },
    roleChecks: () => roleChecks,
    viewer: () => {
      role = "viewer";
    },
    advance: () => {
      clock += 1000;
    },
    request: (path: string, body?: string) =>
      app.request(`https://giveaway.test/api/twitch/giveaways${path}`, {
        method: body ? "POST" : "GET",
        headers: {
          Cookie: cookie,
          Origin: "https://giveaway.test",
          "Content-Type": "application/json",
        },
        body: body ?? null,
      }),
  };
}

it("requires the giveaways grant from a member before checking their Twitch role", async () => {
  const f = await fixture();
  try {
    f.mod();
    f.grantGhost(["calls"]);
    const refused = await f.request("/202");
    expect(refused.status).toBe(403);
    expect(JSON.stringify(await refused.json())).toContain("giveaways");
    expect(f.roleChecks()).toBe(0);
    f.grantGhost(["giveaways"]);
    expect((await f.request("/202")).status).toBe(200);
  } finally {
    await f.collector.close();
    f.db.close();
  }
});

it("rejects Ghost's pool override, allows verified moderators, sends as the owner, and preserves a winner on retries", async () => {
  const f = await fixture();
  try {
    expect((await f.request("/202")).status).toBe(403);
    f.mod();
    const initial = giveawaySnapshotSchema.parse(await (await f.request("/202")).json());
    const start = JSON.stringify({
      operationId: crypto.randomUUID(),
      expected: { revision: initial.pool.revision, poolId: null },
      command: { kind: "start", keyword: "!join", botLogins: [] },
    });
    expect((await f.request("/202/commands", start)).status).toBe(200);
    f.advance();
    f.feeds[0]?.onEvent(
      twitchChannelEventSchema.parse({
        kind: "message",
        channelId: "202",
        sourceChannelId: "202",
        viewerId: "900",
        name: "Winner",
        text: "!join",
        order: { at: "2026-09-28T12:00:01Z", id: "join" },
      }),
    );
    await f.collector.flush(f.membera);
    const state = giveawaySnapshotSchema.parse(await (await f.request("/202")).json());
    if (state.pool.collection.kind !== "active") throw new Error("Missing pool");
    f.advance();
    const roll = JSON.stringify({
      operationId: crypto.randomUUID(),
      expected: { revision: state.pool.revision, poolId: state.pool.collection.poolId },
      command: { kind: "draw" },
    });
    const first = giveawayReceiptSchema.parse(
      await (await f.request("/202/commands", roll)).json(),
    );
    expect(
      giveawayReceiptSchema.parse(await (await f.request("/202/commands", roll)).json()),
    ).toEqual(first);
    expect(f.announcements).toHaveLength(2);
    expect(first.announcement.kind).toBe("sent");
    f.viewer();
    expect((await f.request("/202/commands", roll)).status).toBe(403);
    expect((await f.request("/202")).status).toBe(403);
  } finally {
    await f.collector.close();
    f.db.close();
  }
});

it("finishes an in-flight announcement before shutdown allows SQLite to close", async () => {
  const f = await fixture();
  const entered = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  try {
    f.mod();
    f.delayAnnouncement(() => {
      entered.resolve();
      return release.promise;
    });
    const initial = giveawaySnapshotSchema.parse(await (await f.request("/202")).json());
    const start = JSON.stringify({
      operationId: crypto.randomUUID(),
      expected: { revision: initial.pool.revision, poolId: null },
      command: { kind: "start", keyword: "!join", botLogins: [] },
    });
    const request = f.request("/202/commands", start);
    await entered.promise;
    let closed = false;
    const shutdown = f.giveaways.close().then(() => {
      closed = true;
    });
    await Promise.resolve();
    expect(closed).toBe(false);
    release.resolve();
    expect((await request).status).toBe(200);
    await shutdown;
    expect(closed).toBe(true);
    const state = f.db.giveaways.snapshot(f.membera, 1, 1);
    expect(state.ok && state.value.announcements[0]?.announcement.kind).toBe("sent");
    expect((await f.request("/202/commands", start)).status).toBe(500);
  } finally {
    release.resolve();
    await f.giveaways.close();
    await f.collector.close();
    f.db.close();
  }
});

it("routes an active giveaway keyword ahead of game calls on one shared owner feed", async () => {
  const f = await fixture();
  const matcher = createGameCallMatcher(f.db.ledger.catalog);
  const calls = createGameCallCollector({
    store: f.db.calls,
    matcher,
    auth: f.auth,
    source: f.events,
    roster: f.roster,
    now: f.time,
    reservedMessage: f.collector.reservedMessage,
  });
  try {
    f.mod();
    const pool = f.db.calls.ensure(f.membera, crypto.randomUUID(), f.time());
    const catalog = await matcher.load();
    if (!pool.ok || !catalog.ok) throw new Error("Missing call fixture");
    expect(
      f.db.calls.change(
        f.membera,
        { roundId: pool.value.roundId, revision: pool.value.revision },
        { kind: "start" },
        catalog.value,
        f.time(),
        crypto.randomUUID(),
      ).ok,
    ).toBe(true);
    expect((await calls.start(f.membera)).ok).toBe(true);
    const initial = giveawaySnapshotSchema.parse(await (await f.request("/202")).json());
    const start = JSON.stringify({
      operationId: crypto.randomUUID(),
      expected: { revision: initial.pool.revision, poolId: null },
      command: { kind: "start", keyword: "!wanted", botLogins: [] },
    });
    expect((await f.request("/202/commands", start)).status).toBe(200);
    expect(f.feeds).toHaveLength(1);
    for (const [viewerId, text] of [
      ["900", "!wanted"],
      ["901", "!other"],
    ]) {
      f.advance();
      f.feeds[0]?.onEvent(
        twitchChannelEventSchema.parse({
          kind: "message",
          channelId: f.membera,
          sourceChannelId: f.membera,
          viewerId,
          name: "Viewer",
          text,
          order: { at: f.time(), id: crypto.randomUUID() },
        }),
      );
    }
    await Promise.all([calls.flush(f.membera), f.collector.flush(f.membera)]);
    const callPool = f.db.calls.read(f.membera);
    expect(
      callPool.ok &&
        callPool.value.viewers.filter((viewer) => viewer.accepted).map((viewer) => viewer.id),
    ).toEqual([twitchUserIdSchema.parse("901")]);
    const giveaway = giveawaySnapshotSchema.parse(await (await f.request("/202")).json());
    expect(giveaway.entries.map((entry) => entry.userId)).toEqual([
      twitchUserIdSchema.parse("900"),
    ]);
    if (giveaway.pool.collection.kind !== "active") throw new Error("Missing giveaway");
    const reset = JSON.stringify({
      operationId: crypto.randomUUID(),
      expected: { revision: giveaway.pool.revision, poolId: giveaway.pool.collection.poolId },
      command: { kind: "reset" },
    });
    expect((await f.request("/202/commands", reset)).status).toBe(200);
    f.advance();
    f.feeds[0]?.onEvent(
      twitchChannelEventSchema.parse({
        kind: "message",
        channelId: f.membera,
        sourceChannelId: f.membera,
        viewerId: "902",
        name: "NewViewer",
        text: "!wanted",
        order: { at: f.time(), id: "after-reset" },
      }),
    );
    await calls.flush(f.membera);
    const after = f.db.calls.read(f.membera);
    expect(after.ok && after.value.viewers.filter((viewer) => viewer.accepted).length).toBe(2);
    expect(f.feeds).toHaveLength(1);
  } finally {
    await calls.close();
    await f.giveaways.close();
    await f.collector.close();
    f.db.close();
  }
});
