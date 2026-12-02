import { expect, it } from "bun:test";
import { betRecordSchema } from "./bet-record";
import { GameTimeline, gameTimelineSchema } from "./game-timeline";
import { GameTimelineFilter } from "./ledger-query";

it("retains real peaks and troughs in long histories and restores every bet when zoomed", () => {
  const bets = Array.from({ length: 4000 }, (_, index) =>
    betRecordSchema.parse({
      id: `bet-${String(index + 1).padStart(6, "0")}`,
      game: "Slot",
      provider: "Hacksaw",
      amountUnits: 10000,
      payoutUnits: index === 1499 ? 100000000 : 0,
      multiplier: index === 1499 ? "10000" : "0",
      currency: "USD",
      status: "complete",
      createdAt: "2026-09-16 10:00:00",
      updatedAt: "2026-09-16 10:00:01",
    }),
  );
  const filter = GameTimelineFilter.schema.parse({ game: "Slot", provider: "Hacksaw" });
  const result = GameTimeline.build(bets, filter, []);
  if (!result.ok) throw new Error(result.error.message);
  gameTimelineSchema.parse(result.value);
  expect(result.value.sampling).toBe("extrema");
  expect(result.value.points.length).toBeLessThanOrEqual(1500);
  expect(result.value.points[0]?.sequence).toBe(1);
  expect(result.value.points.at(-1)).toMatchObject({
    sequence: 4000,
    runningPnl: "6000.0000",
    runningRtp: 250,
  });
  expect(result.value.points.find((point) => point.sequence === 1499)?.runningPnl).toBe(
    "-1499.0000",
  );
  expect(result.value.points.find((point) => point.sequence === 1500)?.runningPnl).toBe(
    "8500.0000",
  );
  const zoom = GameTimeline.build(
    bets,
    GameTimelineFilter.schema.parse({ ...filter, fromBet: 1490, toBet: 1510 }),
    [],
  );
  if (!zoom.ok) throw new Error(zoom.error.message);
  expect(zoom.value.sampling).toBe("all-bets");
  expect(zoom.value.points).toHaveLength(21);
  expect(zoom.value.points[0]).toMatchObject({ sequence: 1490, runningPnl: "-1490.0000" });
});
