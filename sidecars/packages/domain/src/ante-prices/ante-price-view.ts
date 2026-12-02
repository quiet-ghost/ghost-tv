import { z } from "zod";
import { BetMoney, LedgerDecimal, currencySchema } from "../bet-money.ts";
import type { Currency } from "../bet-money.ts";
import { LedgerCurrency } from "../display/ledger-currency.ts";
import { formatLedgerAmount } from "../display/ledger-format.ts";
import { AntePrices, antePriceQuerySchema } from "./ante-prices.ts";
import type { AntePriceEntry, antePricePageSchema } from "./ante-prices.ts";

/** The calculator's inputs beside the page filters; an unusable stake still returns the table, unpriced. */
export const antePriceViewQuerySchema = antePriceQuerySchema.extend({
  stake: z.string().max(32).default("1"),
  currency: currencySchema.default("USD"),
});
export type AntePriceViewQuery = z.infer<typeof antePriceViewQuerySchema>;

/** One boost column of a row: a priced mode, no mode in a fully checked configuration, or unverified. */
export const antePriceCellSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("priced"),
    /** The game's own name for the mode. */
    label: z.string(),
    price: z.discriminatedUnion("kind", [
      z.object({ kind: z.literal("shown"), text: z.string() }),
      /** The base stake is invalid; its message is the view's `stake`. */
      z.object({ kind: z.literal("no-stake") }),
      z.object({ kind: z.literal("out-of-range"), message: z.string() }),
    ]),
  }),
  z.object({ kind: z.literal("not-available") }),
  z.object({
    kind: z.literal("undocumented"),
    label: z.string().nullable(),
    reason: z.string(),
  }),
]);

/**
 * The ante table ready to show (`/api/ante-prices/view`): every charged price is calculated and formatted by the
 * service in the chosen native currency (no FX conversion), so clients never compute money.
 */
export const antePriceViewSchema = z.object({
  currency: currencySchema,
  stake: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("valid"), text: z.string() }),
    z.object({ kind: z.literal("invalid"), message: z.string() }),
  ]),
  /** Boost column headings, one per cell in every row. */
  columns: z.array(z.string()),
  rows: z.array(
    z.object({
      slug: z.string(),
      title: z.string(),
      provider: z.string(),
      url: z.url(),
      evidence: z.enum(["priced", "none", "undocumented"]),
      /** Every priced multiplier ("3× / 75×"), or N/A / Undocumented. */
      multipliers: z.string(),
      cells: z.array(antePriceCellSchema),
    }),
  ),
  /** "Reviewed games first · 84 matches". */
  matches: z.string(),
  /** Priced, without-boost, undocumented and indexed counts in one line. */
  summary: z.string(),
  /** What an empty table means: no match, or no indexed games yet. */
  empty: z.string(),
  page: z.number().int().positive(),
  pages: z.number().int().positive(),
  providers: z.array(z.string()),
  refreshedAt: z.iso.datetime().nullable(),
});
export type AntePriceView = z.infer<typeof antePriceViewSchema>;
type AntePriceCell = z.infer<typeof antePriceCellSchema>;

const count = (value: number) => formatLedgerAmount(value, 0);
/** Exact amounts keep every significant fractional digit, at least two. */
const money = (value: string, currency: Currency) =>
  LedgerCurrency.format(value, currency, Math.max(2, new LedgerDecimal(value).decimalPlaces()));
/** Indexed titles derived from URLs are lower case; the dashboard capitalises them for display. */
const capitalised = (title: string) =>
  title.replace(
    /(^|\s)(\p{Ll})/gu,
    (_, space: string, letter: string) => space + letter.toUpperCase(),
  );

function cell(
  pricing: AntePriceEntry["pricing"],
  index: number,
  stake: ReturnType<typeof AntePrices.stake>,
  currency: Currency,
): AntePriceCell {
  const mode = AntePrices.mode(pricing, index);
  if (mode.kind === "not_available") return { kind: "not-available" };
  if (mode.kind === "undocumented")
    return { kind: "undocumented", label: mode.label, reason: mode.reason };
  const { option } = mode;
  if (!stake.ok) return { kind: "priced", label: option.label, price: { kind: "no-stake" } };
  const price = AntePrices.price(stake.value, option);
  return {
    kind: "priced",
    label: option.label,
    price: price.ok
      ? { kind: "shown", text: money(price.value, currency) }
      : { kind: "out-of-range", message: price.error.message },
  };
}

function evidence(entry: AntePriceEntry): AntePriceView["rows"][number]["evidence"] {
  if (entry.pricing.kind === "none") return "none";
  if (entry.pricing.kind === "documented" && entry.pricing.options.length) return "priced";
  return "undocumented";
}

function multipliers(entry: AntePriceEntry): string {
  if (entry.pricing.kind === "none") return "N/A";
  if (entry.pricing.kind === "documented" && entry.pricing.options.length)
    return entry.pricing.options.map((option) => `${option.multiplier}×`).join(" / ");
  return "Undocumented";
}

export const AntePriceView = {
  /** Projects one ante page and the calculator's stake into display text. */
  build(
    page: z.infer<typeof antePricePageSchema>,
    query: Pick<AntePriceViewQuery, "stake" | "currency">,
  ): AntePriceView {
    const stake = AntePrices.stake(query.stake);
    const { currency } = query;
    const columns = Array.from(
      { length: page.columnCount },
      (_, index) => `Boost ${index + 1} · ${currency}`,
    );
    const undocumented = page.catalogSize - page.documentedCount - page.noModesCount;
    return {
      currency,
      stake: stake.ok
        ? { kind: "valid", text: money(BetMoney.text(stake.value), currency) }
        : { kind: "invalid", message: stake.error.message },
      columns,
      rows: page.items.map((entry) => ({
        slug: entry.slug,
        title: capitalised(entry.title),
        provider: entry.provider,
        url: `https://rainbet.com/casino/slots/${entry.slug}`,
        evidence: evidence(entry),
        multipliers: multipliers(entry),
        cells: columns.map((_, index) => cell(entry.pricing, index, stake, currency)),
      })),
      matches: `Reviewed games first · ${count(page.total)} ${page.total === 1 ? "match" : "matches"}`,
      summary: page.evidenceCount
        ? `${count(page.documentedCount)} priced · ${count(page.noModesCount)} without boosts · ${count(undocumented)} Undocumented · ${count(page.catalogSize)} indexed games`
        : `Ante prices come in a data pack (coming later) · ${count(page.catalogSize)} indexed games`,
      empty: page.catalogSize
        ? "No matching games. Try another name or provider."
        : "No indexed games yet. Refresh the catalog to load Rainbet slots.",
      page: page.page,
      pages: Math.max(1, Math.ceil(page.total / page.pageSize)),
      providers: page.providers,
      refreshedAt: page.refreshedAt,
    };
  },
} as const;
