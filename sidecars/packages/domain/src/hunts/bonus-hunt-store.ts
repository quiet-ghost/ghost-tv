import type { BonusHunt, BonusEntry, BonusGame } from "./bonus-hunt";
import type { LedgerResult } from "../ledger-result";

/** Hunts per history page (`BonusHuntStore.list`). */
export const bonusHuntPageSize = 12;
/** Bounded history pages retain full hunt snapshots for reproducible summaries. */
export type BonusHuntPage = {
  readonly items: readonly BonusHunt[];
  readonly active: BonusHunt | null;
  readonly total: number;
  readonly page: number;
};
/** Owner-scoped persistence guards whole-hunt updates atomically by revision. */
export interface BonusHuntStore {
  create(ownerId: string, hunt: BonusHunt): Promise<LedgerResult<BonusHunt>>;
  read(ownerId: string, id: string): Promise<LedgerResult<BonusHunt>>;
  remove(ownerId: string, id: string, expectedRevision: number): Promise<LedgerResult<string>>;
  list(ownerId: string, page: number, historyOnly: boolean): Promise<LedgerResult<BonusHuntPage>>;
  save(
    ownerId: string,
    expectedRevision: number,
    next: BonusHunt,
  ): Promise<LedgerResult<BonusHunt>>;
  pastBonuses(
    ownerId: string,
    gameKey: string,
    excludeHuntId: string,
  ): Promise<LedgerResult<BonusEntry[]>>;
  playedGames(ownerId: string, query: string): Promise<LedgerResult<BonusGame[]>>;
}
