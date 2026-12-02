import type { TwitchAuthorizedAccount, TwitchSendResult } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { LedgerResult } from "../../ledger-result";
import type { GiveawayBot } from "./giveaway";

/** Management verifies the operator's actual role; announcements explicitly use the broadcaster's own grant. */
export type GiveawaySource = {
  role(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<"broadcaster" | "moderator" | "viewer">>;
  bots(
    account: TwitchAuthorizedAccount,
    logins: readonly string[],
  ): Promise<LedgerResult<readonly GiveawayBot[]>>;
  announce(
    owner: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    text: string,
  ): Promise<LedgerResult<TwitchSendResult>>;
};
