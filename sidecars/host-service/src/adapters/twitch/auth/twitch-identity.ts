import { z } from "zod";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchTokenIdentity } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const validationSchema = z.object({
  client_id: z.string().min(1),
  user_id: twitchUserIdSchema,
  login: z
    .string()
    .regex(/^[a-z0-9_]+$/)
    .max(25),
  scopes: z.array(z.string().min(1)).max(200),
  expires_in: z.number().int().positive(),
});

/** Validates individual user tokens against Twitch and the configured app; response bodies and tokens never enter errors. */
export function createTwitchIdentitySource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
) {
  return {
    async validate(
      accessToken: string,
      signal?: AbortSignal,
    ): Promise<LedgerResult<TwitchTokenIdentity>> {
      if (!/^[a-zA-Z0-9_-]{1,2048}$/.test(accessToken)) {
        return LedgerResult.error(
          "access_denied",
          "The Twitch token is invalid. Reconnect your own Twitch account.",
        );
      }
      try {
        const timeout = AbortSignal.timeout(10_000);
        const response = await fetcher(
          new Request("https://id.twitch.tv/oauth2/validate", {
            headers: { Authorization: `OAuth ${accessToken}` },
            redirect: "error",
            signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
          }),
        );
        if (response.status === 401) {
          return LedgerResult.error(
            "access_denied",
            "Twitch authorization has expired or been revoked. Reconnect your own Twitch account before sending or moderating.",
          );
        }
        if (!response.ok) {
          return LedgerResult.error(
            "request_failed",
            "Twitch token validation is unavailable. Retry shortly; no Twitch action was performed.",
          );
        }
        const parsed = validationSchema.safeParse(await response.json());
        if (!parsed.success || parsed.data.client_id !== clientId) {
          return LedgerResult.error(
            "access_denied",
            "Twitch did not verify an active user token for this application. Reconnect your own Twitch account.",
          );
        }
        return LedgerResult.ok({
          userId: parsed.data.user_id,
          login: parsed.data.login,
          scopes: parsed.data.scopes,
          expiresInSeconds: parsed.data.expires_in,
        });
      } catch {
        return LedgerResult.error(
          "request_failed",
          "Twitch token validation was interrupted or returned unreadable data. Retry the connection; no Twitch action was performed.",
        );
      }
    },
    /** Revokes a user token issued to this (public) client; no client secret is involved. */
    async revoke(accessToken: string): Promise<LedgerResult<void>> {
      try {
        const response = await fetcher(
          new Request("https://id.twitch.tv/oauth2/revoke", {
            method: "POST",
            redirect: "error",
            signal: AbortSignal.timeout(10_000),
            body: new URLSearchParams({ client_id: clientId, token: accessToken }),
          }),
        );
        if (response.ok) return LedgerResult.ok(undefined);
      } catch {
        /* Reported below without the token or response body. */
      }
      return LedgerResult.error(
        "request_failed",
        "Twitch did not confirm revoking the token. It expires on its own within hours; remove the app in Twitch Settings → Connections to end it sooner.",
      );
    },
  };
}
