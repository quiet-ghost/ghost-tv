import type { Decimal } from "decimal.js";
import { z } from "zod";
import { BetMoney, currencySchema, LedgerDecimal, ledgerMoneyTextSchema } from "../bet-money";
import type { Currency } from "../bet-money";
import { exportTimestampSchema } from "./bet-record";
import type { BetRecord } from "./bet-record";
import { FxReport } from "../fx/fx-report";
import type { FxQuote, FxStore } from "../fx/fx-report";
import { LedgerProfile } from "../ledger-profile";
import type { LedgerProfileId } from "../ledger-profile";
import { GameTimelineFilter, ReportFilter } from "./ledger-query";
import { ledgerReportSchema } from "./ledger-report";
import type { LedgerReport } from "./ledger-report";
import { LedgerResult } from "../ledger-result";
import type { LedgerStore } from "./ledger-store";
import { LedgerCache } from "../ledger-cache";
import { FxProvider } from "../fx/fx-provider";

const maxPoints = 1500;

/** Every plotted point is an actual completed bet, with exact decimal-text money and prefix ratios. */
export const gameTimelinePointSchema = z.object({
  sequence: z.number().int().positive(),
  betId: z.string().min(1),
  createdAt: exportTimestampSchema,
  originalCurrency: currencySchema,
  originalStake: ledgerMoneyTextSchema,
  originalPayout: ledgerMoneyTextSchema,
  stake: ledgerMoneyTextSchema,
  payout: ledgerMoneyTextSchema,
  betPnl: ledgerMoneyTextSchema,
  runningWagered: ledgerMoneyTextSchema,
  runningReturned: ledgerMoneyTextSchema,
  runningPnl: ledgerMoneyTextSchema,
  runningRtp: z.number().nonnegative(),
  netReturnPercent: z.number(),
});

/** Money is projected to the chosen display currency; ratios remain on the historical USD basis. */
export type GameTimelinePoint = Readonly<z.infer<typeof gameTimelinePointSchema>>;

/** Sampling is explicit; narrowing the bet range recovers every point in small windows. */
export const gameTimelineSchema = ledgerReportSchema.pick({ valuation: true }).extend({
  game: z.string(),
  provider: z.string(),
  totalBets: z.number().int().nonnegative(),
  fromBet: z.number().int().nonnegative(),
  toBet: z.number().int().nonnegative(),
  sampling: z.enum(["all-bets", "extrema"]),
  points: z.array(gameTimelinePointSchema).max(maxPoints),
});

/** A chronological, profile-scoped timeline for one game and date period. */
export type GameTimeline = z.infer<typeof gameTimelineSchema>;

type TimelineSnapshot = {
  readonly bet: BetRecord;
  readonly sequence: number;
  readonly stakeUsd: Decimal;
  readonly payoutUsd: Decimal;
  readonly wageredUsd: Decimal;
  readonly returnedUsd: Decimal;
  readonly pnlUsd: number;
  readonly betPnlUsd: number;
  readonly rtp: number;
  readonly netReturn: number;
};

function bucketExtrema(bucket: readonly TimelineSnapshot[]): TimelineSnapshot[] {
  const first = bucket[0];
  const last = bucket.at(-1);
  if (!first || !last) return [];
  const picked = new Map([
    [first.sequence, first],
    [last.sequence, last],
  ]);
  for (const metric of ["pnlUsd", "betPnlUsd", "rtp"] as const) {
    let minimum = first;
    let maximum = first;
    for (const point of bucket) {
      if (point[metric] < minimum[metric]) minimum = point;
      if (point[metric] > maximum[metric]) maximum = point;
    }
    picked.set(minimum.sequence, minimum);
    picked.set(maximum.sequence, maximum);
  }
  return [...picked.values()].toSorted((a, b) => a.sequence - b.sequence);
}

