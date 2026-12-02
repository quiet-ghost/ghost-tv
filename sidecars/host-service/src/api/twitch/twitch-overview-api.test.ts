import { expect, it } from "bun:test";
import { Hono } from "hono";
import { z } from "zod";
import { createLocalLedger } from "../../storage/local-ledger";
import { createTwitchTokenVault } from "../../adapters/twitch/auth/twitch-token-vault";
import { createTwitchOverviewSource } from "../../adapters/twitch/overview/twitch-overview";
import { createTwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import { createTwitchChatAccess } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import {
  createTwitchOverviewService,
  twitchOverviewSchema,
} from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor as Actor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult, ledgerFailureSchema } from "@ghost-stream/domain/ledger-result.ts";
import { createTwitchAuthApi } from "./twitch-auth-api";

type OverviewNetwork = {
  requests: Request[];
  mode: "live" | "offline" | "wrong_channel" | "invalid" | "unavailable" | "oversized" | "limited";
};

async function fixture(person: "ghost" | "membera" = "ghost") {
  const database = createLocalLedger(":memory:");
  const ids = {
    ghost: twitchUserIdSchema.parse("101"),
    membera: twitchUserIdSchema.parse("202"),
  };
  // MemberA streams on this install; Ghost is a paired member who runs calls for MemberA.
  const roster = HostRoster.fixed({ userId: ids.membera, login: "membera" }, [
    { userId: ids.ghost, grants: ["calls"] },
  ]);
  const vault = await createTwitchTokenVault("cd".repeat(32), "overview-fixture");
  if (!vault.ok) throw new Error(vault.error.message);
  let now = Date.parse("2026-09-28T15:00:00Z");
  const network: OverviewNetwork = { requests: [], mode: "live" };
  const auth = createTwitchAuthService({
    chatAccess: createTwitchChatAccess(database.chatWorkspace, roster),
    store: database.twitch,
    vault: vault.value,
    roster,
    connectionOrigin: "https://overview.example.test",
    now: () => now,
    source: {
      authorizeUrl: (state) => `https://id.twitch.tv/oauth2/authorize?state=${state}`,
      exchange: async () =>
        LedgerResult.ok({ accessToken: `${person}-access`, refreshToken: `${person}-refresh` }),
      refresh: async () =>
        LedgerResult.ok({ accessToken: `${person}-access`, refreshToken: `${person}-refresh` }),
      validate: async () =>
        LedgerResult.ok({
          userId: ids[person],
          login: person,
          scopes: ["user:read:chat", "user:write:chat"],
          expiresInSeconds: 3600,
        }),
      revoke: async () => LedgerResult.ok(undefined),
      send: async () => LedgerResult.ok({ kind: "sent", messageId: "unused" }),
    },
  });
  const started = await auth.begin();
  if (!started.ok) throw new Error(started.error.message);
  const state = new URL(started.value.authorizationUrl).searchParams.get("state");
  if (!state) throw new Error("Missing fixture state");
  const session = await auth.complete(state, started.value.cookie, "fixture-code");
  if (!session.ok) throw new Error(session.error.message);
  const overview = createTwitchOverviewService(
    createTwitchOverviewSource(
      async (request) => {
        network.requests.push(request);
        if (network.mode === "limited")
          return new Response(null, {
            status: 429,
            headers: { "Ratelimit-Reset": String((now + 90_000) / 1000) },
          });
        if (network.mode === "unavailable")
          return new Response("private upstream error", { status: 503 });
        if (network.mode === "oversized") return new Response("x".repeat(65 * 1024));
        if (network.mode === "invalid") return Response.json({ data: "not an array" });
        const url = new URL(request.url);
        const channel = url.searchParams.get("broadcaster_id") ?? url.searchParams.get("user_id");
        if (url.pathname === "/helix/channels")
          return Response.json({
            data: [
              {
                broadcaster_id: channel,
                broadcaster_login: channel === "101" ? "ghost" : "membera",
                broadcaster_name: channel === "101" ? "Ghost" : "MemberA",
                title: "Fixture stream title",
                game_name: "Just Chatting",
                broadcaster_language: "en",
              },
            ],
          });
        return Response.json({
          data:
            network.mode === "offline"
              ? []
              : [
                  {
                    user_id: network.mode === "wrong_channel" ? "999" : channel,
                    type: "live",
                    viewer_count: 42,
                    started_at: "2026-09-28T14:00:00Z",
                  },
                ],
        });
      },
      "overview-fixture",
      () => now,
    ),
    roster,
    () => now,
  );
  const app = new Hono<{ Variables: { actor: Actor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route("/api/twitch", createTwitchAuthApi({ auth, overview }));
  return {
    database,
    network,
    logout: () => auth.logout(session.value),
    advance() {
      now += 31_000;
    },
    request(path = "/overview/202", cookie = true) {
      return app.request(`https://overview.example.test/api/twitch${path}`, {
        headers: cookie ? { Cookie: `__Secure-rb_twitch_session=${session.value}` } : {},
      });
    },
  };
}

it("returns real channel metadata and sampled live state using the requesting account, with coalesced polling", async () => {
  const f = await fixture();
  try {
    const responses = await Promise.all([f.request("/overview/202"), f.request("/overview/202")]);
    for (const response of responses) {
      expect(response.status).toBe(200);
      expect(response.headers.get("Cache-Control")).toBe("no-store");
      const data = twitchOverviewSchema.parse(await response.json());
      expect(data.channelId).toBe(twitchUserIdSchema.parse("202"));
      expect(data.broadcast).toEqual({
        kind: "live",
        viewers: 42,
        startedAt: "2026-09-28T14:00:00Z",
      });
      expect(data.title).toBe("Fixture stream title");
      expect(data.category).toBe("Just Chatting");
    }
    expect(f.network.requests).toHaveLength(2);
    for (const request of f.network.requests)
      expect(request.headers.get("Authorization")).toBe("Bearer ghost-access");
    await f.request("/overview/202");
    expect(f.network.requests).toHaveLength(2);
    f.advance();
    f.network.mode = "offline";
    const offline = twitchOverviewSchema.parse(await (await f.request("/overview/202")).json());
    expect(offline.broadcast).toEqual({ kind: "offline" });
    expect(f.network.requests).toHaveLength(4);
  } finally {
    f.database.close();
  }
});

it("honors Twitch rate-reset headers and resumes reads after the cooldown", async () => {
  const f = await fixture();
  try {
    f.network.mode = "limited";
    expect((await f.request()).status).toBe(429);
    expect(f.network.requests).toHaveLength(2);
    f.advance();
    expect((await f.request("/overview/202")).status).toBe(429);
    expect(f.network.requests).toHaveLength(2);
    f.advance();
    f.advance();
    f.network.mode = "live";
    expect((await f.request()).status).toBe(200);
    expect(f.network.requests).toHaveLength(4);
  } finally {
    f.database.close();
  }
});

it("requires a Twitch session and configured-channel authority before contacting Helix", async () => {
  const f = await fixture("membera");
  try {
    expect((await f.request("/overview/202", false)).status).toBe(403);
    expect((await f.request("/overview/101")).status).toBe(403);
    expect((await f.request("/overview/999")).status).toBe(403);
    expect((await f.request("/overview/invalid")).status).toBe(400);
    expect((await f.request("/overview/202?profile=ghost")).status).toBe(400);
    expect(f.network.requests).toHaveLength(0);
    expect((await f.request("/overview/202")).status).toBe(200);
    expect(f.network.requests[0]?.headers.get("Authorization")).toBe("Bearer membera-access");
    expect((await f.logout()).ok).toBe(true);
    expect((await f.request("/overview/202")).status).toBe(403);
    expect(f.network.requests).toHaveLength(2);
  } finally {
    f.database.close();
  }
});

it.each(["wrong_channel", "invalid", "unavailable", "oversized"] as const)(
  "keeps %s Twitch data unavailable instead of reporting offline",
  async (mode) => {
    const f = await fixture();
    try {
      f.network.mode = mode;
      const response = await f.request();
      expect(response.status).toBe(500);
      const { error: failure } = z
        .object({ error: ledgerFailureSchema })
        .parse(await response.json());
      expect(failure.code).toBe("request_failed");
      expect(failure.message).toContain("live status is unknown");
      expect(failure.message).not.toContain("private upstream error");
    } finally {
      f.database.close();
    }
  },
);
