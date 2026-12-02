import { LedgerDecimal, rainbetCurrencyCodes } from "../bet-money";
import type { Currency } from "../bet-money";
import type { BonusHunt } from "./bonus-hunt";
import type { FxQuote } from "../fx/fx-report";
import { FxProvider } from "../fx/fx-provider";

function rate(hunt: BonusHunt, currency: Currency) {
  if (currency === "USD") return new LedgerDecimal(1);
  const quote = hunt.fx.quotes.find(
    (item) => item.currency === currency && item.provider === FxProvider.forCurrency(currency),
  );
  return quote ? new LedgerDecimal(quote.usdRate) : null;
}
/** Hunt FX pins quote values and values native stake/payout at one consistent cross-rate. */
export const BonusHuntFx = {
  capture(hunt: BonusHunt, quotes: readonly FxQuote[]): BonusHunt {
    const pinned = [...hunt.fx.quotes];
    for (const currency of rainbetCurrencyCodes) {
      if (currency === "USD" || pinned.some((quote) => quote.currency === currency)) continue;
      const quote = quotes
        .filter(
          (item) =>
            item.currency === currency &&
            item.provider === FxProvider.forCurrency(currency) &&
            item.date <= hunt.fx.asOf,
        )
        .toSorted((a, b) => b.date.localeCompare(a.date))[0];
      if (
        quote &&
        Date.parse(`${hunt.fx.asOf}T00:00:00Z`) - Date.parse(`${quote.date}T00:00:00Z`) <=
          7 * 86_400_000
      )
        pinned.push(quote);
    }
    return { ...hunt, fx: { ...hunt.fx, quotes: pinned } };
  },
  factor(hunt: BonusHunt, currency: Currency) {
    if (currency === hunt.currency) return new LedgerDecimal(1);
    const source = rate(hunt, currency);
    const target = rate(hunt, hunt.currency);
    return source && target ? target.div(source) : null;
  },
  missing(hunt: BonusHunt): Currency[] {
    const required = new Set<Currency>();
    for (const entry of hunt.entries) {
      if (entry.currency === hunt.currency) continue;
      if (!rate(hunt, entry.currency)) required.add(entry.currency);
      if (!rate(hunt, hunt.currency)) required.add(hunt.currency);
    }
    return [...required].toSorted();
  },
} as const;
