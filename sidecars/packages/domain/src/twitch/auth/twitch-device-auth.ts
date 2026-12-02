import type { LedgerResult } from "../../ledger-result.ts";
import type { TwitchTokens } from "./twitch-auth.ts";

/**
 * A started Device Code sign-in. `deviceCode` is the polling secret and never leaves the service; the user sees
 * only `userCode` and `verificationUri` (which Twitch prefills with the code).
 */
export type TwitchDeviceAuthorization = {
  readonly deviceCode: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly expiresInSeconds: number;
  readonly intervalSeconds: number;
};

/** One poll of the token endpoint; only `authorized` carries credentials. */
export type TwitchDevicePoll =
  | { readonly kind: "pending" }
  | { readonly kind: "slow_down"; readonly intervalSeconds: number }
  | { readonly kind: "authorized"; readonly tokens: TwitchTokens }
  | { readonly kind: "denied" }
  | { readonly kind: "expired" };

/** Device Code grant for a public client: no client secret, and every refresh token works exactly once. */
export type TwitchDeviceAuthSource = {
  start(scopes: readonly string[]): Promise<LedgerResult<TwitchDeviceAuthorization>>;
  poll(
    authorization: Pick<TwitchDeviceAuthorization, "deviceCode" | "intervalSeconds">,
    scopes: readonly string[],
  ): Promise<LedgerResult<TwitchDevicePoll>>;
  /** Spends `refreshToken`; persist the returned pair before discarding the old one. */
  refresh(refreshToken: string): Promise<LedgerResult<TwitchTokens>>;
};
