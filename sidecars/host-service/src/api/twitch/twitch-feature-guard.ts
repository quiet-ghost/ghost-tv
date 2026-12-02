import type { MiddlewareHandler } from "hono";
import { getCookie } from "hono/cookie";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { TwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Feature routers receive a parsed channel and the cookie's own verified Twitch account. */
export type TwitchFeatureContext = {
  Variables: {
    actor: LedgerActor;
    twitchAccount: TwitchAuthorizedAccount;
    twitchChannel: TwitchUserId;
  };
};
export function createTwitchFeatureGuard(
  auth: TwitchAuthService,
  cookieName: string,
): MiddlewareHandler<TwitchFeatureContext> {
  return async (context, next) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Choose a valid configured Twitch channel.",
      });
    const account = await auth.session(
      getCookie(context, cookieName),
      context.req.method !== "GET",
    );
    if (!account.ok) return ledgerFailureResponse(account.error);
    if (!account.value)
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Sign in with your own Twitch account before using this feature.",
      });
    context.set("twitchAccount", account.value);
    context.set("twitchChannel", channel.data);
    await next();
  };
}
