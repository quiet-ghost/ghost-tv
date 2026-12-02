import { z } from "zod";
import { importSummarySchema } from "./bet-import";
import { exportTimestampSchema } from "./bet-record";
import { currencySchema } from "../bet-money";
import { FxReport } from "../fx/fx-report";
import type { FxQuote, FxStore } from "../fx/fx-report";
import { LedgerProfile, ledgerProfileIdSchema } from "../ledger-profile";
import type { LedgerProfileId } from "../ledger-profile";
import { ReportFilter } from "./ledger-query";
import { LedgerReport, ledgerSummarySchema } from "./ledger-report";
import type { ReportBucket } from "./ledger-report";
import { LedgerCache } from "../ledger-cache";
import { LedgerResult, ledgerFailureSchema } from "../ledger-result";
import type { LedgerStore } from "./ledger-store";

/** Import previews and confirmations include the account assignment they actually used. */
export const assignedImportSchema = z.object({
  profileId: ledgerProfileIdSchema,
  summary: importSummarySchema,
});

/** Native breakdowns use exported amounts directly and require no exchange-rate cache. */
export const currencyBreakdownSchema = z.object({ currencies: z.array(ledgerSummarySchema) });

/** Each comparison preserves missing-rate failures instead of replacing them with zero results. */
export const profileComparisonSchema = z.object({
  profiles: z.array(
    z.object({
      profileId: ledgerProfileIdSchema,
      importedRecords: z.number().int().nonnegative(),
      importedFrom: exportTimestampSchema.nullable(),
      importedTo: exportTimestampSchema.nullable(),
      providers: z.array(z.string()),
      report: z.discriminatedUnion("ok", [
        z.object({ ok: z.literal(true), value: ledgerSummarySchema }),
        z.object({ ok: z.literal(false), error: ledgerFailureSchema }),
      ]),
    }),
  ),
});

/** All people are compared using the same date, game, source-currency, and display-currency filters. */
export type ProfileComparison = z.infer<typeof profileComparisonSchema>;

type CachedReport = {
  rows: readonly ReportBucket[];
  quotes: readonly FxQuote[] | null;
  report: LedgerReport;
};

/** Overview uses one historical USD basis; native per-currency totals have a separate view. */
export const ProfileReport = {
  create(store: LedgerStore, fx: FxStore) {
    const cache = LedgerCache.create<CachedReport>(
      64,
      100_000,
      (entry) =>
        entry.rows.length +
        (entry.quotes?.length ?? 0) +
        entry.report.games.length +
        entry.report.series.length +
        1,
    );
    const build = async (
      profileId: LedgerProfileId,
      filter: ReportFilter,
      detail: "full" | "summary" = "full",
    ): Promise<LedgerResult<LedgerReport>> => {
      const rows = await store.reportRows(LedgerProfile.ownerId(profileId), filter);
      if (!rows.ok) return rows;
      const key = JSON.stringify([
        profileId,
        ReportFilter.sourceKey(filter),
        filter.currency,
        detail,
      ]);
      const cached = cache.get(key);
      if (cached?.rows === rows.value && cached.quotes === null)
        return LedgerResult.ok(cached.report);
      if (
        !rows.value.length ||
        (filter.currency === "USD" && rows.value.every((row) => row.currency === "USD"))
      ) {
        const report = LedgerReport.native(rows.value, filter.currency, detail);
        cache.set(key, { rows: rows.value, quotes: null, report });
        return LedgerResult.ok(report);
      }
      const quotes = await fx.readQuotes();
      if (!quotes.ok) return quotes;
      if (cached?.rows === rows.value && cached.quotes === quotes.value)
        return LedgerResult.ok(cached.report);
      const result = FxReport.build(rows.value, filter.currency, quotes.value, detail);
      if (result.ok)
        cache.set(key, { rows: rows.value, quotes: quotes.value, report: result.value });
      return result;
    };
    return {
      build,
      async currencies(
        profileId: LedgerProfileId,
        filter: ReportFilter,
      ): Promise<LedgerResult<z.infer<typeof currencyBreakdownSchema>>> {
        const rows = await store.reportRows(LedgerProfile.ownerId(profileId), {
          ...filter,
          sourceCurrency: "all",
        });
        if (!rows.ok) return rows;
        const present = new Set(rows.value.map((row) => row.currency));
        return LedgerResult.ok({
          currencies: currencySchema.options
            .filter((currency) => present.has(currency))
            .map((currency) =>
              LedgerReport.summary(LedgerReport.native(rows.value, currency, "summary")),
            ),
        });
      },
      async compare(filter: ReportFilter): Promise<LedgerResult<ProfileComparison>> {
        const entries: ProfileComparison["profiles"] = [];
        for (const profileId of LedgerProfile.ids) {
          const workspace = await store.workspace(LedgerProfile.ownerId(profileId));
          if (!workspace.ok) return workspace;
          const report = await build(profileId, filter, "summary");
          entries.push({
            profileId,
            importedRecords: workspace.value.rows,
            importedFrom: workspace.value.from,
            importedTo: workspace.value.to,
            providers: workspace.value.providers,
            report: report.ok ? LedgerResult.ok(LedgerReport.summary(report.value)) : report,
          });
        }
        return LedgerResult.ok({ profiles: entries });
      },
    };
  },
} as const;
