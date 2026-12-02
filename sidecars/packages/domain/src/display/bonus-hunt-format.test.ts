import { expect, it } from "bun:test";
import { BonusHuntFormat } from "./bonus-hunt-format";

it("displays hunt multipliers to hundredths, including sub-one and zero returns", () => {
  expect(BonusHuntFormat.multiplier("0.85")).toBe("0.85×");
  expect(BonusHuntFormat.multiplier("1.2399")).toBe("1.24×");
  expect(BonusHuntFormat.multiplier("0")).toBe("0.00×");
  expect(BonusHuntFormat.multiplier(null)).toBe("—");
});
