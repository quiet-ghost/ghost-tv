import type { Database } from "bun:sqlite";
import { asc, eq, sql } from "drizzle-orm";
import { drizzle } from "drizzle-orm/bun-sqlite";
import { ReportFilter } from "@ghost-stream/domain/ledger/ledger-query.ts";
import { reportBucketSchema } from "@ghost-stream/domain/ledger/ledger-report.ts";
import type { ReportBucket } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { ledgerBets } from "../ledger-schema";
import { createLocalReadCache } from "../local-read-cache";

// Preserve SQLite's ASCII lower() semantics when filtering cached database values.
const searchText = (value: string) => value.replace(/[A-Z]/g, (letter) => letter.toLowerCase());
type SearchBucket = { row: ReportBucket; game: string; provider: string };
type ReportIndex = { rows: ReportBucket[]; search: SearchBucket[] };

/** Scans bets once per owner revision; subsequent filters scan daily buckets, not individual bets. */
export function createLocalReportRows(sqlite: Database) {
  const db = drizzle(sqlite);
  const indexes = createLocalReadCache<ReportIndex>(
    sqlite,
    8,
    100_000,
    (index) => index.rows.length + 1,
  );
  const selections = createLocalReadCache<ReportBucket[]>(
    sqlite,
    64,
    100_000,
    (rows) => rows.length + 1,
  );
  const indexFor = (ownerId: string): ReportIndex => {
    const cached = indexes.get(ownerId);
    if (cached) return cached;
    const day = sql<string>`substr(${ledgerBets.createdAt}, 1, 10)`;
    const rows = reportBucketSchema.array().parse(
      db
        .select({
          game: ledgerBets.game,
          provider: ledgerBets.provider,
          currency: ledgerBets.currency,
          status: ledgerBets.status,
          date: day,
          betCount: sql<number>`count(*)`,
          amountUnits: sql<number>`sum(${ledgerBets.amountUnits})`,
          payoutUnits: sql<number>`sum(${ledgerBets.payoutUnits})`,
          maxPayoutUnits: sql<number>`max(${ledgerBets.payoutUnits})`,
          payoutCount: sql<number>`sum(case when ${ledgerBets.payoutUnits} > 0 then 1 else 0 end)`,
          profitableCount: sql<number>`sum(case when ${ledgerBets.payoutUnits} > ${ledgerBets.amountUnits} then 1 else 0 end)`,
          maxMultiplier: sql<number>`max(1.0 * ${ledgerBets.payoutUnits} / ${ledgerBets.amountUnits})`,
          firstAt: sql<string>`min(${ledgerBets.createdAt})`,
          lastAt: sql<string>`max(${ledgerBets.createdAt})`,
        })
        .from(ledgerBets)
        .where(eq(ledgerBets.ownerId, ownerId))
        .groupBy(ledgerBets.game, ledgerBets.provider, ledgerBets.currency, ledgerBets.status, day)
        .orderBy(asc(day))
        .all(),
    );
    const index = {
      rows,
      search: rows.map((row) => ({
        row,
        game: searchText(row.game),
        provider: searchText(row.provider),
      })),
    };
    indexes.set(ownerId, index);
    return index;
  };
  return {
    all: (ownerId: string) => indexFor(ownerId).rows,
    read(ownerId: string, filter: ReportFilter): ReportBucket[] {
      const key = JSON.stringify([ownerId, ReportFilter.sourceKey(filter)]);
      const cached = selections.get(key);
      if (cached) return cached;
      const query = filter.query.trim().toLowerCase();
      const rows = indexFor(ownerId)
        .search.filter(
          ({ row, game, provider }) =>
            (filter.sourceCurrency === "all" || row.currency === filter.sourceCurrency) &&
            (!filter.from || row.date >= filter.from) &&
            (!filter.to || row.date <= filter.to) &&
            (!filter.game || row.game === filter.game) &&
            (!filter.provider || row.provider === filter.provider) &&
            (!query || game.includes(query) || provider.includes(query)),
        )
        .map(({ row }) => row);
      selections.set(key, rows);
      return rows;
    },
    invalidate(ownerId: string) {
      indexes.delete(ownerId);
      selections.clear();
    },
  };
}
