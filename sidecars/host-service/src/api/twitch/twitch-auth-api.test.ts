import { expect, it } from "bun:test";
import { Hono } from "hono";
import { z } from "zod";
import { createLocalLedger } from "../../storage/local-ledger";
import { createTwitchTokenVault } from "../../adapters/twitch/auth/twitch-token-vault";
import { createTwitchOAuthSource } from "../../adapters/twitch/auth/twitch-oauth";
import { createTwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import { createTwitchChatAccess } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { chatWorkspaceSnapshotSchema } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import { createChatArchive } from "@ghost-stream/domain/twitch/chat/chat-archive.ts";
import { createChatWorkspaceService } from "@ghost-stream/domain/twitch/chat/chat-workspace-service.ts";
import { ChatPreferences } from "@ghost-stream/domain/twitch/chat/chat-preferences.ts";
import { chatLogPageSchema } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  twitchAuthStatusSchema,
  twitchSendResultSchema,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor as Actor } from "@ghost-stream/domain/ledger-profile.ts";
import { createTwitchAuthApi } from "./twitch-auth-api";
import { createTwitchChatService } from "@ghost-stream/domain/twitch/chat/twitch-chat-service.ts";
import { twitchChatFrameSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat-frame.ts";
import type {
  TwitchChatSource,
  TwitchChatIncoming,
} from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { createGameCallMatcher } from "@ghost-stream/domain/twitch/calls/game-call-matcher.ts";
import { createGameCallCollector } from "@ghost-stream/domain/twitch/calls/game-call-collector.ts";
import { createGameCallService } from "@ghost-stream/domain/twitch/calls/game-call-service.ts";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import {
  gameCallSnapshotSchema,
  gameCallReceiptSchema,
} from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import type { TwitchChannelSource } from "@ghost-stream/domain/twitch/events/twitch-channel-source.ts";
import { twitchEventTimeSchema } from "@ghost-stream/domain/twitch/events/twitch-channel-event.ts";
import type { BonusGame } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type {
  TwitchRoster,
  TwitchUserId,
} from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const origin = "https://chat.example.test";
const ids = {
  ghost: twitchUserIdSchema.parse("101"),
  membera: twitchUserIdSchema.parse("202"),
  memberb: twitchUserIdSchema.parse("303"),
};
const configured = {
  clientId: "dev-app",
  clientSecret: "private-client-secret",
  redirectUri: `${origin}/api/twitch/callback`,
};
const authorizeSchema = z.object({ authorizationUrl: z.url() });
const sendBodySchema = z.object({
  sender_id: z.string(),
  broadcaster_id: z.string(),
  message: z.string(),
});
const testBodySchema = z.record(z.string(), z.json());

async function fixture() {
  const db = createLocalLedger(":memory:");
  const vault = await createTwitchTokenVault("ab".repeat(32), configured.clientId);
  if (!vault.ok) throw new Error(vault.error.message);
  let now = 1_790_000_000_000;
  const sends: { actor: string; token: string | null; channel: string }[] = [];
  const network = {
    refreshes: 0,
    exchanges: 0,
    sends,
    expired: new Set<string>(),
    revoked: new Set<string>(),
    scopes: ["user:read:chat", "user:write:chat", "channel:moderate"],
    dropped: false,
    interruptSend: false,
    validationUnavailable: false,
    beforeRefresh: async () => Promise.resolve(),
    beforeCatalog: async () => Promise.resolve(),
  };
  const users = new Map([
    ["ghost", ids.ghost],
    ["membera", ids.membera],
    ["memberb", ids.memberb],
    ["outsider", twitchUserIdSchema.parse("909")],
  ]);
  const fetcher = async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    if (url.pathname === "/oauth2/token") {
      const body = new URLSearchParams(await request.text());
      expect(body.get("client_secret")).toBe(configured.clientSecret);
      const refresh = body.get("grant_type") === "refresh_token";
      const user = refresh
        ? body.get("refresh_token")?.split("-")[0]
        : body.get("code")?.split("-")[0];
      if (!user || !users.has(user))
        return Response.json({ message: "private-provider-error" }, { status: 400 });
      if (refresh) {
        network.refreshes++;
        await network.beforeRefresh();
        if (network.revoked.has(user)) return Response.json({}, { status: 400 });
      } else network.exchanges++;
      return Response.json({
        access_token: `${user}-${refresh ? "renewed" : "access"}`,
        refresh_token: `${user}-refresh%/new`,
        token_type: "bearer",
      });
    }
    if (url.pathname === "/oauth2/validate") {
      if (network.validationUnavailable) return Response.json({}, { status: 503 });
      const token = request.headers.get("Authorization")?.replace("OAuth ", "") ?? "";
      const user = token.split("-")[0] ?? "";
      if (network.expired.has(token) || network.revoked.has(user))
        return Response.json({}, { status: 401 });
      return Response.json({
        client_id: configured.clientId,
        user_id: users.get(user),
        login: user,
        scopes: network.scopes,
        expires_in: 3600,
      });
    }
    if (url.pathname === "/oauth2/revoke") return new Response(null, { status: 200 });
    if (url.pathname === "/helix/chat/messages") {
      const body = sendBodySchema.parse(await request.json());
      network.sends.push({
        actor: body.sender_id,
        channel: body.broadcaster_id,
        token: request.headers.get("Authorization"),
      });
      if (network.interruptSend) throw new Error("private-network-error");
      return Response.json({
        data: [
          {
            message_id: network.dropped ? "" : "message-1",
            is_sent: !network.dropped,
            drop_reason: network.dropped
              ? { code: "automod_held", message: "Held for review." }
              : null,
          },
        ],
      });
    }
    throw new Error("Unexpected fixture request");
  };
  // MemberA streams on this install; Ghost and MemberB are paired members. Grants can change mid-test.
  const owner = { userId: ids.membera, login: "membera" };
  const members = new Map<TwitchUserId, ToolGrants>([
    [ids.ghost, ToolGrants.normalize(["calls", "giveaways"])],
    [ids.memberb, ToolGrants.normalize(["calls"])],
  ]);
  const roster: TwitchRoster = {
    actor: (userId) =>
      HostRoster.fixed(
        owner,
        [...members].map(([member, grants]) => ({ userId: member, grants })),
      ).actor(userId),
    channels: () => HostRoster.fixed(owner, []).channels(),
  };
  const chatAccess = createTwitchChatAccess(db.chatWorkspace, roster);
  const archive = createChatArchive(db.chatLogs, db.chatWorkspace, () =>
    new Date(now).toISOString(),
  );
  const auth = createTwitchAuthService({
    chatAccess,
    store: db.twitch,
    source: createTwitchOAuthSource(fetcher, configured),
    vault: vault.value,
    roster,
    connectionOrigin: origin,
    now: () => now,
  });
  const readers: Parameters<TwitchChatSource["connect"]>[0][] = [];
  const closedReaders: string[] = [];
  const chat = createTwitchChatService(
    auth,
    {
      connect(input) {
        readers.push(input);
        return {
          update(channels) {
            for (const channel of channels) input.onState(channel, "live");
          },
          close() {
            closedReaders.push(input.userId);
          },
        };
      },
    },
    chatAccess,
    { now: () => new Date(now).toISOString(), id: () => crypto.randomUUID() },
    archive,
  );
  const catalogGames = new Map<string, BonusGame>([
    [
      "fixture-wanted",
      { key: "wanted", source: "catalog", title: "Wanted", provider: "Fixture", imageUrl: null },
    ],
    [
      "fixture-other",
      { key: "other", source: "catalog", title: "Other", provider: "Fixture", imageUrl: null },
    ],
  ]);
  expect(
    (await db.ledger.catalog.refresh([...catalogGames.keys()], new Date(now).toISOString())).ok,
  ).toBe(true);
  for (const [slug, game] of catalogGames)
    expect((await db.ledger.catalog.resolve(slug, game)).ok).toBe(true);
  const catalog = createGameCatalogService(
    db.ledger.catalog,
    {
      index: async () => LedgerResult.ok([...catalogGames.keys()]),
      game: async (slug) => {
        const game = catalogGames.get(slug);
        return game
          ? LedgerResult.ok(game)
          : LedgerResult.error("not_found", "Fixture game missing");
      },
    },
    () => new Date(now),
  );
  const matcher = createGameCallMatcher(db.ledger.catalog);
  const callFeeds = new Map<string, Parameters<TwitchChannelSource["connect"]>[0]>();
  const timestamp = () => twitchEventTimeSchema.parse(new Date(now).toISOString());
  const collector = createGameCallCollector({
    store: db.calls,
    matcher: {
      load: async () => {
        await network.beforeCatalog();
        return matcher.load();
      },
    },
    auth,
    roster,
    now: timestamp,
    source: {
      connect(input) {
        callFeeds.set(input.channelId, input);
        input.onState("live");
        return {
          async close() {
            if (callFeeds.get(input.channelId) === input) callFeeds.delete(input.channelId);
          },
        };
      },
    },
  });
  const calls = createGameCallService({
    store: db.calls,
    matcher,
    collector,
    catalog,
    roster,
    now: timestamp,
    id: () => crypto.randomUUID(),
    random: () => 0,
    chat,
  });
  const app = new Hono<{ Variables: { actor: Actor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route(
    "/api/twitch",
    createTwitchAuthApi({
      auth,
      chat,
      calls,
      workspace: createChatWorkspaceService(
        db.chatWorkspace,
        chatAccess,
        {
          resolve: async (_account, query) =>
            LedgerResult.ok(
              query.kind === "ids"
                ? query.values.map((userId) => ({
                    userId,
                    login: `channel${userId}`,
                    name: `Channel ${userId}`,
                  }))
                : [
                    {
                      userId: twitchUserIdSchema.parse("909"),
                      login: query.value,
                      name: "Other channel",
                    },
                  ],
            ),
        },
        archive,
        chat,
      ),
    }),
  );
  const request = (path: string, options: RequestInit = {}) =>
    app.request(new Request(`${origin}/api/twitch${path}`, options));
  const post = (
    path: string,
    cookie = "",
    body?: z.infer<typeof testBodySchema>,
    extra: Record<string, string> = {},
  ) =>
    request(path, {
      method: "POST",
      headers: { Origin: origin, Cookie: cookie, "Content-Type": "application/json", ...extra },
      body: body === undefined ? null : JSON.stringify(body),
    });
  const start = async (extra: Record<string, string> = {}) => {
    const response = await post("/connect", "", undefined, extra);
    expect(response.status).toBe(200);
    const url = new URL(authorizeSchema.parse(await response.json()).authorizationUrl);
    const state = url.searchParams.get("state");
    if (!state) throw new Error("Missing state");
    const cookie = response.headers.getSetCookie()[0]?.split(";")[0];
    if (!cookie) throw new Error("Missing binding cookie");
    return { state, cookie, response, url };
  };
  const login = async (
    user: "ghost" | "membera" | "memberb" | "outsider",
    extra: Record<string, string> = {},
  ) => {
    const flow = await start(extra);
    const response = await request(`/callback?state=${flow.state}&code=${user}-code`, {
      headers: { Cookie: flow.cookie, ...extra },
    });
    expect(response.status).toBe(303);
    const cookie = response.headers
      .getSetCookie()
      .find((value) => value.startsWith("__Secure-rb_twitch_session="))
      ?.split(";")[0];
    if (!cookie) throw new Error("Missing session cookie");
    return { cookie, response };
  };
  return {
    db,
    roster,
    members,
    archive,
    async close() {
      await collector.close();
      chat.close();
      archive.close();
      db.close();
    },
    calls,
    collector,
    callFeeds,
    timestamp,
    chat,
    readers,
    closedReaders,
    auth,
    network,
    vault: vault.value,
    request,
    post,
    start,
    login,
    advance: (milliseconds: number) => {
      now += milliseconds;
    },
  };
}

it("refuses Twitch accounts that are neither the owner nor a paired member", async () => {
  const f = await fixture();
  try {
    const flow = await f.start();
    const response = await f.request(`/callback?state=${flow.state}&code=outsider-code`, {
      headers: { Cookie: flow.cookie },
    });
    expect(response.status).not.toBe(303);
    expect(
      response.headers.getSetCookie().some((value) => value.includes("rb_twitch_session=")),
    ).toBe(false);
    expect(f.db.twitch.accounts()).toEqual({ ok: true, value: [] });
  } finally {
    await f.close();
  }
});

it("ends a revoked member's Twitch session and removes their stored grant on the next check", async () => {
  const f = await fixture();
  try {
    const memberb = await f.login("memberb");
    expect((await f.request("/status", { headers: { Cookie: memberb.cookie } })).status).toBe(200);
    f.members.delete(ids.memberb);
    const status = twitchAuthStatusSchema.safeParse(
      await (await f.request("/status", { headers: { Cookie: memberb.cookie } })).json(),
    );
    expect(status.success && status.data.kind === "connected").toBe(false);
    expect(f.db.twitch.account(ids.memberb)).toEqual({ ok: true, value: null });
  } finally {
    await f.close();
  }
});

it("gives pool access and the install's channel only to members with the calls grant", async () => {
  const f = await fixture();
  try {
    f.members.set(ids.memberb, ToolGrants.normalize(["widgets"]));
    const memberb = await f.login("memberb");
    const status = twitchAuthStatusSchema.parse(
      await (await f.request("/status", { headers: { Cookie: memberb.cookie } })).json(),
    );
    expect(status.kind === "connected" && status.channels).toEqual([]);
    expect(
      (await f.request(`/calls/${ids.membera}`, { headers: { Cookie: memberb.cookie } })).status,
    ).toBe(403);
    f.members.set(ids.memberb, ToolGrants.normalize(["calls"]));
    expect(
      (await f.request(`/calls/${ids.membera}`, { headers: { Cookie: memberb.cookie } })).status,
    ).toBe(200);
  } finally {
    await f.close();
  }
});

it("monitors an arbitrary channel with the actor's own token, preserves other buffers and isolates saved preferences/logs", async () => {
  const f = await fixture();
  try {
    const membera = await f.login("membera");
    const account = await f.auth.session(membera.cookie.split("=")[1]);
    if (!account.ok || !account.value) throw new Error("Missing MemberA account");
    const identity = account.value.identity;
    expect(
      (await f.request("/chat/workspace", { headers: { Cookie: membera.cookie } })).status,
    ).toBe(200);
    expect(f.readers).toHaveLength(1);
    const other = twitchUserIdSchema.parse("909");
    expect(f.chat.snapshot(identity, ids.membera).ok).toBe(true);
    const reader = f.readers[0];
    if (!reader) throw new Error("Missing reader");
    reader.onState(ids.membera, "live");
    const before = f.chat.snapshot(identity, ids.membera);
    expect(
      (await f.post("/messages", membera.cookie, { channelId: other, message: "Not monitored" }))
        .status,
    ).toBe(403);
    expect(
      (await f.post("/chat/channels", membera.cookie, { login: "arbitrarychannel" })).status,
    ).toBe(200);
    expect(f.readers).toHaveLength(1);
    expect(f.chat.snapshot(identity, ids.membera)).toEqual(before);
    expect(f.chat.snapshot(identity, other).ok).toBe(true);
    expect(
      (await f.post("/messages", membera.cookie, { channelId: other, message: "Own account" }))
        .status,
    ).toBe(200);
    expect(f.network.sends.at(-1)).toMatchObject({ actor: ids.membera, channel: other });
    expect(
      (await f.request(`/calls/${other}`, { headers: { Cookie: membera.cookie } })).status,
    ).toBe(403);
    const current = chatWorkspaceSnapshotSchema.parse(
      await (await f.request("/chat/workspace", { headers: { Cookie: membera.cookie } })).json(),
    );
    const preferences = {
      ...ChatPreferences.defaults(),
      logging: { kind: "on", retentionDays: 7 },
    };
    const write = () =>
      f.request("/chat/preferences", {
        method: "PUT",
        headers: { Cookie: membera.cookie, Origin: origin, "Content-Type": "application/json" },
        body: JSON.stringify({ expectedRevision: current.settings.revision, preferences }),
      });
    expect((await write()).status).toBe(200);
    expect((await write()).status).toBe(409);
    reader.onEvent({
      kind: "message",
      message: {
        id: "archived-other",
        channelId: other,
        userId: ids.memberb,
        login: "memberb",
        name: "MemberB",
        text: "private log marker",
        parts: [],
        badges: [],
        color: null,
        reply: null,
        source: null,
      },
    });
    f.archive.flush();
    const search = async (cookie: string) =>
      chatLogPageSchema.parse(
        await (await f.request("/chat/logs?query=marker", { headers: { Cookie: cookie } })).json(),
      );
    expect((await search(membera.cookie)).entries).toHaveLength(1);
    const ghost = await f.login("ghost");
    await f.request("/chat/workspace", { headers: { Cookie: ghost.cookie } });
    expect((await search(ghost.cookie)).entries).toHaveLength(0);
    expect(
      (await f.request("/chat/logs?actorId=202", { headers: { Cookie: ghost.cookie } })).status,
    ).toBe(400);
    expect(
      (
        await f.request("/chat/workspace", {
          headers: { Cookie: ghost.cookie, "X-Twitch-User": ids.membera },
        })
      ).status,
    ).toBe(403);
    reader.onEvent({ kind: "delete", channelId: other, messageId: "archived-other" });
    expect((await search(membera.cookie)).entries).toHaveLength(0);
    expect(
      (
        await f.request(`/chat/channels/${other}`, {
          method: "DELETE",
          headers: { Cookie: membera.cookie, Origin: origin },
        })
      ).status,
    ).toBe(200);
    expect(f.chat.snapshot(identity, other).ok).toBe(false);
    expect(f.chat.snapshot(identity, ids.membera)).toEqual(before);
  } finally {
    await f.close();
  }
});

it("links each browser to its own Twitch account, encrypts grants, and sends as Ghost with MemberA credentials also loaded", async () => {
  const f = await fixture();
  try {
    const membera = await f.login("membera");
    const ghost = await f.login("ghost");
    const memberb = await f.login("memberb");
    const status = twitchAuthStatusSchema.parse(
      await (await f.request("/status", { headers: { Cookie: ghost.cookie } })).json(),
    );
    expect(status.kind).toBe("connected");
    if (status.kind !== "connected") throw new Error("Missing account");
    expect(status.account.role).toBe("member");
    expect(status.channels).toEqual([{ userId: ids.membera, login: "membera" }]);
    const records = f.db.twitch.accounts();
    expect(records.ok).toBe(true);
    const stored = JSON.stringify(records);
    expect(stored).not.toContain("ghost-access");
    expect(stored).not.toContain("ghost-refresh");
    expect(stored).not.toContain(ghost.cookie.split("=")[1]);
    for (const header of ghost.response.headers.getSetCookie()) {
      expect(header).toContain("HttpOnly");
      expect(header).toContain("Secure");
      expect(header).toContain("SameSite=Lax");
    }
    expect(ghost.response.headers.get("Location")).toBe(`${origin}/?view=chat`);
    const sent = await f.post("/messages", ghost.cookie, {
      channelId: ids.membera,
      message: "Hello",
    });
    expect(twitchSendResultSchema.parse(await sent.json())).toEqual({
      kind: "sent",
      messageId: "message-1",
    });
    await f.post("/messages", memberb.cookie, { channelId: ids.membera, message: "MemberB here" });
    expect(f.network.sends).toEqual([
      { actor: ids.ghost, channel: ids.membera, token: "Bearer ghost-access" },
      { actor: ids.memberb, channel: ids.membera, token: "Bearer memberb-access" },
    ]);
    expect(
      (await f.post("/messages", membera.cookie, { channelId: ids.ghost, message: "No" })).status,
    ).toBe(403);
    expect(
      (
        await f.post("/messages", ghost.cookie, {
          channelId: ids.membera,
          message: "No",
          sender_id: ids.membera,
        })
      ).status,
    ).toBe(400);
    expect(
      (await f.request("/status?profile=membera", { headers: { Cookie: ghost.cookie } })).status,
    ).toBe(400);
  } finally {
    await f.close();
  }
});

it("rejects login CSRF, expired and replayed callbacks, including concurrent replay", async () => {
  const f = await fixture();
  try {
    expect(
      (await f.post("/connect", "", undefined, { Origin: "https://attacker.example" })).status,
    ).toBe(403);
    const flow = await f.start();
    expect(flow.url.searchParams.get("response_type")).toBe("code");
    expect(flow.url.searchParams.get("force_verify")).toBe("true");
    expect((await f.request(`/callback?state=${flow.state}&code=ghost-code`)).status).toBe(403);
    const callbacks = await Promise.all(
      [1, 2].map(() =>
        f.request(`/callback?state=${flow.state}&code=ghost-code`, {
          headers: { Cookie: flow.cookie },
        }),
      ),
    );
    expect(callbacks.map((response) => response.status).toSorted()).toEqual([303, 403]);
    expect(f.network.exchanges).toBe(1);
    const expired = await f.start();
    f.advance(10 * 60_000 + 1);
    expect(
      (
        await f.request(`/callback?state=${expired.state}&code=ghost-code`, {
          headers: { Cookie: expired.cookie },
        })
      ).status,
    ).toBe(403);
  } finally {
    await f.close();
  }
});

it("keeps a returning browser signed in after a day without another Twitch authorization", async () => {
  const f = await fixture();
  try {
    const ghost = await f.login("ghost");
    f.advance(24 * 60 * 60_000);
    f.network.expired.add("ghost-access");
    const response = await f.request("/status", { headers: { Cookie: ghost.cookie } });
    expect(twitchAuthStatusSchema.parse(await response.json()).kind).toBe("connected");
    const lifetimeSeconds = 30 * 24 * 60 * 60;
    for (const headers of [ghost.response.headers, response.headers]) {
      const cookie = headers
        .getSetCookie()
        .find((value) => value.startsWith("__Secure-rb_twitch_session="));
      expect(cookie).toContain(`Max-Age=${lifetimeSeconds}`);
      expect(cookie).toContain("HttpOnly");
      expect(cookie).toContain("Secure");
      expect(cookie).toContain("SameSite=Lax");
      expect(cookie).toContain("Path=/api/twitch");
    }
    expect(f.network.exchanges).toBe(1);
    expect(f.network.refreshes).toBe(1);
    f.advance(60 * 60_000);
    const next = await f.request("/status", { headers: { Cookie: ghost.cookie } });
    expect(next.headers.get("Set-Cookie")).toContain(`Max-Age=${lifetimeSeconds - 3600}`);
  } finally {
    await f.close();
  }
});

it("renews returning browsers beyond the original month without renewing an inactive browser", async () => {
  const f = await fixture();
  try {
    const active = await f.login("ghost");
    const inactive = await f.login("ghost");
    const day = 24 * 60 * 60_000;
    for (const elapsed of [29 * day, 29 * day]) {
      f.advance(elapsed);
      const response = await f.request("/status", { headers: { Cookie: active.cookie } });
      expect(twitchAuthStatusSchema.parse(await response.json()).kind).toBe("connected");
      expect(response.headers.get("Set-Cookie")).toContain("Max-Age=2592000");
    }
    const inactiveStatus = await f.request("/status", { headers: { Cookie: inactive.cookie } });
    expect(twitchAuthStatusSchema.parse(await inactiveStatus.json()).kind).toBe("signed_out");
    expect(inactiveStatus.headers.getSetCookie()).toEqual([]);
    f.advance(29 * day);
    expect((await f.auth.maintain()).ok).toBe(true);
    f.advance(day);
    const expired = await f.request("/status", { headers: { Cookie: active.cookie } });
    expect(twitchAuthStatusSchema.parse(await expired.json()).kind).toBe("signed_out");
    expect(expired.headers.getSetCookie()).toEqual([]);
    expect(f.network.exchanges).toBe(2);
  } finally {
    await f.close();
  }
});

it("preserves the browser login through a temporary Twitch validation outage", async () => {
  const f = await fixture();
  try {
    const ghost = await f.login("ghost");
    f.advance(24 * 60 * 60_000);
    f.network.validationUnavailable = true;
    const failed = await f.request("/status", { headers: { Cookie: ghost.cookie } });
    expect(failed.status).toBe(500);
    expect(failed.headers.getSetCookie()).toEqual([]);
    f.network.validationUnavailable = false;
    const recovered = await f.request("/status", { headers: { Cookie: ghost.cookie } });
    expect(twitchAuthStatusSchema.parse(await recovered.json()).kind).toBe("connected");
    expect(f.network.exchanges).toBe(1);
  } finally {
    await f.close();
  }
});

for (const action of ["logout", "disconnect"]) {
  it(`${action} wins over browser session renewal awaiting Twitch refresh`, async () => {
    const f = await fixture();
    const gate = Promise.withResolvers<void>();
    try {
      const ghost = await f.login("ghost");
      f.advance(24 * 60 * 60_000);
      f.network.expired.add("ghost-access");
      const started = Promise.withResolvers<void>();
      f.network.beforeRefresh = async () => {
        started.resolve();
        await gate.promise;
      };
      const pending = f.request("/status", { headers: { Cookie: ghost.cookie } });
      await started.promise;
      expect((await f.post(`/${action}`, ghost.cookie)).status).toBe(200);
      gate.resolve();
      const response = await pending;
      expect(response.status).toBe(403);
      expect(response.headers.getSetCookie()).toEqual([]);
      const replay = await f.request("/status", { headers: { Cookie: ghost.cookie } });
      expect(twitchAuthStatusSchema.parse(await replay.json()).kind).toBe("signed_out");
      expect(replay.headers.getSetCookie()).toEqual([]);
    } finally {
      gate.resolve();
      await f.close();
    }
  });
}

it("serializes token refresh, stores the rotated pair, and expires inactive browser sessions", async () => {
  const f = await fixture();
  try {
    const ghost = await f.login("ghost");
    f.network.expired.add("ghost-access");
    f.advance(51 * 60_000);
    const results = await Promise.all(
      [1, 2, 3].map(() => f.request("/status", { headers: { Cookie: ghost.cookie } })),
    );
    expect(results.map((response) => response.status)).toEqual([200, 200, 200]);
    expect(f.network.refreshes).toBe(1);
    await f.post("/messages", ghost.cookie, { channelId: ids.membera, message: "Renewed" });
    expect(f.network.sends[0]?.token).toBe("Bearer ghost-renewed");
    f.advance(30 * 24 * 60 * 60_000);
    const status = twitchAuthStatusSchema.parse(
      await (await f.request("/status", { headers: { Cookie: ghost.cookie } })).json(),
    );
    expect(status.kind).toBe("signed_out");
  } finally {
    await f.close();
  }
});

it("revocation removes all sessions, and disconnect wins over an in-flight refresh", async () => {
  const f = await fixture();
  try {
    const membera = await f.login("membera");
    f.network.revoked.add("membera");
    await f.auth.maintain();
    expect(
      twitchAuthStatusSchema.parse(
        await (await f.request("/status", { headers: { Cookie: membera.cookie } })).json(),
      ).kind,
    ).toBe("signed_out");
    const ghost = await f.login("ghost");
    f.network.expired.add("ghost-access");
    const started = Promise.withResolvers<void>();
    const gate = Promise.withResolvers<void>();
    f.network.beforeRefresh = async () => {
      started.resolve();
      await gate.promise;
    };
    const maintenance = f.auth.maintain();
    await started.promise;
    expect((await f.post("/disconnect", ghost.cookie)).status).toBe(200);
    gate.resolve();
    expect((await maintenance).ok).toBe(false);
    expect(f.db.twitch.accounts()).toEqual({ ok: true, value: [] });
    expect(
      twitchAuthStatusSchema.parse(
        await (await f.request("/status", { headers: { Cookie: ghost.cookie } })).json(),
      ).kind,
    ).toBe("signed_out");
  } finally {
    await f.close();
  }
});

it("preserves dropped-message reasons and never retries an ambiguous send", async () => {
  const f = await fixture();
  try {
    const ghost = await f.login("ghost");
    f.network.dropped = true;
    const dropped = await f.post("/messages", ghost.cookie, {
      channelId: ids.membera,
      message: "Held",
    });
    expect(twitchSendResultSchema.parse(await dropped.json())).toEqual({
      kind: "dropped",
      code: "automod_held",
      message: "Held for review.",
    });
    f.network.interruptSend = true;
    const interrupted = await f.post("/messages", ghost.cookie, {
      channelId: ids.membera,
      message: "Unknown delivery",
    });
    expect(interrupted.status).toBe(500);
    expect(await interrupted.text()).not.toContain("private-network-error");
    expect(f.network.sends).toHaveLength(2);
  } finally {
    await f.close();
  }
});

it("shares bounded readers across views, isolates accounts/channels, and applies deletions and gap markers", async () => {
  const f = await fixture();
  try {
    const ghost = await f.login("ghost");
    const session = await f.auth.session(ghost.cookie.split("=")[1]);
    if (!session.ok || !session.value) throw new Error("No session");
    const identity = session.value.identity;
    f.chat.snapshot(identity, ids.membera);
    // Members start with the install's channel; Ghost adds his own to compare isolated buffers.
    expect(
      f.db.chatWorkspace.watch(ids.ghost, { userId: ids.ghost, login: "ghost", name: "ghost" }).ok,
    ).toBe(true);
    f.chat.snapshot(identity, ids.ghost);
    expect(f.readers).toHaveLength(1);
    const reader = f.readers[0];
    if (!reader) throw new Error("No reader");
    reader.onState(ids.membera, "live");
    const message: TwitchChatIncoming = {
      id: "first",
      channelId: ids.membera,
      userId: ids.memberb,
      name: "MemberB",
      login: "memberb",
      reply: null,
      source: null,
      text: "Hello",
      color: null,
      badges: [],
      parts: [{ kind: "text", text: "Hello" }],
    };
    for (let index = 0; index < 1250; index++)
      reader.onEvent({ kind: "message", message: { ...message, id: `message-${index}` } });
    reader.onEvent({ kind: "message", message: { ...message, id: "message-1249" } });
    const snapshot = f.chat.snapshot(identity, ids.membera);
    if (!snapshot.ok) throw new Error(snapshot.error.message);
    expect(snapshot.value.messages).toHaveLength(1000);
    expect(snapshot.value.messages[0]?.id).toBe("message-250");
    expect(f.chat.snapshot(identity, ids.ghost)).toMatchObject({
      ok: true,
      value: { messages: [] },
    });
    reader.onEvent({ kind: "delete", channelId: ids.membera, messageId: "message-1249" });
    reader.onEvent({ kind: "message", message: { ...message, id: "message-1249" } });
    const deleted = f.chat.snapshot(identity, ids.membera);
    if (!deleted.ok) throw new Error(deleted.error.message);
    expect(deleted.value.messages).toHaveLength(999);
    reader.onState(ids.membera, "gap");
    reader.onState(ids.membera, "live");
    expect(f.chat.snapshot(identity, ids.membera)).toMatchObject({
      ok: true,
      value: { state: "live", gaps: 1 },
    });
    reader.onEvent({
      kind: "clear_user",
      channelId: ids.membera,
      userId: ids.memberb,
      login: "memberb",
      name: "MemberB",
    });
    expect(f.chat.snapshot(identity, ids.membera)).toMatchObject({
      ok: true,
      value: { messages: [] },
    });
    for (let index = 0; index < 200; index++)
      reader.onEvent({
        kind: "message",
        message: {
          ...message,
          id: `large-${index}`,
          text: "x".repeat(4096),
          parts: [{ kind: "text", text: "x".repeat(4096) }],
        },
      });
    const bounded = f.chat.snapshot(identity, ids.membera);
    if (!bounded.ok) throw new Error(bounded.error.message);
    expect(bounded.value.retainedBytes).toBeLessThanOrEqual(1024 * 1024);
    expect(bounded.value.messages.length).toBeLessThan(200);
    reader.onEvent({
      kind: "message",
      message: {
        ...message,
        id: "oversized",
        parts: Array.from({ length: 50 }, () => ({
          kind: "text" as const,
          text: "x".repeat(4096),
        })),
      },
    });
    const dropped = f.chat.snapshot(identity, ids.membera);
    if (!dropped.ok) throw new Error(dropped.error.message);
    expect(dropped.value.messages.some((entry) => entry.id === "oversized")).toBe(false);
    reader.onState(ids.membera, "revoked");
    reader.onEvent({ kind: "message", message: { ...message, id: "after-revocation" } });
    expect(f.chat.snapshot(identity, ids.membera)).toMatchObject({
      ok: true,
      value: { messages: [], state: "revoked" },
    });
    await f.post("/disconnect", ghost.cookie);
    expect(f.closedReaders).toEqual([ids.ghost]);
  } finally {
    await f.close();
  }
});

it("streams authenticated chat snapshots and closes the stream when its browser signs out", async () => {
  const f = await fixture();
  let stream: ReadableStreamDefaultReader<Uint8Array> | null = null;
  try {
    expect((await f.request(`/events?channelId=${ids.membera}`)).status).toBe(403);
    const ghost = await f.login("ghost");
    const response = await f.request(`/events?channelId=${ids.membera}`, {
      headers: { Cookie: ghost.cookie },
    });
    expect(response.headers.get("Content-Type")).toContain("text/event-stream");
    stream = response.body?.getReader() ?? null;
    if (!stream) throw new Error("Missing SSE body");
    let text = "";
    while (!text.includes("event: chat")) {
      const chunk = await stream.read();
      if (chunk.done) break;
      text += new TextDecoder().decode(chunk.value);
    }
    expect(text).toContain(`data: {"userId":"${ids.ghost}"}`);
    const json = /event: chat\ndata: (.+)/.exec(text)?.[1];
    if (!json) throw new Error("Missing SSE snapshot");
    const frame = twitchChatFrameSchema.parse(JSON.parse(json));
    expect(frame.kind === "full" && frame.snapshot.channelId).toBe(ids.membera);
    expect(text).not.toContain("ghost-access");
    await f.post("/logout", ghost.cookie);
    let next = "";
    while (!next.includes("event: unavailable")) {
      const chunk = await stream.read();
      if (chunk.done) break;
      next += new TextDecoder().decode(chunk.value);
    }
    expect(next).toContain("event: unavailable");
    expect((await stream.read()).done).toBe(true);
  } finally {
    await stream?.cancel();
    await f.close();
  }
});

it("shares owner pools with Ghost and MemberB, accepts unknown calls directly, and persists one winner for competing draws", async () => {
  const f = await fixture();
  try {
    const membera = await f.login("membera");
    const ghost = await f.login("ghost");
    const memberb = await f.login("memberb");
    const path = `/calls/${ids.membera}`;
    const read = async (cookie = ghost.cookie) =>
      gameCallSnapshotSchema.parse(
        await (await f.request(path, { headers: { Cookie: cookie } })).json(),
      );
    const pool = await read(memberb.cookie);
    expect(
      (await f.request(`/calls/${ids.ghost}`, { headers: { Cookie: membera.cookie } })).status,
    ).toBe(403);
    expect((await f.request(path)).status).toBe(403);
    expect(
      (
        await f.post(path, memberb.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { kind: "start" },
        })
      ).status,
    ).toBe(200);
    const feed = f.callFeeds.get(ids.membera);
    if (!feed) throw new Error("Owner collector missing");
    const owner = await feed.account(false);
    if (!owner.ok) throw new Error(owner.error.message);
    expect(owner.value.identity.userId).toBe(ids.membera);
    const caller = twitchUserIdSchema.parse("9001");
    const emit = (text: string, viewerId = caller) => {
      f.advance(1);
      feed.onEvent({
        kind: "message",
        channelId: ids.membera,
        sourceChannelId: ids.membera,
        viewerId,
        name: `Viewer ${viewerId}`,
        order: { at: f.timestamp(), id: crypto.randomUUID() },
        text,
      });
    };
    emit("!Wanted");
    await f.collector.flush(ids.membera);
    emit("!mystery");
    emit("!discord");
    await f.collector.flush(ids.membera);
    const review = await read();
    expect(review.games[0]?.game.title).toBe("mystery");
    expect(review.pendingTotal).toBe(0);
    expect(review.calls[0]).toMatchObject({ viewerId: caller, game: { title: "mystery" } });
    expect(
      (
        await f.post(path, memberb.cookie, {
          expected: { roundId: review.roundId, revision: review.revision },
          command: {
            kind: "alias",
            name: "mystery",
            target: { kind: "custom", title: "Mystery" },
          },
        })
      ).status,
    ).toBe(200);
    emit("!mystery", twitchUserIdSchema.parse("9002"));
    emit("!Wanted", twitchUserIdSchema.parse("9003"));
    await f.collector.flush(ids.membera);
    const ready = await read();
    expect(ready.eligibleCount).toBe(2);
    expect(ready.games.find((entry) => entry.game.key === "custom:mystery")?.supporters).toBe(2);
    expect((await read(memberb.cookie)).revision).toBe(ready.revision);
    const operationId = crypto.randomUUID();
    const drawRequest = {
      expected: { roundId: ready.roundId, revision: ready.revision },
      operationId,
    };
    const draw = await f.post(`${path}/draw`, ghost.cookie, drawRequest);
    expect(draw.status).toBe(200);
    const receipt = gameCallReceiptSchema.parse(await draw.json());
    expect(receipt.candidates).toHaveLength(2);
    expect(
      gameCallReceiptSchema.parse(
        await (await f.post(`${path}/draw`, ghost.cookie, drawRequest)).json(),
      ),
    ).toEqual(receipt);
    const afterDraw = await read();
    const competing = await Promise.all(
      [ghost.cookie, memberb.cookie].map((cookie) =>
        f.post(`${path}/draw`, cookie, {
          expected: { roundId: afterDraw.roundId, revision: afterDraw.revision },
          operationId: crypto.randomUUID(),
        }),
      ),
    );
    expect(competing.map((response) => response.status).toSorted()).toEqual([200, 409]);
    const finished = await read();
    expect(finished.draws).toHaveLength(2);
    expect(finished.eligibleCount).toBe(0);
    await f.post("/logout", memberb.cookie);
    emit("!Other", twitchUserIdSchema.parse("9004"));
    await f.collector.flush(ids.membera);
    expect((await read()).games.some((entry) => entry.game.title === "Other")).toBe(true);
  } finally {
    await f.close();
  }
});

it("blocks queued old-generation calls after Stop/Start and reports collector overload instead of silently losing calls", async () => {
  const f = await fixture();
  const gate = Promise.withResolvers<void>();
  const overload = Promise.withResolvers<void>();
  try {
    const membera = await f.login("membera");
    const path = `/calls/${ids.membera}`;
    const read = async () =>
      gameCallSnapshotSchema.parse(
        await (await f.request(path, { headers: { Cookie: membera.cookie } })).json(),
      );
    let pool = await read();
    await f.post(path, membera.cookie, {
      expected: { roundId: pool.roundId, revision: pool.revision },
      command: { kind: "start" },
    });
    const feed = f.callFeeds.get(ids.membera);
    if (!feed) throw new Error("Missing collector");
    const entered = Promise.withResolvers<void>();
    f.network.beforeCatalog = async () => {
      entered.resolve();
      await gate.promise;
    };
    f.advance(1);
    feed.onEvent({
      kind: "message",
      channelId: ids.membera,
      sourceChannelId: ids.membera,
      viewerId: ids.ghost,
      name: "Ghost",
      text: "!Wanted",
      order: { at: f.timestamp(), id: "old-message" },
    });
    await entered.promise;
    pool = await read();
    f.advance(1);
    expect(
      (
        await f.post(path, membera.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { kind: "stop" },
        })
      ).status,
    ).toBe(200);
    pool = await read();
    f.advance(1);
    expect(
      (
        await f.post(path, membera.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { kind: "start" },
        })
      ).status,
    ).toBe(200);
    gate.resolve();
    await f.collector.flush(ids.membera);
    expect((await read()).viewerCount).toBe(0);
    f.network.beforeCatalog = () => overload.promise;
    for (let index = 0; index < 253; index++) {
      f.advance(1);
      feed.onEvent({
        kind: "message",
        channelId: ids.membera,
        sourceChannelId: ids.membera,
        viewerId: twitchUserIdSchema.parse(String(index + 10000)),
        name: `Viewer ${index}`,
        text: "!Wanted",
        order: { at: f.timestamp(), id: `burst-${index}` },
      });
    }
    overload.resolve();
    await f.collector.flush(ids.membera);
    expect((await read()).health).toMatchObject({ kind: "incomplete", reason: "overload" });
  } finally {
    gate.resolve();
    overload.resolve();
    await f.close();
  }
});

