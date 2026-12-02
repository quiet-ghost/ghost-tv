import { expect, it } from "bun:test";
import { maxHostMembers } from "@ghost-stream/domain/host/host-members.ts";
import type { HostMember } from "@ghost-stream/domain/host/host-members.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../local-ledger";

const member = (id: string): HostMember => ({
  userId: twitchUserIdSchema.parse(id),
  login: `member_${id}`,
  grants: ["hunts"],
  revision: 0,
  pairedAt: "2026-11-10T12:00:00.000Z",
});

it("adds, lists, re-grants and revokes members with revision checks", () => {
  const database = createLocalLedger(":memory:");
  try {
    const members = database.hostMembers;
    expect(members.add(member("2002")).ok).toBe(true);
    expect(members.add(member("2002"))).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
    const updated = members.updateGrants(twitchUserIdSchema.parse("2002"), 0, ["hunts", "widgets"]);
    expect(updated).toMatchObject({
      ok: true,
      value: { revision: 1, grants: ["hunts", "widgets"] },
    });
    expect(members.updateGrants(twitchUserIdSchema.parse("2002"), 0, [])).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
    expect(members.list()).toMatchObject({ ok: true, value: [{ userId: "2002", revision: 1 }] });
    expect(members.revoke(twitchUserIdSchema.parse("2002"), 0).ok).toBe(false);
    expect(members.revoke(twitchUserIdSchema.parse("2002"), 1).ok).toBe(true);
    expect(members.read(twitchUserIdSchema.parse("2002"))).toEqual({ ok: true, value: null });
  } finally {
    database.close();
  }
});

it("refuses members beyond the limit", () => {
  const database = createLocalLedger(":memory:");
  try {
    for (let index = 0; index < maxHostMembers; index++)
      expect(database.hostMembers.add(member(String(10_000 + index))).ok).toBe(true);
    expect(database.hostMembers.add(member("99999"))).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
  } finally {
    database.close();
  }
});
