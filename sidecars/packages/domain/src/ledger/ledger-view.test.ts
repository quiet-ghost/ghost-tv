import { expect, it } from "bun:test";
import { betRecordSchema } from "./bet-record";
import { GameTimeline } from "./game-timeline";
import { GameTimelineFilter } from "./ledger-query";
import { LedgerReport, reportBucketSchema } from "./ledger-report";
import { LedgerView } from "./ledger-view";

const bucket = (
  date: string,
  amountUnits: number,
  payoutUnits: number,
  { game = "Gates", betCount = 2, currency = "USD" } = {},
) =>
  reportBucketSchema.parse({
    game,
    provider: "Pragmatic",
    currency,
    date,
    status: "complete",
    betCount,
    amountUnits,
    payoutUnits,
    maxPayoutUnits: payoutUnits,
    payoutCount: payoutUnits > 0 ? 1 : 0,
    profitableCount: payoutUnits > amountUnits ? 1 : 0,
    maxMultiplier: 12.5,
    firstAt: `${date} 10:00:00`,
    lastAt: `${date} 11:00:00`,
  });

it("formats the report in its currency, with a running chart series", () => {
  const report = LedgerReport.native(
    [bucket("2026-09-16", 100_000, 50_000), bucket("2026-09-17", 100_000, 250_000)],
    "USD",
  );
  const view = LedgerView.report(report);
  expect(view).toMatchObject({
    currency: "$ USD",
    valuation: "Native USD amounts",
    summary: { bets: "4", wagered: "$20.00", returned: "$30.00", pnl: "$10.00", pnlTone: "profit" },
  });
  expect(view.summary.rtp).toContain("150");
  expect(view.games).toHaveLength(1);
  expect(view.series.map((point) => [point.date, point.cumulativeValue])).toEqual([
    ["2026-09-16", -5],
    ["2026-09-17", 10],
  ]);
  expect(view.series[1]).toMatchObject({
    label: "Sep 17",
    bets: "2",
    wagered: "$10.00",
    returned: "$25.00",
    pnl: "$15.00",
    pnlTone: "profit",
    cumulativePnl: "$10.00",
    rtp: "250.00%",
    pnlValue: 15,
    rtpValue: 250,
  });
  expect(view.axes).toEqual({
    cumulative: {
      low: -5,
      high: 10,
      baseline: 0,
      lowLabel: "−$5.00",
      highLabel: "$10.00",
      baselineLabel: "$0.00",
    },
    daily: {
      low: -5,
      high: 15,
      baseline: 0,
      lowLabel: "−$5.00",
      highLabel: "$15.00",
      baselineLabel: "$0.00",
    },
    rtp: {
      low: 50,
      high: 250,
      baseline: 100,
      lowLabel: "50.00%",
      highLabel: "250.00%",
      baselineLabel: "100.00%",
    },
  });
});

it("keeps every axis at its baseline without completed bets", () => {
  const { axes } = LedgerView.report(LedgerReport.native([], "USD"));
  expect([axes.cumulative.low, axes.cumulative.high, axes.cumulative.highLabel]).toEqual([
    0,
    0,
    "$0.00",
  ]);
  expect([axes.rtp.low, axes.rtp.high]).toEqual([100, 100]);
});

it("ranks hot and cold games past the sample-size cutoff", () => {
  const report = LedgerReport.native(
    [
      bucket("2026-09-16", 500_000, 1_000_000, { game: "Hot one", betCount: 50 }),
      bucket("2026-09-16", 500_000, 600_000, { game: "Warm one", betCount: 60 }),
      bucket("2026-09-16", 500_000, 100_000, { game: "Cold one", betCount: 50 }),
      bucket("2026-09-16", 500_000, 5_000_000, { game: "Lucky few", betCount: 3 }),
    ],
    "USD",
  );
  const { temperature } = LedgerView.report(report);
  expect(temperature.minimumBets).toBe(50);
  expect(temperature.smallSamples).toBe(1);
  expect(temperature.hot.count).toBe(2);
  expect(temperature.hot.games.map((game) => [game.game, game.rtp, game.bets])).toEqual([
    ["Hot one", "200.00%", "50"],
    ["Warm one", "120.00%", "60"],
  ]);
  expect(temperature.cold.games.map((game) => game.game)).toEqual(["Cold one"]);
});

