import { expect, it } from "bun:test";
import { z } from "zod";
import { createTwitchGiveawaySource } from "./twitch-giveaway-source";
import { twitchAccountSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const owner: TwitchAuthorizedAccount = {
  account: twitchAccountSchema.parse({
    userId: "101",
    login: "ghost",
    scopes: ["user:write:chat"],
    expiresAt: 2_000_000_000_000,
    validatedAt: 1_900_000_000_000,
    revision: crypto.randomUUID(),
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  }),
  identity: {
    userId: twitchUserIdSchema.parse("101"),
    actor: LedgerActor.owner,
    login: "ghost",
    scopes: ["user:write:chat"],
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "owner-fixture-token", refreshToken: "fixture-refresh" },
};

it("resolves configured bots to immutable IDs and never retries an ambiguous owner announcement", async () => {
  const requests: Request[] = [];
  const source = createTwitchGiveawaySource(
    async (request) => {
      requests.push(request);
      expect(request.headers.get("Authorization")).toBe("Bearer owner-fixture-token");
      const url = new URL(request.url);
      if (url.pathname === "/helix/users") {
        expect(url.searchParams.getAll("login")).toEqual(["nightbot"]);
        return Response.json({ data: [{ id: "900", login: "nightbot" }] });
      }
      expect(
        z
          .object({ broadcaster_id: z.string(), sender_id: z.string(), message: z.string() })
          .parse(await request.json()),
      ).toEqual({ broadcaster_id: "101", sender_id: "101", message: "Winner selected" });
      throw new Error("fixture private transport detail");
    },
    "fixture-app",
    () => 0,
  );
  expect(await source.bots(owner, ["nightbot"])).toEqual({
    ok: true,
    value: [{ userId: twitchUserIdSchema.parse("900"), login: "nightbot" }],
  });
  const sent = await source.announce(owner, owner.identity.userId, "Winner selected");
  expect(sent.ok).toBe(false);
  expect(JSON.stringify(sent)).toContain("Delivery is unknown");
  expect(JSON.stringify(sent)).not.toContain("private transport detail");
  expect(requests).toHaveLength(2);
  expect((await source.announce(owner, twitchUserIdSchema.parse("202"), "Wrong owner")).ok).toBe(
    false,
  );
  expect(requests).toHaveLength(2);
});

it("honors announcement rate limits and preserves Twitch dropped-message outcomes", async () => {
  let clock = 0;
  let requests = 0;
  const source = createTwitchGiveawaySource(
    async () => {
      requests++;
      return requests === 1
        ? new Response(null, { status: 429, headers: { "Retry-After": "60" } })
        : Response.json({
            data: [{ is_sent: false, drop_reason: { code: "automod_held", message: "Held" } }],
          });
    },
    "fixture-app",
    () => clock,
  );
  expect((await source.announce(owner, owner.identity.userId, "Winner")).ok).toBe(false);
  expect((await source.announce(owner, owner.identity.userId, "Winner")).ok).toBe(false);
  expect(requests).toBe(1);
  clock = 60_001;
  expect(await source.announce(owner, owner.identity.userId, "Winner")).toEqual({
    ok: true,
    value: { kind: "dropped", code: "automod_held", message: "Held" },
  });
});
