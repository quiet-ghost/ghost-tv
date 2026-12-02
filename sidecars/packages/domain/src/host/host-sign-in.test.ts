import { expect, it } from "bun:test";
import { LedgerResult } from "../ledger-result.ts";
import type { TwitchSealedTokens, TwitchTokens } from "../twitch/auth/twitch-auth.ts";
import type { TwitchDevicePoll } from "../twitch/auth/twitch-device-auth.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import type { HostOwnerGrant, HostOwnerRecord, HostOwnerStore } from "./host-owner.ts";
import { createHostSignIn, hostOwnerScopes } from "./host-sign-in.ts";
import type { HostSignInDependencies } from "./host-sign-in.ts";

const owner = { userId: twitchUserIdSchema.parse("1001"), login: "sampleviewer" };
const scopes = ["user:read:chat", "channel:moderate"];
const sealed: TwitchSealedTokens = { nonce: "a".repeat(24), ciphertext: "b".repeat(64) };

function memoryStore(initial: HostOwnerGrant | null = null) {
  let row: HostOwnerRecord | null = initial ? { kind: "signed-in", grant: initial } : null;
  const revision = () =>
    row?.kind === "signed-in"
      ? row.grant.revision
      : row?.kind === "signed-out"
        ? row.revision
        : null;
  const store: HostOwnerStore = {
    read: () => LedgerResult.ok(row?.kind === "signed-in" ? row.grant : null),
    record: () => LedgerResult.ok(row),
    claim(next) {
      if (row) return LedgerResult.error("owner_conflict", "owned");
      row = { kind: "signed-in", grant: next };
      return LedgerResult.ok(undefined);
    },
    replace(expected, next) {
      if (revision() !== expected) return LedgerResult.error("owner_conflict", "stale");
      row = { kind: "signed-in", grant: next };
      return LedgerResult.ok(undefined);
    },
    signOut(expected, next) {
      if (row?.kind !== "signed-in" || row.grant.revision !== expected)
        return LedgerResult.error("owner_conflict", "stale");
      row = {
        kind: "signed-out",
        owner: { userId: row.grant.userId, login: row.grant.login },
        revision: next,
      };
      return LedgerResult.ok(undefined);
    },
  };
  return { store, current: () => (row?.kind === "signed-in" ? row.grant : null), row: () => row };
}

function harness(options: {
  polls: TwitchDevicePoll[];
  /** What Twitch answers a revocation with. */
  revoke?: LedgerResult<void>;
  /** The live access token; a failure falls back to the saved one. */
  accessToken?: LedgerResult<string>;
  identity?: { userId: string; login: string };
  store?: HostOwnerStore;
  /** Whether saved tokens open (false: sealed under another Twitch app or keyring key). */
  opens?: boolean;
}) {
  let now = Date.parse("2026-11-10T12:00:00Z");
  let polls = 0;
  const revoked: string[] = [];
  const memory = memoryStore();
  const store = options.store ?? memory.store;
  const dependencies: HostSignInDependencies = {
    scopes,
    now: () => new Date(now),
    source: {
      start: async () =>
        LedgerResult.ok({
          deviceCode: "device-secret",
          userCode: "ABCDEFGH",
          verificationUri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH",
          expiresInSeconds: 1800,
          intervalSeconds: 5,
        }),
      poll: async () => {
        const next = options.polls[polls++];
        return next ? LedgerResult.ok(next) : LedgerResult.error("request_failed", "no more polls");
      },
      refresh: async () => LedgerResult.error("request_failed", "unused"),
    },
    validate: async (accessToken: string) =>
      accessToken === "access1"
        ? LedgerResult.ok({
            userId: twitchUserIdSchema.parse(options.identity?.userId ?? owner.userId),
            login: options.identity?.login ?? owner.login,
            scopes,
            expiresInSeconds: 14_000,
          })
        : LedgerResult.error("access_denied", "bad token"),
    vault: {
      seal: async (_userId, _tokens: TwitchTokens) => LedgerResult.ok(sealed),
      revision: () => `rev-${polls}`,
      open: async () =>
        options.opens === false
          ? LedgerResult.error("storage_unavailable", "cannot open")
          : LedgerResult.ok({ accessToken: "access1", refreshToken: "refresh1" }),
    },
    store,
    accessToken: async () => options.accessToken ?? LedgerResult.ok("live-access"),
    revoke: async (token) => {
      revoked.push(token);
      return options.revoke ?? LedgerResult.ok(undefined);
    },
  };
  return {
    dependencies,
    revoked,
    signIn: createHostSignIn(dependencies),
    advance: (seconds: number) => {
      now += seconds * 1000;
    },
    pollCount: () => polls,
    current: memory.current,
  };
}

