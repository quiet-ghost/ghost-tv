import type { LedgerResult } from "../../ledger-result";
import type { TwitchUserId } from "../auth/twitch-identity";
import type {
  GameCallAction,
  GameCallCatalog,
  GameCallDisposition,
  GameCallExpected,
  GameCallGapReason,
  GameCallPool,
  GameCallReceipt,
  GameCallReceiptSummary,
  GameCallSubmission,
} from "./game-call-pool";
import type { TwitchChannelModeration } from "../events/twitch-channel-event";

/** Every mutation re-reads state inside one transaction; receipt lookup precedes the draw revision check. */
export type GameCallStore = {
  ensure(channelId: TwitchUserId, roundId: string, at: string): LedgerResult<GameCallPool>;
  read(channelId: TwitchUserId): LedgerResult<GameCallPool>;
  saved(): LedgerResult<readonly GameCallPool[]>;
  ingest(input: GameCallSubmission, catalog: GameCallCatalog): LedgerResult<GameCallDisposition>;
  moderate(event: TwitchChannelModeration): LedgerResult<void>;
  gap(channelId: TwitchUserId, reason: GameCallGapReason, at: string): LedgerResult<void>;
  openInterval(channelId: TwitchUserId, at: string): LedgerResult<void>;
  change(
    channelId: TwitchUserId,
    expected: GameCallExpected,
    action: GameCallAction,
    catalog: GameCallCatalog,
    at: string,
    roundId: string,
  ): LedgerResult<GameCallPool>;
  draw(
    channelId: TwitchUserId,
    expected: GameCallExpected,
    operationId: string,
    actorId: TwitchUserId,
    catalog: GameCallCatalog,
    at: string,
    random: () => number,
  ): LedgerResult<GameCallReceipt>;
  recent(channelId: TwitchUserId): LedgerResult<readonly GameCallReceiptSummary[]>;
};
