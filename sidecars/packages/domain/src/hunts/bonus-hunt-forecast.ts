import { LedgerDecimal } from "../bet-money";
import { BonusHunt } from "./bonus-hunt";
import type { BonusBadge, BonusEntry, BonusForecast } from "./bonus-hunt";

/** Personal bonus forecasts match an exact game identity and badge; ordinary spins are excluded. */
export const BonusHuntForecast = {
  baseline(
    samples: readonly BonusEntry[],
    badge: BonusBadge,
    fallback: string | null,
    now: string,
  ): BonusForecast {
    const matching = samples.filter(
      (entry) =>
        entry.result.kind === "opened" &&
        BonusHunt.badgeKey(entry.badge) === BonusHunt.badgeKey(badge),
    );
    if (!matching.length)
      return fallback === null
        ? { kind: "unavailable" }
        : { kind: "fallback", expectedX: fallback };
    const sum = matching.reduce(
      (total, entry) =>
        entry.result.kind === "opened"
          ? total.plus(new LedgerDecimal(entry.result.payoutUnits).div(entry.stakeUnits))
          : total,
      new LedgerDecimal(0),
    );
    return {
      kind: "history",
      expectedX: sum.div(matching.length).toFixed(8),
      samples: matching.length,
      asOf: now,
    };
  },
} as const;