const authorized: TwitchDevicePoll = {
  kind: "authorized",
  tokens: { accessToken: "access1", refreshToken: "refresh1" },
};

it("starts by showing the code and prefilled link, never the device code", async () => {
  const { signIn } = harness({ polls: [] });
  const started = await signIn.start();
  expect(started).toEqual({
    ok: true,
    value: {
      kind: "waiting",
      userCode: "ABCDEFGH",
      verificationUri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH",
      expiresAt: "2026-11-10T12:30:00.000Z",
    },
  });
  expect(JSON.stringify(started)).not.toContain("device-secret");
});

it("polls Twitch only after the interval and records the first account as owner", async () => {
  const h = harness({ polls: [{ kind: "pending" }, authorized] });
  await h.signIn.start();
  expect((await h.signIn.status()).ok && h.pollCount()).toBe(0);
  h.advance(5);
  expect(await h.signIn.status()).toMatchObject({ ok: true, value: { kind: "waiting" } });
  expect(h.pollCount()).toBe(1);
  h.advance(5);
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
  expect(h.current()).toEqual({ ...owner, scopes, sealed, revision: "rev-2" });
});

it("backs off when Twitch asks it to slow down", async () => {
  const h = harness({ polls: [{ kind: "slow_down", intervalSeconds: 10 }, authorized] });
  await h.signIn.start();
  h.advance(5);
  await h.signIn.status();
  h.advance(5);
  await h.signIn.status();
  expect(h.pollCount()).toBe(1);
  h.advance(5);
  await h.signIn.status();
  expect(h.pollCount()).toBe(2);
});

it("polls once for concurrent status checks, because a device code can be exchanged only once", async () => {
  const h = harness({ polls: [authorized] });
  await h.signIn.start();
  h.advance(5);
  const [first, second] = await Promise.all([h.signIn.status(), h.signIn.status()]);
  expect(h.pollCount()).toBe(1);
  expect(first).toEqual(second);
});

it("reports denial and expiry, and lets the user start again", async () => {
  const denied = harness({ polls: [{ kind: "denied" }] });
  await denied.signIn.start();
  denied.advance(5);
  expect(await denied.signIn.status()).toMatchObject({
    ok: true,
    value: { kind: "failed", reason: "denied" },
  });
  expect((await denied.signIn.start()).ok).toBe(true);

  const expired = harness({ polls: [] });
  await expired.signIn.start();
  expired.advance(1801);
  expect(await expired.signIn.status()).toMatchObject({
    ok: true,
    value: { kind: "failed", reason: "expired" },
  });
  expect(expired.pollCount()).toBe(0);
});

it("refuses a different Twitch account once the install has an owner, without saving its tokens", async () => {
  const existing = { ...owner, scopes, sealed, revision: "rev-old" };
  const memory = memoryStore(existing);
  const h = harness({
    polls: [authorized],
    identity: { userId: "2002", login: "someone_else" },
    store: memory.store,
  });
  await h.signIn.start();
  h.advance(5);
  expect(await h.signIn.status()).toMatchObject({
    ok: true,
    value: { kind: "failed", reason: "different-account" },
  });
  expect(memory.current()).toEqual(existing);
});

