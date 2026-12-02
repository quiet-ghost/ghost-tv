import { expect, it } from "bun:test";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../local-ledger";

it("reads the owner and members live, so pairing changes apply immediately", () => {
  const database = createLocalLedger(":memory:");
  try {
    const roster = HostRoster.fromStores(database.hostOwner, database.hostMembers);
    const owner = twitchUserIdSchema.parse("1001");
    const member = twitchUserIdSchema.parse("2002");
    expect(roster.channels()).toEqual({ ok: true, value: [] });
    expect(roster.actor(owner)).toEqual({ ok: true, value: null });

    database.hostOwner.claim({
      userId: owner,
      login: "sampleviewer",
      revision: "rev-1",
      scopes: [],
      sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
    });
    database.hostMembers.add({
      userId: member,
      login: "crew",
      grants: ["calls"],
      revision: 0,
      pairedAt: "2026-11-10T12:00:00.000Z",
    });
    expect(roster.channels()).toEqual({
      ok: true,
      value: [{ userId: owner, login: "sampleviewer" }],
    });
    expect(roster.actor(owner)).toEqual({ ok: true, value: LedgerActor.owner });
    expect(roster.actor(member)).toEqual({
      ok: true,
      value: LedgerActor.member(member, ["calls"]),
    });

    database.hostMembers.revoke(member, 0);
    expect(roster.actor(member)).toEqual({ ok: true, value: null });

    // Logging out of Twitch keeps the install's owner.
    expect(database.hostOwner.signOut("rev-1", "rev-2").ok).toBe(true);
    expect(roster.actor(owner)).toEqual({ ok: true, value: LedgerActor.owner });
    expect(roster.channels()).toEqual({
      ok: true,
      value: [{ userId: owner, login: "sampleviewer" }],
    });
  } finally {
    database.close();
  }
});
