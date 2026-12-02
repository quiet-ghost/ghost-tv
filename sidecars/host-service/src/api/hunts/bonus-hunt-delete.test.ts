import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { bonusHuntSchema, bonusHuntPageSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("guards hunt deletion by the hunts grant and revision while preserving imports and catalog", async () => {
  const database = createLocalLedger(":memory:");
  let actor: LedgerActor = member("hunts", "imports");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline") },
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-09-19T12:00:00Z"),
  });
  try {
    const upload = new FormData();
    upload.set("profile", "owner");
    upload.set(
      "file",
      new File(
        [
          "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At\nretained,Fixture,Provider,1,2,2,USD,complete,2026/09/19 10:00:00,2026/09/19 10:00:01",
        ],
        "bets.csv",
      ),
    );
    expect((await app.request("/api/imports", { method: "POST", body: upload })).status).toBe(200);
    await database.ledger.catalog.refresh(["provider-fixture"], "2026-09-19T12:00:00Z");
    const created = await app.request("/api/hunts", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        title: "Delete this fixture",
        currency: "USD",
        startTarget: "100",
        date: "2026-09-19",
        fallbackExpectedX: null,
      }),
    });
    const hunt = bonusHuntSchema.parse(await created.json());
    const remove = (revision: number) =>
      app.request(`/api/hunts/${hunt.id}?profile=owner`, {
        method: "DELETE",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ revision }),
      });
    actor = member("history.read", "widgets");
    expect((await remove(hunt.revision)).status).toBe(403);
    actor = member("hunts", "imports");
    expect((await remove(hunt.revision + 1)).status).toBe(409);
    expect((await app.request(`/api/hunts/${hunt.id}`)).status).toBe(200);
    const deleted = await remove(hunt.revision);
    expect(deleted.status).toBe(200);
    expect(await deleted.json()).toEqual({ deletedId: hunt.id });
    expect((await app.request(`/api/hunts/${hunt.id}`)).status).toBe(404);
    const page = bonusHuntPageSchema.parse(await (await app.request("/api/hunts")).json());
    expect(page.total).toBe(0);
    expect(page.active).toBeNull();
    const imported = await database.ledger.workspace("owner");
    expect(imported.ok && imported.value.rows).toBe(1);
    const catalog = await database.ledger.catalog.search("", 1);
    expect(catalog.ok && catalog.value.catalogSize).toBe(1);
  } finally {
    database.close();
  }
});
