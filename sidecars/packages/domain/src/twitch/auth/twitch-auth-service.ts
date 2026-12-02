import { LedgerResult } from "../../ledger-result";
import type { TwitchChatAccess } from "../chat/chat-workspace";
import { TwitchIdentity } from "./twitch-identity";
import type { TwitchRoster, TwitchUserId } from "./twitch-identity";
import type {
  TwitchAccount,
  TwitchAuthStatus,
  TwitchAuthStore,
  TwitchAuthorizedAccount,
  TwitchOAuthSource,
  TwitchSendInput,
  TwitchSession,
  TwitchTokenVault,
} from "./twitch-auth";

type Dependencies = {
  readonly store: TwitchAuthStore;
  readonly source: TwitchOAuthSource;
  readonly vault: TwitchTokenVault;
  readonly roster: TwitchRoster;
  readonly connectionOrigin: string;
  readonly now: () => number;
  readonly chatAccess: TwitchChatAccess;
};
type PendingLogin = {
  readonly binding: string;
  readonly expiresAt: number;
};
type AuthorizedSession = TwitchAuthorizedAccount & { readonly session: TwitchSession };
type BrowserStatus = {
  readonly status: TwitchAuthStatus;
  readonly sessionMaxAgeSeconds: number;
};
const denied = () =>
  LedgerResult.error<never>(
    "access_denied",
    "This Twitch session is unavailable or belongs to another person. Sign in with your own Twitch account.",
  );
const badState = () =>
  LedgerResult.error<never>(
    "access_denied",
    "Twitch sign-in expired or does not match this browser. Return to Chat and start a new connection; no account was linked.",
  );
const secretPattern = /^[a-f0-9]{64}$/;
const sessionLifetime = 30 * 24 * 60 * 60 * 1000;
const sessionRenewalInterval = 24 * 60 * 60 * 1000;
const validationInterval = 50 * 60 * 1000;

