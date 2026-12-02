import { expect, it } from "bun:test";
import { createLocalLedger } from "../storage/local-ledger";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { workspaceSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";
import { ledgerReportSchema } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { createLedgerApi } from "./ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

function csvRequestBody(text: string) {
  const form = new FormData();
  form.set("profile", "owner");
  form.set("file", new File([text], "bets.txt", { type: "text/plain" }));
  return { method: "POST", body: form };
}

it("previews without writes, imports once, and rejects invalid uploads through the HTTP boundary", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: {
      load: async () => LedgerResult.error("fx_unavailable", "Test reference service is offline."),
    },
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    now: () => new Date("2026-09-16T12:00:00.000Z"),
  });
  const csv = [
    "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At",
    "one,Slot A,Hacksaw,1.28,1.1378,1.4565,USD,complete,2026/08/30 04:35:17,2026/08/30 04:35:18",
  ].join("\n");
  try {
    const preview = await app.request("/api/imports/preview", csvRequestBody(csv));
    expect(preview.status).toBe(200);
    const before = workspaceSchema.parse(await (await app.request("/api/workspace")).json());
    expect(before.rows).toBe(0);
    expect((await app.request("/api/imports", csvRequestBody(csv))).status).toBe(200);
    expect((await app.request("/api/imports", csvRequestBody(csv))).status).toBe(200);
    const report = ledgerReportSchema.parse(
      await (await app.request("/api/report?currency=USD&ownerId=someone-else")).json(),
    );
    expect(report.summary).toMatchObject({
      betCount: 1,
      wagered: "1.2800",
      returned: "1.4565",
      pnl: "0.1765",
    });
    expect(
      (await app.request("/api/imports", csvRequestBody(csv.replace("1.4565", "-1.4565")))).status,
    ).toBe(400);
    const after = workspaceSchema.parse(await (await app.request("/api/workspace")).json());
    expect(after.rows).toBe(1);
    expect(after.imports).toHaveLength(1);
    expect((await app.request("/api/report?currency=EUR")).status).toBe(422);
    expect((await app.request("/api/report?currency=BTC")).status).toBe(400);
    expect((await app.request("/api/report?from=2026-09-15&to=2026-09-01")).status).toBe(400);
  } finally {
    database.close();
  }
});
