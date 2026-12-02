import { expect, it } from "bun:test";
import { Hono } from "hono";
import type { HostSignInStatus } from "@ghost-stream/domain/host/host-sign-in.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createOwnerSignInApi } from "./owner-sign-in-api";
import type { OwnerSignIn } from "./owner-sign-in-api";

const waiting: HostSignInStatus = {
  kind: "waiting",
  userCode: "ABCDEFGH",
  verificationUri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH",
  expiresAt: "2026-11-10T12:30:00.000Z",
};

function setup(signIn: OwnerSignIn | null, actor: LedgerActor = LedgerActor.owner) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route("/api/host/sign-in", createOwnerSignInApi(signIn));
  return app;
}

it("lets only the owner start and read the owner sign-in", async () => {
  let starts = 0;
  const signIn: OwnerSignIn = {
    start: async () => {
      starts++;
      return LedgerResult.ok(waiting);
    },
    status: async () => LedgerResult.ok({ kind: "signed-out", owner: null }),
    signOut: async () => LedgerResult.error("not_found", "unused"),
  };
  const owner = setup(signIn);
  expect(await (await owner.request("/api/host/sign-in")).json()).toEqual({
    kind: "signed-out",
    owner: null,
  });
  const started = await owner.request("/api/host/sign-in", { method: "POST" });
  expect(started.status).toBe(200);
  expect(await started.json()).toEqual(waiting);
  expect(starts).toBe(1);

  const member = setup(
    signIn,
    LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(["pairings.manage"])),
  );
  expect((await member.request("/api/host/sign-in", { method: "POST" })).status).toBe(403);
  expect(starts).toBe(1);
});

it("explains missing Twitch configuration instead of failing silently", async () => {
  const response = await setup(null).request("/api/host/sign-in");
  expect(response.status).toBe(503);
  expect(JSON.stringify(await response.json())).toContain("GHOST_STREAM_TWITCH_CLIENT_ID");
});

it("signs the owner out on DELETE and refuses members", async () => {
  let signOuts = 0;
  const ownerIdentity = { userId: twitchUserIdSchema.parse("1001"), login: "sampleviewer" };
  const signIn: OwnerSignIn = {
    start: async () => LedgerResult.ok(waiting),
    status: async () => LedgerResult.ok({ kind: "signed-out", owner: ownerIdentity }),
    signOut: async () => {
      signOuts++;
      return LedgerResult.ok({
        status: { kind: "signed-out", owner: ownerIdentity },
        twitch: { kind: "failed", message: "Twitch did not confirm revoking the token." },
      });
    },
  };
  const member = setup(
    signIn,
    LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(["pairings.manage"])),
  );
  expect((await member.request("/api/host/sign-in", { method: "DELETE" })).status).toBe(403);
  expect(signOuts).toBe(0);
  const response = await setup(signIn).request("/api/host/sign-in", { method: "DELETE" });
  expect(response.status).toBe(200);
  expect(await response.json()).toEqual({
    status: { kind: "signed-out", owner: ownerIdentity },
    twitch: { kind: "failed", message: "Twitch did not confirm revoking the token." },
  });
  expect(signOuts).toBe(1);
});
