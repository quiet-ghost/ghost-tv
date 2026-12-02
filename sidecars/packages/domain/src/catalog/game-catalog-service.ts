import type { z } from "zod";
import type { BonusGame } from "../hunts/bonus-hunt";
import type { GameCatalogSource, GameCatalogStore, gameCatalogSearchSchema } from "./game-catalog";
import type { GameProvider } from "./game-provider";
import { LedgerResult } from "../ledger-result";

/** Hunt and wheel routes share bounded public discovery and metadata resolution. */
export interface GameCatalogService {
  page(query: string, page: number): Promise<LedgerResult<z.infer<typeof gameCatalogSearchSchema>>>;
  refresh(): Promise<LedgerResult<number>>;
  providers(): Promise<LedgerResult<readonly GameProvider[]>>;
  resolve(slug: string, signal: AbortSignal): Promise<LedgerResult<BonusGame>>;
}

/** Discovery survives canceled searches; provider metadata is shared for at most one hour. */
export function createGameCatalogService(
  store: GameCatalogStore,
  source: GameCatalogSource | null,
  now: () => Date,
): GameCatalogService {
  let refreshing: Promise<LedgerResult<number>> | null = null;
  let loadingProviders: Promise<LedgerResult<readonly GameProvider[]>> | null = null;
  let providerCache: { providers: readonly GameProvider[]; expiresAt: number } | null = null;
  const refresh = async (): Promise<LedgerResult<number>> => {
    if (refreshing) return refreshing;
    const load = async (): Promise<LedgerResult<number>> => {
      if (!source)
        return LedgerResult.error(
          "catalog_unavailable",
          "The catalog source is unavailable. Use an imported game or retry later.",
        );
      const loaded = await source.index(AbortSignal.timeout(20_000));
      if (!loaded.ok) return loaded;
      const saved = await store.refresh(loaded.value, now().toISOString());
      if (saved.ok) providerCache = null;
      return saved;
    };
    refreshing = load();
    try {
      return await refreshing;
    } finally {
      refreshing = null;
    }
  };
  return {
    refresh,
    async page(query, page) {
      const cached = await store.search(query, page);
      if (!cached.ok || cached.value.catalogSize || !source) return cached;
      const loaded = await refresh();
      return loaded.ok ? store.search(query, page) : loaded;
    },
    async providers() {
      if (providerCache && providerCache.expiresAt > now().getTime())
        return LedgerResult.ok(providerCache.providers);
      if (loadingProviders) return loadingProviders;
      const load = async (): Promise<LedgerResult<readonly GameProvider[]>> => {
        if (!source?.providers)
          return LedgerResult.error(
            "catalog_unavailable",
            "Provider discovery is unavailable. Reload the picker when the public catalog source is connected.",
          );
        const result = await source.providers(AbortSignal.timeout(20_000));
        if (result.ok)
          providerCache = { providers: result.value, expiresAt: now().getTime() + 3_600_000 };
        return result;
      };
      loadingProviders = load();
      try {
        return await loadingProviders;
      } finally {
        loadingProviders = null;
      }
    },
    async resolve(slug, signal) {
      const cached = await store.read(slug);
      if (!cached.ok) return cached;
      if (cached.value.game) return LedgerResult.ok(cached.value.game);
      if (!source)
        return LedgerResult.error(
          "catalog_unavailable",
          "Game metadata is unavailable. Retry when the public catalog source is connected.",
        );
      const game = await source.game(slug, signal);
      return game.ok ? store.resolve(slug, game.value) : game;
    },
  };
}
