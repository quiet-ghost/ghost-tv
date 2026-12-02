import { LedgerDecimal } from "../bet-money";

const integerFormat = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const percentFormat = new Intl.NumberFormat("en-US", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});
const dayFormat = new Intl.DateTimeFormat("en-US", {
  month: "short",
  day: "numeric",
  timeZone: "UTC",
});

/** Decimal display rounds before grouping, without coercing authoritative money to a float. */
export function formatLedgerAmount(value: string | number, places = 2): string {
  const fixed = new LedgerDecimal(value).toFixed(places);
  const negative = fixed.startsWith("-");
  const [whole = "0", fraction = ""] = fixed.replace(/^-/, "").split(".");
  return `${negative ? "−" : ""}${integerFormat.format(BigInt(whole))}${places ? `.${fraction}` : ""}`;
}

/** Null percentages mean no eligible turnover, not a zero return. */
export function formatLedgerPercent(value: number | null): string {
  return value === null ? "—" : `${percentFormat.format(value)}%`;
}

/** Displays RB's recorded gross payout multiple; preserves up to four exported fractional digits. */
export function formatBetMultiplier(value: string): string {
  const places = Math.max(2, Math.min(4, new LedgerDecimal(value).decimalPlaces()));
  return `${formatLedgerAmount(value, places)}×`;
}

/** Date labels use the exported calendar date, without guessing its timezone. */
export function formatExportDay(value: string): string {
  return dayFormat.format(new Date(`${value.slice(0, 10)}T00:00:00Z`));
}

/** Color supplements the written sign; zero is neutral. */
export function ledgerAmountTone(value: string | number): string {
  const decimal = new LedgerDecimal(value);
  return decimal.isZero() ? "text-foreground" : decimal.isNegative() ? "text-loss" : "text-profit";
}
