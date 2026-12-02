import type { AccessTokenWithUserId, AuthProvider } from "@twurple/auth";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

/** SDK requests must name this exact actor; empty scope sets do not authorize account fallback. */
export function createTwurpleUserAuth(
  clientId: string,
  userId: TwitchUserId,
  account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>,
  active: () => boolean,
): AuthProvider {
  let scopes: string[] = [];
  const token = async (force: boolean): Promise<AccessTokenWithUserId> => {
    const result = await account(force);
    if (!active() || !result.ok || result.value.identity.userId !== userId)
      throw new Error("Twitch EventSub account authorization is unavailable.");
    const saved = result.value;
    scopes = [...saved.identity.scopes];
    return {
      userId,
      accessToken: saved.tokens.accessToken,
      refreshToken: null,
      scope: scopes,
      obtainmentTimestamp: saved.account.validatedAt,
      expiresIn: Math.max(0, (saved.account.expiresAt - saved.account.validatedAt) / 1000),
    };
  };
  return {
    clientId,
    getCurrentScopesForUser: (user) => (user === userId ? scopes : []),
    getAccessTokenForUser: async (user, ...scopeSets) => {
      if (user !== userId) return null;
      const value = await token(false);
      return scopeSets.every(
        (set) => !set || set.length === 0 || set.some((scope) => value.scope.includes(scope)),
      )
        ? value
        : null;
    },
    getAnyAccessToken: async (user) => {
      if (user !== userId) throw new Error("Twitch EventSub requires an explicit acting user.");
      return token(false);
    },
    refreshAccessTokenForUser: async (user) => {
      if (user !== userId) throw new Error("Twitch EventSub cannot refresh another user's token.");
      return token(true);
    },
  };
}
