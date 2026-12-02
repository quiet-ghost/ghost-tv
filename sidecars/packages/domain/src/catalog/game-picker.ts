import { z } from "zod";
import { rainbetSlotSlugSchema } from "./game-catalog";
import type { gameCatalogEntrySchema } from "./game-catalog";
import { GameProvider } from "./game-provider";
import { LedgerResult } from "../ledger-result";

/** Wheel entries are public catalog projections; unresolved names are readable URL-derived labels. */
export const gamePickerEntrySchema = z.object({
  slug: rainbetSlotSlugSchema,
  title: z.string().min(1).max(250),
  providerKey: z.string().min(1).max(170),
  providerName: z.string().min(1).max(150),
});
/** A pool filter distinguishes unrestricted draws from explicitly selected providers. */
export const gamePickerSelectionSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("all") }),
  z.object({
    kind: z.literal("providers"),
    keys: z
      .array(z.string().min(1).max(170))
      .min(1)
      .max(300)
      .refine((keys) => new Set(keys).size === keys.length, "Select each provider only once."),
  }),
]);
/** A spin request: the pool to draw from and how many segments the wheel shows. */
export const gamePickerSpinInputSchema = z.object({
  selection: gamePickerSelectionSchema,
  wheelSize: z.union([z.literal(12), z.literal(24)]),
});
/** Catalog counts and previews are bounded; the browser never needs thousands of wheel elements. */
export const gamePickerCatalogSchema = z.object({
  total: z.number().int().nonnegative(),
  eligibleCount: z.number().int().nonnegative(),
  providers: z.array(
    z.object({ key: z.string(), name: z.string(), count: z.number().int().positive() }),
  ),
  preview: z.array(gamePickerEntrySchema).max(24),
  refreshedAt: z.iso.datetime().nullable(),
});
/** A spin result fixes its outcome before animation and contains no private ledger data. */
export const gamePickerSpinSchema = z
  .object({
    id: z.uuid(),
    entries: z.array(gamePickerEntrySchema).min(1).max(24),
    winnerIndex: z.number().int().nonnegative(),
    eligibleCount: z.number().int().positive(),
    turns: z.number().int().min(5).max(7),
    landingFraction: z.number().min(0.2).max(0.8),
  })
  .refine(
    (spin) =>
      spin.winnerIndex < spin.entries.length &&
      spin.entries.length <= spin.eligibleCount &&
      new Set(spin.entries.map((entry) => entry.slug)).size === spin.entries.length,
    "The wheel must contain a unique sample and a valid winner.",
  );
/** Validated public game displayed on the wheel. */
export type GamePickerEntry = z.infer<typeof gamePickerEntrySchema>;
/** Explicit provider union; an empty selection is rejected before drawing. */
export type GamePickerSelection = z.infer<typeof gamePickerSelectionSchema>;
/** Immutable spin receipt shared by selection, animation, and result rendering. */
export type GamePickerSpin = z.infer<typeof gamePickerSpinSchema>;
/** Public inventory summary and a representative preview of the active provider pool. */
export type GamePickerCatalog = z.infer<typeof gamePickerCatalogSchema>;
/** Internal full catalog stays on the server; only a small spin sample crosses HTTP. */
export type GamePickerPool = {
  readonly games: readonly GamePickerEntry[];
  readonly providers: GamePickerCatalog["providers"];
  readonly refreshedAt: string | null;
};

const wordRange = 4_294_967_296;
function randomIndex(count: number, readWord: () => number): number {
  if (!Number.isSafeInteger(count) || count < 1 || count > wordRange)
    throw new RangeError("Random game selection requires a positive bounded pool size.");
  const limit = wordRange - (wordRange % count);
  for (;;) {
    const word = readWord();
    if (!Number.isInteger(word) || word < 0 || word >= wordRange)
      throw new RangeError("Game picker entropy source must return an unsigned 32-bit integer.");
    if (word < limit) return word % count;
  }
}

