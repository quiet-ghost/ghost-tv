import { BetMoney, LedgerDecimal } from "../bet-money";
import type { Currency, MoneyUnits } from "../bet-money";
import { formatLedgerAmount } from "./ledger-format";
import { LedgerCurrency } from "./ledger-currency";

/** Hunt display precision is independent from exact stored money and calculation precision. */
export const BonusHuntFormat = {
  money(value: string | null, currency: Currency): string {
    return LedgerCurrency.format(value, currency);
  },
  multiplier(value: string | null): string {
    return value === null ? "—" : `${formatLedgerAmount(value, 2)}×`;
  },
  native(units: MoneyUnits, currency: Currency): string {
    const value = BetMoney.text(units);
    return LedgerCurrency.format(
      value,
      currency,
      Math.max(2, new LedgerDecimal(value).decimalPlaces()),
    );
  },
} as const;
