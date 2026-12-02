import { expect, it } from "bun:test";
import { LedgerActor } from "../ledger-profile.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import { HostMembers } from "./host-members.ts";
import type { HostMember } from "./host-members.ts";
import { ToolGrants } from "./tool-grants.ts";
import type { ToolGrant } from "./tool-grants.ts";

const target = (...grants: ToolGrant[]): HostMember => ({
  userId: twitchUserIdSchema.parse("3003"),
  login: "target",
  grants: ToolGrants.normalize(grants),
  revision: 0,
  pairedAt: "2026-11-10T12:00:00.000Z",
});
const manager = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("lets the owner manage any member", () => {
  expect(HostMembers.authorize(LedgerActor.owner, target("imports"), ["pairings.manage"]).ok).toBe(
    true,
  );
});

it("requires pairings.manage for members", () => {
  expect(HostMembers.authorize(manager("hunts"), target("hunts"), null)).toMatchObject({
    ok: false,
    error: { code: "access_denied" },
  });
});

it("limits a pairing manager to members and grants within its own grants", () => {
  const actor = manager("pairings.manage", "hunts", "widgets");
  expect(HostMembers.authorize(actor, target("hunts"), ["hunts", "widgets"]).ok).toBe(true);
  expect(HostMembers.authorize(actor, target("hunts"), null).ok).toBe(true);
  expect(HostMembers.authorize(actor, target("hunts"), ["giveaways"]).ok).toBe(false);
  expect(HostMembers.authorize(actor, target("imports"), null).ok).toBe(false);
});
