import { describe, expect, it } from "bun:test";
import { RainbetCsv } from "./rainbet-csv";
import { moneyUnitsSchema } from "../bet-money";

describe("Rainbet CSV import", () => {
  it("preserves quoted titles, mixed currencies, fractional payouts and settlement status", () => {
    const csv = [
      "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At",
      'a,"Slot, Deluxe",Hacksaw,1.28,1.1378,1.4565,USD,complete,2026/08/30 04:35:17,2026/08/30 04:35:18',
      "b,Slot B,Pragmatic Play,120,0,0,ARS,pending,2026/09/16 08:46:38,2026/09/16 08:46:40",
      "c,Slot C,Hacksaw,30,0,0,JPY,rollback,2026/05/31 00:32:46,2026/05/31 00:33:05",
    ].join("\r\n");

    const result = RainbetCsv.parse(csv);
    expect(result.ok).toBe(true);
    if (!result.ok) throw new Error(result.error.message);
    expect(result.value.bets).toEqual([
      {
        id: "a",
        game: "Slot, Deluxe",
        provider: "Hacksaw",
        amountUnits: moneyUnitsSchema.parse(12800),
        payoutUnits: moneyUnitsSchema.parse(14565),
        multiplier: "1.1378",
        currency: "USD",
        status: "complete",
        createdAt: "2026-08-30 04:35:17",
        updatedAt: "2026-08-30 04:35:18",
      },
      {
        id: "b",
        game: "Slot B",
        provider: "Pragmatic Play",
        amountUnits: moneyUnitsSchema.parse(1200000),
        payoutUnits: moneyUnitsSchema.parse(0),
        multiplier: "0",
        currency: "ARS",
        status: "pending",
        createdAt: "2026-09-16 08:46:38",
        updatedAt: "2026-09-16 08:46:40",
      },
      {
        id: "c",
        game: "Slot C",
        provider: "Hacksaw",
        amountUnits: moneyUnitsSchema.parse(300000),
        payoutUnits: moneyUnitsSchema.parse(0),
        multiplier: "0",
        currency: "JPY",
        status: "rollback",
        createdAt: "2026-05-31 00:32:46",
        updatedAt: "2026-05-31 00:33:05",
      },
    ]);
  });

  it.each([
    ["unsupported precision", "1.00001", "0", "2026/09/01 10:00:00", "four decimal places"],
    ["negative payout", "1", "-1", "2026/09/01 10:00:00", "nonnegative decimal"],
    ["invalid calendar date", "1", "0", "2026/02/30 10:00:00", "Invalid calendar date"],
    [
      "unsafe integer amount",
      "900719925475",
      "0",
      "2026/09/01 10:00:00",
      "exact supported amount range",
    ],
  ])(
    "rejects %s instead of silently changing the financial data",
    (_name, amount, payout, created, message) => {
      const csv = [
        "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At",
        `a,Slot,Hacksaw,${amount},0,${payout},USD,complete,${created},2026/09/02 10:00:00`,
      ].join("\n");
      const result = RainbetCsv.parse(csv);
      expect(result.ok).toBe(false);
      if (!result.ok) expect(result.error.message).toContain(message);
    },
  );
});
