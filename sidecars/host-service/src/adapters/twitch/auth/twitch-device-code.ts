import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchTokensSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchTokens } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type {
  TwitchDeviceAuthSource,
  TwitchDeviceAuthorization,
  TwitchDevicePoll,
} from "@ghost-stream/domain/twitch/auth/twitch-device-auth.ts";

const deviceGrant = "urn:ietf:params:oauth:grant-type:device_code";
/** RFC 8628: each `slow_down` adds five seconds to the polling interval. */
const slowDownSeconds = 5;

const authorizationResponse = z.object({
  device_code: z.string().min(1).max(4096),
  user_code: z.string().min(1).max(64),
  verification_uri: z.url({ protocol: /^https$/, hostname: /^(www\.)?twitch\.tv$/ }).max(2048),
  expires_in: z.number().int().positive(),
  interval: z.number().int().nonnegative().default(5),
});
const tokenResponse = z.object({
  access_token: z.string(),
  refresh_token: z.string(),
  token_type: z.literal("bearer"),
});
/** Documented non-success poll messages; anything else is treated as an unreadable response. */
const pollErrorResponse = z.object({
  message: z.enum([
    "authorization_pending",
    "slow_down",
    "access_denied",
    "expired_token",
    "invalid device code",
  ]),
});

function pollState(
  message: z.infer<typeof pollErrorResponse>["message"],
  intervalSeconds: number,
): TwitchDevicePoll {
  switch (message) {
    case "authorization_pending":
      return { kind: "pending" };
    case "slow_down":
      return { kind: "slow_down", intervalSeconds: intervalSeconds + slowDownSeconds };
    case "access_denied":
      return { kind: "denied" };
    case "expired_token":
    case "invalid device code":
      return { kind: "expired" };
  }
}

const unavailable = <T>(): LedgerResult<T> =>
  LedgerResult.error(
    "request_failed",
    "Twitch sign-in is unavailable or returned unreadable data. Retry shortly; no account or token was changed.",
  );

function tokensFrom(
  parsed: ReturnType<typeof tokenResponse.safeParse>,
): LedgerResult<TwitchTokens> {
  const tokens = parsed.success
    ? twitchTokensSchema.safeParse({
        accessToken: parsed.data.access_token,
        refreshToken: parsed.data.refresh_token,
      })
    : null;
  return tokens?.success
    ? LedgerResult.ok(tokens.data)
    : LedgerResult.error(
        "request_failed",
        "Twitch returned an incomplete token pair. Sign in again; no credentials were saved.",
      );
}

/**
 * Device Code grant for a public Twitch client (no client secret). Token values and provider messages never enter
 * returned errors.
 */
export function createTwitchDeviceCodeSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): TwitchDeviceAuthSource {
  const post = (url: string, fields: Record<string, string>) =>
    fetcher(
      new Request(url, {
        method: "POST",
        redirect: "error",
        signal: AbortSignal.timeout(10_000),
        body: new URLSearchParams({ client_id: clientId, ...fields }),
      }),
    );

  return {
    async start(scopes): Promise<LedgerResult<TwitchDeviceAuthorization>> {
      try {
        const response = await post("https://id.twitch.tv/oauth2/device", {
          scopes: scopes.join(" "),
        });
        if (response.status === 400 || response.status === 401)
          return LedgerResult.error(
            "access_denied",
            "Twitch rejected the sign-in request for this application. Check the configured Twitch client ID; no account was changed.",
          );
        if (!response.ok) return unavailable();
        const parsed = authorizationResponse.safeParse(await response.json());
        if (!parsed.success) return unavailable();
        return LedgerResult.ok({
          deviceCode: parsed.data.device_code,
          userCode: parsed.data.user_code,
          verificationUri: parsed.data.verification_uri,
          expiresInSeconds: parsed.data.expires_in,
          intervalSeconds: parsed.data.interval,
        });
      } catch {
        return unavailable();
      }
    },

    async poll(authorization, scopes): Promise<LedgerResult<TwitchDevicePoll>> {
      try {
        const response = await post("https://id.twitch.tv/oauth2/token", {
          scopes: scopes.join(" "),
          device_code: authorization.deviceCode,
          grant_type: deviceGrant,
        });
        const body = await response.json();
        if (response.ok) {
          const tokens = tokensFrom(tokenResponse.safeParse(body));
          return tokens.ok ? LedgerResult.ok({ kind: "authorized", tokens: tokens.value }) : tokens;
        }
        const failure = pollErrorResponse.safeParse(body);
        return failure.success
          ? LedgerResult.ok(pollState(failure.data.message, authorization.intervalSeconds))
          : unavailable();
      } catch {
        return unavailable();
      }
    },

    async refresh(refreshToken): Promise<LedgerResult<TwitchTokens>> {
      try {
        const response = await post("https://id.twitch.tv/oauth2/token", {
          grant_type: "refresh_token",
          refresh_token: refreshToken,
        });
        if (response.status === 400 || response.status === 401)
          return LedgerResult.error(
            "access_denied",
            "Twitch no longer accepts this sign-in (the refresh token was spent, revoked, or unused for 30 days). Sign in with Twitch again; saved data is preserved.",
          );
        if (!response.ok) return unavailable();
        return tokensFrom(tokenResponse.safeParse(await response.json()));
      } catch {
        return unavailable();
      }
    },
  };
}
