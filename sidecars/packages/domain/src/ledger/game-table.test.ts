import { expect, it } from "bun:test";
import { GameTable } from "./game-table";
import { LedgerReport, reportBucketSchema } from "./ledger-report";

function bucket(
  game: string,
  provider: string,
  betCount: number,
  stakeUnits: number,
  payoutUnits: number,
) {
  return reportBucketSchema.parse({
    game,
    provider,
    betCount,
    amountUnits: stakeUnits,
    payoutUnits,
    status: "complete",
    currency: "USD",
    date: "2026-09-16",
    maxPayoutUnits: payoutUnits,
    payoutCount: payoutUnits > 0 ? betCount : 0,
    profitableCount: payoutUnits > stakeUnits ? betCount : 0,
    maxMultiplier: payoutUnits / stakeUnits,
    firstAt: "2026-09-16 10:00:00",
    lastAt: "2026-09-16 11:00:00",
  });
}

const report = LedgerReport.native(
  [
    // Exact amounts that differ only past float precision still order correctly.
    bucket("Alpha", "Studio", 60, 1_000_000, 2_000_000),
    bucket("beta", "Studio", 10, 100_000_000_000_001, 0),
    bucket("=SUM(A1)", "Studio, Ltd", 50, 500_000, 500_000),
  ],
  "USD",
);

it("ranks each column in ascending order with exact money comparisons", () => {
  const ranks = GameTable.ranks(report.games);
  const byGame = new Map(report.games.map((game, index) => [game.game, ranks[index]]));
  expect(byGame.get("beta")?.wagered).toBe(2);
  expect(byGame.get("beta")?.pnl).toBe(0);
  expect(byGame.get("Alpha")?.pnl).toBe(2);
  expect(byGame.get("beta")?.bets).toBe(0);
  // Text sorts ignore case.
  expect(byGame.get("Alpha")?.game).toBeLessThan(byGame.get("beta")?.game ?? -1);
});

it("filters by form and sorts in either direction", () => {
  const hot = GameTable.select(report.games, "hot", "game", "asc").map((game) => game.game);
  expect(hot).toEqual(["Alpha"]);
  const byProfit = GameTable.select(report.games, "all", "pnl", "desc").map((game) => game.game);
  expect(byProfit).toEqual(["Alpha", "=SUM(A1)", "beta"]);
});

it("exports exact amounts, quoting separators and neutralising formulas", () => {
  const rows = GameTable.csv(GameTable.select(report.games, "all", "pnl", "desc"), report.valuation)
    .trimEnd()
    .split("\r\n");
  expect(rows[0]).toBe(
    "Game,Provider,Currency,Valuation,Completed Bets,Wagered,Returned,Gaming PnL,Observed RTP %,Last Played (Export Time)",
  );
  expect(rows[1]).toBe(
    "Alpha,Studio,USD,native,60,100.0000,200.0000,100.0000,200,2026-09-16 11:00:00",
  );
  expect(rows[2]).toStartWith(`'=SUM(A1),"Studio, Ltd",USD,native,50,`);
});
