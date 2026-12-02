import { z } from "zod";
import { BetMoney, LedgerDecimal } from "../bet-money.ts";
import type { Currency } from "../bet-money.ts";
import { LedgerCurrency } from "../display/ledger-currency.ts";
import {
  formatBetMultiplier,
  formatExportDay,
  formatLedgerAmount,
  formatLedgerPercent,
} from "../display/ledger-format.ts";
import type { betStatusSchema } from "./bet-record.ts";
import { GameTable, gameTableFormSchema } from "./game-table.ts";
import { GameTemperature } from "./game-temperature.ts";
import type { GameTimeline } from "./game-timeline.ts";
import type { HistoryPage } from "./ledger-store.ts";
import type { LedgerReport, LedgerSummary } from "./ledger-report.ts";

/** The sign of an amount, so clients colour it without parsing money. */
export const ledgerToneSchema = z.enum(["profit", "loss", "even"]);
const toneSchema = ledgerToneSchema;
const tone = (value: string): z.infer<typeof toneSchema> => {
  const decimal = new LedgerDecimal(value);
  return decimal.isZero() ? "even" : decimal.isNegative() ? "loss" : "profit";
};

const metricsViewSchema = z.object({
  bets: z.string(),
  wagered: z.string(),
  returned: z.string(),
  pnl: z.string(),
  pnlTone: toneSchema,
  rtp: z.string(),
  hitRate: z.string(),
  profitableRate: z.string(),
  averageStake: z.string(),
  largestPayout: z.string(),
  maxMultiplier: z.string(),
});

/** Shown per form list (the dashboard's hot & cold cards). */
const formGamesShown = 3;

/**
 * The best-ranked games of one form (`GameTemperature.rank`): hot by highest observed RTP, cold by lowest. `count` is
 * every qualifying game; `games` holds only the first few.
 */
export const ledgerFormGamesSchema = z.object({
  count: z.number().int().nonnegative(),
  games: z.array(
    z.object({
      game: z.string(),
      provider: z.string(),
      rtp: z.string(),
      bets: z.string(),
      /** Bets with any positive payout, including returns smaller than the stake. */
      hitRate: z.string(),
    }),
  ),
});

/**
 * A chart's value axis: the lowest and highest values drawn, which always include the baseline (break-even: zero
 * profit, 100% RTP). The floats place things; the labels are the exact values formatted.
 */
export const ledgerChartAxisSchema = z.object({
  low: z.number(),
  high: z.number(),
  baseline: z.number(),
  lowLabel: z.string(),
  highLabel: z.string(),
  baselineLabel: z.string(),
});
export type LedgerChartAxis = z.infer<typeof ledgerChartAxisSchema>;

/**
 * A report ready to show (`/api/report/view`): every amount formatted by the service in the report's display currency,
 * so clients never compute money. Chart points carry an approximate float only for drawing.
 */
export const ledgerReportViewSchema = z.object({
  currency: z.string(),
  /** How amounts were valued, in words. */
  valuation: z.string(),
  coverage: z.object({
    records: z.string(),
    from: z.string().nullable(),
    to: z.string().nullable(),
  }),
  summary: metricsViewSchema.extend({
    games: z.string(),
    providers: z.string(),
    pending: z.number().int().nonnegative(),
    rollback: z.number().int().nonnegative(),
  }),
  games: z.array(
    metricsViewSchema.extend({
      game: z.string(),
      provider: z.string(),
      lastPlayed: z.string(),
      /** Hot, cold, break-even, small sample or unsettled (`GameTemperature`). */
      form: z.string(),
      formKey: gameTableFormSchema.exclude(["all"]),
      /** The row's ascending position per sortable column, computed from exact amounts. */
      ranks: z.object({
        game: z.number().int().nonnegative(),
        bets: z.number().int().nonnegative(),
        wagered: z.number().int().nonnegative(),
        pnl: z.number().int().nonnegative(),
        rtp: z.number().int().nonnegative(),
        lastPlayed: z.number().int().nonnegative(),
      }),
    }),
  ),
  /** Completed bets per export day, oldest first. */
  series: z.array(
    z.object({
      date: z.string(),
      label: z.string(),
      bets: z.string(),
      wagered: z.string(),
      returned: z.string(),
      pnl: z.string(),
      pnlTone: toneSchema,
      cumulativePnl: z.string(),
      cumulativeTone: toneSchema,
      rtp: z.string(),
      /** Approximate, for chart coordinates only. */
      pnlValue: z.number(),
      cumulativeValue: z.number(),
      /** `null` when the day wagered nothing. */
      rtpValue: z.number().nullable(),
    }),
  ),
  /** Value axes per overview chart mode, each spanning its points and baseline. */
  axes: z.object({
    cumulative: ledgerChartAxisSchema,
    daily: ledgerChartAxisSchema,
    rtp: ledgerChartAxisSchema,
  }),
  /** Historical form over the selected period; never a prediction of the next spin. */
  temperature: z.object({
    /** Completed bets a game needs before it is called hot or cold. */
    minimumBets: z.number().int().positive(),
    /** Games below that sample size. */
    smallSamples: z.number().int().nonnegative(),
    hot: ledgerFormGamesSchema,
    cold: ledgerFormGamesSchema,
  }),
});
export type LedgerReportView = z.infer<typeof ledgerReportViewSchema>;

