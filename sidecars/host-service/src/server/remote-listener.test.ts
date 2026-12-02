import { expect, it } from "bun:test";
import { z } from "zod";
import { createHostPairing } from "@ghost-stream/domain/host/host-pairing.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLedgerApi } from "../api/ledger-api";
import { createLocalLedger } from "../storage/local-ledger";
import { createRemoteApp, memberActorResolver } from "./remote-listener";

const remote = "https://abc.route.opentunnel.xyz";
const inviteSchema = z.object({ code: z.string(), url: z.string().nullable() });
const now = () => new Date("2026-11-10T12:00:00Z");
type JsonBody = { readonly [key: string]: string | number | readonly string[] };
const json = (body: JsonBody) => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify(body),
});
const pairedSchema = z.object({
  session: z.string(),
  member: z.object({ userId: z.string(), grants: z.array(z.string()) }),
});

function fixture() {
  const database = createLocalLedger(":memory:");
  database.hostOwner.claim({
    userId: twitchUserIdSchema.parse("1001"),
    login: "sampleviewer",
    revision: "rev-1",
    scopes: [],
    sealed: { nonce: "a".repeat(24), ciphertext: "b".repeat(64) },
  });
  const pairing = createHostPairing({
    store: database.hostPairing,
    members: database.hostMembers,
    owner: database.hostOwner,
    proof: {
      validate: async (token) =>
        token === "crew-token"
          ? LedgerResult.ok({
              userId: twitchUserIdSchema.parse("2002"),
              login: "crew",
              scopes: [],
              expiresInSeconds: 3600,
            })
          : LedgerResult.error("access_denied", "Twitch did not verify this token."),
      revoke: async () => LedgerResult.ok(undefined),
    },
    now,
  });
  const shared = {
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    now,
    members: database.hostMembers,
    pairing,
    inviteUrl: (code: string) => `${remote}/invite/${code}`,
  };
  const owner = createLedgerApi({
    ...shared,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
  });
  const app = createRemoteApp(
    pairing,
    createLedgerApi({ ...shared, resolveActor: memberActorResolver(pairing) }),
  );
  return { database, owner, app, json };
}

it("pairs a member over the remote listener and serves only what their grants allow", async () => {
  const f = fixture();
  try {
    const created = await f.owner.request(
      "http://127.0.0.1:3090/api/members/invites",
      f.json({ grants: ["hunts"] }),
    );
    expect(created.status).toBe(201);
    const invite = inviteSchema.parse(await created.json());
    expect(invite.url).toBe(`${remote}/invite/${invite.code}`);

    // A visitor-chosen Host such as localhost grants nothing.
    const anonymous = await f.app.request("http://localhost/api/hunts");
    expect(anonymous.status).toBe(403);
    const paired = await f.app.request(
      `${remote}/api/pairing`,
      f.json({ code: invite.code, accessToken: "crew-token" }),
    );
    expect(paired.status).toBe(201);
    const { session, member } = pairedSchema.parse(await paired.json());
    expect(member).toEqual({ userId: "2002", grants: ["hunts"] });
    const auth = { headers: { Authorization: `Bearer ${session}` } };

    expect(await (await f.app.request(`${remote}/api/session`, auth)).json()).toEqual(
      LedgerActor.member(twitchUserIdSchema.parse("2002"), ["hunts"]),
    );
    expect((await f.app.request(`${remote}/api/hunts`, auth)).status).toBe(200);
    expect((await f.app.request(`${remote}/api/history`, auth)).status).toBe(403);
    expect((await f.app.request(`${remote}/api/members`, auth)).status).toBe(403);
    expect((await f.app.request(`${remote}/api/host/sign-in`, auth)).status).toBe(403);
    expect((await f.app.request(`${remote}/`, auth)).status).toBe(404);

    const revoked = await f.owner.request("http://127.0.0.1:3090/api/members/2002", {
      method: "DELETE",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ revision: 0 }),
    });
    expect(revoked.status).toBe(200);
    expect((await f.app.request(`${remote}/api/hunts`, auth)).status).toBe(403);
    expect((await f.app.request(`${remote}/api/session`, auth)).status).toBe(403);
  } finally {
    f.database.close();
  }
});

it("rejects reused invites and malformed pairing requests, and signs a device out", async () => {
  const f = fixture();
  try {
    const invite = inviteSchema.parse(
      await (
        await f.owner.request(
          "http://127.0.0.1:3090/api/members/invites",
          f.json({ grants: ["calls"] }),
        )
      ).json(),
    );
    const pair = () =>
      f.app.request(
        `${remote}/api/pairing`,
        f.json({ code: invite.code, accessToken: "crew-token" }),
      );
    const first = await pair();
    expect(first.status).toBe(201);
    expect((await pair()).status).toBe(403);
    expect((await f.app.request(`${remote}/api/pairing`, f.json({ code: 1 }))).status).toBe(400);
    expect(
      (
        await f.app.request(
          `${remote}/api/pairing`,
          f.json({ code: invite.code, accessToken: "x".repeat(5000) }),
        )
      ).status,
    ).toBe(400);

    const { session } = pairedSchema.parse(await first.json());
    const auth = { headers: { Authorization: `Bearer ${session}` } };
    expect(
      (await f.app.request(`${remote}/api/session`, { ...auth, method: "DELETE" })).status,
    ).toBe(200);
    expect((await f.app.request(`${remote}/api/session`, auth)).status).toBe(403);
  } finally {
    f.database.close();
  }
});

it("answers invite links with a static page that does not echo the code", async () => {
  const f = fixture();
  try {
    const code = "0123456789abcdef0123456789abcdef";
    const page = await f.app.request(`${remote}/invite/${code}`);
    expect(page.status).toBe(200);
    expect(page.headers.get("Content-Security-Policy")).toContain("default-src 'none'");
    const html = await page.text();
    expect(html).toContain("Workspaces → Add");
    expect(html).not.toContain(code);
  } finally {
    f.database.close();
  }
});