/** Owns one-use browser-bound OAuth state, explicit actors, serialized refresh, and revocation-safe persistence. */
export function createTwitchAuthService(dependencies: Dependencies) {
  const { store, source, vault, roster, now } = dependencies;
  const pending = new Map<string, PendingLogin>();
  const validatedHere = new Set<TwitchUserId>();
  const revocations = new Set<(userId: TwitchUserId) => void>();
  const refreshing = new Map<TwitchUserId, Promise<LedgerResult<TwitchAuthorizedAccount>>>();

  const invalidate = (account: TwitchAccount): LedgerResult<never> => {
    const removed = store.remove(account.userId, account.revision);
    if (removed.ok) for (const notify of revocations) notify(account.userId);
    return removed.ok ? denied() : removed;
  };
  const ensureAccount = (
    userId: TwitchUserId,
    force: boolean,
  ): Promise<LedgerResult<TwitchAuthorizedAccount>> => {
    const running = refreshing.get(userId);
    if (running) return running;
    const task = async (): Promise<LedgerResult<TwitchAuthorizedAccount>> => {
      const saved = store.account(userId);
      if (!saved.ok) return saved;
      if (!saved.value) return denied();
      const account = saved.value;
      const linked = TwitchIdentity.link(
        {
          userId,
          login: account.login,
          scopes: account.scopes,
          expiresInSeconds: Math.max(0, Math.floor((account.expiresAt - now()) / 1000)),
        },
        roster,
      );
      // An account that is no longer the owner or a paired member loses its grant and sessions.
      if (!linked.ok) return linked.error.code === "access_denied" ? invalidate(account) : linked;
      const opened = await vault.open(userId, account.tokens);
      if (!opened.ok) return opened;
      let tokens = opened.value;
      if (
        !force &&
        validatedHere.has(userId) &&
        account.expiresAt > now() + 60_000 &&
        account.validatedAt > now() - validationInterval
      ) {
        return LedgerResult.ok({ account, identity: linked.value, tokens });
      }
      let verified = await source.validate(tokens.accessToken);
      if (!verified.ok && verified.error.code === "access_denied") {
        const renewed = await source.refresh(tokens.refreshToken);
        if (!renewed.ok)
          return renewed.error.code === "access_denied" ? invalidate(account) : renewed;
        tokens = renewed.value;
        verified = await source.validate(tokens.accessToken);
      }
      if (!verified.ok)
        return verified.error.code === "access_denied" ? invalidate(account) : verified;
      const identity = TwitchIdentity.link(verified.value, roster);
      if (!identity.ok)
        return identity.error.code === "access_denied" ? invalidate(account) : identity;
      if (identity.value.userId !== userId) return invalidate(account);
      const sealed = await vault.seal(userId, tokens);
      if (!sealed.ok) return sealed;
      const updated: TwitchAccount = {
        ...account,
        login: identity.value.login,
        scopes: [...identity.value.scopes],
        expiresAt: now() + identity.value.expiresInSeconds * 1000,
        validatedAt: now(),
        revision: vault.revision(),
        tokens: sealed.value,
      };
      const written = store.update(updated, account.revision);
      if (written.ok && !identity.value.scopes.includes("user:read:chat")) {
        for (const notify of revocations) notify(userId);
      }
      return written.ok
        ? LedgerResult.ok({ account: updated, identity: identity.value, tokens })
        : written;
    };
    const result = task()
      .then((outcome) => {
        if (outcome.ok) validatedHere.add(userId);
        else validatedHere.delete(userId);
        return outcome;
      })
      .finally(() => refreshing.delete(userId));
    refreshing.set(userId, result);
    return result;
  };

  const session = async (
    secret: string | undefined,
    force = false,
  ): Promise<LedgerResult<AuthorizedSession | null>> => {
    if (!secret || !secretPattern.test(secret)) return LedgerResult.ok(null);
    const digest = await vault.digest(secret);
    const saved = store.session(digest, now());
    if (!saved.ok) return saved;
    if (!saved.value) return LedgerResult.ok(null);
    const authorized = await ensureAccount(saved.value.userId, force);
    if (!authorized.ok) return authorized;
    // Logout/disconnect may have committed while validation or refresh was awaiting Twitch.
    const current = store.session(digest, now());
    if (!current.ok) return current;
    if (!current.value) return denied();
    const account = store.account(saved.value.userId);
    if (!account.ok) return account;
    if (account.value?.revision !== authorized.value.account.revision) return denied();
    return LedgerResult.ok({ ...authorized.value, session: current.value });
  };

  return {
    account: ensureAccount,
    onRevoked(notify: (userId: TwitchUserId) => void) {
      revocations.add(notify);
      return () => {
        revocations.delete(notify);
      };
    },
    connectionOrigin: dependencies.connectionOrigin,
    sessionLifetimeSeconds: sessionLifetime / 1000,
    async begin() {
      for (const [key, value] of pending) if (value.expiresAt <= now()) pending.delete(key);
      if (pending.size >= 100)
        return LedgerResult.error<never>(
          "request_failed",
          "Too many Twitch sign-ins are pending. Wait ten minutes, then retry.",
        );
      const state = vault.secret();
      const cookie = vault.secret();
      const key = await vault.digest(state);
      const binding = await vault.digest(cookie);
      if (pending.size >= 100)
        return LedgerResult.error<never>(
          "request_failed",
          "Too many Twitch sign-ins are pending. Wait ten minutes, then retry.",
        );
      pending.set(key, { binding, expiresAt: now() + 10 * 60_000 });
      return LedgerResult.ok({ authorizationUrl: source.authorizeUrl(state), cookie });
    },
    async complete(
      state: string,
      cookie: string | undefined,
      code: string,
    ): Promise<LedgerResult<string>> {
      if (!secretPattern.test(state) || !cookie || !secretPattern.test(cookie)) return badState();
      const key = await vault.digest(state);
      const binding = await vault.digest(cookie);
      const login = pending.get(key);
      if (!login || login.expiresAt <= now() || login.binding !== binding) return badState();
      pending.delete(key);
      const tokens = await source.exchange(code);
      if (!tokens.ok) return tokens;
      const verified = await source.validate(tokens.value.accessToken);
      if (!verified.ok) return verified;
      const identity = TwitchIdentity.link(verified.value, roster);
      if (!identity.ok) return identity;
      if (
        !["user:read:chat", "user:write:chat"].every((scope) =>
          identity.value.scopes.includes(scope),
        )
      )
        return LedgerResult.error(
          "access_denied",
          "Twitch chat read/write permissions were not granted. Restart sign-in and approve both chat permissions; no account was linked.",
        );
      const sealed = await vault.seal(identity.value.userId, tokens.value);
      if (!sealed.ok) return sealed;
      const secret = vault.secret();
      const account: TwitchAccount = {
        userId: identity.value.userId,
        login: identity.value.login,
        scopes: [...identity.value.scopes],
        expiresAt: now() + identity.value.expiresInSeconds * 1000,
        validatedAt: now(),
        revision: vault.revision(),
        tokens: sealed.value,
      };
      const stored = store.connect(account, {
        digest: await vault.digest(secret),
        userId: account.userId,
        expiresAt: now() + sessionLifetime,
      });
      if (stored.ok) validatedHere.add(account.userId);
      return stored.ok ? LedgerResult.ok(secret) : stored;
    },
    session,
    async status(secret: string | undefined): Promise<LedgerResult<BrowserStatus>> {
      const result = await session(secret);
      if (!result.ok) return result;
      if (!result.value)
        return LedgerResult.ok({
          status: { kind: "signed_out", connectionOrigin: dependencies.connectionOrigin },
          sessionMaxAgeSeconds: 0,
        });
      const timestamp = now();
      let browserSession = result.value.session;
      // Only browser status checks extend login; server-owned readers/maintenance do not.
      if (browserSession.expiresAt <= timestamp + sessionLifetime - sessionRenewalInterval) {
        const renewed = store.renewSession(
          { ...browserSession, expiresAt: timestamp + sessionLifetime },
          timestamp,
        );
        if (!renewed.ok) return renewed;
        browserSession = renewed.value;
      }
      const identity = result.value.identity;
      const channels = roster.channels();
      if (!channels.ok) return channels;
      return LedgerResult.ok({
        status: {
          kind: "connected",
          connectionOrigin: dependencies.connectionOrigin,
          account: {
            userId: identity.userId,
            role: identity.actor.role,
            login: identity.login,
            scopes: [...identity.scopes],
          },
          channels: channels.value
            .filter((channel) => TwitchIdentity.canManagePool(identity, channel.userId))
            .map((channel) => ({ userId: channel.userId, login: channel.login })),
        },
        sessionMaxAgeSeconds: Math.floor((browserSession.expiresAt - timestamp) / 1000),
      });
    },
    async send(secret: string | undefined, input: TwitchSendInput) {
      if (!secret || !secretPattern.test(secret)) return denied();
      const digest = await vault.digest(secret);
      const result = await session(secret, true);
      if (!result.ok) return result;
      if (!result.value) return denied();
      const { identity, tokens } = result.value;
      const permitted = dependencies.chatAccess.authorize(identity, input.channelId);
      if (!permitted.ok) return permitted;
      if (!identity.scopes.includes("user:write:chat"))
        return LedgerResult.error(
          "access_denied",
          "This Twitch identity cannot send to the selected workspace channel. Choose an authorized channel or reconnect with chat permission.",
        );
      // A logout may commit between session resolution and this continuation; check immediately before dispatch.
      const currentSession = store.session(digest, now());
      if (!currentSession.ok) return currentSession;
      const currentAccount = store.account(identity.userId);
      if (!currentAccount.ok) return currentAccount;
      if (
        currentSession.value?.userId !== identity.userId ||
        currentAccount.value?.revision !== result.value.account.revision
      )
        return denied();
      return source.send(tokens.accessToken, identity.userId, input);
    },
    async logout(secret: string | undefined) {
      return secret && secretPattern.test(secret)
        ? store.logout(await vault.digest(secret))
        : LedgerResult.ok(undefined);
    },
    async disconnect(secret: string | undefined) {
      if (!secret || !secretPattern.test(secret)) return denied();
      const saved = store.session(await vault.digest(secret), now());
      if (!saved.ok) return saved;
      if (!saved.value) return denied();
      const result = store.account(saved.value.userId);
      if (!result.ok) return result;
      const account = result.value;
      if (!account) return denied();
      const tokens = await vault.open(account.userId, account.tokens);
      const removed = store.remove(account.userId, account.revision);
      if (!removed.ok) return removed;
      for (const notify of revocations) notify(account.userId);
      return tokens.ok
        ? source.revoke(tokens.value.accessToken)
        : LedgerResult.error(
            "storage_unavailable",
            "The account was disconnected locally, but its token could not be recovered for Twitch revocation. Remove the app in Twitch Settings → Connections.",
          );
    },
    async maintain(): Promise<LedgerResult<void>> {
      const accounts = store.accounts();
      if (!accounts.ok) return accounts;
      let failure: LedgerResult<void> = LedgerResult.ok(undefined);
      for (const account of accounts.value) {
        const result = await ensureAccount(account.userId, true);
        if (!result.ok) failure = result;
      }
      return failure;
    },
  };
}

/** Runtime contract shared by HTTP routes and the server-owned validation lifecycle. */
export type TwitchAuthService = ReturnType<typeof createTwitchAuthService>;
/** What collectors and owner-side services need: the channel owner's account, and notice when it is revoked. */
export type TwitchOwnerAccounts = Pick<TwitchAuthService, "account" | "onRevoked">;
