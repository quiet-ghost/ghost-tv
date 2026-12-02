import type { LedgerReport } from "./ledger-report";

type GameResult = LedgerReport["games"][number];
const minimumBets = 50;

/** Historical labels describe the selected period, never a game's next-spin odds. */
export type GameTemperature = "hot" | "cold" | "break-even" | "small-sample" | "unsettled";

/** The 50-bet display cutoff is a sample-size guard, not a statistical confidence claim. */
export const GameTemperature = {
  minimumBets,
  classify(game: GameResult): GameTemperature {
    if (game.betCount === 0 || game.rtp === null) return "unsettled";
    if (game.betCount < minimumBets) return "small-sample";
    if (game.rtp > 100) return "hot";
    if (game.rtp < 100) return "cold";
    return "break-even";
  },
  label(temperature: GameTemperature): string {
    return {
      hot: "Hot",
      cold: "Cold",
      "break-even": "Break-even",
      "small-sample": "Small sample",
      unsettled: "No settled bets",
    }[temperature];
  },
  rank(games: readonly GameResult[], temperature: "hot" | "cold"): GameResult[] {
    return games
      .filter((game) => GameTemperature.classify(game) === temperature)
      .toSorted((a, b) => {
        const difference = (b.rtp ?? 0) - (a.rtp ?? 0);
        return (
          (temperature === "hot" ? difference : -difference) ||
          b.betCount - a.betCount ||
          a.provider.localeCompare(b.provider) ||
          a.game.localeCompare(b.game)
        );
      });
  },
} as const;
