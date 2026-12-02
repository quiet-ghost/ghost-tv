import { expect, it } from "bun:test";
import { BetMoney, moneyUnitsSchema } from "./bet-money";

it("accepts leading-decimal amounts without losing exact fractional units", () => {
  for (const [input, units] of [
    [".85", 8500],
    [".0001", 1],
    [".0", 0],
    [".85000", 8500],
  ] as const) {
    const result = BetMoney.parse(input);
    expect(result.ok).toBe(true);
    if (!result.ok) throw new Error(result.error.message);
    expect(result.value).toBe(moneyUnitsSchema.parse(units));
  }
});

it("still rejects incomplete decimals, negative payouts, and unsupported precision", () => {
  for (const input of [".", "-.85", ".00001", "..85", ".85e2", "$.85", ""])
    expect(BetMoney.parse(input).ok).toBe(false);
});