it("removes banned callers while paused, rejects shared-channel calls, and never restores a call merely because its viewer is unbanned", async () => {
  const f = await fixture();
  try {
    const membera = await f.login("membera");
    const path = `/calls/${ids.membera}`;
    const read = async () =>
      gameCallSnapshotSchema.parse(
        await (await f.request(path, { headers: { Cookie: membera.cookie } })).json(),
      );
    let pool = await read();
    await f.post(path, membera.cookie, {
      expected: { roundId: pool.roundId, revision: pool.revision },
      command: { kind: "start" },
    });
    const feed = f.callFeeds.get(ids.membera);
    if (!feed) throw new Error("Missing collector");
    f.advance(1);
    feed.onEvent({
      kind: "message",
      channelId: ids.membera,
      sourceChannelId: ids.ghost,
      viewerId: ids.ghost,
      name: "Ghost",
      text: "!Wanted",
      order: { at: f.timestamp(), id: "shared-message" },
    });
    await f.collector.flush(ids.membera);
    expect((await read()).viewerCount).toBe(0);
    f.advance(1);
    feed.onEvent({
      kind: "message",
      channelId: ids.membera,
      sourceChannelId: ids.membera,
      viewerId: ids.ghost,
      name: "Ghost",
      text: "!Wanted",
      order: { at: f.timestamp(), id: "own-message" },
    });
    await f.collector.flush(ids.membera);
    pool = await read();
    await f.post(path, membera.cookie, {
      expected: { roundId: pool.roundId, revision: pool.revision },
      command: { kind: "stop" },
    });
    f.advance(1);
    feed.onEvent({
      kind: "moderation",
      channelId: ids.membera,
      viewerId: ids.ghost,
      name: "Ghost",
      action: "ban",
      order: { at: f.timestamp(), id: "permanent-ban" },
    });
    expect((await read()).eligibleCount).toBe(0);
    f.advance(1);
    feed.onEvent({
      kind: "moderation",
      channelId: ids.membera,
      viewerId: ids.ghost,
      name: "Ghost",
      action: "unban",
      order: { at: f.timestamp(), id: "unban" },
    });
    expect((await read()).eligibleCount).toBe(0);
  } finally {
    await f.close();
  }
});

