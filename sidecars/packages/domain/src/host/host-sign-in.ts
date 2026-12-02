import { z } from "zod";
import { LedgerResult } from "../ledger-result.ts";
import type { TwitchTokens, TwitchTokenVault } from "../twitch/auth/twitch-auth.ts";
import type {
  TwitchDeviceAuthSource,
  TwitchDeviceAuthorization,
} from "../twitch/auth/twitch-device-auth.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import type { TwitchTokenIdentity } from "../twitch/auth/twitch-identity.ts";
import { TwitchUserCard } from "../twitch/chat/twitch-user-card.ts";
import { TwitchModeration } from "../twitch/moderation/twitch-moderation.ts";
import { TwitchStream } from "../twitch/stream/twitch-stream.ts";
import { TwitchWhispers } from "../twitch/whispers/twitch-whispers.ts";
import { ChatHeaderScopes } from "../twitch/chat/chat-header.ts";
import { HostOwnerRecord } from "./host-owner.ts";
import type { HostOwner, HostOwnerStore } from "./host-owner.ts";

/** Every scope the owner's tools use (chat, moderation, the stream manager, whispers), requested in one consent. */
export const hostOwnerScopes: readonly string[] = [
  ...new Set([
    ...TwitchModeration.requestedScopes,
    ...TwitchStream.requestedScopes,
    ...TwitchWhispers.requestedScopes,
    ...ChatHeaderScopes.requestedScopes,
    ...TwitchUserCard.requestedScopes,
  ]),
];

/** The features a grant lacking `missing` cannot use, named for the owner. */
function missingFeatures(missing: readonly string[]): string {
  const features = [
    ...new Set(
      missing.map(
        (scope) =>
          TwitchStream.feature(scope) ??
          TwitchWhispers.feature(scope) ??
          ChatHeaderScopes.feature(scope) ??
          "chat and moderation tools",
      ),
    ),
  ];
  return features.length <= 1
    ? (features[0] ?? "")
    : `${features.slice(0, -1).join(", ")} and ${features.at(-1) ?? ""}`;
}

/** The install's owner as the client shows them. */
export const hostSignInOwnerSchema = z.object({ userId: twitchUserIdSchema, login: z.string() });

/**
 * Nobody is signed in with Twitch: `owner` is null before the first sign-in, or the install's owner after they signed
 * out (their tokens are gone; only that account can sign in again).
 */
export const hostSignedOutSchema = z.object({
  kind: z.literal("signed-out"),
  owner: hostSignInOwnerSchema.nullable(),
});

/** What the owner's client shows. The device code itself never appears here. */
export const hostSignInStatusSchema = z.discriminatedUnion("kind", [
  hostSignedOutSchema,
  z.object({
    kind: z.literal("waiting"),
    userCode: z.string(),
    verificationUri: z.url(),
    expiresAt: z.iso.datetime(),
  }),
  z.object({ kind: z.literal("signed-in"), owner: hostSignInOwnerSchema }),
  /**
   * The install has an owner, but their saved Twitch tokens no longer open (sealed under another Twitch application, or
   * a lost keyring key), or their grant lacks permissions this version requests. The owner signs in again; ownership
   * and every record stay.
   */
  z.object({
    kind: z.literal("reconnect"),
    owner: hostSignInOwnerSchema,
    message: z.string(),
  }),
  z.object({
    kind: z.literal("failed"),
    reason: z.enum(["denied", "expired", "different-account", "rejected"]),
    message: z.string(),
  }),
]);
export type HostSignInStatus = z.infer<typeof hostSignInStatusSchema>;

/**
 * Signing out: the owner's tokens are forgotten on this install either way; `twitch` says whether Twitch confirmed
 * revoking them (`not-needed` when the owner was already signed out).
 */
export const hostSignOutSchema = z.object({
  status: hostSignedOutSchema,
  twitch: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("revoked") }),
    z.object({ kind: z.literal("not-needed") }),
    z.object({ kind: z.literal("failed"), message: z.string() }),
  ]),
});
export type HostSignOut = z.infer<typeof hostSignOutSchema>;

export type HostSignInDependencies = {
  /** Every scope the owner's tools use, requested in one consent. */
  readonly scopes: readonly string[];
  readonly now: () => Date;
  readonly source: TwitchDeviceAuthSource;
  readonly validate: (accessToken: string) => Promise<LedgerResult<TwitchTokenIdentity>>;
  readonly vault: Pick<TwitchTokenVault, "seal" | "revision" | "open">;
  readonly store: HostOwnerStore;
  /** The owner's current access token, refreshed if it lapsed, so signing out revokes a live one. */
  readonly accessToken: () => Promise<LedgerResult<string>>;
  /** Revokes a token with Twitch (`POST /oauth2/revoke`). */
  readonly revoke: (accessToken: string) => Promise<LedgerResult<void>>;
};

