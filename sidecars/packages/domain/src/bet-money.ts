import { Decimal } from "decimal.js";
import { z } from "zod";
import { LedgerResult } from "./ledger-result";

/** Rainbet wallet currencies confirmed by the supplied wallet-settings screenshot; USD stays first. */
export const rainbetCurrencyCodes = [
  "USD",
  "ARS",
  "AUD",
  "BRL",
  "CAD",
  "CHF",
  "CNY",
  "DKK",
  "EUR",
  "GBP",
  "HKD",
  "JPY",
  "MXN",
  "PHP",
  "RUB",
  "SEK",
  "SGD",
  "TRY",
] as const;

/** Shared boundary validator for RB native amounts, filters, and display units. */
export const currencySchema = z.enum(rainbetCurrencyCodes);

/** Native currency and reporting currency are always explicit. */
export type Currency = z.infer<typeof currencySchema>;

/** Financial DTOs use four-decimal text, including signed PnL, rather than JSON floats. */
export const ledgerMoneyTextSchema = z.string().regex(/^-?\d+\.\d{4}$/);

/** Source money uses exact 1/10,000 units within JavaScript's safe integer range. */
export const moneyUnitsSchema = z
  .number()
  .int()
  .min(0)
  .max(Number.MAX_SAFE_INTEGER)
  .brand<"MoneyUnits">();

/** Parsed fixed-point amounts; use BetMoney.parse for exported decimal strings. */
export type MoneyUnits = z.infer<typeof moneyUnitsSchema>;

/** Decimal precision is local to this constructor, never a mutable global setting. */
export const LedgerDecimal = Decimal.clone({ precision: 40, rounding: Decimal.ROUND_HALF_UP });

/** Reference-rate text is positive and bounded before decimal arithmetic. */
export const exchangeRateTextSchema = z
  .string()
  .max(40)
  .regex(/^\d+(?:\.\d+)?$/)
  .refine((rate) => new LedgerDecimal(rate).gt(0), "FX rate must be positive.");

/** Money arithmetic retains source precision; display rounding happens at the edge. */
export const BetMoney = {
  scale: 10_000,
  parse(value: string): LedgerResult<MoneyUnits> {
    const decimal = value.startsWith(".") ? `0${value}` : value;
    if (value.length > 32 || !/^\d+(?:\.\d+)?$/.test(decimal)) {
      return LedgerResult.error(
        "invalid_input",
        "Money must be a nonnegative decimal without separators or currency symbols.",
      );
    }
    const [whole = "0", rawFraction = ""] = decimal.split(".");
    const fraction = rawFraction.replace(/0+$/, "");
    if (fraction.length > 4) {
      return LedgerResult.error(
        "invalid_input",
        "Money exceeds the supported four decimal places. No amounts have been rounded; review the export precision.",
      );
    }
    const units = BigInt(whole) * 10_000n + BigInt(fraction.padEnd(4, "0"));
    const parsed = moneyUnitsSchema.safeParse(Number(units));
    if (units > BigInt(Number.MAX_SAFE_INTEGER) || !parsed.success) {
      return LedgerResult.error(
        "invalid_input",
        "Money exceeds the exact supported amount range. Review this export before importing.",
      );
    }
    return LedgerResult.ok(parsed.data);
  },
  decimal(units: number): Decimal {
    return new LedgerDecimal(units).div(10_000);
  },
  text(units: number): string {
    return new LedgerDecimal(units).div(10_000).toFixed(4);
  },
} as const;
