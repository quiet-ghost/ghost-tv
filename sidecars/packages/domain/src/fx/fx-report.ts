import type { Decimal } from "decimal.js";
import { z } from "zod";
import { currencySchema, LedgerDecimal, exchangeRateTextSchema } from "../bet-money";
import type { Currency } from "../bet-money";
import { exportDateSchema } from "../ledger/bet-record";
import { LedgerReport } from "../ledger/ledger-report";
import type { ReportBucket, LedgerDisplayConversion } from "../ledger/ledger-report";
import { LedgerResult } from "../ledger-result";
import { FxProvider } from "./fx-provider";

const fxQuoteSchema = z.object({
  provider: FxProvider.schema,
  currency: currencySchema,
  date: exportDateSchema,
  usdRate: exchangeRateTextSchema,
  fetchedAt: z.iso.datetime(),
});

/** A reference quote expresses units of currency per one USD on its effective date. */
export type FxQuote = Readonly<z.infer<typeof fxQuoteSchema>>;

/** Reference provenance is validated both on network entry and cache reads. */
export const FxQuote = { schema: fxQuoteSchema } as const;

/** FX storage is public reference data, separate from owner-scoped bet storage. */
export interface FxStore {
  readQuotes(): Promise<LedgerResult<readonly FxQuote[]>>;
  saveQuotes(quotes: readonly FxQuote[]): Promise<LedgerResult<number>>;
}

/** Remote source calls carry cancellation and return parsed quotes or a typed failure. */
export interface FxSource {
  load(from: string, to: string, signal: AbortSignal): Promise<LedgerResult<FxQuote[]>>;
}

/** Cache status is informational; report generation checks every required historical rate. */
export const fxStatusSchema = z.object({
  quotes: z.number().int(),
  from: z.string().nullable(),
  to: z.string().nullable(),
  fetchedAt: z.string().nullable(),
});

type FxValuationSource = Pick<ReportBucket, "currency" | "date" | "status">;
type PreparedFxValuation = {
  readonly factors: ReadonlyMap<string, Decimal>;
  readonly rateDates: readonly string[];
  readonly display: LedgerDisplayConversion;
  readonly providers: readonly FxProvider[];
};

function quoteOnOrBefore(quotes: readonly FxQuote[], day: string): FxQuote | undefined {
  let from = 0;
  let to = quotes.length;
  while (from < to) {
    const middle = Math.floor((from + to) / 2);
    const quote = quotes[middle];
    if (!quote) throw new Error("FX quote index invariant failed: a sorted quote is missing.");
    if (quote.date <= day) from = middle + 1;
    else to = middle;
  }
  return quotes[from - 1];
}

/** Historical source amounts become USD first; a single display rate never changes RTP. */
export const FxReport = {
  prepare(
    rows: readonly FxValuationSource[],
    currency: Currency,
    quotes: readonly FxQuote[],
  ): LedgerResult<PreparedFxValuation> {
    const byCurrency = new Map<Currency, FxQuote[]>();
    for (const quote of quotes) {
      if (quote.provider !== FxProvider.forCurrency(quote.currency)) continue;
      const series = byCurrency.get(quote.currency) ?? [];
      series.push(quote);
      byCurrency.set(quote.currency, series);
    }
    for (const series of byCurrency.values()) series.sort((a, b) => a.date.localeCompare(b.date));
    const factors = new Map<string, Decimal>();
    const rateDates = new Set<string>();
    const providers = new Set<FxProvider>();
    const missing = new Set<string>();
    const visited = new Set<string>();
    const rateFor = (source: Currency, day: string) => {
      if (source === "USD") return new LedgerDecimal(1);
      const quote = quoteOnOrBefore(byCurrency.get(source) ?? [], day);
      if (
        !quote ||
        Date.parse(`${day}T00:00:00Z`) - Date.parse(`${quote.date}T00:00:00Z`) > 7 * 86_400_000
      ) {
        missing.add(`${source} on ${day}`);
        return null;
      }
      rateDates.add(quote.date);
      providers.add(quote.provider);
      return new LedgerDecimal(quote.usdRate);
    };
    for (const row of rows) {
      const key = `${row.date}:${row.currency}`;
      // Non-complete rows contribute counts only, so require no monetary conversion.
      if (row.status !== "complete" || visited.has(key)) continue;
      visited.add(key);
      const source = rateFor(row.currency, row.date);
      if (source) factors.set(key, new LedgerDecimal(1).div(source));
    }
    if (missing.size) {
      const examples = [...missing].slice(0, 3).join(", ");
      return LedgerResult.error(
        "missing_rates",
        `Historical rates are missing for ${missing.size} currency/date combinations (${examples}). Update reference rates to use the combined estimate. The Currencies view and bet history remain available.`,
      );
    }
    for (const row of rows) {
      const key = `${row.date}:${row.currency}`;
      if (!factors.has(key)) factors.set(key, new LedgerDecimal(1));
    }
    let display: LedgerDisplayConversion;
    if (!rows.some((row) => row.status === "complete")) display = { kind: "not-needed" };
    else if (currency === "USD") display = { kind: "identity" };
    else {
      const quote = byCurrency.get(currency)?.at(-1);
      if (!quote)
        return LedgerResult.error(
          "missing_rates",
          `No cached USD/${currency} display rate is available. Update reference rates or view USD. Bet history is preserved.`,
        );
      display = { kind: "quote", date: quote.date, usdRate: quote.usdRate };
      providers.add(quote.provider);
    }
    return LedgerResult.ok({
      factors,
      rateDates: [...rateDates].toSorted(),
      display,
      providers: [...providers].toSorted(),
    });
  },
  build(
    rows: readonly ReportBucket[],
    currency: Currency,
    quotes: readonly FxQuote[],
    detail: "full" | "summary" = "full",
  ): LedgerResult<LedgerReport> {
    const prepared = FxReport.prepare(rows, currency, quotes);
    if (!prepared.ok) return prepared;
    return LedgerResult.ok(
      LedgerReport.reference(
        rows,
        currency,
        prepared.value.factors,
        prepared.value.rateDates,
        prepared.value.display,
        prepared.value.providers,
        detail,
      ),
    );
  },
} as const;
