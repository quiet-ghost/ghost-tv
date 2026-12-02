import { LedgerActor } from "../ledger-profile.ts";
import { LedgerResult } from "../ledger-result.ts";
import type {
  TwitchAuthorizedAccount,
  TwitchTokens,
  TwitchTokenVault,
} from "../twitch/auth/twitch-auth.ts";
import type { TwitchDeviceAuthSource } from "../twitch/auth/twitch-device-auth.ts";
import type { TwitchTokenIdentity, TwitchUserId } from "../twitch/auth/twitch-identity.ts";
import type { HostOwnerGrant, HostOwnerStore } from "./host-owner.ts";

/** Tokens closer than this to expiry are refreshed before use. */
export const hostOwnerTokenMarginMs = 5 * 60_000;

const signedOut = () =>
  LedgerResult.error<never>(
    "access_denied",
    "The owner has not signed in with Twitch on this install. Sign in from the ghost-stream app; Twitch tools stay off until then.",
  );

/**
 * The owner's Device Code grant as a ready-to-use Twitch account. Every miss is serialized behind one promise: a
 * public client's refresh token works once, so two refreshes must never race. The new pair is persisted, revision
 * checked, before the access token is handed out.
 */
export function createHostOwnerToken(dependencies: {
  readonly store: HostOwnerStore;
  readonly vault: Pick<TwitchTokenVault, "open" | "seal" | "revision">;
  readonly source: Pick<TwitchDeviceAuthSource, "refresh">;
  readonly validate: (accessToken: string) => Promise<LedgerResult<TwitchTokenIdentity>>;
  readonly now: () => number;
}) {
  const { store, vault, source, validate, now } = dependencies;
  let cached: TwitchAuthorizedAccount | null = null;
  let loading: Promise<LedgerResult<TwitchAuthorizedAccount>> | null = null;

  const authorized = (
    grant: HostOwnerGrant,
    tokens: TwitchTokens,
    identity: TwitchTokenIdentity,
  ): TwitchAuthorizedAccount => {
    const at = now();
    return {
      identity: { ...identity, actor: LedgerActor.owner },
      tokens,
      account: {
        userId: grant.userId,
        login: identity.login,
        scopes: [...identity.scopes],
        validatedAt: at,
        expiresAt: at + identity.expiresInSeconds * 1000,
        revision: grant.revision,
        tokens: grant.sealed,
      },
    };
  };

  async function refresh(grant: HostOwnerGrant, tokens: TwitchTokens) {
    const next = await source.refresh(tokens.refreshToken);
    if (!next.ok) return next;
    const identity = await validate(next.value.accessToken);
    if (!identity.ok) return identity;
    if (identity.value.userId !== grant.userId)
      return LedgerResult.error<never>(
        "access_denied",
        "Twitch returned a token for a different account. Sign in again as the owner; the saved grant was not changed.",
      );
    const sealed = await vault.seal(grant.userId, next.value);
    if (!sealed.ok) return sealed;
    const replaced: HostOwnerGrant = {
      ...grant,
      login: identity.value.login,
      scopes: identity.value.scopes,
      sealed: sealed.value,
      revision: vault.revision(),
    };
    const written = store.replace(grant.revision, replaced);
    if (!written.ok) return written;
    return LedgerResult.ok(authorized(replaced, next.value, identity.value));
  }

  async function load(force: boolean): Promise<LedgerResult<TwitchAuthorizedAccount>> {
    const grant = store.read();
    if (!grant.ok) return grant;
    if (!grant.value) return signedOut();
    if (
      !force &&
      cached &&
      cached.account.revision === grant.value.revision &&
      cached.account.expiresAt - hostOwnerTokenMarginMs > now()
    )
      return LedgerResult.ok(cached);
    const tokens = await vault.open(grant.value.userId, grant.value.sealed);
    if (!tokens.ok) return tokens;
    if (!force) {
      const identity = await validate(tokens.value.accessToken);
      // Validation outages are reported, not "fixed" by spending the single-use refresh token.
      if (!identity.ok && identity.error.code !== "access_denied") return identity;
      if (
        identity.ok &&
        identity.value.userId === grant.value.userId &&
        identity.value.expiresInSeconds * 1000 > hostOwnerTokenMarginMs
      ) {
        cached = authorized(grant.value, tokens.value, identity.value);
        return LedgerResult.ok(cached);
      }
    }
    const refreshed = await refresh(grant.value, tokens.value);
    cached = refreshed.ok ? refreshed.value : null;
    return refreshed;
  }

  return {
    /** The owner's account for Twitch calls; `force` refreshes even a token that still validates. */
    account(force = false): Promise<LedgerResult<TwitchAuthorizedAccount>> {
      loading ??= load(force).finally(() => {
        loading = null;
      });
      return loading;
    },
    /** The owner's Twitch user ID, without contacting Twitch. */
    ownerId(): LedgerResult<TwitchUserId | null> {
      const grant = store.read();
      return grant.ok ? LedgerResult.ok(grant.value?.userId ?? null) : grant;
    },
  };
}

export type HostOwnerToken = ReturnType<typeof createHostOwnerToken>;