it("lets the owner sign in again and replaces their tokens", async () => {
  const memory = memoryStore({ ...owner, scopes, sealed, revision: "rev-old" });
  const h = harness({ polls: [authorized], store: memory.store });
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
  await h.signIn.start();
  h.advance(5);
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
  expect(memory.current()?.revision).toBe("rev-1");
  expect(memory.current()?.scopes).toEqual(scopes);
});

it("reports signed-out before any sign-in", async () => {
  const h = harness({ polls: [] });
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-out", owner: null } });
});

it("asks the owner to sign in again when their saved tokens no longer open, then accepts them", async () => {
  // Sealed under another Twitch app's client ID (or a lost keyring key): ownership stays, the tokens do not.
  const memory = memoryStore({ ...owner, scopes, sealed, revision: "rev-old" });
  let opens = false;
  const h = harness({
    polls: [authorized],
    store: memory.store,
    get opens() {
      return opens;
    },
  });
  const status = await h.signIn.status();
  expect(status).toMatchObject({ ok: true, value: { kind: "reconnect", owner } });
  expect(JSON.stringify(status)).toContain("@sampleviewer");
  await h.signIn.start();
  h.advance(5);
  opens = true;
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
  expect(memory.current()?.revision).toBe("rev-1");
});

it("reports a failed re-sign-in once, then the owner whose saved sign-in still works", async () => {
  const memory = memoryStore({ ...owner, scopes, sealed, revision: "rev-old" });
  const h = harness({ polls: [{ kind: "denied" }], store: memory.store });
  await h.signIn.start();
  h.advance(5);
  expect(await h.signIn.status()).toMatchObject({ ok: true, value: { kind: "failed" } });
  // A later status (or a restarted app) must not mistake the install for signed out.
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
});

it("keeps a first sign-in's failure visible until the owner starts again", async () => {
  const h = harness({ polls: [{ kind: "denied" }] });
  await h.signIn.start();
  h.advance(5);
  await h.signIn.status();
  expect(await h.signIn.status()).toMatchObject({ ok: true, value: { kind: "failed" } });
});

it("asks the owner to sign in again when their grant lacks permissions this version requests", async () => {
  // A grant from before the stream manager: it still opens, but polls, raids and the rest would each fail.
  const memory = memoryStore({ ...owner, scopes: ["user:read:chat"], sealed, revision: "rev-old" });
  const h = harness({ polls: [authorized], store: memory.store });
  const status = await h.signIn.status();
  expect(status).toMatchObject({ ok: true, value: { kind: "reconnect", owner } });
  expect(JSON.stringify(status)).toContain("chat and moderation tools");
  expect(JSON.stringify(status)).toContain("Sign in again as @sampleviewer");
  await h.signIn.start();
  h.advance(5);
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
  expect(memory.current()?.scopes).toEqual(scopes);
});

it("names the stream-manager features a saved grant lacks", async () => {
  const signIn = createHostSignIn({
    ...harness({ polls: [] }).dependencies,
    scopes: hostOwnerScopes,
    store: memoryStore({
      ...owner,
      scopes: hostOwnerScopes.filter(
        (scope) => scope !== "channel:manage:polls" && scope !== "channel:manage:raids",
      ),
      sealed,
      revision: "rev-old",
    }).store,
  });
  const status = await signIn.status();
  expect(status).toMatchObject({ ok: true, value: { kind: "reconnect", owner } });
  const message = status.ok && status.value.kind === "reconnect" ? status.value.message : "";
  // Both missing features are named; their order follows the scope lists, not this test.
  expect(message).toMatch(/for (polls and raids|raids and polls)\./);
});

