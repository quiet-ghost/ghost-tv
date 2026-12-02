import { z } from "zod";
import { currencySchema, LedgerDecimal } from "@ghost-stream/domain/bet-money.ts";
import { exportDateSchema } from "@ghost-stream/domain/ledger/bet-record.ts";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import type { FxSource } from "@ghost-stream/domain/fx/fx-report.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { FxProvider } from "@ghost-stream/domain/fx/fx-provider.ts";

const responseSchema = z.array(
  z.object({
    date: exportDateSchema,
    base: z.literal("USD"),
    quote: currencySchema,
    rate: z.number().finite().positive(),
  }),
);

/** Fetches only currency/date references; no bets, amounts, or account identifiers leave the host. */
export function createFrankfurterFxSource(fetcher: typeof fetch, now: () => Date): FxSource {
  return {
    async load(from, to, signal) {
      const start = new Date(`${from}T00:00:00Z`);
      start.setUTCDate(start.getUTCDate() - 14);
      const fromDate = start.toISOString().slice(0, 10);
      const results = await Promise.all(
        FxProvider.schema.options.map(async (provider) => {
          const currencies = currencySchema.options.filter(
            (currency) => currency !== "USD" && FxProvider.forCurrency(currency) === provider,
          );
          const url = new URL(`https://api.frankfurter.dev/v2/providers/${provider}/rates`);
          url.search = new URLSearchParams({
            base: "USD",
            quotes: currencies.join(","),
            from: fromDate,
            to,
          }).toString();
          try {
            const response = await fetcher(url, {
              signal: AbortSignal.any([signal, AbortSignal.timeout(20_000)]),
            });
            if (!response.ok) {
              return LedgerResult.error(
                "fx_unavailable",
                `${provider} reference-rate service returned HTTP ${response.status}. Existing cached rates are preserved. Retry later or use native-currency reporting.`,
              );
            }
            const parsed = responseSchema.safeParse(await response.json());
            if (
              !parsed.success ||
              !parsed.data.some((entry) => entry.date >= fromDate) ||
              parsed.data.some((entry) => !currencies.includes(entry.quote) || entry.date > to)
            ) {
              return LedgerResult.error(
                "fx_unavailable",
                `${provider} returned no usable historical data for the requested currencies and dates. Cached rates are preserved; use native-currency reporting or retry later.`,
              );
            }
            // Weekend/holiday starts can include the previous business day's quote.
            // Keep the requested lookback window and the provider's actual publication dates.
            const entries = parsed.data.filter((entry) => entry.date >= fromDate);
            const fetchedAt = now().toISOString();
            const quotes = z.array(FxQuote.schema).safeParse(
              entries.map((entry) => ({
                provider,
                currency: entry.quote,
                date: entry.date,
                usdRate: new LedgerDecimal(entry.rate).toFixed(),
                fetchedAt,
              })),
            );
            if (!quotes.success)
              return LedgerResult.error(
                "fx_unavailable",
                "Reference quotes failed validation. The previous rate cache is preserved; retry later.",
              );
            return LedgerResult.ok(quotes.data);
          } catch (error) {
            const cancelled =
              error instanceof Error &&
              (error.name === "AbortError" || error.name === "TimeoutError");
            return LedgerResult.error(
              "fx_unavailable",
              cancelled
                ? "Reference-rate request was cancelled or timed out. Cached rates are preserved; retry when connected."
                : "Could not reach or read the reference-rate service. Cached rates are preserved; check your connection and retry.",
            );
          }
        }),
      );
      const quotes: FxQuote[] = [];
      for (const result of results) {
        if (!result.ok) return result;
        quotes.push(...result.value);
      }
      return LedgerResult.ok(quotes);
    },
  };
}
