import { expect, it } from "bun:test";
import { GameTemperature } from "./game-temperature";
import { LedgerReport, reportBucketSchema } from "./ledger-report";
import type { ReportBucket } from "./ledger-report";
import { FxQuote, FxReport } from "../fx/fx-report";

function gameBucket(
  game: string,
  provider: string,
  betCount: number,
  amountUnits: number,
  payoutUnits: number,
  status: ReportBucket["status"] = "complete",
): ReportBucket {
  return reportBucketSchema.parse({
    game,
    provider,
    betCount,
    amountUnits,
    payoutUnits,
    status,
    currency: "USD",
    date: "2026-09-16",
    maxPayoutUnits: payoutUnits / betCount,
    payoutCount: payoutUnits > 0 ? betCount : 0,
    profitableCount: payoutUnits > amountUnits ? betCount : 0,
    maxMultiplier: payoutUnits / amountUnits,
    firstAt: "2026-09-16 10:00:00",
    lastAt: "2026-09-16 11:00:00",
  });
}

it("labels stake-weighted settled results and keeps small or unsettled samples unclassified", () => {
  const report = LedgerReport.native(
    [
      gameBucket("Weighted", "Studio", 49, 490_000, 980_000),
      gameBucket("Weighted", "Studio", 1, 990_000, 0),
      gameBucket("Small", "Studio", 49, 490_000, 980_000),
      gameBucket("Small", "Studio", 100, 1_000_000, 0, "pending"),
      gameBucket("Hot", "Studio", 50, 500_000, 1_000_000),
      gameBucket("Hot", "Studio", 100, 100_000_000, 0, "rollback"),
      gameBucket("Even", "Studio", 50, 500_000, 500_000),
      gameBucket("Pending", "Studio", 100, 1_000_000, 0, "pending"),
    ],
    "USD",
  );
  const labels = new Map(report.games.map((game) => [game.game, GameTemperature.classify(game)]));
  expect(labels.get("Weighted")).toBe("cold");
  expect(labels.get("Small")).toBe("small-sample");
  expect(labels.get("Hot")).toBe("hot");
  expect(labels.get("Even")).toBe("break-even");
  expect(labels.get("Pending")).toBe("unsettled");
});

it("ranks hot and cold games separately without merging providers or mutating the report", () => {
  const report = LedgerReport.native(
    [
      gameBucket("Same title", "Studio A", 50, 500_000, 1_000_000),
      gameBucket("Same title", "Studio B", 50, 500_000, 0),
      gameBucket("Warm", "Studio A", 50, 500_000, 750_000),
      gameBucket("Cool", "Studio A", 50, 500_000, 250_000),
    ],
    "USD",
  );
  const originalOrder = [...report.games];
  expect(
    GameTemperature.rank(report.games, "hot").map((game) => [game.game, game.provider]),
  ).toEqual([
    ["Same title", "Studio A"],
    ["Warm", "Studio A"],
  ]);
  expect(
    GameTemperature.rank(report.games, "cold").map((game) => [game.game, game.provider]),
  ).toEqual([
    ["Same title", "Studio B"],
    ["Cool", "Studio A"],
  ]);
  expect(report.games).toEqual(originalOrder);
  expect(GameTemperature.rank([], "hot")).toEqual([]);
});

it("keeps labels across display currencies even when displayed profit rounds to zero", () => {
  const rows = [gameBucket("Narrow gain", "Studio", 50, 500_000, 500_050)];
  const quotes = [
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "JPY",
      date: "2026-09-16",
      usdRate: "0.000001",
      fetchedAt: "2026-09-16T12:00:00Z",
    }),
  ];
  const report = FxReport.build(rows, "JPY", quotes);
  if (!report.ok) throw new Error(report.error.message);
  const game = report.value.games[0];
  if (!game) throw new Error("Expected the settled game in the report.");
  expect(game.pnl).toBe("0.0000");
  expect(GameTemperature.classify(game)).toBe("hot");
});
