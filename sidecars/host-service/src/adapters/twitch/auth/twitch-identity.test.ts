import { expect, it } from "bun:test";
import { createTwitchIdentitySource } from "./twitch-identity";
import {
  TwitchIdentity,
  twitchUserIdSchema,
} from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const ghostId = twitchUserIdSchema.parse("101");
const memberAId = twitchUserIdSchema.parse("202");
const memberBId = twitchUserIdSchema.parse("303");
const widgetsOnlyId = twitchUserIdSchema.parse("404");
// MemberA streams on this install; Ghost and MemberB run calls for MemberA; another member only edits widgets.
const roster = HostRoster.fixed({ userId: memberAId, login: "membera" }, [
  { userId: ghostId, grants: ["calls"] },
  { userId: memberBId, grants: ["calls"] },
  { userId: widgetsOnlyId, grants: ["widgets"] },
]);
const validation = {
  client_id: "dev-app",
  login: "ghost",
  user_id: ghostId,
  scopes: ["user:read:chat"],
  expires_in: 3600,
};

it("uses the token's verified ID rather than its login to resolve the owner", async () => {
  const requests: Request[] = [];
  const source = createTwitchIdentitySource(async (request) => {
    requests.push(request);
    // A matching display/login name cannot turn the owner into a member or vice versa.
    return Response.json({ ...validation, user_id: memberAId, login: "ghost" });
  }, "dev-app");
  const verified = await source.validate("membera-token");
  if (!verified.ok) throw new Error(verified.error.message);
  const linked = TwitchIdentity.link(verified.value, roster);
  if (!linked.ok) throw new Error(linked.error.message);
  expect(linked.value.actor).toEqual(LedgerActor.owner);
  expect(TwitchIdentity.canManagePool(linked.value, memberAId)).toBe(true);
  expect(requests[0]?.headers.get("Authorization")).toBe("OAuth membera-token");
  expect(requests[0]?.redirect).toBe("error");
});

it("gives members with the calls grant pool access without manufacturing Twitch scopes", async () => {
  for (const [userId, expected] of [
    [ghostId, true],
    [memberBId, true],
    [widgetsOnlyId, false],
  ] as const) {
    const source = createTwitchIdentitySource(
      async () => Response.json({ ...validation, user_id: userId }),
      "dev-app",
    );
    const verified = await source.validate("own-token");
    if (!verified.ok) throw new Error(verified.error.message);
    const linked = TwitchIdentity.link(verified.value, roster);
    if (!linked.ok) throw new Error(linked.error.message);
    expect(TwitchIdentity.canManagePool(linked.value, memberAId)).toBe(expected);
    expect(linked.value.scopes).toEqual(["user:read:chat"]);
  }
});

it("rejects app tokens, foreign apps, expired tokens, and accounts that are neither owner nor member", async () => {
  for (const payload of [
    { ...validation, user_id: null, login: null },
    { ...validation, client_id: "another-app" },
    { ...validation, expires_in: 0 },
    { ...validation, user_id: "not-an-id" },
  ]) {
    const source = createTwitchIdentitySource(async () => Response.json(payload), "dev-app");
    expect((await source.validate("token")).ok).toBe(false);
  }
  const source = createTwitchIdentitySource(
    async () => Response.json({ ...validation, user_id: "505" }),
    "dev-app",
  );
  const verified = await source.validate("token");
  if (!verified.ok) throw new Error(verified.error.message);
  expect(TwitchIdentity.link(verified.value, roster)).toMatchObject({
    ok: false,
    error: { code: "access_denied" },
  });
  expect(TwitchIdentity.link(verified.value, HostRoster.fixed(null, [])).ok).toBe(false);
});

it("reports revocation and upstream failure without exposing credentials or response bodies", async () => {
  for (const status of [401, 429, 503]) {
    const source = createTwitchIdentitySource(
      async () => Response.json({ message: "private-response" }, { status }),
      "dev-app",
    );
    const result = await source.validate("secret-token");
    expect(result.ok).toBe(false);
    if (result.ok) throw new Error("Twitch failure unexpectedly succeeded.");
    expect(result.error.code).toBe(status === 401 ? "access_denied" : "request_failed");
    expect(JSON.stringify(result)).not.toContain("secret-token");
    expect(JSON.stringify(result)).not.toContain("private-response");
  }
  const unreadable = createTwitchIdentitySource(async () => new Response("not-json"), "dev-app");
  expect((await unreadable.validate("token")).ok).toBe(false);
  const unavailable = createTwitchIdentitySource(async () => {
    throw new Error("secret-token");
  }, "dev-app");
  expect(JSON.stringify(await unavailable.validate("secret-token"))).not.toContain("secret-token");
});

it("revokes a public-client token with only the client ID, without leaking it in failures", async () => {
  const requests: Request[] = [];
  const source = createTwitchIdentitySource(async (request) => {
    requests.push(request);
    return new Response(null, { status: requests.length === 1 ? 200 : 400 });
  }, "dev-app");
  expect(await source.revoke("proof-token")).toEqual({ ok: true, value: undefined });
  const [request] = requests;
  expect(request?.url).toBe("https://id.twitch.tv/oauth2/revoke");
  expect(request?.method).toBe("POST");
  expect(Object.fromEntries(new URLSearchParams(await request?.text()))).toEqual({
    client_id: "dev-app",
    token: "proof-token",
  });
  const failed = await source.revoke("proof-token");
  expect(failed.ok).toBe(false);
  expect(JSON.stringify(failed)).not.toContain("proof-token");
});
