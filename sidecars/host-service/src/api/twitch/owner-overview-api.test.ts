import { expect, it } from "bun:test";
import { Hono } from "hono";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  createOwnerOverview,
  twitchOverviewSchema,
} from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createOwnerOverviewApi } from "./owner-overview-api";

const owner: TwitchAuthorizedAccount = {
  account: twitchAccountSchema.parse({
    userId: "101",
    login: "ghost",
    scopes: [],
    expiresAt: 2_000_000_000_000,
    validatedAt: 1_900_000_000_000,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  }),
  identity: {
    userId: twitchUserIdSchema.parse("101"),
    actor: LedgerActor.owner,
    login: "ghost",
    scopes: [],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-token", refreshToken: "unused" },
};

function fixture(actor: LedgerActor, signedIn = true) {
  let now = Date.parse("2026-11-10T12:00:00Z");
  const loads: string[] = [];
  const overview = createOwnerOverview({
    source: {
      load: async (account, channel) => {
        loads.push(`${account.identity.login}:${channel}`);
        return LedgerResult.ok({
          channelId: channel,
          login: "membera",
          name: "MemberA",
          title: "Bonus hunt",
          category: "Slots",
          language: "en",
          broadcast: { kind: "live", viewers: 42, startedAt: "2026-11-10T11:00:00Z" },
        });
      },
    },
    account: async () =>
      signedIn
        ? LedgerResult.ok(owner)
        : LedgerResult.error("access_denied", "Sign in with Twitch first."),
    now: () => now,
  });
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route("/api/overview", createOwnerOverviewApi(overview));
  return {
    app,
    loads,
    advance: (ms: number) => {
      now += ms;
    },
  };
}

it("reads any channel with the owner's own token and caches it for 30 seconds", async () => {
  const f = fixture(LedgerActor.owner);
  const first = twitchOverviewSchema.parse(await (await f.app.request("/api/overview/202")).json());
  expect(first).toMatchObject({ login: "membera", broadcast: { kind: "live", viewers: 42 } });
  await f.app.request("/api/overview/202");
  expect(f.loads).toEqual(["ghost:202"]);
  f.advance(30_001);
  await f.app.request("/api/overview/202");
  expect(f.loads).toEqual(["ghost:202", "ghost:202"]);
});

it("refuses members and reports a missing sign-in", async () => {
  const member = fixture(LedgerActor.member(twitchUserIdSchema.parse("303"), ["calls"]));
  expect((await member.app.request("/api/overview/202")).status).toBe(403);
  expect(member.loads).toEqual([]);
  const signedOut = fixture(LedgerActor.owner, false);
  expect((await signedOut.app.request("/api/overview/202")).status).toBe(403);
});