it("formats native currency totals in each currency, without conversion", () => {
  const usd = LedgerReport.summary(
    LedgerReport.native([bucket("2026-09-16", 100_000, 50_000)], "USD", "summary"),
  );
  const ars = LedgerReport.summary(
    LedgerReport.native(
      [bucket("2026-09-17", 10_000_000, 30_000_000, { currency: "ARS" })],
      "ARS",
      "summary",
    ),
  );
  const view = LedgerView.currencies([usd, ars]);
  expect(view.currencies).toEqual([
    {
      currency: "USD",
      records: "2",
      completed: "2",
      wagered: "$10.00",
      returned: "$5.00",
      pnl: "−$5.00",
      pnlTone: "loss",
      rtp: "50.00%",
      latest: "Sep 16",
    },
    {
      currency: "ARS",
      records: "2",
      completed: "2",
      wagered: "AR$1,000.00",
      returned: "AR$3,000.00",
      pnl: "AR$2,000.00",
      pnlTone: "profit",
      rtp: "300.00%",
      latest: "Sep 17",
    },
  ]);
});

const record = (id: string, createdAt: string, amountUnits: number, payoutUnits: number) =>
  betRecordSchema.parse({
    id,
    game: "Gates",
    provider: "Pragmatic",
    amountUnits,
    payoutUnits,
    multiplier: "0",
    currency: "USD",
    status: "complete",
    createdAt,
    updatedAt: createdAt,
  });

it("formats a game timeline's checkpoints and keeps floats for the chart", () => {
  const timeline = GameTimeline.build(
    [
      record("a", "2026-09-16 10:00:00", 10_000, 0),
      record("b", "2026-09-17 10:00:00", 10_000, 30_000),
    ],
    GameTimelineFilter.schema.parse({ game: "Gates", provider: "Pragmatic" }),
    [],
  );
  if (!timeline.ok) throw new Error(timeline.error.message);
  const view = LedgerView.timeline(timeline.value);
  expect(view).toMatchObject({
    game: "Gates",
    currency: "$ USD",
    valuation: "Native USD amounts",
    totalBets: 2,
    range: "Bets 1–2 of 2.",
    first: { bet: "#1", runningPnl: "−$1.00", runningPnlTone: "loss", runningRtp: "0.00%" },
    last: { bet: "#2", runningPnl: "$1.00", betPnl: "$2.00", runningRtp: "150.00%" },
  });
  expect(view.points.map((point) => [point.sequence, point.runningPnl, point.runningRtp])).toEqual([
    [1, -1, 0],
    [2, 1, 150],
  ]);
});

it("describes an empty timeline without checkpoints", () => {
  const timeline = GameTimeline.build(
    [],
    GameTimelineFilter.schema.parse({ game: "Gates", provider: "Pragmatic" }),
    [],
  );
  if (!timeline.ok) throw new Error(timeline.error.message);
  expect(LedgerView.timeline(timeline.value)).toMatchObject({
    totalBets: 0,
    points: [],
    first: null,
    last: null,
    range: "No completed bets in this selection.",
  });
});

it("formats history rows in each bet's own currency", () => {
  const view = LedgerView.history({
    rows: [
      betRecordSchema.parse({
        id: "bet-1",
        game: "Gates",
        provider: "Pragmatic",
        amountUnits: 4_000,
        payoutUnits: 0,
        multiplier: "0",
        currency: "USD",
        status: "complete",
        createdAt: "2026-09-16 10:00:00",
        updatedAt: "2026-09-16 10:00:00",
      }),
    ],
    total: 1,
    page: 1,
    pageSize: 50,
  });
  expect(view.rows[0]).toMatchObject({
    stake: "$0.40",
    payout: "$0.00",
    pnlTone: "loss",
    status: "complete",
    statusLabel: "Complete",
  });
});

const unsettled = (id: string, status: "pending" | "rollback") =>
  betRecordSchema.parse({
    id,
    game: "Gates",
    provider: "Pragmatic",
    amountUnits: 10_000,
    payoutUnits: 0,
    multiplier: "0",
    currency: "USD",
    status,
    createdAt: "2026-09-16 10:00:00",
    updatedAt: "2026-09-16 10:00:00",
  });

it("shows no result for pending or rolled-back bets", () => {
  const view = LedgerView.history({
    rows: [unsettled("p", "pending"), unsettled("r", "rollback")],
    total: 2,
    page: 1,
    pageSize: 50,
  });
  expect(
    view.rows.map((row) => [row.stake, row.multiplier, row.pnl, row.pnlTone, row.statusLabel]),
  ).toEqual([
    ["$1.00", "—", "—", "even", "Pending"],
    ["$1.00", "—", "—", "even", "Rolled back"],
  ]);
});