it("requires the owner's saved grant and resumes enabled collection after restart with existing calls and a gap", async () => {
  const f = await fixture();
  let restarted: ReturnType<typeof createGameCallCollector> | null = null;
  try {
    const ghost = await f.login("ghost");
    const path = `/calls/${ids.membera}`;
    let pool = gameCallSnapshotSchema.parse(
      await (await f.request(path, { headers: { Cookie: ghost.cookie } })).json(),
    );
    expect(
      (
        await f.post(path, ghost.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { kind: "start" },
        })
      ).status,
    ).toBe(403);
    expect(f.callFeeds.size).toBe(0);
    await f.login("membera");
    expect(
      (
        await f.post(path, ghost.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { kind: "start" },
        })
      ).status,
    ).toBe(200);
    const feed = f.callFeeds.get(ids.membera);
    if (!feed) throw new Error("Owner collector missing");
    f.advance(1);
    feed.onEvent({
      kind: "message",
      channelId: ids.membera,
      sourceChannelId: ids.membera,
      viewerId: ids.memberb,
      name: "MemberB",
      text: "!Wanted",
      order: { at: f.timestamp(), id: "before-restart" },
    });
    await f.collector.flush(ids.membera);
    pool = gameCallSnapshotSchema.parse(
      await (await f.request(path, { headers: { Cookie: ghost.cookie } })).json(),
    );
    expect(pool.eligibleCount).toBe(1);
    await f.collector.close();
    f.advance(1000);
    const owners: string[] = [];
    restarted = createGameCallCollector({
      store: f.db.calls,
      matcher: createGameCallMatcher(f.db.ledger.catalog),
      auth: f.auth,
      roster: f.roster,
      now: f.timestamp,
      source: {
        connect(input) {
          owners.push(input.channelId);
          input.onState("live");
          return { close: async () => Promise.resolve() };
        },
      },
    });
    expect((await restarted.resume("restart")).ok).toBe(true);
    expect(owners).toEqual([ids.membera]);
    const saved = f.db.calls.read(ids.membera);
    if (!saved.ok) throw new Error(saved.error.message);
    expect(saved.value.collection.kind).toBe("listening");
    expect(saved.value.viewers[0]?.accepted?.game.title).toBe("Wanted");
    expect(saved.value.health).toMatchObject({ kind: "incomplete", reason: "restart" });
  } finally {
    await restarted?.close();
    await f.close();
  }
});

