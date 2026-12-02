import { z } from "zod";
import type {
  TwitchOAuthSource,
  TwitchTokens,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchTokensSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createTwitchIdentitySource } from "./twitch-identity";
import { createTwitchChatSender } from "../chat/twitch-chat-sender";
import { TwitchModeration } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";

const tokenResponse = z.object({
  access_token: z.string(),
  refresh_token: z.string(),
  token_type: z.literal("bearer"),
});
/** Authorization Code grant and Helix calls use explicit credentials; opaque provider errors are never returned. */
export function createTwitchOAuthSource(
  fetcher: (request: Request) => Promise<Response>,
  settings: {
    readonly clientId: string;
    readonly clientSecret: string;
    readonly redirectUri: string;
  },
): TwitchOAuthSource {
  const sender = createTwitchChatSender(fetcher, settings.clientId);
  const token = async (fields: Record<string, string>): Promise<LedgerResult<TwitchTokens>> => {
    try {
      const response = await fetcher(
        new Request("https://id.twitch.tv/oauth2/token", {
          method: "POST",
          redirect: "error",
          signal: AbortSignal.timeout(10_000),
          body: new URLSearchParams({
            client_id: settings.clientId,
            client_secret: settings.clientSecret,
            ...fields,
          }),
        }),
      );
      if (response.status === 400 || response.status === 401)
        return LedgerResult.error(
          "access_denied",
          "Twitch rejected the authorization grant. Reconnect your Twitch account; no chat action was performed.",
        );
      if (!response.ok)
        return LedgerResult.error(
          "request_failed",
          "Twitch authorization is unavailable. Retry shortly; existing saved data is preserved.",
        );
      const parsed = tokenResponse.safeParse(await response.json());
      if (!parsed.success)
        return LedgerResult.error(
          "request_failed",
          "Twitch returned an incomplete authorization grant. Reconnect your account; no credentials were saved.",
        );
      const tokens = twitchTokensSchema.safeParse({
        accessToken: parsed.data.access_token,
        refreshToken: parsed.data.refresh_token,
      });
      return tokens.success
        ? LedgerResult.ok(tokens.data)
        : LedgerResult.error(
            "request_failed",
            "Twitch returned an invalid token pair. Reconnect your account; no credentials were saved.",
          );
    } catch {
      return LedgerResult.error(
        "request_failed",
        "Twitch authorization was interrupted. Restart sign-in to check the grant; credentials were not logged.",
      );
    }
  };
  return {
    authorizeUrl(state) {
      const url = new URL("https://id.twitch.tv/oauth2/authorize");
      url.search = new URLSearchParams({
        client_id: settings.clientId,
        redirect_uri: settings.redirectUri,
        response_type: "code",
        scope: TwitchModeration.requestedScopes.join(" "),
        state,
        force_verify: "true",
      }).toString();
      return url.toString();
    },
    exchange: (code) =>
      token({ grant_type: "authorization_code", code, redirect_uri: settings.redirectUri }),
    refresh: (refreshToken) => token({ grant_type: "refresh_token", refresh_token: refreshToken }),
    validate: createTwitchIdentitySource(fetcher, settings.clientId).validate,
    async revoke(accessToken) {
      try {
        const response = await fetcher(
          new Request("https://id.twitch.tv/oauth2/revoke", {
            method: "POST",
            redirect: "error",
            signal: AbortSignal.timeout(10_000),
            body: new URLSearchParams({ client_id: settings.clientId, token: accessToken }),
          }),
        );
        if (response.ok) return LedgerResult.ok(undefined);
      } catch {
        /* Local removal is already committed; the caller receives the remote-revocation failure below. */
      }
      return LedgerResult.error(
        "request_failed",
        "The account was disconnected locally, but Twitch revocation could not be confirmed. Remove this app in Twitch Settings → Connections to revoke its authorization.",
      );
    },
    send: (accessToken, actor, input) => sender.send(accessToken, actor, input),
  };
}
