import { describe, expect, it } from "bun:test";
import { RainbetCsv } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import { ReportFilter, HistoryFilter } from "@ghost-stream/domain/ledger/ledger-query.ts";
import { LedgerReport } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { createLocalLedger } from "./local-ledger";

const csvHeader = "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At";
const sampleCsv = [
  csvHeader,
  "win,Slot A,Hacksaw,1,2,2,USD,complete,2026/09/01 10:00:00,2026/09/01 10:00:01",
  "loss,Slot B,Pragmatic Play,99,0,0,USD,complete,2026/09/01 10:01:00,2026/09/01 10:01:01",
  "pending,Slot A,Hacksaw,500,0,0,USD,pending,2026/09/01 10:02:00,2026/09/01 10:02:01",
  "rolled,Slot A,Hacksaw,200,0,0,USD,rollback,2026/09/01 10:03:00,2026/09/01 10:03:01",
  "ars,Slot A,Hacksaw,1000,1.2,1200,ARS,complete,2026/09/01 10:04:00,2026/09/01 10:04:01",
].join("\n");

describe("Local Rainbet ledger", () => {
  it("sorts every history column across pages with stable ties and unavailable results last", async () => {
    const database = createLocalLedger(":memory:");
    try {
      const parsed = RainbetCsv.parse(
        [
          sampleCsv,
          "ten,Slot C,Hacksaw,2,10,20,JPY,complete,2026/09/01 10:05:00,2026/09/01 10:05:01",
          ...Array.from(
            { length: 51 },
            (_, i) =>
              `tie-${String(i).padStart(2, "0")},Tie Game,Hacksaw,3,1,3,USD,complete,2026/09/02 10:00:00,2026/09/02 10:00:00`,
          ),
        ].join("\n"),
      );
      if (!parsed.ok) throw new Error(parsed.error.message);
      const saved = await database.ledger.importBets("owner", parsed.value, {
        filename: "sort.csv",
        hash: "sort",
        importedAt: "2026-09-16T12:00:00Z",
      });
      expect(saved.ok).toBe(true);
      const history = async (
        sort: HistoryFilter["sort"],
        direction: HistoryFilter["direction"],
        page = 1,
        game = "",
      ) => {
        const result = await database.ledger.betHistory(
          "owner",
          HistoryFilter.schema.parse({ sort, direction, page, game }),
        );
        if (!result.ok) throw new Error(result.error.message);
        return result.value;
      };
      const firstIds: readonly [HistoryFilter["sort"], string, string][] = [
        ["date", "win", "tie-50"],
        ["game", "win", "tie-50"],
        ["currency", "ars", "tie-50"],
        ["stake", "win", "ars"],
        ["payout", "loss", "ars"],
        ["multiplier", "loss", "ten"],
        ["pnl", "loss", "ars"],
        ["status", "win", "rolled"],
      ];
      for (const [sort, ascending, descending] of firstIds) {
        expect((await history(sort, "asc")).rows[0]?.id).toBe(ascending);
        expect((await history(sort, "desc")).rows[0]?.id).toBe(descending);
      }
      for (const direction of ["asc", "desc"] as const) {
        const first = await history("multiplier", direction);
        const last = await history("multiplier", direction, 2);
        const ids = [...first.rows, ...last.rows].map((row) => row.id);
        expect(new Set(ids).size).toBe(57);
        expect(last.rows.slice(-2).every((row) => row.status !== "complete")).toBe(true);
      }
      expect((await history("stake", "desc", 1, "Slot A")).rows.map((row) => row.id)).toEqual([
        "ars",
        "pending",
        "rolled",
        "win",
      ]);
      const searched = await database.ledger.betHistory(
        "owner",
        HistoryFilter.schema.parse({
          query: "hAcK",
          sourceCurrency: "USD",
          status: "complete",
          sort: "stake",
          direction: "desc",
          page: 2,
        }),
      );
      if (!searched.ok) throw new Error(searched.error.message);
      expect(searched.value.total).toBe(52);
      expect(searched.value.rows.map((row) => row.id)).toEqual(["tie-00", "win"]);
      const other = await database.ledger.betHistory(
        "memberb",
        HistoryFilter.schema.parse({ sort: "stake" }),
      );
      expect(other.ok && other.value.total).toBe(0);
      expect(HistoryFilter.schema.safeParse({ sort: "unknown" }).success).toBe(false);
    } finally {
      database.close();
    }
  });
  it("imports into real SQLite and reports weighted native RTP without pending or rolled-back losses", async () => {
    const database = createLocalLedger(":memory:");
    try {
      const parsed = RainbetCsv.parse(sampleCsv);
      if (!parsed.ok) throw new Error(parsed.error.message);
      const imported = await database.ledger.importBets("owner-a", parsed.value, {
        filename: "bets.txt",
        hash: "sample-one",
        importedAt: "2026-09-16T12:00:00.000Z",
      });
      expect(imported.ok).toBe(true);
      const filter = ReportFilter.schema.parse({ currency: "USD" });
      const rows = await database.ledger.reportRows("owner-a", filter);
      if (!rows.ok) throw new Error(rows.error.message);
      const report = LedgerReport.native(rows.value, filter.currency);
      expect(report.summary).toMatchObject({
        betCount: 2,
        wagered: "100.0000",
        returned: "2.0000",
        pnl: "-98.0000",
        rtp: 2,
        pendingCount: 1,
        rollbackCount: 1,
      });
      expect(report.games).toHaveLength(2);
      expect(report.series).toHaveLength(1);
      expect(report.series[0]).toMatchObject({
        date: "2026-09-01",
        pnl: "-98.0000",
        cumulativePnl: "-98.0000",
      });
    } finally {
      database.close();
    }
  });

  it("merges repeats and revisions atomically while isolating owners", async () => {
    const database = createLocalLedger(":memory:");
    try {
      const parsed = RainbetCsv.parse(sampleCsv);
      if (!parsed.ok) throw new Error(parsed.error.message);
      const metadata = {
        filename: "bets.txt",
        hash: "first",
        importedAt: "2026-09-16T12:00:00.000Z",
      };
      await database.ledger.importBets("owner-a", parsed.value, metadata);
      const repeat = await database.ledger.importBets("owner-a", parsed.value, metadata);
      if (!repeat.ok) throw new Error(repeat.error.message);
      expect(repeat.value).toMatchObject({ inserted: 0, updated: 0, unchanged: 5 });

      const corrected = RainbetCsv.parse(
        [
          csvHeader,
          "pending,Slot A,Hacksaw,500,2,1000,USD,complete,2026/09/01 10:02:00,2026/09/02 10:02:01",
        ].join("\n"),
      );
      if (!corrected.ok) throw new Error(corrected.error.message);
      const updated = await database.ledger.importBets("owner-a", corrected.value, {
        ...metadata,
        hash: "corrected",
      });
      if (!updated.ok) throw new Error(updated.error.message);
      expect(updated.value).toMatchObject({ inserted: 0, updated: 1 });
      const stale = await database.ledger.importBets("owner-a", parsed.value, metadata);
      if (!stale.ok) throw new Error(stale.error.message);
      expect(stale.value).toMatchObject({ stale: 1, unchanged: 4 });

      const conflict = RainbetCsv.parse(
        [
          csvHeader,
          "new,Slot A,Hacksaw,10,0,0,USD,complete,2026/09/01 11:00:00,2026/09/01 11:00:01",
          "pending,Slot A,Hacksaw,500,3,1500,USD,complete,2026/09/01 10:02:00,2026/09/02 10:02:01",
        ].join("\n"),
      );
      if (!conflict.ok) throw new Error(conflict.error.message);
      const rejected = await database.ledger.importBets("owner-a", conflict.value, {
        ...metadata,
        hash: "conflict",
      });
      expect(rejected.ok).toBe(false);
      const workspace = await database.ledger.workspace("owner-a");
      if (!workspace.ok) throw new Error(workspace.error.message);
      expect(workspace.value.rows).toBe(5);
      expect(workspace.value.imports).toHaveLength(2);
      const other = await database.ledger.workspace("owner-b");
      if (!other.ok) throw new Error(other.error.message);
      expect(other.value.rows).toBe(0);
      const filter = ReportFilter.schema.parse({ currency: "USD" });
      const rows = await database.ledger.reportRows("owner-a", filter);
      if (!rows.ok) throw new Error(rows.error.message);
      expect(LedgerReport.native(rows.value, "USD").summary).toMatchObject({
        betCount: 3,
        wagered: "600.0000",
        returned: "1002.0000",
        pnl: "402.0000",
        rtp: 167,
      });
    } finally {
      database.close();
    }
  });
});
