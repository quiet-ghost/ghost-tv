import { BetMoney, LedgerDecimal } from "../bet-money";
import type { BonusHunt } from "./bonus-hunt";
import { BonusHuntFx } from "./bonus-hunt-fx";

type HuntExtreme = { readonly entryId: string; readonly game: string; readonly value: string };
type HuntExtremes = {
  highestWin: HuntExtreme | null;
  highestMultiplier: HuntExtreme | null;
  lowestMultiplier: HuntExtreme | null;
};
/** Exact hunt totals, break-even, and forecasts share the same pinned valuation in every screen. */
export const BonusHuntReport = {
  build(hunt: BonusHunt) {
    let winnings = new LedgerDecimal(0);
    let pendingStakes = new LedgerDecimal(0);
    let totalX = new LedgerDecimal(0);
    let pendingEstimate = new LedgerDecimal(0);
    let totalEstimate = new LedgerDecimal(0);
    let opened = 0;
    let forecastsReady = true;
    let pendingForecastsReady = true;
    const extremes: HuntExtremes = {
      highestWin: null,
      highestMultiplier: null,
      lowestMultiplier: null,
    };
    const missingCurrencies = BonusHuntFx.missing(hunt);
    const rows = hunt.entries.map((entry) => {
      const factor = BonusHuntFx.factor(hunt, entry.currency);
      const stake = factor ? BetMoney.decimal(entry.stakeUnits).mul(factor) : null;
      const expected =
        stake && entry.forecast.kind !== "unavailable" ? stake.mul(entry.forecast.expectedX) : null;
      if (expected) totalEstimate = totalEstimate.plus(expected);
      else forecastsReady = false;
      if (entry.result.kind === "unopened") {
        if (stake) pendingStakes = pendingStakes.plus(stake);
        if (expected) pendingEstimate = pendingEstimate.plus(expected);
        else pendingForecastsReady = false;
        return {
          id: entry.id,
          stake: stake?.toString() ?? null,
          payout: null,
          multiplier: null,
          expectedPayout: expected?.toString() ?? null,
        };
      }
      opened += 1;
      const multiplier = new LedgerDecimal(entry.result.payoutUnits).div(entry.stakeUnits);
      const payout = factor ? BetMoney.decimal(entry.result.payoutUnits).mul(factor) : null;
      totalX = totalX.plus(multiplier);
      const multiExtreme = {
        entryId: entry.id,
        game: entry.game.title,
        value: multiplier.toString(),
      };
      if (!extremes.highestMultiplier || multiplier.gt(extremes.highestMultiplier.value))
        extremes.highestMultiplier = multiExtreme;
      if (!extremes.lowestMultiplier || multiplier.lt(extremes.lowestMultiplier.value))
        extremes.lowestMultiplier = multiExtreme;
      if (payout) {
        winnings = winnings.plus(payout);
        if (!extremes.highestWin || payout.gt(extremes.highestWin.value))
          extremes.highestWin = {
            entryId: entry.id,
            game: entry.game.title,
            value: payout.toString(),
          };
      }
      return {
        id: entry.id,
        stake: stake?.toString() ?? null,
        payout: payout?.toString() ?? null,
        multiplier: multiplier.toFixed(4),
        expectedPayout: expected?.toString() ?? null,
      };
    });
    const remaining = hunt.entries.length - opened;
    const target = BetMoney.decimal(hunt.startTargetUnits);
    const gap = LedgerDecimal.max(target.minus(winnings), 0);
    const valued = missingCurrencies.length === 0;
    const projected =
      valued && pendingForecastsReady && hunt.entries.length
        ? winnings.plus(pendingEstimate)
        : null;
    const projectedGap = projected ? LedgerDecimal.max(target.minus(projected), 0) : null;
    const more = projectedGap?.isZero()
      ? new LedgerDecimal(0)
      : projectedGap && forecastsReady && totalEstimate.gt(0)
        ? projectedGap.div(totalEstimate.div(hunt.entries.length)).ceil()
        : null;
    return {
      rows,
      opened,
      remaining,
      missingCurrencies,
      winnings: valued ? winnings.toFixed(4) : null,
      pnl: valued ? winnings.minus(target).toFixed(4) : null,
      breakEven: valued ? gap.toFixed(4) : null,
      requiredAverage: valued && remaining ? gap.div(remaining).toFixed(4) : null,
      requiredX:
        valued && remaining && pendingStakes.gt(0) ? gap.div(pendingStakes).toFixed(4) : null,
      currentAverage: valued && opened ? winnings.div(opened).toFixed(4) : null,
      totalX: totalX.toFixed(4),
      currentAverageX: opened ? totalX.div(opened).toFixed(4) : null,
      highestWin: valued ? extremes.highestWin : null,
      highestMultiplier: extremes.highestMultiplier,
      lowestMultiplier: extremes.lowestMultiplier,
      projectedWinnings: projected?.toFixed(4) ?? null,
      projectedPnl: projected ? projected.minus(target).toFixed(4) : null,
      additionalBonuses: more?.toFixed(0) ?? null,
      recoveryPercent:
        valued && target.gt(0)
          ? LedgerDecimal.min(winnings.div(target).mul(100), 100).toNumber()
          : 0,
    };
  },
} as const;
/** Derived report values remain decimal strings; only the decorative progress width is a float. */
export type BonusHuntReport = ReturnType<typeof BonusHuntReport.build>;