it("requests the stream manager's permissions with the chat and moderation ones", () => {
  for (const scope of [
    "channel:manage:broadcast",
    "channel:manage:polls",
    "channel:manage:predictions",
    "channel:edit:commercial",
    "channel:read:ads",
    "channel:manage:ads",
    "channel:manage:raids",
    "moderator:manage:shoutouts",
    "clips:edit",
    "channel:read:subscriptions",
    "moderator:read:followers",
    "user:read:chat",
    "moderator:manage:banned_users",
    "user:manage:whispers",
  ])
    expect(hostOwnerScopes).toContain(scope);
  expect(new Set(hostOwnerScopes).size).toBe(hostOwnerScopes.length);
});

it("signs out: forgets the tokens, stops the owner's work first, then revokes the live token", async () => {
  const memory = memoryStore({ ...owner, scopes, sealed, revision: "rev-old" });
  const h = harness({ polls: [authorized], store: memory.store });
  const order: string[] = [];
  h.signIn.onSignedOut(async (who) => {
    order.push(`stopped ${who.login}`);
    // Nothing may still reach the token while work stops.
    expect(memory.current()).toBeNull();
    expect(h.revoked).toEqual([]);
  });
  const result = await h.signIn.signOut();
  order.push("revoked");
  expect(result).toEqual({
    ok: true,
    value: { status: { kind: "signed-out", owner }, twitch: { kind: "revoked" } },
  });
  expect(order).toEqual(["stopped sampleviewer", "revoked"]);
  expect(h.revoked).toEqual(["live-access"]);
  expect(memory.row()).toEqual({ kind: "signed-out", owner, revision: "rev-0" });
  expect(await h.signIn.status()).toEqual({ ok: true, value: { kind: "signed-out", owner } });
  // Already signed out: nothing to revoke, nothing changes.
  expect(await h.signIn.signOut()).toEqual({
    ok: true,
    value: { status: { kind: "signed-out", owner }, twitch: { kind: "not-needed" } },
  });
  expect(h.revoked).toEqual(["live-access"]);
});

it("still signs out when Twitch does not confirm the revocation, and says so", async () => {
  const memory = memoryStore({ ...owner, scopes, sealed, revision: "rev-old" });
  const h = harness({
    polls: [],
    store: memory.store,
    // Twitch unreachable: the live token cannot be read, so the saved one is revoked.
    accessToken: LedgerResult.error("request_failed", "offline"),
    revoke: LedgerResult.error("request_failed", "Twitch did not confirm revoking the token."),
  });
  const result = await h.signIn.signOut();
  expect(result).toEqual({
    ok: true,
    value: {
      status: { kind: "signed-out", owner },
      twitch: { kind: "failed", message: "Twitch did not confirm revoking the token." },
    },
  });
  expect(h.revoked).toEqual(["access1"]);
  expect(memory.current()).toBeNull();
});

it("after signing out, only the owner's account can sign in again, and work resumes", async () => {
  const memory = memoryStore({ ...owner, scopes, sealed, revision: "rev-old" });
  await harness({ polls: [], store: memory.store }).signIn.signOut();
  const other = harness({
    polls: [authorized],
    identity: { userId: "2002", login: "someone_else" },
    store: memory.store,
  });
  await other.signIn.start();
  other.advance(5);
  const refused = await other.signIn.status();
  expect(refused).toMatchObject({
    ok: true,
    value: { kind: "failed", reason: "different-account" },
  });
  expect(JSON.stringify(refused)).toContain("@sampleviewer");
  expect(memory.current()).toBeNull();

  const again = harness({ polls: [authorized], store: memory.store });
  let resumed = 0;
  again.signIn.onSignedIn(async () => {
    resumed += 1;
  });
  await again.signIn.start();
  again.advance(5);
  expect(await again.signIn.status()).toEqual({ ok: true, value: { kind: "signed-in", owner } });
  expect(memory.current()?.revision).toBe("rev-1");
  expect(resumed).toBe(1);
});

it("cannot sign out an install nobody signed in on", async () => {
  const h = harness({ polls: [] });
  expect(await h.signIn.signOut()).toMatchObject({ ok: false, error: { code: "not_found" } });
  expect(h.revoked).toEqual([]);
});