type Pending = Pick<TwitchDeviceAuthorization, "deviceCode" | "userCode" | "verificationUri"> & {
  readonly expiresAt: number;
  intervalSeconds: number;
  nextPollAt: number;
};
type Attempt =
  | { readonly kind: "none" }
  | ({ readonly kind: "pending" } & Pending)
  | Extract<HostSignInStatus, { kind: "failed" }>;

const failed = (
  reason: Extract<HostSignInStatus, { kind: "failed" }>["reason"],
  message: string,
): Attempt => ({ kind: "failed", reason, message });

/**
 * Owner sign-in with the Twitch Device Code flow. Twitch is polled only when the client asks for status and the
 * interval has elapsed, one poll at a time, so no timers run and a device code is never exchanged twice.
 */
export function createHostSignIn(dependencies: HostSignInDependencies) {
  const { scopes, now, source, store } = dependencies;
  let attempt: Attempt = { kind: "none" };
  let polling: Promise<void> | null = null;
  const signOutListeners = new Set<(owner: HostOwner) => Promise<void>>();
  const signInListeners = new Set<() => Promise<void>>();

  async function complete(tokens: TwitchTokens): Promise<Attempt> {
    const identity = await dependencies.validate(tokens.accessToken);
    if (!identity.ok) return failed("rejected", identity.error.message);
    // An owner who signed out still owns the install: only their account may sign in again.
    const existing = store.record();
    if (!existing.ok) return failed("rejected", existing.error.message);
    const claimed = existing.value ? HostOwnerRecord.owner(existing.value) : null;
    if (claimed && claimed.userId !== identity.value.userId)
      return failed(
        "different-account",
        `This install belongs to @${claimed.login}. Sign in with that Twitch account; the other account's tokens were not saved.`,
      );
    const sealed = await dependencies.vault.seal(identity.value.userId, tokens);
    if (!sealed.ok) return failed("rejected", sealed.error.message);
    const grant = {
      userId: identity.value.userId,
      login: identity.value.login,
      scopes: identity.value.scopes,
      sealed: sealed.value,
      revision: dependencies.vault.revision(),
    };
    const written = existing.value
      ? store.replace(HostOwnerRecord.revision(existing.value), grant)
      : store.claim(grant);
    if (!written.ok) return failed("rejected", written.error.message);
    // Work stopped by an earlier sign-out picks up again; nobody waits for it.
    void Promise.allSettled([...signInListeners].map((listener) => listener()));
    return { kind: "none" };
  }

  async function poll(pending: Pending): Promise<void> {
    const result = await source.poll(pending, scopes);
    const at = now().getTime();
    if (!result.ok) {
      // Transient: keep waiting and try again after the interval.
      pending.nextPollAt = at + pending.intervalSeconds * 1000;
      return;
    }
    switch (result.value.kind) {
      case "pending":
        pending.nextPollAt = at + pending.intervalSeconds * 1000;
        return;
      case "slow_down":
        pending.intervalSeconds = result.value.intervalSeconds;
        pending.nextPollAt = at + pending.intervalSeconds * 1000;
        return;
      case "denied":
        attempt = failed("denied", "Sign-in was declined on Twitch. Start again to retry.");
        return;
      case "expired":
        attempt = failed("expired", "The sign-in code expired. Start again for a new code.");
        return;
      case "authorized":
        attempt = await complete(result.value.tokens);
    }
  }

  async function current(): Promise<LedgerResult<HostSignInStatus>> {
    if (attempt.kind === "pending") {
      const at = now().getTime();
      if (at >= attempt.expiresAt)
        attempt = failed("expired", "The sign-in code expired. Start again for a new code.");
      else if (at >= attempt.nextPollAt) {
        const pending = attempt;
        polling ??= poll(pending).finally(() => {
          polling = null;
        });
        await polling;
      }
    }
    if (attempt.kind === "failed") {
      const failure = attempt;
      // A failed re-sign-in leaves the owner's saved grant in place: report the failure once, then the owner again,
      // so a later status (or a restarted client) never mistakes the install for signed out.
      const existing = store.read();
      if (
        existing.ok &&
        existing.value &&
        (await dependencies.vault.open(existing.value.userId, existing.value.sealed)).ok
      )
        attempt = { kind: "none" };
      return LedgerResult.ok(failure);
    }
    if (attempt.kind === "pending")
      return LedgerResult.ok({
        kind: "waiting",
        userCode: attempt.userCode,
        verificationUri: attempt.verificationUri,
        expiresAt: new Date(attempt.expiresAt).toISOString(),
      });
    const owner = store.read();
    if (!owner.ok) return owner;
    if (!owner.value) return signedOut();
    const who = { userId: owner.value.userId, login: owner.value.login };
    // Opening is local (no Twitch call); a grant that cannot be opened would fail every Twitch tool.
    const opened = await dependencies.vault.open(owner.value.userId, owner.value.sealed);
    if (!opened.ok)
      return LedgerResult.ok({
        kind: "reconnect",
        owner: who,
        message: `Your saved Twitch sign-in can no longer be used: ghost-stream now signs in with its own Twitch app, or this computer's keyring key changed. Sign in again as @${owner.value.login}; your history, crew and settings are kept.`,
      });
    // A grant from an older version still works, but the tools it never consented to would fail one by one.
    const granted = owner.value.scopes;
    const missing = scopes.filter((scope) => !granted.includes(scope));
    if (missing.length > 0)
      return LedgerResult.ok({
        kind: "reconnect",
        owner: who,
        message: `ghost-stream now needs more Twitch permissions, for ${missingFeatures(missing)}. Sign in again as @${owner.value.login} to grant them; your history, crew and settings are kept.`,
      });
    return LedgerResult.ok({ kind: "signed-in", owner: who });
  }

  function signedOut(): LedgerResult<Extract<HostSignInStatus, { kind: "signed-out" }>> {
    const record = store.record();
    if (!record.ok) return record;
    const owner = record.value ? HostOwnerRecord.owner(record.value) : null;
    return LedgerResult.ok({
      kind: "signed-out",
      owner: owner ? { userId: owner.userId, login: owner.login } : null,
    });
  }

  return {
    /**
     * Forgets the owner's tokens, stops everything that used them (`onSignedOut`), then revokes them with Twitch. A
     * revocation Twitch does not confirm still leaves the install signed out, and says so. The owner, their history,
     * crew and settings stay.
     */
    async signOut(): Promise<LedgerResult<HostSignOut>> {
      if (polling) await polling;
      // A sign-in still waiting for Twitch must not complete after signing out.
      attempt = { kind: "none" };
      // Read first: a lapsed token is refreshed (and saved), so the revision is read after it.
      const live = await dependencies.accessToken();
      const record = store.record();
      if (!record.ok) return record;
      if (!record.value)
        return LedgerResult.error(
          "not_found",
          "Nobody has signed in with Twitch on this install, so there is nothing to sign out of.",
        );
      if (record.value.kind === "signed-out") {
        const status = signedOut();
        return status.ok
          ? LedgerResult.ok({ status: status.value, twitch: { kind: "not-needed" } })
          : status;
      }
      const { grant } = record.value;
      let token: string | null = live.ok ? live.value : null;
      if (!token) {
        const saved = await dependencies.vault.open(grant.userId, grant.sealed);
        token = saved.ok ? saved.value.accessToken : null;
      }
      const forgotten = store.signOut(grant.revision, dependencies.vault.revision());
      if (!forgotten.ok) return forgotten;
      const owner = { userId: grant.userId, login: grant.login };
      await Promise.allSettled([...signOutListeners].map((listener) => listener(owner)));
      const revoked = token
        ? await dependencies.revoke(token)
        : LedgerResult.error<void>(
            "storage_unavailable",
            "The saved Twitch sign-in could not be opened, so ghost-stream could not ask Twitch to revoke it. Remove ghost-stream in Twitch Settings → Connections to end it.",
          );
      const status = signedOut();
      if (!status.ok) return status;
      return LedgerResult.ok({
        status: status.value,
        twitch: revoked.ok
          ? { kind: "revoked" }
          : { kind: "failed", message: revoked.error.message },
      });
    },
    /** Runs `listener` after the owner's tokens are forgotten and before Twitch revokes them. */
    onSignedOut(listener: (owner: HostOwner) => Promise<void>): () => void {
      signOutListeners.add(listener);
      return () => {
        signOutListeners.delete(listener);
      };
    },
    /** Runs `listener` once a sign-in saved the owner's tokens. */
    onSignedIn(listener: () => Promise<void>): () => void {
      signInListeners.add(listener);
      return () => {
        signInListeners.delete(listener);
      };
    },
    /** Starts a new code, replacing any previous attempt. */
    async start(): Promise<LedgerResult<HostSignInStatus>> {
      if (polling) await polling;
      const started = await source.start(scopes);
      if (!started.ok) return started;
      const at = now().getTime();
      attempt = {
        kind: "pending",
        deviceCode: started.value.deviceCode,
        userCode: started.value.userCode,
        verificationUri: started.value.verificationUri,
        expiresAt: at + started.value.expiresInSeconds * 1000,
        intervalSeconds: started.value.intervalSeconds,
        nextPollAt: at + started.value.intervalSeconds * 1000,
      };
      return current();
    },
    status: current,
  };
}

export type HostSignIn = ReturnType<typeof createHostSignIn>;