/**
 * Exact totals per bet currency (`/api/currencies/view`), each in its own currency with no conversion, so they need no
 * reference rates. The bet-currency filter does not apply; the other report filters do.
 */
export const ledgerCurrencyTotalsViewSchema = z.object({
  currencies: z.array(
    z.object({
      currency: z.string(),
      /** Every matching record, including pending and rolled-back bets. */
      records: z.string(),
      completed: z.string(),
      wagered: z.string(),
      returned: z.string(),
      pnl: z.string(),
      pnlTone: toneSchema,
      rtp: z.string(),
      /** The latest record's export day, or "—". */
      latest: z.string(),
    }),
  ),
});
export type LedgerCurrencyTotalsView = z.infer<typeof ledgerCurrencyTotalsViewSchema>;

/** The game table as a CSV file with exact amounts (`/api/report/games/export`), for the client to save. */
export const ledgerGameExportSchema = z.object({
  fileName: z.string(),
  csv: z.string(),
});
export type LedgerGameExport = z.infer<typeof ledgerGameExportSchema>;

/** One completed bet of a game timeline, with running totals from the start of the selected period. */
export const ledgerTimelineCheckpointSchema = z.object({
  bet: z.string(),
  at: z.string(),
  runningPnl: z.string(),
  runningPnlTone: toneSchema,
  betPnl: z.string(),
  betPnlTone: toneSchema,
  runningRtp: z.string(),
  runningWagered: z.string(),
  runningReturned: z.string(),
});

/**
 * One game's bet-by-bet timeline ready to show (`/api/game-timeline/view`). Points carry approximate floats for chart
 * coordinates only; the first and last checkpoints are formatted for labels.
 */
export const ledgerGameTimelineViewSchema = z.object({
  game: z.string(),
  provider: z.string(),
  currency: z.string(),
  valuation: z.string(),
  totalBets: z.number().int().nonnegative(),
  fromBet: z.number().int().nonnegative(),
  toBet: z.number().int().nonnegative(),
  /** The shown bet range in words, including whether large windows were sampled to real extrema. */
  range: z.string(),
  points: z.array(
    z.object({
      sequence: z.number().int().positive(),
      runningPnl: z.number(),
      betPnl: z.number(),
      runningRtp: z.number(),
    }),
  ),
  first: ledgerTimelineCheckpointSchema.nullable(),
  last: ledgerTimelineCheckpointSchema.nullable(),
});
export type LedgerGameTimelineView = z.infer<typeof ledgerGameTimelineViewSchema>;

/** One page of source bets ready to show (`/api/history/view`), in each bet's own currency. */
export const ledgerHistoryViewSchema = z.object({
  rows: z.array(
    z.object({
      id: z.string(),
      game: z.string(),
      provider: z.string(),
      currency: z.string(),
      stake: z.string(),
      payout: z.string(),
      /** "—" unless the bet is complete: pending and rolled-back bets have no settled result. */
      multiplier: z.string(),
      pnl: z.string(),
      pnlTone: toneSchema,
      status: z.string(),
      statusLabel: z.string(),
      at: z.string(),
    }),
  ),
  total: z.number().int().nonnegative(),
  page: z.number().int().positive(),
  pageSize: z.number().int().positive(),
});
export type LedgerHistoryView = z.infer<typeof ledgerHistoryViewSchema>;

type Metrics = LedgerReport["summary"];

const count = (value: number) => formatLedgerAmount(value, 0);