function projectPoint(snapshot: TimelineSnapshot, displayFactor: Decimal): GameTimelinePoint {
  return {
    sequence: snapshot.sequence,
    betId: snapshot.bet.id,
    createdAt: snapshot.bet.createdAt,
    originalCurrency: snapshot.bet.currency,
    originalStake: BetMoney.text(snapshot.bet.amountUnits),
    originalPayout: BetMoney.text(snapshot.bet.payoutUnits),
    stake: snapshot.stakeUsd.mul(displayFactor).toFixed(4),
    payout: snapshot.payoutUsd.mul(displayFactor).toFixed(4),
    betPnl: snapshot.payoutUsd.minus(snapshot.stakeUsd).mul(displayFactor).toFixed(4),
    runningWagered: snapshot.wageredUsd.mul(displayFactor).toFixed(4),
    runningReturned: snapshot.returnedUsd.mul(displayFactor).toFixed(4),
    runningPnl: snapshot.returnedUsd.minus(snapshot.wageredUsd).mul(displayFactor).toFixed(4),
    runningRtp: snapshot.rtp,
    netReturnPercent: snapshot.netReturn,
  };
}

type TimelinePrefix = {
  snapshots: TimelineSnapshot[];
  nativeUsd: boolean;
  rateDates: readonly string[];
  providers: readonly FxProvider[];
  displayQuotes: ReadonlyMap<Currency, FxQuote>;
  windows: LedgerCache<TimelineSnapshot[]>;
};

function prepareTimeline(
  records: readonly BetRecord[],
  quotes: readonly FxQuote[],
): LedgerResult<TimelinePrefix> {
  const bets = records
    .filter((bet) => bet.status === "complete")
    .toSorted((a, b) =>
      a.createdAt === b.createdAt
        ? a.id === b.id
          ? 0
          : a.id < b.id
            ? -1
            : 1
        : a.createdAt < b.createdAt
          ? -1
          : 1,
    );
  if (bets.length > GameTimelineFilter.maxBets)
    return LedgerResult.error(
      "invalid_input",
      "Narrow the date range to at most 100,000 completed bets for this game timeline.",
    );
  const prepared = FxReport.prepare(
    bets.map((bet) => ({
      currency: bet.currency,
      date: bet.createdAt.slice(0, 10),
      status: bet.status,
    })),
    "USD",
    quotes,
  );
  if (!prepared.ok) return prepared;
  const { factors, rateDates } = prepared.value;
  const snapshots: TimelineSnapshot[] = [];
  let wagered = new LedgerDecimal(0);
  let returned = new LedgerDecimal(0);
  for (const [index, bet] of bets.entries()) {
    const sequence = index + 1;
    const factor = factors.get(`${bet.createdAt.slice(0, 10)}:${bet.currency}`);
    if (!factor)
      throw new Error("Game timeline invariant failed: a prepared FX factor is missing.");
    const stakeUsd = BetMoney.decimal(bet.amountUnits).mul(factor);
    const payoutUsd = BetMoney.decimal(bet.payoutUnits).mul(factor);
    wagered = wagered.plus(stakeUsd);
    returned = returned.plus(payoutUsd);
    const ratio = returned.div(wagered);
    const snapshot: TimelineSnapshot = {
      bet,
      sequence,
      stakeUsd,
      payoutUsd,
      wageredUsd: wagered,
      returnedUsd: returned,
      pnlUsd: returned.minus(wagered).toNumber(),
      betPnlUsd: payoutUsd.minus(stakeUsd).toNumber(),
      rtp: ratio.mul(100).toNumber(),
      netReturn: ratio.minus(1).mul(100).toNumber(),
    };
    snapshots.push(snapshot);
  }
  const displayQuotes = new Map<Currency, FxQuote>();
  for (const quote of quotes) {
    if (quote.provider !== FxProvider.forCurrency(quote.currency)) continue;
    const previous = displayQuotes.get(quote.currency);
    if (!previous || quote.date >= previous.date) displayQuotes.set(quote.currency, quote);
  }
  return LedgerResult.ok({
    snapshots,
    nativeUsd: bets.every((bet) => bet.currency === "USD"),
    rateDates,
    providers: prepared.value.providers,
    displayQuotes,
    windows: LedgerCache.create<TimelineSnapshot[]>(
      8,
      maxPoints * 8,
      (points) => points.length + 1,
    ),
  });
}

