import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { LedgerResult } from "../../ledger-result";
import type { TwitchChannelEvent } from "./twitch-channel-event";

/** Collection uses the owner's read/moderation grant and keeps envelope timestamps outside the chat renderer. */
export type TwitchChannelSource = {
  connect(input: {
    readonly channelId: TwitchUserId;
    readonly account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>;
    readonly onEvent: (event: TwitchChannelEvent) => void;
    readonly onState: (state: "connecting" | "live" | "gap" | "unavailable") => void;
  }): { close(): Promise<void> };
};