/** Each eligible indexed game has equal probability, regardless of its provider's size. */
export const GamePicker = {
  randomIndex,
  pool(
    entries: readonly z.infer<typeof gameCatalogEntrySchema>[],
    providers: readonly GameProvider[],
    refreshedAt: string | null,
  ): GamePickerPool {
    const prefixes = GameProvider.prefixes(providers);
    const groups = new Map<string, GamePickerCatalog["providers"][number]>();
    const games: GamePickerEntry[] = [];
    const identities = new Set<string>();
    for (const entry of entries) {
      const identity = entry.game?.key ?? `slug:${entry.slug}`;
      if (identities.has(identity)) continue;
      identities.add(identity);
      const matched = prefixes.find((provider) => entry.slug.startsWith(`${provider.prefix}-`));
      const providerName = entry.game
        ? GameProvider.canonical(entry.game.provider, providers)
        : (matched?.name ?? null);
      const providerKey = providerName ? `provider:${providerName}` : "unclassified";
      const indexedTitle = matched ? entry.slug.slice(matched.prefix.length + 1) : entry.slug;
      const title =
        entry.game?.title ??
        indexedTitle
          .split("-")
          .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
          .join(" ");
      games.push({
        slug: entry.slug,
        title,
        providerKey,
        providerName: providerName ?? "Unclassified",
      });
      const group = groups.get(providerKey);
      groups.set(providerKey, {
        key: providerKey,
        name: providerName ?? "Unclassified",
        count: (group?.count ?? 0) + 1,
      });
    }
    return {
      games,
      providers: [...groups.values()].toSorted((left, right) =>
        left.name.localeCompare(right.name),
      ),
      refreshedAt,
    };
  },
  filter(
    pool: GamePickerPool,
    selection: GamePickerSelection,
  ): LedgerResult<readonly GamePickerEntry[]> {
    if (selection.kind === "all") return LedgerResult.ok(pool.games);
    if (
      !selection.keys.length ||
      selection.keys.some((key) => !pool.providers.some((provider) => provider.key === key))
    )
      return LedgerResult.error(
        "invalid_input",
        "Choose providers from the current catalog, or use All providers. Refresh the catalog if its provider list changed.",
      );
    const keys = new Set(selection.keys);
    return LedgerResult.ok(pool.games.filter((game) => keys.has(game.providerKey)));
  },
  describe(pool: GamePickerPool, selection: GamePickerSelection): LedgerResult<GamePickerCatalog> {
    const eligible = GamePicker.filter(pool, selection);
    if (!eligible.ok) return eligible;
    const preview: GamePickerEntry[] = [];
    const count = Math.min(24, eligible.value.length);
    for (let index = 0; index < count; index += 1) {
      const game = eligible.value[Math.floor((index * eligible.value.length) / count)];
      if (game) preview.push(game);
    }
    return LedgerResult.ok({
      total: pool.games.length,
      eligibleCount: eligible.value.length,
      providers: pool.providers,
      preview,
      refreshedAt: pool.refreshedAt,
    });
  },
  draw(
    pool: GamePickerPool,
    selection: GamePickerSelection,
    size: number,
    readWord: () => number,
    id: string,
  ): LedgerResult<GamePickerSpin> {
    const eligible = GamePicker.filter(pool, selection);
    if (!eligible.ok) return eligible;
    if (!eligible.value.length)
      return LedgerResult.error(
        "invalid_input",
        "No games match this wheel. Select a provider with games or refresh the catalog.",
      );
    if (size !== 12 && size !== 24)
      return LedgerResult.error("invalid_input", "Choose a supported wheel size.");
    const swaps = new Map<number, number>();
    const entries: GamePickerEntry[] = [];
    for (let index = 0; index < Math.min(size, eligible.value.length); index += 1) {
      const chosen = index + randomIndex(eligible.value.length - index, readWord);
      const sourceIndex = swaps.get(chosen) ?? chosen;
      swaps.set(chosen, swaps.get(index) ?? index);
      const game = eligible.value[sourceIndex];
      if (!game)
        return LedgerResult.error(
          "request_failed",
          "The game pool changed unexpectedly. Refresh the picker and try again.",
        );
      entries.push(game);
    }
    return LedgerResult.ok({
      id,
      entries,
      winnerIndex: randomIndex(entries.length, readWord),
      eligibleCount: eligible.value.length,
      turns: 5 + randomIndex(3, readWord),
      landingFraction: 0.2 + randomIndex(6001, readWord) / 10_000,
    });
  },
} as const;
