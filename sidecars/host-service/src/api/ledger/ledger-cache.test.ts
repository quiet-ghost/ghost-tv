import { expect, it } from "bun:test";
import { gunzipSync } from "node:zlib";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { RainbetCsv } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import { ledgerSummarySchema } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { gameTimelineSchema } from "@ghost-stream/domain/ledger/game-timeline.ts";
import { workspaceSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";

const header = "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At";

it("refreshes warm summaries, prefixes, workspace, and suggestions after bet and FX revisions", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    fxSource: { load: async () => LedgerResult.ok([]) },
    now: () => new Date("2026-09-20T00:00:00Z"),
  });
  const save = async (rows: string[], hash: string) => {
    const parsed = RainbetCsv.parse([header, ...rows].join("\n"));
    if (!parsed.ok) throw new Error(parsed.error.message);
    const result = await database.ledger.importBets("owner", parsed.value, {
      filename: "fixture.csv",
      hash,
      importedAt: "2026-09-20T00:00:00Z",
    });
    if (!result.ok) throw new Error(result.error.message);
  };
  const rates = (usdRate: string) =>
    database.fx.saveQuotes([
      FxQuote.schema.parse({
        provider: "BCRA",
        currency: "ARS",
        date: "2026-09-01",
        usdRate,
        fetchedAt: "2026-09-20T00:00:00Z",
      }),
    ]);
  const summary = async () =>
    ledgerSummarySchema.parse(
      await (await app.request("/api/report?profile=owner&detail=summary")).json(),
    );
  const timeline = async () =>
    gameTimelineSchema.parse(
      await (
        await app.request(
          "/api/game-timeline?profile=owner&game=Slot&provider=Provider&fromBet=2&toBet=2",
        )
      ).json(),
    );
  try {
    await save(
      [
        "a,Slot,Provider,1000,2,2000,ARS,complete,2026/09/01 10:00:00,2026/09/01 10:00:01",
        "b,Slot,Provider,9,0,0,USD,complete,2026/09/01 11:00:00,2026/09/01 11:00:01",
      ],
      "first",
    );
    await rates("1000");
    for (let repeat = 0; repeat < 2; repeat++) {
      expect((await summary()).summary.pnl).toBe("-8.0000");
      expect((await timeline()).points[0]?.runningPnl).toBe("-8.0000");
      expect((await database.ledger.hunts.playedGames("owner", "slot")).ok).toBe(true);
      await app.request("/api/workspace?profile=owner");
    }
    const body = await (await app.request("/api/report?profile=owner&detail=summary")).json();
    expect(body).not.toHaveProperty("games");
    expect(body).not.toHaveProperty("series");
    const compressed = await app.request("/api/report?profile=owner", {
      headers: { "Accept-Encoding": "gzip" },
    });
    expect(compressed.headers.get("Content-Encoding")).toBe("gzip");
    expect(compressed.headers.get("Cache-Control")).toBe("no-store");
    const decoded = JSON.parse(
      gunzipSync(new Uint8Array(await compressed.arrayBuffer())).toString(),
    );
    expect(ledgerSummarySchema.parse(decoded).summary.pnl).toBe("-8.0000");
    await rates("500");
    expect((await summary()).summary.pnl).toBe("-7.0000");
    expect((await timeline()).points[0]?.runningPnl).toBe("-7.0000");
    await save(
      ["b,Other,Provider,9,2,18,USD,complete,2026/09/02 11:00:00,2026/09/03 11:00:01"],
      "revision",
    );
    expect((await summary()).summary.pnl).toBe("11.0000");
    expect(
      (await app.request("/api/game-timeline?profile=owner&game=Slot&provider=Provider&fromBet=2"))
        .status,
    ).toBe(400);
    const workspace = workspaceSchema.parse(
      await (await app.request("/api/workspace?profile=owner")).json(),
    );
    expect(workspace).toMatchObject({ rows: 2, games: 2, to: "2026-09-02 11:00:00" });
    const played = await database.ledger.hunts.playedGames("owner", "other");
    expect(played.ok && played.value.map((game) => game.title)).toEqual(["Other"]);
    expect((await app.request("/api/report?profile=membera&detail=summary")).status).toBe(400);
  } finally {
    database.close();
  }
});

it("checks owner-wide monetary limits when an import only looks up its incoming IDs", async () => {
  const database = createLocalLedger(":memory:");
  try {
    const existing = RainbetCsv.parse(
      `${header}\nlarge,Slot,Provider,900719925474.0991,0,0,USD,complete,2026/09/01 10:00:00,2026/09/01 10:00:01`,
    );
    const incoming = RainbetCsv.parse(
      `${header}\nnew,Slot,Provider,1,0,0,USD,complete,2026/09/01 10:00:00,2026/09/01 10:00:01`,
    );
    if (!existing.ok || !incoming.ok) throw new Error("Invalid exact-range fixture");
    const metadata = { filename: "range.csv", hash: "range", importedAt: "2026-09-20T00:00:00Z" };
    expect((await database.ledger.importBets("owner", existing.value, metadata)).ok).toBe(true);
    expect((await database.ledger.previewImport("owner", incoming.value)).ok).toBe(false);
    expect(
      (await database.ledger.importBets("owner", incoming.value, { ...metadata, hash: "overflow" }))
        .ok,
    ).toBe(false);
    const workspace = await database.ledger.workspace("owner");
    expect(workspace.ok && workspace.value.rows).toBe(1);
  } finally {
    database.close();
  }
});