const valuationText = (valuation: LedgerReport["valuation"]) =>
  valuation.kind === "native"
    ? `Native ${valuation.currency} amounts`
    : `Valued in ${valuation.currency} from USD reference rates (${valuation.providers.join(", ") || "no rates needed"})`;

const formGames = (
  games: LedgerReport["games"],
  temperature: "hot" | "cold",
): z.infer<typeof ledgerFormGamesSchema> => {
  const ranked = GameTemperature.rank(games, temperature);
  return {
    count: ranked.length,
    games: ranked.slice(0, formGamesShown).map((game) => ({
      game: game.game,
      provider: game.provider,
      rtp: formatLedgerPercent(game.rtp),
      bets: count(game.betCount),
      hitRate: formatLedgerPercent(game.hitRate),
    })),
  };
};

/** A money axis over exact display amounts, from zero. */
const moneyAxis = (
  values: readonly string[],
  money: (value: string) => string,
): LedgerChartAxis => {
  const zero = new LedgerDecimal(0);
  const low = values.reduce((least, value) => LedgerDecimal.min(least, value), zero);
  const high = values.reduce((most, value) => LedgerDecimal.max(most, value), zero);
  return {
    low: low.toNumber(),
    high: high.toNumber(),
    baseline: 0,
    lowLabel: money(low.toFixed(4)),
    highLabel: money(high.toFixed(4)),
    baselineLabel: money(zero.toFixed(4)),
  };
};

/** An RTP axis from 100% (break-even); days that wagered nothing are skipped. */
const rtpAxis = (values: readonly (number | null)[]): LedgerChartAxis => {
  const known = values.filter((value) => value !== null);
  const low = Math.min(100, ...known);
  const high = Math.max(100, ...known);
  return {
    low,
    high,
    baseline: 100,
    lowLabel: formatLedgerPercent(low),
    highLabel: formatLedgerPercent(high),
    baselineLabel: formatLedgerPercent(100),
  };
};

const statusLabels = {
  complete: "Complete",
  pending: "Pending",
  rollback: "Rolled back",
} as const satisfies Record<z.infer<typeof betStatusSchema>, string>;