function projectTimeline(
  prefix: TimelinePrefix,
  filter: GameTimelineFilter,
): LedgerResult<GameTimeline> {
  const totalBets = prefix.snapshots.length;
  if (!totalBets)
    return LedgerResult.ok({
      game: filter.game,
      provider: filter.provider,
      valuation: { kind: "native", currency: filter.currency },
      totalBets: 0,
      fromBet: 0,
      toBet: 0,
      sampling: "all-bets",
      points: [],
    });
  const fromBet = filter.fromBet;
  const toBet = filter.toBet ?? totalBets;
  if (fromBet > totalBets || toBet > totalBets)
    return LedgerResult.error(
      "invalid_input",
      `Choose bet numbers between 1 and ${totalBets}. Use All bets to reset the chart range.`,
    );
  const quote = prefix.displayQuotes.get(filter.currency);
  if (filter.currency !== "USD" && !quote)
    return LedgerResult.error(
      "missing_rates",
      `No cached USD/${filter.currency} display rate is available. Update reference rates or view USD. Bet history is preserved.`,
    );
  const display: LedgerReport["valuation"] =
    filter.currency === "USD" && prefix.nativeUsd
      ? { kind: "native", currency: "USD" }
      : {
          kind: "reference",
          currency: filter.currency,
          baseCurrency: "USD",
          providers: [
            ...new Set([
              ...prefix.providers,
              ...(filter.currency !== "USD" && quote ? [quote.provider] : []),
            ]),
          ].toSorted(),
          rateDates: [...prefix.rateDates],
          displayConversion:
            filter.currency !== "USD" && quote
              ? { kind: "quote", date: quote.date, usdRate: quote.usdRate }
              : { kind: "identity" },
        };
  const factor = new LedgerDecimal(filter.currency !== "USD" && quote ? quote.usdRate : 1);
  const windowSize = toBet - fromBet + 1;
  const sampled = windowSize > maxPoints;
  const key = `${fromBet}:${toBet}`;
  let selected = prefix.windows.get(key);
  if (!selected) {
    selected = [];
    const bucketSize = sampled ? Math.ceil(windowSize / Math.floor(maxPoints / 8)) : windowSize;
    for (let offset = fromBet - 1; offset < toBet; offset += bucketSize) {
      const bucket = prefix.snapshots.slice(offset, Math.min(toBet, offset + bucketSize));
      selected.push(...(sampled ? bucketExtrema(bucket) : bucket));
    }
    prefix.windows.set(key, selected);
  }
  return LedgerResult.ok({
    game: filter.game,
    provider: filter.provider,
    valuation: display,
    totalBets,
    fromBet,
    toBet,
    sampling: sampled ? "extrema" : "all-bets",
    points: selected.map((point) => projectPoint(point, factor)),
  });
}

type CachedTimeline = {
  records: readonly BetRecord[];
  quotes: readonly FxQuote[];
  prefix: TimelinePrefix;
};

/** Exact USD prefix totals are shared across zoom/display changes; only real extrema are sampled. */
export const GameTimeline = {
  build(
    records: readonly BetRecord[],
    filter: GameTimelineFilter,
    quotes: readonly FxQuote[],
  ): LedgerResult<GameTimeline> {
    const prepared = prepareTimeline(records, quotes);
    return prepared.ok ? projectTimeline(prepared.value, filter) : prepared;
  },
  create(store: LedgerStore, fx: FxStore) {
    const cache = LedgerCache.create<CachedTimeline>(
      8,
      150_000,
      (entry) => entry.records.length + entry.quotes.length + 1,
    );
    const identityQuotes: readonly FxQuote[] = [];
    return {
      async load(
        profileId: LedgerProfileId,
        filter: GameTimelineFilter,
      ): Promise<LedgerResult<GameTimeline>> {
        const records = await store.gameBets(LedgerProfile.ownerId(profileId), filter);
        if (!records.ok) return records;
        const key = JSON.stringify([profileId, ReportFilter.sourceKey(filter)]);
        const cached = cache.get(key);
        if (
          cached?.records === records.value &&
          cached.prefix.nativeUsd &&
          filter.currency === "USD"
        ) {
          return projectTimeline(cached.prefix, filter);
        }
        let quotes = identityQuotes;
        if (
          records.value.length &&
          !(filter.currency === "USD" && records.value.every((bet) => bet.currency === "USD"))
        ) {
          const loaded = await fx.readQuotes();
          if (!loaded.ok) return loaded;
          quotes = loaded.value;
        }
        if (cached?.records === records.value && cached.quotes === quotes)
          return projectTimeline(cached.prefix, filter);
        const prepared = prepareTimeline(records.value, quotes);
        if (!prepared.ok) return prepared;
        cache.set(key, { records: records.value, quotes, prefix: prepared.value });
        return projectTimeline(prepared.value, filter);
      },
    };
  },
} as const;
