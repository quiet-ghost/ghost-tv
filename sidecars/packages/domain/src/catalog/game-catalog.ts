import { z } from "zod";
import { bonusGameSchema } from "../hunts/bonus-hunt";
import type { BonusGame } from "../hunts/bonus-hunt";
import type { LedgerResult } from "../ledger-result";
import type { GameProvider } from "./game-provider";

/** A bounded page can browse the complete public slot index, without limiting inventory coverage. */
export const GameCatalog = { pageSize: 60 } as const;

/** Only Rainbet slot slugs can cross the public catalog fetch boundary. */
export const rainbetSlotSlugSchema = z
  .string()
  .min(1)
  .max(250)
  .regex(/^[a-z0-9]+(?:-[a-z0-9]+)*$/);
/** Unresolved sitemap titles remain searchable until their public game metadata is loaded. */
export const gameCatalogEntrySchema = z.object({
  slug: rainbetSlotSlugSchema,
  game: bonusGameSchema.nullable(),
});
/** Catalog pages contain public inventory only; imported suggestions have their own endpoint. */
export const gameCatalogSearchSchema = z.object({
  items: z.array(gameCatalogEntrySchema),
  total: z.number().int().nonnegative(),
  page: z.number().int().positive(),
  pageSize: z.literal(GameCatalog.pageSize),
  catalogSize: z.number().int().nonnegative(),
  refreshedAt: z.iso.datetime().nullable(),
});
/** Imported suggestions are independently available even when the public catalog is offline. */
export const playedGamesSchema = z.object({ games: z.array(bonusGameSchema).max(20) });
/** Parsed full inventory is server-side and cached by immutable identity, never rendered wholesale. */
export type GameCatalogInventory = {
  readonly items: readonly z.infer<typeof gameCatalogEntrySchema>[];
  readonly refreshedAt: string | null;
};
/** Public catalog source never receives private bets, balances, or account credentials. */
export interface GameCatalogSource {
  index(signal: AbortSignal): Promise<LedgerResult<string[]>>;
  game(slug: string, signal: AbortSignal): Promise<LedgerResult<BonusGame>>;
  providers?(signal: AbortSignal): Promise<LedgerResult<GameProvider[]>>;
}
/** Locally cached inventory separates sitemap presence from verified game metadata. */
export interface GameCatalogStore {
  inventory(): Promise<LedgerResult<GameCatalogInventory>>;
  search(
    query: string,
    page: number,
  ): Promise<LedgerResult<z.infer<typeof gameCatalogSearchSchema>>>;
  refresh(slugs: readonly string[], now: string): Promise<LedgerResult<number>>;
  read(slug: string): Promise<LedgerResult<z.infer<typeof gameCatalogEntrySchema>>>;
  resolve(slug: string, game: BonusGame): Promise<LedgerResult<BonusGame>>;
  find(key: string): Promise<LedgerResult<BonusGame>>;
}
