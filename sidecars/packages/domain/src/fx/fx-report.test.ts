import { expect, it } from "bun:test";
import { FxQuote, FxReport } from "./fx-report";
import { reportBucketSchema } from "../ledger/ledger-report";

it("indexes unsorted quotes without changing same-day selection or the seven-day historical boundary", () => {
  const quotes = [
    ["2026-09-10", "400"],
    ["2026-09-01", "100"],
    ["2026-09-10", "200"],
  ].map(([date, usdRate]) =>
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date,
      usdRate,
      fetchedAt: "2026-09-20T00:00:00Z",
    }),
  );
  const prepared = FxReport.prepare(
    [
      { currency: "ARS", date: "2026-09-08", status: "pending" },
      { currency: "ARS", date: "2026-09-08", status: "complete" },
      { currency: "ARS", date: "2026-09-10", status: "complete" },
      { currency: "ARS", date: "2026-09-17", status: "complete" },
    ],
    "ARS",
    quotes,
  );
  if (!prepared.ok) throw new Error(prepared.error.message);
  expect(prepared.value.factors.get("2026-09-08:ARS")?.toString()).toBe("0.01");
  expect(prepared.value.factors.get("2026-09-10:ARS")?.toString()).toBe("0.005");
  expect(prepared.value.factors.get("2026-09-17:ARS")?.toString()).toBe("0.005");
  expect(prepared.value.display).toEqual({ kind: "quote", date: "2026-09-10", usdRate: "200" });
  expect(
    FxReport.prepare([{ currency: "ARS", date: "2026-09-18", status: "complete" }], "USD", quotes)
      .ok,
  ).toBe(false);
  expect(
    FxReport.prepare([{ currency: "ARS", date: "2026-08-31", status: "complete" }], "USD", quotes)
      .ok,
  ).toBe(false);
});

it("values mixed currencies using the latest prior reference date, never a future quote", () => {
  const rows = [
    reportBucketSchema.parse({
      game: "Slot A",
      provider: "Hacksaw",
      currency: "ARS",
      date: "2026-09-13",
      status: "complete",
      betCount: 1,
      amountUnits: 10000000,
      payoutUnits: 20000000,
      maxPayoutUnits: 20000000,
      payoutCount: 1,
      profitableCount: 1,
      maxMultiplier: 2,
      firstAt: "2026-09-13 10:00:00",
      lastAt: "2026-09-13 10:00:00",
    }),
    reportBucketSchema.parse({
      game: "Slot B",
      provider: "Hacksaw",
      currency: "JPY",
      date: "2026-09-13",
      status: "complete",
      betCount: 1,
      amountUnits: 1500000,
      payoutUnits: 0,
      maxPayoutUnits: 0,
      payoutCount: 0,
      profitableCount: 0,
      maxMultiplier: 0,
      firstAt: "2026-09-13 10:01:00",
      lastAt: "2026-09-13 10:01:00",
    }),
  ];
  const quotes = [
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-09-11",
      usdRate: "1000",
      fetchedAt: "2026-09-14T12:00:00.000Z",
    }),
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "JPY",
      date: "2026-09-11",
      usdRate: "150",
      fetchedAt: "2026-09-14T12:00:00.000Z",
    }),
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-09-14",
      usdRate: "2000",
      fetchedAt: "2026-09-14T12:00:00.000Z",
    }),
  ];
  const report = FxReport.build(rows, "USD", quotes);
  if (!report.ok) throw new Error(report.error.message);
  expect(report.value.summary).toMatchObject({
    wagered: "2.0000",
    returned: "2.0000",
    pnl: "0.0000",
    rtp: 100,
  });
  expect(report.value.valuation).toEqual({
    kind: "reference",
    currency: "USD",
    providers: ["BCRA"],
    baseCurrency: "USD",
    displayConversion: { kind: "identity" },
    rateDates: ["2026-09-11"],
  });

  const missing = FxReport.build(
    rows,
    "USD",
    quotes.filter((quote) => quote.currency !== "JPY"),
  );
  expect(missing.ok).toBe(false);
  if (!missing.ok) expect(missing.error.code).toBe("missing_rates");
});

it("changes display units without changing the historical USD-base RTP or bet count", () => {
  const rows = [
    reportBucketSchema.parse({
      game: "Slot A",
      provider: "Hacksaw",
      currency: "ARS",
      date: "2026-09-01",
      status: "complete",
      betCount: 1,
      amountUnits: 10000000,
      payoutUnits: 30000000,
      maxPayoutUnits: 30000000,
      payoutCount: 1,
      profitableCount: 1,
      maxMultiplier: 3,
      firstAt: "2026-09-01 10:00:00",
      lastAt: "2026-09-01 10:00:00",
    }),
    reportBucketSchema.parse({
      game: "Slot B",
      provider: "Hacksaw",
      currency: "ARS",
      date: "2026-09-16",
      status: "complete",
      betCount: 1,
      amountUnits: 20000000,
      payoutUnits: 0,
      maxPayoutUnits: 0,
      payoutCount: 0,
      profitableCount: 0,
      maxMultiplier: 0,
      firstAt: "2026-09-16 10:00:00",
      lastAt: "2026-09-16 10:00:00",
    }),
  ];
  const quotes = [
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-09-01",
      usdRate: "1000",
      fetchedAt: "2026-09-18T12:00:00.000Z",
    }),
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-09-16",
      usdRate: "2000",
      fetchedAt: "2026-09-18T12:00:00.000Z",
    }),
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-09-17",
      usdRate: "3000",
      fetchedAt: "2026-09-18T12:00:00.000Z",
    }),
  ];
  const usd = FxReport.build(rows, "USD", quotes);
  const ars = FxReport.build(rows, "ARS", quotes);
  if (!usd.ok) throw new Error(usd.error.message);
  if (!ars.ok) throw new Error(ars.error.message);
  expect(usd.value.summary).toMatchObject({
    betCount: 2,
    wagered: "2.0000",
    returned: "3.0000",
    pnl: "1.0000",
    rtp: 150,
  });
  expect(ars.value.summary).toMatchObject({
    betCount: 2,
    wagered: "6000.0000",
    returned: "9000.0000",
    pnl: "3000.0000",
    rtp: 150,
  });
  expect(ars.value.coverage).toEqual(usd.value.coverage);
});
