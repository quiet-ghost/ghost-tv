import { expect, it } from "bun:test";
import type { HostOwnerGrant } from "@ghost-stream/domain/host/host-owner.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../local-ledger";

const grant: HostOwnerGrant = {
  userId: twitchUserIdSchema.parse("1001"),
  login: "sampleviewer",
  revision: "rev-1",
  scopes: ["user:read:chat"],
  sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
};

it("stores one owner and refuses a second claim", () => {
  const database = createLocalLedger(":memory:");
  try {
    const owner = database.hostOwner;
    expect(owner.read()).toEqual({ ok: true, value: null });
    expect(owner.claim(grant).ok).toBe(true);
    expect(owner.read()).toEqual({ ok: true, value: grant });
    const second = owner.claim({
      ...grant,
      userId: twitchUserIdSchema.parse("2002"),
      login: "other",
    });
    expect(second).toMatchObject({ ok: false, error: { code: "owner_conflict" } });
    expect(owner.read()).toEqual({ ok: true, value: grant });
  } finally {
    database.close();
  }
});

it("replaces tokens only from the current revision", () => {
  const database = createLocalLedger(":memory:");
  try {
    const owner = database.hostOwner;
    owner.claim(grant);
    const next = { ...grant, revision: "rev-2", scopes: ["user:read:chat", "channel:moderate"] };
    expect(owner.replace("rev-1", next).ok).toBe(true);
    expect(owner.replace("rev-1", { ...grant, revision: "rev-3" })).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
    expect(owner.read()).toEqual({ ok: true, value: next });
    expect(
      owner.replace("rev-2", {
        ...next,
        userId: twitchUserIdSchema.parse("2002"),
        revision: "rev-4",
      }),
    ).toMatchObject({ ok: false, error: { code: "owner_conflict" } });
  } finally {
    database.close();
  }
});

it("signs out keeping the owner, and takes the owner's tokens again from the signed-out revision", () => {
  const database = createLocalLedger(":memory:");
  try {
    const owner = database.hostOwner;
    owner.claim(grant);
    expect(owner.signOut("rev-stale", "rev-2")).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
    expect(owner.signOut("rev-1", "rev-2").ok).toBe(true);
    expect(owner.read()).toEqual({ ok: true, value: null });
    expect(owner.record()).toEqual({
      ok: true,
      value: {
        kind: "signed-out",
        owner: { userId: grant.userId, login: grant.login },
        revision: "rev-2",
      },
    });
    expect(owner.signOut("rev-2", "rev-3")).toMatchObject({ ok: false });
    // The row still belongs to the owner: no one else can claim the install.
    expect(owner.claim({ ...grant, userId: twitchUserIdSchema.parse("2002") })).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
    const back = { ...grant, revision: "rev-4" };
    expect(owner.replace("rev-2", back).ok).toBe(true);
    expect(owner.record()).toEqual({ ok: true, value: { kind: "signed-in", grant: back } });
  } finally {
    database.close();
  }
});
