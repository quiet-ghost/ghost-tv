import type { Currency } from "../bet-money";
import { formatLedgerAmount } from "./ledger-format";

const symbols = {
  USD: "$",
  ARS: "AR$",
  AUD: "A$",
  BRL: "R$",
  CAD: "C$",
  CHF: "CHF",
  CNY: "CN¥",
  DKK: "kr",
  EUR: "€",
  GBP: "£",
  HKD: "HK$",
  JPY: "¥",
  MXN: "MX$",
  PHP: "₱",
  RUB: "₽",
  SEK: "kr",
  SGD: "S$",
  TRY: "₺",
} as const satisfies Readonly<Record<Currency, string>>;

/** Currency prefixes disambiguate dollars/yuan while preserving exact decimal formatting. */
export const LedgerCurrency = {
  symbol(currency: Currency): string {
    return symbols[currency];
  },
  label(currency: Currency): string {
    return symbols[currency] === currency ? currency : `${symbols[currency]} ${currency}`;
  },
  format(value: string | null, currency: Currency, places = 2): string {
    if (value === null) return "—";
    const amount = formatLedgerAmount(value, places);
    const symbol = symbols[currency];
    const prefix = `${symbol}${/^[a-z]+$/i.test(symbol) ? "\u00a0" : ""}`;
    return amount.startsWith("−") ? `−${prefix}${amount.slice(1)}` : `${prefix}${amount}`;
  },
} as const;