export const LedgerView = {
  report(report: LedgerReport): LedgerReportView {
    const currency: Currency = report.valuation.currency;
    const ranks = GameTable.ranks(report.games);
    const money = (value: string) => LedgerCurrency.format(value, currency);
    const metrics = (row: Metrics | LedgerReport["games"][number]) => ({
      bets: count(row.betCount),
      wagered: money(row.wagered),
      returned: money(row.returned),
      pnl: money(row.pnl),
      pnlTone: tone(row.pnl),
      rtp: formatLedgerPercent(row.rtp),
      hitRate: formatLedgerPercent(row.hitRate),
      profitableRate: formatLedgerPercent(row.profitableRate),
      averageStake: money(row.averageStake),
      largestPayout: money(row.largestPayout),
      maxMultiplier: formatBetMultiplier(String(row.maxMultiplier)),
    });
    return ledgerReportViewSchema.parse({
      currency: LedgerCurrency.label(currency),
      valuation: valuationText(report.valuation),
      coverage: {
        records: count(report.coverage.records),
        from: report.coverage.from,
        to: report.coverage.to,
      },
      summary: {
        ...metrics(report.summary),
        games: count(report.summary.gameCount),
        providers: count(report.summary.providerCount),
        pending: report.summary.pendingCount,
        rollback: report.summary.rollbackCount,
      },
      games: report.games.map((game, index) => ({
        ...metrics(game),
        game: game.game,
        provider: game.provider,
        lastPlayed: game.lastPlayed,
        form: GameTemperature.label(GameTemperature.classify(game)),
        formKey: GameTemperature.classify(game),
        ranks: ranks[index],
      })),
      series: report.series.map((point) => ({
        date: point.date,
        label: formatExportDay(point.date),
        bets: count(point.betCount),
        wagered: money(point.wagered),
        returned: money(point.returned),
        pnl: money(point.pnl),
        pnlTone: tone(point.pnl),
        cumulativePnl: money(point.cumulativePnl),
        cumulativeTone: tone(point.cumulativePnl),
        rtp: formatLedgerPercent(point.rtp),
        pnlValue: new LedgerDecimal(point.pnl).toNumber(),
        cumulativeValue: new LedgerDecimal(point.cumulativePnl).toNumber(),
        rtpValue: point.rtp,
      })),
      axes: {
        cumulative: moneyAxis(
          report.series.map((point) => point.cumulativePnl),
          money,
        ),
        daily: moneyAxis(
          report.series.map((point) => point.pnl),
          money,
        ),
        rtp: rtpAxis(report.series.map((point) => point.rtp)),
      },
      temperature: {
        minimumBets: GameTemperature.minimumBets,
        smallSamples: report.games.filter(
          (game) => GameTemperature.classify(game) === "small-sample",
        ).length,
        hot: formGames(report.games, "hot"),
        cold: formGames(report.games, "cold"),
      },
    });
  },
  /** Native per-currency summaries (`ProfileReport.currencies`), each formatted in its own currency. */
  currencies(currencies: readonly LedgerSummary[]): LedgerCurrencyTotalsView {
    return ledgerCurrencyTotalsViewSchema.parse({
      currencies: currencies.map((report) => {
        const currency: Currency = report.valuation.currency;
        const money = (value: string) => LedgerCurrency.format(value, currency);
        return {
          currency,
          records: count(report.coverage.records),
          completed: count(report.summary.betCount),
          wagered: money(report.summary.wagered),
          returned: money(report.summary.returned),
          pnl: money(report.summary.pnl),
          pnlTone: tone(report.summary.pnl),
          rtp: formatLedgerPercent(report.summary.rtp),
          latest: report.coverage.to ? formatExportDay(report.coverage.to) : "—",
        };
      }),
    });
  },
  timeline(timeline: GameTimeline): LedgerGameTimelineView {
    const currency: Currency = timeline.valuation.currency;
    const money = (value: string) => LedgerCurrency.format(value, currency);
    const checkpoint = (point: GameTimeline["points"][number] | undefined) =>
      point
        ? {
            bet: `#${count(point.sequence)}`,
            at: point.createdAt,
            runningPnl: money(point.runningPnl),
            runningPnlTone: tone(point.runningPnl),
            betPnl: money(point.betPnl),
            betPnlTone: tone(point.betPnl),
            runningRtp: formatLedgerPercent(point.runningRtp),
            runningWagered: money(point.runningWagered),
            runningReturned: money(point.runningReturned),
          }
        : null;
    const sampled =
      timeline.sampling === "extrema"
        ? ` ${count(timeline.points.length)} sampled checkpoints.`
        : "";
    return ledgerGameTimelineViewSchema.parse({
      game: timeline.game,
      provider: timeline.provider,
      currency: LedgerCurrency.label(currency),
      valuation: valuationText(timeline.valuation),
      totalBets: timeline.totalBets,
      fromBet: timeline.fromBet,
      toBet: timeline.toBet,
      range: timeline.totalBets
        ? `Bets ${count(timeline.fromBet)}–${count(timeline.toBet)} of ${count(timeline.totalBets)}.${sampled}`
        : "No completed bets in this selection.",
      points: timeline.points.map((point) => ({
        sequence: point.sequence,
        runningPnl: new LedgerDecimal(point.runningPnl).toNumber(),
        betPnl: new LedgerDecimal(point.betPnl).toNumber(),
        runningRtp: point.runningRtp,
      })),
      first: checkpoint(timeline.points[0]),
      last: checkpoint(timeline.points.at(-1)),
    });
  },
  history(page: HistoryPage): LedgerHistoryView {
    return ledgerHistoryViewSchema.parse({
      rows: page.rows.map((bet) => {
        const pnl = BetMoney.decimal(bet.payoutUnits)
          .minus(BetMoney.decimal(bet.amountUnits))
          .toString();
        const settled = bet.status === "complete";
        return {
          id: bet.id,
          game: bet.game,
          provider: bet.provider,
          currency: bet.currency,
          stake: LedgerCurrency.format(BetMoney.text(bet.amountUnits), bet.currency),
          payout: LedgerCurrency.format(BetMoney.text(bet.payoutUnits), bet.currency),
          multiplier: settled ? formatBetMultiplier(bet.multiplier) : "—",
          pnl: settled ? LedgerCurrency.format(pnl, bet.currency) : "—",
          pnlTone: settled ? tone(pnl) : "even",
          status: bet.status,
          statusLabel: statusLabels[bet.status],
          at: bet.createdAt,
        };
      }),
      total: page.total,
      page: page.page,
      pageSize: page.pageSize,
    });
  },
} as const;