it("adds only an authenticated retained message as an operator call and never replaces the viewer's existing choice", async () => {
  const f = await fixture();
  try {
    const ghost = await f.login("ghost");
    const session = await f.auth.session(ghost.cookie.split("=")[1]);
    if (!session.ok || !session.value) throw new Error("Missing identity");
    f.chat.snapshot(session.value.identity, ids.membera);
    const reader = f.readers[0];
    if (!reader) throw new Error("Missing reader");
    reader.onState(ids.membera, "live");
    reader.onEvent({
      kind: "message",
      message: {
        id: "normal-chat",
        channelId: ids.membera,
        userId: ids.memberb,
        name: "MemberB",
        login: "memberb",
        text: "Wanted would be fun",
        parts: [],
        badges: [],
        color: null,
        reply: null,
        source: null,
      },
    });
    const path = `/calls/${ids.membera}`;
    const read = async () =>
      gameCallSnapshotSchema.parse(
        await (await f.request(path, { headers: { Cookie: ghost.cookie } })).json(),
      );
    let pool = await read();
    const command = {
      kind: "manual",
      messageId: "normal-chat",
      target: { kind: "catalog", slug: "fixture-wanted" },
    };
    expect(
      (
        await f.post(path, ghost.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { ...command, viewerId: ids.membera },
        })
      ).status,
    ).toBe(400);
    expect(
      (
        await f.post(path, ghost.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command,
        })
      ).status,
    ).toBe(200);
    pool = await read();
    expect(pool.games[0]?.callers[0]).toMatchObject({
      id: ids.memberb,
      origin: { kind: "operator", actorId: ids.ghost },
    });
    expect(
      (
        await f.post(path, ghost.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command,
        })
      ).status,
    ).toBe(409);
    expect(
      (
        await f.post(path, ghost.cookie, {
          expected: { roundId: pool.roundId, revision: pool.revision },
          command: { ...command, messageId: "not-retained" },
        })
      ).status,
    ).toBe(404);
  } finally {
    await f.close();
  }
});
