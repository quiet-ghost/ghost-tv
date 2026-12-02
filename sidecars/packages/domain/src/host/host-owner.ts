import { z } from "zod";
import type { LedgerResult } from "../ledger-result.ts";
import { twitchSealedTokensSchema } from "../twitch/auth/twitch-auth.ts";
import type { TwitchSealedTokens } from "../twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "../twitch/auth/twitch-identity.ts";

/** The single Twitch identity that owns this install: its LedgerOwner and the holder of every tool grant. */
export type HostOwner = {
  readonly userId: TwitchUserId;
  readonly login: string;
};

/** The owner's persisted Twitch grant. `revision` changes on every token write so a spent refresh token is never reused. */
export type HostOwnerGrant = HostOwner & {
  readonly revision: string;
  readonly scopes: readonly string[];
  readonly sealed: TwitchSealedTokens;
};

/**
 * The install's owner row: signed in with a saved grant, or signed out (the owner logged out). Signing out forgets
 * the tokens but keeps who owns the install, so only that Twitch account can sign in again.
 */
export type HostOwnerRecord =
  | { readonly kind: "signed-in"; readonly grant: HostOwnerGrant }
  | { readonly kind: "signed-out"; readonly owner: HostOwner; readonly revision: string };

export const HostOwnerRecord = {
  owner(record: HostOwnerRecord): HostOwner {
    return record.kind === "signed-in"
      ? { userId: record.grant.userId, login: record.grant.login }
      : record.owner;
  },
  revision(record: HostOwnerRecord): string {
    return record.kind === "signed-in" ? record.grant.revision : record.revision;
  },
} as const;

export type HostOwnerStore = {
  /** The owner's saved grant; `null` when nobody has signed in or the owner signed out. */
  read(): LedgerResult<HostOwnerGrant | null>;
  /** The owner row whether or not its tokens are saved; `null` before the first sign-in. */
  record(): LedgerResult<HostOwnerRecord | null>;
  /** Records the first owner; fails with `owner_conflict` if this install already has one. */
  claim(grant: HostOwnerGrant): LedgerResult<void>;
  /**
   * Saves the owner's tokens (a refresh, or signing in again after signing out) only if `expectedRevision` is still
   * current and the account is the owner's; otherwise `owner_conflict`.
   */
  replace(expectedRevision: string, grant: HostOwnerGrant): LedgerResult<void>;
  /** Forgets the owner's tokens, keeping the owner, only if `expectedRevision` is still current. */
  signOut(expectedRevision: string, revision: string): LedgerResult<void>;
};

/** The stored row of an owner who signed out: no tokens. */
export const hostOwnerSignedOutSchema = z.strictObject({
  kind: z.literal("signed-out"),
  userId: twitchUserIdSchema,
  login: z
    .string()
    .regex(/^[a-z0-9_]+$/)
    .max(25),
  revision: z.string().min(1).max(128),
});

/** Storage boundary for the persisted grant; the payload never contains plaintext tokens. */
export const hostOwnerGrantSchema = z.object({
  userId: twitchUserIdSchema,
  login: z
    .string()
    .regex(/^[a-z0-9_]+$/)
    .max(25),
  revision: z.string().min(1).max(128),
  scopes: z.array(z.string().min(1)).max(200),
  sealed: twitchSealedTokensSchema,
});
