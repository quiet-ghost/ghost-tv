import { expect, it } from "bun:test";
import { LedgerActor } from "../ledger-profile.ts";
import { LedgerResult } from "../ledger-result.ts";
import type { TwitchAuthorizedAccount } from "../twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "../twitch/auth/twitch-identity.ts";
import { createHostChannelRoles } from "./host-channel-roles.ts";

const ownerId = twitchUserIdSchema.parse("1001");
const modId = twitchUserIdSchema.parse("2002");
const viewerId = twitchUserIdSchema.parse("3003");
const owner: TwitchAuthorizedAccount = {
  identity: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: ["moderator:read:moderators"],
    expiresInSeconds: 3600,
    actor: LedgerActor.owner,
  },
  tokens: { accessToken: "owner-access", refreshToken: "owner-refresh" },
  account: {
    userId: ownerId,
    login: "sampleviewer",
    scopes: ["moderator:read:moderators"],
    expiresAt: 0,
    validatedAt: 0,
    revision: crypto.randomUUID(),
    tokens: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  },
};

function fixture() {
  let clock = 0;
  const lookups: TwitchUserId[] = [];
  let available = true;
  const roles = createHostChannelRoles({
    owner: {
      account: async () =>
        available
          ? LedgerResult.ok(owner)
          : LedgerResult.error("access_denied", "Owner signed out."),
    },
    moderatorOf: async (broadcaster, userId) => {
      expect(broadcaster.identity.userId).toBe(ownerId);
      lookups.push(userId);
      return LedgerResult.ok(userId === modId);
    },
    now: () => clock,
  });
  return {
    roles,
    lookups,
    advance: (ms: number) => {
      clock += ms;
    },
    signOut: () => {
      available = false;
    },
  };
}

it("treats the owner as broadcaster and asks Twitch about members with the owner's token", async () => {
  const f = fixture();
  expect(await f.roles.role(LedgerActor.owner, 0)).toEqual({ ok: true, value: "broadcaster" });
  expect(await f.roles.role(LedgerActor.member(modId, ["giveaways"]), 0)).toEqual({
    ok: true,
    value: "moderator",
  });
  expect(await f.roles.role(LedgerActor.member(viewerId, ["giveaways"]), 0)).toEqual({
    ok: true,
    value: "viewer",
  });
  expect(f.lookups).toEqual([modId, viewerId]);
});

it("reuses a role only within the caller's freshness window", async () => {
  const f = fixture();
  const member = LedgerActor.member(modId, ["giveaways"]);
  await f.roles.role(member, 60_000);
  f.advance(59_000);
  await f.roles.role(member, 60_000);
  expect(f.lookups).toHaveLength(1);
  // Commands always ask Twitch.
  await f.roles.role(member, 0);
  f.advance(61_000);
  await f.roles.role(member, 60_000);
  expect(f.lookups).toHaveLength(3);
});

it("fails closed when the owner's token is unavailable", async () => {
  const f = fixture();
  f.signOut();
  expect(await f.roles.role(LedgerActor.member(modId, ["giveaways"]), 0)).toMatchObject({
    ok: false,
    error: { code: "access_denied" },
  });
  expect(f.lookups).toEqual([]);
});
