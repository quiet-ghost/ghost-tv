import { z } from "zod";
import { BetMoney, LedgerDecimal } from "../bet-money";
import type { MoneyUnits } from "../bet-money";
import { GameCatalog, rainbetSlotSlugSchema } from "../catalog/game-catalog";
import type { GameCatalogInventory } from "../catalog/game-catalog";
import { GameProvider } from "../catalog/game-provider";
import { bonusGameSchema } from "../hunts/bonus-hunt";
import { LedgerResult } from "../ledger-result";

/** Ante multipliers describe the total charged stake, never a probability boost or surcharge. */
export const anteOptionSchema = z.object({
  label: z.string().trim().min(1).max(100),
  multiplier: z
    .string()
    .max(16)
    .regex(/^\d+(?:\.\d{1,4})?$/)
    .refine((value) => new LedgerDecimal(value).gt(1), "Ante cost must exceed the base stake."),
});

const anteSourceSchema = z.object({
  label: z.string().min(1).max(150),
  url: z.url({ protocol: /^https$/ }),
  kind: z.enum(["provider", "review"]),
  checkedOn: z.iso.date(),
  quote: z.string().min(1).max(8_000),
});
const documentedAnteSchema = z
  .object({
    kind: z.literal("documented"),
    coverage: z.enum(["complete", "partial"]).default("partial"),
    options: z.array(anteOptionSchema).max(16),
    unpricedModes: z
      .array(
        z.object({
          label: z.string().trim().min(1).max(100),
          reason: z.string().max(500).default(""),
        }),
      )
      .max(16)
      .default([]),
    source: anteSourceSchema,
    note: z.string().max(500),
  })
  .refine(
    (record) =>
      record.options.length + record.unpricedModes.length >= 1 &&
      record.options.length + record.unpricedModes.length <= 16,
    "A documented game needs 1–16 recurring modes; use verified no-mode evidence for an empty list.",
  );
const noAnteModesSchema = z.object({
  kind: z.literal("none"),
  source: anteSourceSchema,
  note: z.string().max(500),
});
/** Only exhaustive checked mode lists justify N/A; partial evidence keeps remaining columns undocumented. */
export const antePriceEvidenceSchema = z.object({
  slug: rainbetSlotSlugSchema,
  title: z.string().min(1).max(250),
  provider: z.string().min(1).max(150),
  pricing: z.discriminatedUnion("kind", [documentedAnteSchema, noAnteModesSchema]),
});
/** Sourced ante facts are separate from recorded bet stakes and payout multipliers. */
export type AntePriceEvidence = z.infer<typeof antePriceEvidenceSchema>;

const antePriceEntrySchema = z.object({
  slug: rainbetSlotSlugSchema,
  title: z.string().min(1).max(250),
  provider: z.string().min(1).max(150),
  game: bonusGameSchema.nullable(),
  pricing: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("unknown") }),
    documentedAnteSchema,
    noAnteModesSchema,
  ]),
});
/** Search is bounded and prices stay native to the calculator's selected currency. */
export const antePriceQuerySchema = z.object({
  query: z.string().trim().max(100).default(""),
  provider: z.string().trim().max(150).default(""),
  page: z.coerce.number().int().positive().max(100_000).default(1),
});
/** All indexed slots remain discoverable, with incomplete research visible alongside sourced rows. */
export const antePricePageSchema = z.object({
  items: z.array(antePriceEntrySchema).max(GameCatalog.pageSize),
  total: z.number().int().nonnegative(),
  page: z.number().int().positive(),
  pageSize: z.literal(GameCatalog.pageSize),
  catalogSize: z.number().int().nonnegative(),
  documentedCount: z.number().int().nonnegative(),
  noModesCount: z.number().int().nonnegative(),
  /** Evidence records loaded at all; 0 until the ante data pack exists. */
  evidenceCount: z.number().int().nonnegative(),
  columnCount: z.number().int().min(2).max(17),
  providers: z.array(z.string().min(1).max(150)).max(300),
  refreshedAt: z.iso.datetime().nullable(),
});
/** Each public row explicitly distinguishes sourced ante options from unverified prices. */
export type AntePriceEntry = z.infer<typeof antePriceEntrySchema>;

/** A missing price is never silently treated as proof that a recurring mode does not exist. */
export type AnteModeAvailability =
  | { readonly kind: "priced"; readonly option: z.infer<typeof anteOptionSchema> }
  | { readonly kind: "not_available" }
  | { readonly kind: "undocumented"; readonly label: string | null; readonly reason: string };

