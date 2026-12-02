import { expect, it } from "bun:test";
import { z } from "zod";
import { hostMemberSchema } from "@ghost-stream/domain/host/host-members.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

function setup() {
  const database = createLocalLedger(":memory:");
  let actor: LedgerActor = LedgerActor.owner;
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline") },
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-11-10T12:00:00Z"),
    members: database.hostMembers,
  });
  const added = database.hostMembers.add({
    userId: twitchUserIdSchema.parse("3003"),
    login: "helper",
    grants: ["hunts"],
    revision: 0,
    pairedAt: "2026-11-10T12:00:00.000Z",
  });
  if (!added.ok) throw new Error(added.error.message);
  const send = (
    method: string,
    path: string,
    body: { readonly revision: number; readonly grants?: readonly string[] },
  ) =>
    app.request(path, {
      method,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  return {
    database,
    app,
    send,
    as: (next: LedgerActor) => {
      actor = next;
    },
  };
}

it("lists members to the owner and to pairing managers only", async () => {
  const { database, app, as } = setup();
  try {
    const listed = await app.request("/api/members");
    expect(listed.status).toBe(200);
    expect(z.array(hostMemberSchema).parse(await listed.json())).toMatchObject([
      { userId: "3003", login: "helper", grants: ["hunts"] },
    ]);
    as(member("hunts"));
    expect((await app.request("/api/members")).status).toBe(403);
    as(member("pairings.manage", "hunts"));
    expect((await app.request("/api/members")).status).toBe(200);
  } finally {
    database.close();
  }
});

it("changes grants from the current revision and normalizes them", async () => {
  const { database, send } = setup();
  try {
    const changed = await send("PUT", "/api/members/3003", { revision: 0, grants: ["imports"] });
    expect(changed.status).toBe(200);
    expect(hostMemberSchema.parse(await changed.json())).toMatchObject({
      revision: 1,
      grants: ["history.read", "imports"],
    });
    expect((await send("PUT", "/api/members/3003", { revision: 0, grants: [] })).status).toBe(409);
    expect(
      (await send("PUT", "/api/members/3003", { revision: 1, grants: ["moderation"] })).status,
    ).toBe(400);
    expect((await send("PUT", "/api/members/4004", { revision: 0, grants: [] })).status).toBe(404);
  } finally {
    database.close();
  }
});

it("keeps pairing managers within their own grants and revokes from the current revision", async () => {
  const { database, send, as } = setup();
  try {
    as(member("pairings.manage", "hunts"));
    expect(
      (await send("PUT", "/api/members/3003", { revision: 0, grants: ["giveaways"] })).status,
    ).toBe(403);
    expect(
      (await send("PUT", "/api/members/3003", { revision: 0, grants: ["hunts"] })).status,
    ).toBe(200);
    expect((await send("DELETE", "/api/members/3003", { revision: 0 })).status).toBe(409);
    expect((await send("DELETE", "/api/members/3003", { revision: 1 })).status).toBe(200);
    expect(database.hostMembers.read(twitchUserIdSchema.parse("3003"))).toEqual({
      ok: true,
      value: null,
    });
  } finally {
    database.close();
  }
});
