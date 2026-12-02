import type { Database } from "bun:sqlite";
import { and, asc, desc, eq, inArray, sql } from "drizzle-orm";
import type { SQL } from "drizzle-orm";
import { drizzle } from "drizzle-orm/bun-sqlite";
import { z } from "zod";
import { BetImport, importSummarySchema } from "@ghost-stream/domain/ledger/bet-import.ts";
import type { BetImportBalances } from "@ghost-stream/domain/ledger/bet-import.ts";
import { betRecordSchema } from "@ghost-stream/domain/ledger/bet-record.ts";
import type { BetRecord } from "@ghost-stream/domain/ledger/bet-record.ts";
import { currencySchema } from "@ghost-stream/domain/bet-money.ts";
import type { Currency } from "@ghost-stream/domain/bet-money.ts";
import {
  GameTimelineFilter,
  HistoryFilter,
  ReportFilter,
} from "@ghost-stream/domain/ledger/ledger-query.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { historyPageSchema, workspaceSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";
import type { LedgerStore, WorkspaceSummary } from "@ghost-stream/domain/ledger/ledger-store.ts";
import { ledgerBets, ledgerImports } from "../ledger-schema";
import { createLocalReadCache } from "../local-read-cache";
import type { createLocalReportRows } from "./local-report-rows";
import { storageOperation } from "../local-storage-operation";
function reportPredicate(ownerId: string, filter: ReportFilter, status = "all", search?: SQL): SQL {
  const clauses: SQL[] = [eq(ledgerBets.ownerId, ownerId)];
  if (filter.sourceCurrency !== "all") clauses.push(eq(ledgerBets.currency, filter.sourceCurrency));
  if (filter.from) clauses.push(sql`${ledgerBets.createdAt} >= ${`${filter.from} 00:00:00`}`);
  if (filter.to) clauses.push(sql`${ledgerBets.createdAt} <= ${`${filter.to} 23:59:59`}`);
  if (filter.provider) clauses.push(eq(ledgerBets.provider, filter.provider));
  if (filter.game) clauses.push(eq(ledgerBets.game, filter.game));
  if (filter.query) {
    const query = filter.query.toLowerCase();
    clauses.push(
      search ??
        sql`(instr(lower(${ledgerBets.game}), ${query}) > 0 or instr(lower(${ledgerBets.provider}), ${query}) > 0)`,
    );
  }
  if (status !== "all") clauses.push(sql`${ledgerBets.status} = ${status}`);
  return sql.join(clauses, sql` and `);
}

type HistorySearch = {
  games: { game: string; provider: string }[];
  counts: { all: number; complete: number; pending: number; rollback: number };
};

/** Bet persistence owns import transactions and all dependent read-cache invalidation. */
export function createLocalBets(
  sqlite: Database,
  reportRows: ReturnType<typeof createLocalReportRows>,
): Pick<
  LedgerStore,
  "previewImport" | "importBets" | "reportRows" | "betHistory" | "gameBets" | "workspace"