const searchText = (value: string) => value.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
const evidenceRank = { documented: 0, none: 1, unknown: 2 } as const;

/** Native ante prices use the selected currency directly; there is no FX conversion. */
export const AntePrices = {
  page(
    inventory: GameCatalogInventory,
    evidence: readonly AntePriceEvidence[],
    filter: z.infer<typeof antePriceQuerySchema>,
    providers: readonly GameProvider[],
  ): z.infer<typeof antePricePageSchema> {
    const bySlug = new Map(evidence.map((record) => [record.slug, record]));
    const query = searchText(filter.query);
    const prefixes = GameProvider.prefixes(providers);
    const providerNames = new Set<string>();
    let documentedCount = 0;
    let noModesCount = 0;
    const matches: AntePriceEntry[] = [];
    for (const item of inventory.items) {
      const record = bySlug.get(item.slug);
      if (record?.pricing.kind === "documented" && record.pricing.options.length > 0)
        documentedCount += 1;
      if (record?.pricing.kind === "none") noModesCount += 1;
      const matched = prefixes.find((provider) => item.slug.startsWith(`${provider.prefix}-`));
      const indexedTitle = matched ? item.slug.slice(matched.prefix.length + 1) : item.slug;
      const title = item.game?.title ?? record?.title ?? indexedTitle.replaceAll("-", " ");
      const provider = item.game
        ? GameProvider.canonical(item.game.provider, providers)
        : (matched?.name ??
          (record ? GameProvider.canonical(record.provider, providers) : "Unclassified"));
      providerNames.add(provider);
      if (filter.provider && filter.provider !== provider) continue;
      if (!searchText(`${title} ${provider} ${item.slug}`).includes(query)) continue;
      matches.push({
        slug: item.slug,
        title,
        provider,
        game: item.game,
        pricing: record?.pricing ?? { kind: "unknown" },
      });
    }
    matches.sort(
      (left, right) =>
        evidenceRank[left.pricing.kind] - evidenceRank[right.pricing.kind] ||
        left.title.localeCompare(right.title) ||
        left.slug.localeCompare(right.slug),
    );
    const page = Math.min(
      filter.page,
      Math.max(1, Math.ceil(matches.length / GameCatalog.pageSize)),
    );
    const columnCount = matches.reduce(
      (count, entry) =>
        Math.max(
          count,
          entry.pricing.kind === "documented"
            ? entry.pricing.options.length +
                entry.pricing.unpricedModes.length +
                (entry.pricing.coverage === "partial" ? 1 : 0)
            : 0,
        ),
      2,
    );
    return {
      items: matches.slice((page - 1) * GameCatalog.pageSize, page * GameCatalog.pageSize),
      total: matches.length,
      page,
      pageSize: GameCatalog.pageSize,
      catalogSize: inventory.items.length,
      documentedCount,
      noModesCount,
      evidenceCount: bySlug.size,
      columnCount,
      providers: [...providerNames].toSorted((left, right) => left.localeCompare(right)),
      refreshedAt: inventory.refreshedAt,
    };
  },
  mode(pricing: AntePriceEntry["pricing"], index: number): AnteModeAvailability {
    if (pricing.kind === "none") return { kind: "not_available" };
    if (pricing.kind === "unknown") return { kind: "undocumented", label: null, reason: "" };
    const option = pricing.options[index];
    if (option) return { kind: "priced", option };
    const unpriced = pricing.unpricedModes[index - pricing.options.length];
    if (unpriced) return { kind: "undocumented", label: unpriced.label, reason: unpriced.reason };
    return pricing.coverage === "complete"
      ? { kind: "not_available" }
      : { kind: "undocumented", label: null, reason: "" };
  },
  stake(value: string): LedgerResult<MoneyUnits> {
    const parsed = BetMoney.parse(value.trim());
    if (!parsed.ok || parsed.value === 0)
      return LedgerResult.error(
        "invalid_input",
        "Enter a positive base stake with up to four decimal places, within the supported amount range.",
      );
    return parsed;
  },
  price(stake: MoneyUnits, option: z.infer<typeof anteOptionSchema>): LedgerResult<string> {
    const amount = BetMoney.decimal(stake).times(option.multiplier).toFixed();
    const parsed = BetMoney.parse(amount);
    if (!parsed.ok)
      return LedgerResult.error(
        "invalid_input",
        "This ante exceeds the supported amount range or four-decimal precision. Adjust the base stake; no price has been rounded.",
      );
    return LedgerResult.ok(BetMoney.text(parsed.value));
  },
} as const;
