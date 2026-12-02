import { expect, it } from "bun:test";
import { createHostOwnerToken } from "@ghost-stream/domain/host/host-owner-token.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchTokens } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createTwitchTokenVault } from "../../adapters/twitch/auth/twitch-token-vault";
import { createLocalLedger } from "../local-ledger";

const ownerId = twitchUserIdSchema.parse("1001");

async function fixture(signedIn = true) {
  const database = createLocalLedger(":memory:");
  const vault = await createTwitchTokenVault("cd".repeat(32), "public-client");
  if (!vault.ok) throw new Error(vault.error.message);
  if (signedIn) {
    const sealed = await vault.value.seal(ownerId, {
      accessToken: "access-1",
      refreshToken: "refresh-1",
    });
    if (!sealed.ok) throw new Error(sealed.error.message);
    database.hostOwner.claim({
      userId: ownerId,
      login: "sampleviewer",
      revision: vault.value.revision(),
      scopes: ["moderator:read:moderators"],
      sealed: sealed.value,
    });
  }
  // Access tokens live for `lifetimes[token]` seconds; unknown tokens are rejected as revoked.
  const lifetimes = new Map<string, number>([["access-1", 3600]]);
  let outage = false;
  const validations: string[] = [];
  const refreshes: string[] = [];
  let refreshResult: (refreshToken: string) => LedgerResult<TwitchTokens> = (refreshToken) => {
    const generation = Number(refreshToken.split("-")[1]) + 1;
    lifetimes.set(`access-${generation}`, 14_400);
    return LedgerResult.ok({
      accessToken: `access-${generation}`,
      refreshToken: `refresh-${generation}`,
    });
  };
  const token = createHostOwnerToken({
    store: database.hostOwner,
    vault: vault.value,
    now: () => Date.parse("2026-11-10T12:00:00Z"),
    validate: async (accessToken) => {
      validations.push(accessToken);
      if (outage) return LedgerResult.error("request_failed", "Twitch validation is unavailable.");
      const lifetime = lifetimes.get(accessToken);
      return lifetime === undefined
        ? LedgerResult.error("access_denied", "Expired or revoked.")
        : LedgerResult.ok({
            userId: ownerId,
            login: "sampleviewer",
            scopes: ["moderator:read:moderators"],
            expiresInSeconds: lifetime,
          });
    },
    source: {
      refresh: async (refreshToken) => {
        refreshes.push(refreshToken);
        await Promise.resolve();
        return refreshResult(refreshToken);
      },
    },
  });
  const stored = async () => {
    const grant = database.hostOwner.read();
    if (!grant.ok || !grant.value) throw new Error("No owner grant");
    const opened = await vault.value.open(ownerId, grant.value.sealed);
    if (!opened.ok) throw new Error(opened.error.message);
    return { revision: grant.value.revision, tokens: opened.value };
  };
  return {
    database,
    token,
    lifetimes,
    validations,
    refreshes,
    stored,
    outage: (value: boolean) => {
      outage = value;
    },
    rejectRefresh: () => {
      refreshResult = () => LedgerResult.error("access_denied", "Sign in again.");
    },
  };
}

it("validates the saved token once and serves it from cache while it is fresh", async () => {
  const f = await fixture();
  try {
    const first = await f.token.account();
    if (!first.ok) throw new Error(first.error.message);
    expect(first.value.tokens.accessToken).toBe("access-1");
    expect(first.value.identity.actor).toEqual({ role: "owner" });
    expect((await f.token.account()).ok).toBe(true);
    expect(f.validations).toEqual(["access-1"]);
    expect(f.refreshes).toEqual([]);
  } finally {
    f.database.close();
  }
});

it("refreshes an expired token once for concurrent callers and saves the new pair before using it", async () => {
  const f = await fixture();
  try {
    f.lifetimes.delete("access-1");
    const before = await f.stored();
    const results = await Promise.all([f.token.account(), f.token.account(), f.token.account()]);
    expect(f.refreshes).toEqual(["refresh-1"]);
    for (const result of results)
      expect(result.ok && result.value.tokens.accessToken).toBe("access-2");
    const after = await f.stored();
    expect(after.tokens).toEqual({ accessToken: "access-2", refreshToken: "refresh-2" });
    expect(after.revision).not.toBe(before.revision);
    expect(results[0]?.ok && results[0].value.account.revision).toBe(after.revision);
  } finally {
    f.database.close();
  }
});

it("refreshes tokens about to expire, and on force", async () => {
  const f = await fixture();
  try {
    f.lifetimes.set("access-1", 60);
    expect((await f.token.account()).ok).toBe(true);
    expect(f.refreshes).toEqual(["refresh-1"]);
    expect((await f.token.account(true)).ok).toBe(true);
    expect(f.refreshes).toEqual(["refresh-1", "refresh-2"]);
  } finally {
    f.database.close();
  }
});

it("does not spend the refresh token during a validation outage, and keeps the grant when Twitch rejects it", async () => {
  const f = await fixture();
  try {
    f.outage(true);
    expect(await f.token.account()).toMatchObject({ ok: false, error: { code: "request_failed" } });
    expect(f.refreshes).toEqual([]);

    f.outage(false);
    f.lifetimes.delete("access-1");
    f.rejectRefresh();
    const before = await f.stored();
    expect(await f.token.account()).toMatchObject({ ok: false, error: { code: "access_denied" } });
    expect((await f.stored()).revision).toBe(before.revision);
  } finally {
    f.database.close();
  }
});

it("reports a missing owner without contacting Twitch", async () => {
  const f = await fixture(false);
  try {
    expect(await f.token.account()).toMatchObject({ ok: false, error: { code: "access_denied" } });
    expect(f.token.ownerId()).toEqual({ ok: true, value: null });
    expect(f.validations).toEqual([]);
  } finally {
    f.database.close();
  }
});
