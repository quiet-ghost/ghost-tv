import { GamePicker } from "../../catalog/game-picker";
import { GameProvider } from "../../catalog/game-provider";
import type { GameCatalogInventory, GameCatalogStore } from "../../catalog/game-catalog";
import type { GameCallCatalog, GameCallGame, GameCallMatch, GameCallPool } from "./game-call-pool";
import { LedgerResult } from "../../ledger-result";

const reserved = new Set([
  "join",
  "giveaway",
  "discord",
  "lurk",
  "uptime",
  "followage",
  "watchtime",
  "so",
  "shoutout",
  "commands",
  "help",
  "clip",
  "socials",
  "points",
  "gamble",
  "bet",
  "quote",
  "title",
  "game",
  "mod",
  "unmod",
  "ban",
  "unban",
  "timeout",
]);

/** Matching is Unicode-normalized and exact; reserved commands never become game-call aliases. */
export const GameCallMatcher = {
  normalize(text: string): string {
    return text
      .normalize("NFKC")
      .toLowerCase()
      .replace(/[\p{P}\p{S}\p{C}]+/gu, " ")
      .replace(/\s+/g, " ")
      .trim();
  },
  command(text: string): string | null {
    if (!text.startsWith("!") || text.startsWith("!!")) return null;
    const submitted = text.slice(1).trim();
    const first = GameCallMatcher.normalize(submitted.split(/\s+/)[0] ?? "");
    return submitted.length > 0 &&
      submitted.length <= 120 &&
      !reserved.has(first) &&
      GameCallMatcher.normalize(submitted)
      ? submitted
      : null;
  },
  custom(title: string): LedgerResult<GameCallGame> {
    const normalized = GameCallMatcher.normalize(title);
    return normalized && title.trim().length <= 120
      ? LedgerResult.ok({ kind: "custom", key: `custom:${normalized}`, title: title.trim() })
      : LedgerResult.error(
          "invalid_input",
          "Enter a custom game title of 1–120 characters containing letters or numbers.",
        );
  },
  index(inventory: GameCatalogInventory): GameCallCatalog {
    const providers = [
      ...new Set(inventory.items.flatMap((entry) => (entry.game ? [entry.game.provider] : []))),
    ].map(GameProvider.fromName);
    const projected = new Map(
      GamePicker.pool(inventory.items, providers, inventory.refreshedAt).games.map((game) => [
        game.slug,
        game,
      ]),
    );
    const bySlug = new Map<string, GameCallGame>();
    const byName = new Map<string, GameCallGame[]>();
    const games = new Map<string, GameCallGame>();
    for (const entry of inventory.items) {
      const label = projected.get(entry.slug);
      const game: GameCallGame = {
        kind: "catalog",
        slug: entry.slug,
        key: entry.game ? `catalog:${entry.game.key}` : `slot:${entry.slug}`,
        title: entry.game?.title ?? label?.title ?? entry.slug,
        provider: entry.game?.provider ?? label?.providerName ?? "Unclassified",
      };
      bySlug.set(entry.slug, game);
      games.set(game.key, game);
      for (const name of new Set([
        GameCallMatcher.normalize(game.title),
        GameCallMatcher.normalize(entry.slug),
      ])) {
        const matches = byName.get(name) ?? [];
        if (!matches.some((candidate) => candidate.key === game.key)) matches.push(game);
        byName.set(name, matches);
      }
    }
    return { bySlug, byName, games: [...games.values()] };
  },
  match(submitted: string, pool: GameCallPool, catalog: GameCallCatalog): GameCallMatch {
    const name = GameCallMatcher.normalize(submitted);
    const alias = pool.aliases.find((entry) => entry.name === name);
    if (alias)
      return {
        kind: "matched",
        game:
          alias.game.kind === "catalog"
            ? (catalog.bySlug.get(alias.game.slug) ?? alias.game)
            : alias.game,
      };
    const matches = catalog.byName.get(name) ?? [];
    const match = matches[0];
    if (matches.length === 1 && match) return { kind: "matched", game: match };
    // Calls are viewer choices, not catalogue-editing tasks. Unknown/ambiguous names keep their own identity.
    const named = GameCallMatcher.custom(submitted);
    return named.ok
      ? { kind: "matched", game: named.value }
      : { kind: "unmatched", candidates: [] };
  },
} as const;

/** The immutable local inventory identity invalidates the lookup index; ingestion performs no network fetches. */
export function createGameCallMatcher(store: GameCatalogStore) {
  let cached: { inventory: GameCatalogInventory; catalog: GameCallCatalog } | null = null;
  return {
    async load(): Promise<LedgerResult<GameCallCatalog>> {
      const inventory = await store.inventory();
      if (!inventory.ok) return inventory;
      if (cached?.inventory === inventory.value) return LedgerResult.ok(cached.catalog);
      const catalog = GameCallMatcher.index(inventory.value);
      cached = { inventory: inventory.value, catalog };
      return LedgerResult.ok(catalog);
    },
  };
}
export type GameCallMatcherSource = ReturnType<typeof createGameCallMatcher>;
