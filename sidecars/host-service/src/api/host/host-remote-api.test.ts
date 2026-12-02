import { expect, it } from "bun:test";
import { Hono } from "hono";
import { createHostRemote, hostRemoteNotice } from "@ghost-stream/domain/host/host-remote.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../../storage/local-ledger";
import { createHostRemoteApi } from "./host-remote-api";

function setup(actor: LedgerActor, configured = true) {
  const database = createLocalLedger(":memory:");
  const remote = createHostRemote({
    store: database.hostRemote,
    tunnel: {
      open: async (route) =>
        LedgerResult.ok({ url: `https://${route}.fixture.test`, close: async () => undefined }),
    },
    now: () => new Date("2026-11-10T12:00:00Z"),
    schedule: () => () => undefined,
  });
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route("/api/host/remote", createHostRemoteApi(configured ? remote : null));
  return { database, app };
}

it("shows the notice, requires accepting it once, and starts and stops hosting for the owner", async () => {
  const { database, app } = setup(LedgerActor.owner);
  try {
    const status = await (await app.request("/api/host/remote")).json();
    expect(status).toMatchObject({ consented: false, notice: hostRemoteNotice });
    expect((await app.request("/api/host/remote", { method: "POST" })).status).toBe(400);
    const started = await app.request("/api/host/remote", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ acceptNotice: true }),
    });
    expect(started.status).toBe(200);
    expect(await started.json()).toMatchObject({ consented: true, enabled: true });
    const stopped = await app.request("/api/host/remote", { method: "DELETE" });
    expect(await stopped.json()).toMatchObject({ enabled: false, state: { kind: "off" } });
  } finally {
    database.close();
  }
});

it("refuses members and explains when hosting is unavailable", async () => {
  const member = setup(
    LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(["pairings.manage"])),
  );
  const unavailable = setup(LedgerActor.owner, false);
  try {
    expect((await member.app.request("/api/host/remote", { method: "POST" })).status).toBe(403);
    const response = await unavailable.app.request("/api/host/remote");
    expect(response.status).toBe(503);
    expect(JSON.stringify(await response.json())).toContain("GHOST_STREAM_TWITCH_CLIENT_ID");
  } finally {
    member.database.close();
    unavailable.database.close();
  }
});
