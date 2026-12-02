import type { Decimal } from "decimal.js";
import { z } from "zod";
import {
  BetMoney,
  LedgerDecimal,
  currencySchema,
  moneyUnitsSchema,
  ledgerMoneyTextSchema,
  exchangeRateTextSchema,
} from "../bet-money";
import type { Currency } from "../bet-money";
import { betStatusSchema, exportDateSchema, exportTimestampSchema } from "./bet-record";
import { FxProvider } from "../fx/fx-provider";

const countSchema = z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER);

/** Daily game/status buckets bound transfer volume without losing per-day FX weighting. */
export const reportBucketSchema = z.object({
  game: z.string(),
  provider: z.string(),
  currency: currencySchema,
  date: exportDateSchema,
  status: betStatusSchema,
  betCount: countSchema,
  amountUnits: moneyUnitsSchema,
  payoutUnits: moneyUnitsSchema,
  maxPayoutUnits: moneyUnitsSchema,
  payoutCount: countSchema,
  profitableCount: countSchema,
  maxMultiplier: z.number().nonnegative(),
  firstAt: exportTimestampSchema,
  lastAt: exportTimestampSchema,
});

/** SQL aggregates are parsed into report buckets before entering financial logic. */
export type ReportBucket = Readonly<z.infer<typeof reportBucketSchema>>;

const metricsSchema = z.object({
  betCount: countSchema,
  wagered: ledgerMoneyTextSchema,
  returned: ledgerMoneyTextSchema,
  pnl: ledgerMoneyTextSchema,
  rtp: z.number().nullable(),
  hitRate: z.number().nullable(),
  profitableRate: z.number().nullable(),
  averageStake: ledgerMoneyTextSchema,
  largestPayout: ledgerMoneyTextSchema,
  maxMultiplier: z.number(),
  pendingCount: countSchema,
  rollbackCount: countSchema,
});

const displayConversionSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("identity") }),
  z.object({ kind: z.literal("not-needed") }),
  z.object({ kind: z.literal("quote"), date: exportDateSchema, usdRate: exchangeRateTextSchema }),
]);

/** A single display conversion leaves historical USD-base ratios and counts unchanged. */
export type LedgerDisplayConversion = z.infer<typeof displayConversionSchema>;

/** All API money is decimal text; chart consumers may derive approximate coordinates. */
export const ledgerReportSchema = z.object({
  coverage: z.object({
    records: countSchema,
    from: exportTimestampSchema.nullable(),
    to: exportTimestampSchema.nullable(),
  }),
  valuation: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("native"), currency: currencySchema }),
    z.object({
      kind: z.literal("reference"),
      currency: currencySchema,
      providers: z.array(FxProvider.schema),
      baseCurrency: z.literal("USD"),
      displayConversion: displayConversionSchema,
      rateDates: z.array(exportDateSchema),
    }),
  ]),
  summary: metricsSchema.extend({ gameCount: countSchema, providerCount: countSchema }),
  games: z.array(
    metricsSchema.extend({
      game: z.string(),
      provider: z.string(),
      lastPlayed: exportTimestampSchema,
    }),
  ),
  series: z.array(
    z.object({
      date: exportDateSchema,
      betCount: countSchema,
      wagered: ledgerMoneyTextSchema,
      returned: ledgerMoneyTextSchema,
      pnl: ledgerMoneyTextSchema,
      cumulativePnl: ledgerMoneyTextSchema,
      rtp: z.number().nullable(),
    }),
  ),
});

/** Report DTO shared by the API and validated browser responses. */
export type LedgerReport = z.infer<typeof ledgerReportSchema>;

/** Summary-only views omit game rows and daily chart series from their response. */
export const ledgerSummarySchema = ledgerReportSchema.omit({ games: true, series: true });
/** Shared cards need only valuation, coverage, and aggregate metrics. */
export type LedgerSummary = z.infer<typeof ledgerSummarySchema>;

type Accumulator = {
  wagered: Decimal;
  returned: Decimal;
  largestPayout: Decimal;
  betCount: number;
  payoutCount: number;
  profitableCount: number;
  pendingCount: number;
  rollbackCount: number;
  maxMultiplier: number;
  lastPlayed: string;
};

function emptyAccumulator(): Accumulator {
  return {
    wagered: new LedgerDecimal(0),
    returned: new LedgerDecimal(0),
    largestPayout: new LedgerDecimal(0),
    betCount: 0,
    payoutCount: 0,
    profitableCount: 0,
    pendingCount: 0,
    rollbackCount: 0,
    maxMultiplier: 0,
    lastPlayed: "",
  };
}

function accumulate(total: Accumulator, row: ReportBucket, factor: Decimal): void {
  if (row.lastAt > total.lastPlayed) total.lastPlayed = row.lastAt;
  if (row.status === "pending") {
    total.pendingCount += row.betCount;
    return;
  }
  if (row.status === "rollback") {
    total.rollbackCount += row.betCount;
    return;
  }
  total.betCount += row.betCount;
  total.payoutCount += row.payoutCount;
  total.profitableCount += row.profitableCount;
  total.wagered = total.wagered.plus(BetMoney.decimal(row.amountUnits).mul(factor));
  total.returned = total.returned.plus(BetMoney.decimal(row.payoutUnits).mul(factor));
  total.largestPayout = LedgerDecimal.max(
    total.largestPayout,
    BetMoney.decimal(row.maxPayoutUnits).mul(factor),
  );
  total.maxMultiplier = Math.max(total.maxMultiplier, row.maxMultiplier);
}

