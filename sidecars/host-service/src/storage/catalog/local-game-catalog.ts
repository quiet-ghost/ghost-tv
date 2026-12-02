import type { Database } from "bun:sqlite";
import { z } from "zod";
import { bonusGameSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import {
  GameCatalog,
  gameCatalogEntrySchema,
  rainbetSlotSlugSchema,
} from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { gameCatalogSearchSchema } from "@ghost-stream/domain/catalog/game-catalog.ts";
import type {
  GameCatalogInventory,
  GameCatalogStore,
} from "@ghost-stream/domain/catalog/game-catalog.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createLocalReadCache } from "../local-read-cache";

const rowSchema = z.object({ slug: rainbetSlotSlugSchema, game_payload: z.string().nullable() });
async function catalogStorage<T>(work: () => LedgerResult<T>): Promise<LedgerResult<T>> {
  try {
    return work();
  } catch (error) {
    console.error("game_catalog_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not read or update the game catalog. Previous catalog data is preserved; check database availability.",
    );
  }
}
/** Catalog refreshes preserve resolved metadata and identities used by older hunts. */
export function createLocalGameCatalog(sqlite: Database): GameCatalogStore {
  const inventories = createLocalReadCache<GameCatalogInventory>(
    sqlite,
    1,
    25_001,
    (inventory) => inventory.items.length + 1,
  );
  const searches = createLocalReadCache<z.infer<typeof gameCatalogSearchSchema>>(
    sqlite,
    64,
    4000,
    (page) => page.items.length + 1,
  );
  const statuses = createLocalReadCache<{ count: number; date: string | null }>(
    sqlite,
    1,
    1,
    () => 1,
  );
  const identities = createLocalReadCache<Map<string, z.infer<typeof bonusGameSchema>>>(
    sqlite,
    1,
    25_001,
    (games) => games.size + 1,
  );
  return {
    inventory() {
      return catalogStorage(() => {
        const cached = inventories.get("inventory");
        if (cached) return LedgerResult.ok(cached);
        const rows = z
          .array(rowSchema)
          .parse(
            sqlite
              .query(
                "SELECT slug,game_payload FROM hunt_game_catalog WHERE listed = 1 ORDER BY slug",
              )
              .all(),
          );
        const status = z
          .object({ date: z.string().nullable() })
          .parse(
            sqlite
              .query("SELECT max(seen_at) AS date FROM hunt_game_catalog WHERE listed = 1")
              .get(),
          );
        const inventory = {
          items: rows.map((row) =>
            gameCatalogEntrySchema.parse({
              slug: row.slug,
              game: row.game_payload ? JSON.parse(row.game_payload) : null,
            }),
          ),
          refreshedAt: status.date,
        };
        inventories.set("inventory", inventory);
        return LedgerResult.ok(inventory);
      });
    },
    search(query, page) {
      return catalogStorage(() => {
        const key = JSON.stringify([query.toLowerCase(), page]);
        const cached = searches.get(key);
        if (cached) return LedgerResult.ok(cached);
        const predicate =
          "listed = 1 AND (instr(replace(slug, '-', ' '), ?) > 0 OR instr(lower(coalesce(json_extract(game_payload, '$.title'), '')), ?) > 0 OR instr(lower(coalesce(json_extract(game_payload, '$.provider'), '')), ?) > 0)";
        const needle = query.toLowerCase().replaceAll("-", " ");
        const total = z
          .object({ count: z.number().int() })
          .parse(
            sqlite
              .query(`SELECT count(*) AS count FROM hunt_game_catalog WHERE ${predicate}`)
              .get(needle, query.toLowerCase(), query.toLowerCase()),
          );
        const currentPage = Math.min(
          page,
          Math.max(1, Math.ceil(total.count / GameCatalog.pageSize)),
        );
        const rows = z
          .array(rowSchema)
          .parse(
            sqlite
              .query(
                `SELECT slug,game_payload FROM hunt_game_catalog WHERE ${predicate} ORDER BY slug LIMIT ? OFFSET ?`,
              )
              .all(
                needle,
                query.toLowerCase(),
                query.toLowerCase(),
                GameCatalog.pageSize,
                (currentPage - 1) * GameCatalog.pageSize,
              ),
          );
        const status =
          statuses.get("status") ??
          z
            .object({ count: z.number().int(), date: z.string().nullable() })
            .parse(
              sqlite
                .query(
                  "SELECT count(*) AS count,max(seen_at) AS date FROM hunt_game_catalog WHERE listed = 1",
                )
                .get(),
            );
        statuses.set("status", status);
        const result = {
          items: rows.map((row) =>
            gameCatalogEntrySchema.parse({
              slug: row.slug,
              game: row.game_payload ? JSON.parse(row.game_payload) : null,
            }),
          ),
          total: total.count,
          page: currentPage,
          pageSize: GameCatalog.pageSize,
          catalogSize: status.count,
          refreshedAt: status.date,
        };
        searches.set(key, result);
        return LedgerResult.ok(result);
      });
    },
    refresh(slugs, now) {
      return catalogStorage(() => {
        const result = sqlite.transaction(() => {
          const parsed = z.array(rainbetSlotSlugSchema).min(1).max(25_000).parse(slugs);
          sqlite.query("UPDATE hunt_game_catalog SET listed = 0").run();
          const insert = sqlite.query(
            "INSERT INTO hunt_game_catalog (slug,game_payload,listed,seen_at) VALUES (?,NULL,1,?) ON CONFLICT(slug) DO UPDATE SET listed = 1, seen_at = excluded.seen_at",
          );
          for (const slug of parsed) insert.run(slug, now);
          return LedgerResult.ok(parsed.length);
        })();
        searches.clear();
        statuses.clear();
        inventories.clear();
        return result;
      });
    },
    read(slug) {
      return catalogStorage(() => {
        const saved = sqlite
          .query("SELECT slug,game_payload FROM hunt_game_catalog WHERE slug = ?")
          .get(slug);
        if (!saved)
          return LedgerResult.error(
            "not_found",
            "Game is not in the saved catalog. Refresh the catalog or add it manually.",
          );
        const row = rowSchema.parse(saved);
        return LedgerResult.ok(
          gameCatalogEntrySchema.parse({
            slug: row.slug,
            game: row.game_payload ? JSON.parse(row.game_payload) : null,
          }),
        );
      });
    },
    resolve(slug, game) {
      return catalogStorage(() => {
        const parsed = bonusGameSchema.parse(game);
        const write = sqlite
          .query("UPDATE hunt_game_catalog SET game_payload = ? WHERE slug = ?")
          .run(JSON.stringify(parsed), slug);
        searches.clear();
        identities.clear();
        inventories.clear();
        return write.changes
          ? LedgerResult.ok(parsed)
          : LedgerResult.error("not_found", "Refresh the catalog before selecting this game.");
      });
    },
    find(key) {
      return catalogStorage(() => {
        let games = identities.get("games");
        if (!games) {
          const rows = z
            .array(z.object({ game_payload: z.string() }))
            .parse(
              sqlite
                .query("SELECT game_payload FROM hunt_game_catalog WHERE game_payload IS NOT NULL")
                .all(),
            );
          games = new Map(
            rows.map((row) => {
              const game = bonusGameSchema.parse(JSON.parse(row.game_payload));
              return [game.key, game];
            }),
          );
          identities.set("games", games);
        }
        const game = games.get(key);
        if (!game)
          return LedgerResult.error(
            "not_found",
            "Select this game from the catalog again to load its verified details.",
          );
        return LedgerResult.ok(game);
      });
    },
  };
}
