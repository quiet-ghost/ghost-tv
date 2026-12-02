import { z } from "zod";
import { betRecordSchema } from "./bet-record";
import type { BetRecord } from "./bet-record";
import { currencySchema } from "../bet-money";
import { importSummarySchema } from "./bet-import";
import type { ImportMetadata, ImportSummary } from "./bet-import";
import type { ParsedImport } from "./rainbet-csv";
import type { LedgerResult } from "../ledger-result";
import type { GameTimelineFilter, HistoryFilter, ReportFilter } from "./ledger-query";
import type { ReportBucket } from "./ledger-report";
import type { WalletStore } from "../wallet/wallet-ledger";
import type { BonusHuntStore } from "../hunts/bonus-hunt-store";
import type { GameCatalogStore } from "../catalog/game-catalog";
import type { HuntOverlayStore } from "../overlays/hunt-overlay-store";

/** Import log entries record the first successful merge for each owner/file hash. */
export const importLogSchema = z.object({
  hash: z.string(),
  filename: z.string(),
  importedAt: z.string(),
  summary: importSummarySchema,
});

/** Workspace coverage is imported history, not a claim of complete lifetime data. */
export const workspaceSchema = z.object({
  rows: z.number().int(),
  complete: z.number().int(),
  pending: z.number().int(),
  rollback: z.number().int(),
  games: z.number().int(),
  providers: z.array(z.string()),
  currencies: z.array(currencySchema),
  from: z.string().nullable(),
  to: z.string().nullable(),
  imports: z.array(importLogSchema),
});

/** Workspace metadata does not depend on the active dashboard filters. */
export type WorkspaceSummary = z.infer<typeof workspaceSchema>;

/** Native monetary fields remain exact fixed-point values in history DTOs. */
export const historyPageSchema = z.object({
  rows: z.array(betRecordSchema),
  total: z.number().int(),
  page: z.number().int(),
  pageSize: z.number().int(),
});

/** Bounded source history page, including non-complete records when requested. */
export type HistoryPage = z.infer<typeof historyPageSchema>;

/** Owner-scoped asynchronous persistence seam; Bun/Drizzle handles remain private. */
export interface LedgerStore {
  readonly wallet: WalletStore;
  readonly hunts: BonusHuntStore;
  readonly catalog: GameCatalogStore;
  readonly overlays: HuntOverlayStore;
  previewImport(ownerId: string, input: ParsedImport): Promise<LedgerResult<ImportSummary>>;
  importBets(
    ownerId: string,
    input: ParsedImport,
    metadata: ImportMetadata,
  ): Promise<LedgerResult<ImportSummary>>;
  reportRows(ownerId: string, filter: ReportFilter): Promise<LedgerResult<readonly ReportBucket[]>>;
  betHistory(ownerId: string, filter: HistoryFilter): Promise<LedgerResult<HistoryPage>>;
  gameBets(
    ownerId: string,
    filter: GameTimelineFilter,
  ): Promise<LedgerResult<readonly BetRecord[]>>;
  workspace(ownerId: string): Promise<LedgerResult<WorkspaceSummary>>;
}