> {
  const db = drizzle(sqlite);
  const workspaces = createLocalReadCache<WorkspaceSummary>(sqlite, 8, 8, () => 1);
  const gameRecords = createLocalReadCache<BetRecord[]>(
    sqlite,
    8,
    GameTimelineFilter.maxBets + 1,
    (rows) => rows.length + 1,
  );
  const balanceCache = createLocalReadCache<BetImportBalances>(sqlite, 8, 8, () => 1);
  const historyCounts = createLocalReadCache<number>(sqlite, 128, 128, () => 1);
  const historySearches = createLocalReadCache<HistorySearch>(
    sqlite,
    64,
    25_000,
    (entry) => entry.games.length + 1,
  );
  const historySearch = (ownerId: string, filter: ReportFilter): HistorySearch => {
    const key = JSON.stringify([ownerId, ReportFilter.sourceKey(filter)]);
    const cached = historySearches.get(key);
    if (cached) return cached;
    const games = new Map<string, { game: string; provider: string }>();
    const counts = { all: 0, complete: 0, pending: 0, rollback: 0 };
    for (const row of reportRows.read(ownerId, filter)) {
      games.set(JSON.stringify([row.provider, row.game]), {
        game: row.game,
        provider: row.provider,
      });
      counts.all += row.betCount;
      counts[row.status] += row.betCount;
    }
    const result = { games: [...games.values()], counts };
    historySearches.set(key, result);
    return result;
  };
  const existingBets = (ownerId: string, incoming: readonly BetRecord[]) => {
    const rows: BetRecord[] = [];
    for (let offset = 0; offset < incoming.length; offset += 500) {
      const ids = incoming.slice(offset, offset + 500).map((bet) => bet.id);
      rows.push(
        ...betRecordSchema.array().parse(
          db
            .select()
            .from(ledgerBets)
            .where(and(eq(ledgerBets.ownerId, ownerId), inArray(ledgerBets.id, ids)))
            .all(),
        ),
      );
    }
    return rows;
  };
  const balances = (ownerId: string): BetImportBalances => {
    const cached = balanceCache.get(ownerId);
    if (cached) return cached;
    const rows = z
      .array(
        z.object({
          currency: currencySchema,
          amount: z.string().regex(/^\d+$/),
          payout: z.string().regex(/^\d+$/),
        }),
      )
      .parse(
        db
          .select({
            currency: ledgerBets.currency,
            amount: sql<string>`cast(sum(${ledgerBets.amountUnits}) as text)`,
            payout: sql<string>`cast(sum(${ledgerBets.payoutUnits}) as text)`,
          })
          .from(ledgerBets)
          .where(eq(ledgerBets.ownerId, ownerId))
          .groupBy(ledgerBets.currency)
          .all(),
      );
    const totals = new Map(
      rows.map((row) => [row.currency, { amount: BigInt(row.amount), payout: BigInt(row.payout) }]),
    );
    balanceCache.set(ownerId, totals);
    return totals;
  };

  return {
    previewImport(ownerId, input) {
      return storageOperation("preview this import", () => {
        const plan = BetImport.plan(existingBets(ownerId, input.bets), input, balances(ownerId));
        return plan.ok ? LedgerResult.ok(plan.value.summary) : plan;
      });
    },
    importBets(ownerId, input, metadata) {
      return storageOperation("save this import", () => {
        const result = db.transaction(() => {
          const plan = BetImport.plan(existingBets(ownerId, input.bets), input, balances(ownerId));
          if (!plan.ok) return plan;
          for (let offset = 0; offset < plan.value.writes.length; offset += 250) {
            const batch = plan.value.writes
              .slice(offset, offset + 250)
              .map((bet) => ({ ownerId, ...bet }));
            db.insert(ledgerBets)
              .values(batch)
              .onConflictDoUpdate({
                target: [ledgerBets.ownerId, ledgerBets.id],
                set: {
                  game: sql`excluded.game`,
                  provider: sql`excluded.provider`,
                  amountUnits: sql`excluded.amount_units`,
                  payoutUnits: sql`excluded.payout_units`,
                  multiplier: sql`excluded.multiplier`,
                  currency: sql`excluded.currency`,
                  status: sql`excluded.status`,
                  createdAt: sql`excluded.created_at`,
                  updatedAt: sql`excluded.updated_at`,
                },
              })
              .run();
          }
          db.insert(ledgerImports)
            .values({
              ownerId,
              hash: metadata.hash,
              filename: metadata.filename,
              importedAt: metadata.importedAt,
              summaryJson: JSON.stringify(plan.value.summary),
            })
            .onConflictDoNothing()
            .run();
          return LedgerResult.ok(plan.value.summary);
        });
        if (result.ok) {
          workspaces.delete(ownerId);
          if (result.value.inserted || result.value.updated) {
            reportRows.invalidate(ownerId);
            gameRecords.clear();
            balanceCache.delete(ownerId);
            historyCounts.clear();
            historySearches.clear();
          }
        }
        return result;
      });
    },
    reportRows(ownerId, filter) {
      return storageOperation("read the report", () =>
        LedgerResult.ok(reportRows.read(ownerId, filter)),
      );
    },
    betHistory(ownerId, filter) {
      return storageOperation("read bet history", () => {
        const matches = filter.query ? historySearch(ownerId, filter) : null;
        const indexedSearch =
          matches !== null && matches.games.length > 0 && matches.games.length <= 64;
        const search =
          matches?.games.length === 0
            ? sql`0`
            : indexedSearch
              ? sql`(${ledgerBets.provider}, ${ledgerBets.game}) in (${sql.join(
                  matches.games.map((game) => sql`(${game.provider}, ${game.game})`),
                  sql`, `,
                )})`
              : undefined;
        const predicate = reportPredicate(ownerId, filter, filter.status, search);
        const countKey = JSON.stringify([ownerId, ReportFilter.sourceKey(filter), filter.status]);
        let total = matches?.counts[filter.status] ?? historyCounts.get(countKey);
        if (total === undefined) {
          total = z.object({ total: z.number().int().nonnegative() }).parse(
            db
              .select({ total: sql<number>`count(*)` })
              .from(ledgerBets)
              .where(predicate)
              .get(),
          ).total;
          historyCounts.set(countKey, total);
        }
        const page = Math.min(filter.page, Math.max(1, Math.ceil(total / HistoryFilter.pageSize)));
        const order = filter.direction === "desc" ? desc : asc;
        const sortColumns = {
          date: ledgerBets.createdAt,
          game: sql`lower(${ledgerBets.game})`,
          currency: ledgerBets.currency,
          stake: ledgerBets.amountUnits,
          payout: ledgerBets.payoutUnits,
          multiplier: sql`case when ${ledgerBets.status} = 'complete' then cast(${ledgerBets.multiplier} as real) end`,
          pnl: sql`case when ${ledgerBets.status} = 'complete' then ${ledgerBets.payoutUnits} - ${ledgerBets.amountUnits} end`,
          status: ledgerBets.status,
        };
        const sortColumn = sortColumns[filter.sort];
        const nullsLast =
          filter.sort === "multiplier" || filter.sort === "pnl"
            ? [asc(sql`${sortColumn} is null`)]
            : [];
        const rows = db
          .select({
            id: sql`${ledgerBets.id}`,
            game: sql`${ledgerBets.game}`,
            provider: sql`${ledgerBets.provider}`,
            amountUnits: sql`${ledgerBets.amountUnits}`,
            payoutUnits: sql`${ledgerBets.payoutUnits}`,
            multiplier: sql`${ledgerBets.multiplier}`,
            currency: sql`${ledgerBets.currency}`,
            status: sql`${ledgerBets.status}`,
            createdAt: sql`${ledgerBets.createdAt}`,
            updatedAt: sql`${ledgerBets.updatedAt}`,
          })
          // SQLite otherwise prefers the date index and scans unrelated bets for sparse searches.
          .from(indexedSearch ? sql`${ledgerBets} indexed by bets_owner_game_date` : ledgerBets)
          .where(predicate)
          .orderBy(
            ...nullsLast,
            order(sortColumn),
            order(ledgerBets.createdAt),
            order(ledgerBets.id),
          )
          .limit(HistoryFilter.pageSize)
          .offset((page - 1) * HistoryFilter.pageSize)
          .all();
        return LedgerResult.ok(
          historyPageSchema.parse({
            rows,
            total,
            page,
            pageSize: HistoryFilter.pageSize,
          }),
        );
      });
    },
    gameBets(ownerId, filter) {
      return storageOperation("read the game timeline", () => {
        const key = JSON.stringify([ownerId, ReportFilter.sourceKey(filter)]);
        const cached = gameRecords.get(key);
        if (cached) return LedgerResult.ok(cached);
        const rows = db
          .select()
          .from(ledgerBets)
          .where(reportPredicate(ownerId, filter, "complete"))
          .orderBy(asc(ledgerBets.createdAt), asc(ledgerBets.id))
          .limit(GameTimelineFilter.maxBets + 1)
          .all();
        if (rows.length > GameTimelineFilter.maxBets)
          return LedgerResult.error(
            "invalid_input",
            "This game has more than 100,000 completed bets in the selected period. Narrow the date range to inspect its bet-by-bet timeline.",
          );
        const parsed = z.array(betRecordSchema).parse(rows);
        gameRecords.set(key, parsed);
        return LedgerResult.ok(parsed);
      });
    },
    workspace(ownerId) {
      return storageOperation("read workspace metadata", () => {
        const cached = workspaces.get(ownerId);
        if (cached) return LedgerResult.ok(cached);
        const counts = { complete: 0, pending: 0, rollback: 0 };
        const games = new Set<string>();
        const providers = new Set<string>();
        const currencies = new Set<Currency>();
        let from: string | null = null;
        let to: string | null = null;
        for (const row of reportRows.all(ownerId)) {
          counts[row.status] += row.betCount;
          games.add(JSON.stringify([row.game, row.provider]));
          providers.add(row.provider);
          currencies.add(row.currency);
          if (from === null || row.firstAt < from) from = row.firstAt;
          if (to === null || row.lastAt > to) to = row.lastAt;
        }
        const imports = db
          .select()
          .from(ledgerImports)
          .where(eq(ledgerImports.ownerId, ownerId))
          .orderBy(desc(ledgerImports.importedAt))
          .limit(30)
          .all();
        const result = workspaceSchema.parse({
          rows: counts.complete + counts.pending + counts.rollback,
          ...counts,
          games: games.size,
          providers: [...providers].toSorted(),
          currencies: [...currencies].toSorted(),
          from,
          to,
          imports: imports.map((entry) => ({
            hash: entry.hash,
            filename: entry.filename,
            importedAt: entry.importedAt,
            summary: importSummarySchema.parse(JSON.parse(entry.summaryJson)),
          })),
        });
        workspaces.set(ownerId, result);
        return LedgerResult.ok(result);
      });
    },
  };
}