function metrics(total: Accumulator, displayFactor: Decimal): z.infer<typeof metricsSchema> {
  return {
    betCount: total.betCount,
    wagered: total.wagered.mul(displayFactor).toFixed(4),
    returned: total.returned.mul(displayFactor).toFixed(4),
    pnl: total.returned.minus(total.wagered).mul(displayFactor).toFixed(4),
    rtp: total.wagered.isZero() ? null : total.returned.div(total.wagered).mul(100).toNumber(),
    hitRate: total.betCount ? (total.payoutCount / total.betCount) * 100 : null,
    profitableRate: total.betCount ? (total.profitableCount / total.betCount) * 100 : null,
    averageStake: total.betCount
      ? total.wagered.div(total.betCount).mul(displayFactor).toFixed(4)
      : "0.0000",
    largestPayout: total.largestPayout.mul(displayFactor).toFixed(4),
    maxMultiplier: total.maxMultiplier,
    pendingCount: total.pendingCount,
    rollbackCount: total.rollbackCount,
  };
}

function aggregateReport(
  rows: readonly ReportBucket[],
  valuation: LedgerReport["valuation"],
  factors: ReadonlyMap<string, Decimal>,
  displayFactor: Decimal,
  detail: "full" | "summary",
): LedgerReport {
  const total = emptyAccumulator();
  const games = new Map<string, { game: string; provider: string; values: Accumulator }>();
  const days = new Map<string, Accumulator>();
  const providers = new Set<string>();
  const completedGames = new Set<string>();
  let firstAt: string | null = null;
  let lastAt: string | null = null;
  let records = 0;
  for (const row of rows) {
    records += row.betCount;
    if (firstAt === null || row.firstAt < firstAt) firstAt = row.firstAt;
    if (lastAt === null || row.lastAt > lastAt) lastAt = row.lastAt;
    const factor = factors.get(`${row.date}:${row.currency}`);
    if (!factor)
      throw new Error(
        "Ledger report invariant failed: a required conversion factor was not prepared.",
      );
    accumulate(total, row, factor);
    const gameKey = JSON.stringify([row.provider, row.game]);
    if (detail === "full") {
      const game = games.get(gameKey) ?? {
        game: row.game,
        provider: row.provider,
        values: emptyAccumulator(),
      };
      accumulate(game.values, row, factor);
      games.set(gameKey, game);
    }
    if (row.status === "complete") {
      providers.add(row.provider);
      completedGames.add(gameKey);
      if (detail === "full") {
        const day = days.get(row.date) ?? emptyAccumulator();
        accumulate(day, row, factor);
        days.set(row.date, day);
      }
    }
  }
  let cumulative = new LedgerDecimal(0);
  const series = [...days]
    .toSorted(([a], [b]) => a.localeCompare(b))
    .map(([date, day]) => {
      const value = metrics(day, displayFactor);
      cumulative = cumulative.plus(day.returned.minus(day.wagered));
      return {
        date,
        betCount: value.betCount,
        wagered: value.wagered,
        returned: value.returned,
        pnl: value.pnl,
        cumulativePnl: cumulative.mul(displayFactor).toFixed(4),
        rtp: value.rtp,
      };
    });
  const gameRows = [...games.values()]
    .map(({ game, provider, values }) => ({
      game,
      provider,
      ...metrics(values, displayFactor),
      lastPlayed: values.lastPlayed,
    }))
    .toSorted((a, b) => new LedgerDecimal(b.wagered).comparedTo(a.wagered));
  return {
    coverage: { records, from: firstAt, to: lastAt },
    valuation,
    summary: {
      ...metrics(total, displayFactor),
      gameCount: completedGames.size,
      providerCount: providers.size,
    },
    games: gameRows,
    series,
  };
}

/** Aggregates ratios from total stakes/returns, never from mean per-bet percentages. */
export const LedgerReport = {
  native(
    rows: readonly ReportBucket[],
    currency: Currency,
    detail: "full" | "summary" = "full",
  ): LedgerReport {
    const selected = rows.filter((row) => row.currency === currency);
    const factors = new Map(
      selected.map((row) => [`${row.date}:${row.currency}`, new LedgerDecimal(1)]),
    );
    return aggregateReport(
      selected,
      { kind: "native", currency },
      factors,
      new LedgerDecimal(1),
      detail,
    );
  },
  reference(
    rows: readonly ReportBucket[],
    currency: Currency,
    factors: ReadonlyMap<string, Decimal>,
    rateDates: readonly string[],
    displayConversion: LedgerDisplayConversion,
    providers: readonly FxProvider[],
    detail: "full" | "summary" = "full",
  ): LedgerReport {
    return aggregateReport(
      rows,
      {
        kind: "reference",
        currency,
        providers: [...providers],
        baseCurrency: "USD",
        displayConversion,
        rateDates: [...rateDates],
      },
      factors,
      displayConversion.kind === "quote"
        ? new LedgerDecimal(displayConversion.usdRate)
        : new LedgerDecimal(1),
      detail,
    );
  },
  summary(report: LedgerReport): LedgerSummary {
    return { coverage: report.coverage, valuation: report.valuation, summary: report.summary };
  },
} as const;
