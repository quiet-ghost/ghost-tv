import { expect, it } from "bun:test";
import { createHostPairing, hostPairingLimits } from "@ghost-stream/domain/host/host-pairing.ts";
import type { HostIdentityProof } from "@ghost-stream/domain/host/host-pairing.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../local-ledger";

const ownerId = twitchUserIdSchema.parse("1001");
const crewId = twitchUserIdSchema.parse("2002");

function fixture() {
  const database = createLocalLedger(":memory:");
  database.hostOwner.claim({
    userId: ownerId,
    login: "sampleviewer",
    revision: "rev-1",
    scopes: [],
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  let clock = Date.parse("2026-11-10T12:00:00Z");
  // Each proof token names the Twitch user it belongs to.
  const users = new Map([
    ["owner-token", { userId: ownerId, login: "sampleviewer" }],
    ["crew-token", { userId: crewId, login: "crew" }],
    ["crew-laptop-token", { userId: crewId, login: "crew" }],
  ]);
  const validated: string[] = [];
  const revoked: string[] = [];
  const proof: HostIdentityProof = {
    async validate(token) {
      validated.push(token);
      const user = users.get(token);
      return user
        ? LedgerResult.ok({ ...user, scopes: [], expiresInSeconds: 3600 })
        : LedgerResult.error("access_denied", "Twitch did not verify this token.");
    },
    async revoke(token) {
      revoked.push(token);
      return LedgerResult.ok(undefined);
    },
  };
  const pairing = createHostPairing({
    store: database.hostPairing,
    members: database.hostMembers,
    owner: database.hostOwner,
    proof,
    now: () => new Date(clock),
  });
  return {
    database,
    pairing,
    validated,
    revoked,
    advance: (ms: number) => {
      clock += ms;
    },
  };
}

async function invite(f: ReturnType<typeof fixture>, grants = ToolGrants.normalize(["calls"])) {
  const created = await f.pairing.createInvite(LedgerActor.owner, grants);
  if (!created.ok) throw new Error(created.error.message);
  return created.value;
}

it("pairs the token's verified user once, opens a session and revokes the proof token", async () => {
  const f = fixture();
  try {
    const created = await invite(f, ToolGrants.normalize(["calls", "imports"]));
    expect(created.code).toMatch(/^[a-f0-9]{32}$/);
    expect(f.pairing.invites()).toMatchObject({ ok: true, value: [{ id: created.id }] });

    const paired = await f.pairing.redeem(created.code, "crew-token");
    if (!paired.ok) throw new Error(paired.error.message);
    expect(paired.value.member).toMatchObject({
      userId: crewId,
      login: "crew",
      grants: ["calls", "history.read", "imports"],
    });
    expect(paired.value.host).toEqual({ userId: ownerId, login: "sampleviewer" });
    expect(f.revoked).toEqual(["crew-token"]);
    expect(await f.pairing.resolve(paired.value.session)).toEqual({
      ok: true,
      value: LedgerActor.member(crewId, ["calls", "history.read", "imports"]),
    });
    expect(f.pairing.invites()).toEqual({ ok: true, value: [] });

    // Single use: a second redemption fails before Twitch is contacted.
    const again = await f.pairing.redeem(created.code, "crew-laptop-token");
    expect(again).toMatchObject({ ok: false, error: { code: "access_denied" } });
    expect(f.validated).toEqual(["crew-token"]);
  } finally {
    f.database.close();
  }
});

it("rejects expired, cancelled and malformed invites without contacting Twitch", async () => {
  const f = fixture();
  try {
    const expired = await invite(f);
    f.advance(hostPairingLimits.inviteLifetimeMs);
    expect((await f.pairing.redeem(expired.code, "crew-token")).ok).toBe(false);
    const cancelled = await invite(f);
    expect(f.pairing.cancelInvite(cancelled.id).ok).toBe(true);
    expect((await f.pairing.redeem(cancelled.code, "crew-token")).ok).toBe(false);
    expect((await f.pairing.redeem("not-a-code", "crew-token")).ok).toBe(false);
    expect(f.validated).toEqual([]);
    expect(f.database.hostMembers.list()).toEqual({ ok: true, value: [] });
  } finally {
    f.database.close();
  }
});

it("keeps the invite when the owner's own token or an unverified token is presented", async () => {
  const f = fixture();
  try {
    const created = await invite(f);
    const owner = await f.pairing.redeem(created.code, "owner-token");
    expect(owner).toMatchObject({ ok: false, error: { code: "invalid_input" } });
    expect(f.revoked).toEqual(["owner-token"]);
    expect((await f.pairing.redeem(created.code, "unknown-token")).ok).toBe(false);
    expect((await f.pairing.redeem(created.code, "crew-token")).ok).toBe(true);
  } finally {
    f.database.close();
  }
});

it("refuses invites before the owner has signed in", async () => {
  const database = createLocalLedger(":memory:");
  try {
    const pairing = createHostPairing({
      store: database.hostPairing,
      members: database.hostMembers,
      owner: database.hostOwner,
      proof: {
        validate: async () => LedgerResult.error("access_denied", "unused"),
        revoke: async () => LedgerResult.ok(undefined),
      },
      now: () => new Date("2026-11-10T12:00:00Z"),
    });
    expect(
      await pairing.createInvite(LedgerActor.owner, ToolGrants.normalize(["calls"])),
    ).toMatchObject({ ok: false, error: { code: "invalid_input" } });
    expect(pairing.invites()).toEqual({ ok: true, value: [] });
  } finally {
    database.close();
  }
});

it("lets members invite only with grants they hold", async () => {
  const f = fixture();
  try {
    const manager = LedgerActor.member(crewId, ToolGrants.normalize(["pairings.manage", "calls"]));
    expect((await f.pairing.createInvite(manager, ToolGrants.normalize(["calls"]))).ok).toBe(true);
    expect(await f.pairing.createInvite(manager, ToolGrants.normalize(["hunts"]))).toMatchObject({
      ok: false,
      error: { code: "access_denied" },
    });
    expect(
      await f.pairing.createInvite(
        LedgerActor.member(crewId, ToolGrants.normalize(["calls"])),
        ToolGrants.normalize(["calls"]),
      ),
    ).toMatchObject({ ok: false, error: { code: "access_denied" } });
    expect((await f.pairing.createInvite(LedgerActor.owner, [])).ok).toBe(false);
  } finally {
    f.database.close();
  }
});

it("ends every session of a revoked member immediately", async () => {
  const f = fixture();
  try {
    const desktop = await f.pairing.redeem((await invite(f)).code, "crew-token");
    // A second device for the same member keeps their existing grants.
    const laptop = await f.pairing.redeem(
      (await invite(f, ToolGrants.normalize(["hunts"]))).code,
      "crew-laptop-token",
    );
    if (!desktop.ok || !laptop.ok) throw new Error("pairing failed");
    expect(laptop.value.member.grants).toEqual(["calls"]);
    expect((await f.pairing.resolve(laptop.value.session)).ok).toBe(true);

    expect(f.database.hostMembers.revoke(crewId, 0).ok).toBe(true);
    expect((await f.pairing.resolve(desktop.value.session)).ok).toBe(false);
    expect((await f.pairing.resolve(laptop.value.session)).ok).toBe(false);
  } finally {
    f.database.close();
  }
});

it("expires idle sessions, extends used ones and signs a device out", async () => {
  const f = fixture();
  try {
    const paired = await f.pairing.redeem((await invite(f)).code, "crew-token");
    if (!paired.ok) throw new Error(paired.error.message);
    const session = paired.value.session;
    f.advance(hostPairingLimits.sessionIdleMs - 60_000);
    expect((await f.pairing.resolve(session)).ok).toBe(true);
    f.advance(hostPairingLimits.sessionIdleMs - 60_000);
    expect((await f.pairing.resolve(session)).ok).toBe(true);
    f.advance(hostPairingLimits.sessionIdleMs);
    expect((await f.pairing.resolve(session)).ok).toBe(false);

    const next = await f.pairing.redeem((await invite(f)).code, "crew-token");
    if (!next.ok) throw new Error(next.error.message);
    expect((await f.pairing.signOut(next.value.session)).ok).toBe(true);
    expect((await f.pairing.resolve(next.value.session)).ok).toBe(false);
    expect((await f.pairing.resolve(null)).ok).toBe(false);
  } finally {
    f.database.close();
  }
});

it("bounds sessions per member and pending invites", async () => {
  const f = fixture();
  try {
    const sessions: string[] = [];
    for (let index = 0; index <= hostPairingLimits.sessionsPerMember; index++) {
      const paired = await f.pairing.redeem((await invite(f)).code, "crew-token");
      if (!paired.ok) throw new Error(paired.error.message);
      sessions.push(paired.value.session);
      f.advance(1000);
    }
    expect((await f.pairing.resolve(sessions[0] ?? "")).ok).toBe(false);
    expect((await f.pairing.resolve(sessions.at(-1) ?? "")).ok).toBe(true);

    for (let index = 0; index < hostPairingLimits.pendingInvites; index++) await invite(f);
    expect(
      await f.pairing.createInvite(LedgerActor.owner, ToolGrants.normalize(["calls"])),
    ).toMatchObject({ ok: false, error: { code: "owner_conflict" } });
  } finally {
    f.database.close();
  }
});
