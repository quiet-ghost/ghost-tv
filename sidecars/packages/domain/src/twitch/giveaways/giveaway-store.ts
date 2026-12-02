import type { LedgerResult } from "../../ledger-result";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChannelEvent } from "../events/twitch-channel-event";
import type {
  GiveawayAnnouncement,
  GiveawayBot,
  GiveawayData,
  GiveawayGap,
  GiveawayInput,
  GiveawayPool,
  GiveawayReceipt,
} from "./giveaway";

/** SQLite atomically owns operator commands, current entrants, claim transitions and durable draw receipts. */
export type GiveawayStore = {
  ensure(channel: TwitchUserId): LedgerResult<GiveawayPool>;
  read(channel: TwitchUserId): LedgerResult<GiveawayPool | null>;
  active(): LedgerResult<readonly GiveawayPool[]>;
  snapshot(channel: TwitchUserId, page: number, historyPage: number): LedgerResult<GiveawayData>;
  operation(
    channel: TwitchUserId,
    actor: TwitchUserId,
    input: GiveawayInput,
  ): LedgerResult<GiveawayReceipt | null>;
  apply(
    channel: TwitchUserId,
    actor: TwitchUserId,
    input: GiveawayInput,
    at: string,
    poolId: string,
    bots: readonly GiveawayBot[],
    random: () => number,
  ): LedgerResult<GiveawayReceipt>;
  ingest(channel: TwitchUserId, poolId: string, event: TwitchChannelEvent): LedgerResult<void>;
  gap(channel: TwitchUserId, reason: GiveawayGap["reason"], at: string): LedgerResult<void>;
  openInterval(channel: TwitchUserId, at: string): LedgerResult<void>;
  claimAnnouncement(channel: TwitchUserId, operationId: string): LedgerResult<string | null>;
  finishAnnouncement(
    channel: TwitchUserId,
    operationId: string,
    result: GiveawayAnnouncement,
  ): LedgerResult<void>;
  recoverAnnouncements(): LedgerResult<void>;
};
