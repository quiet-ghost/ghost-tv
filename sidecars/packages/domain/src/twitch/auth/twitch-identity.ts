import { z } from "zod";
import type { ToolGrant } from "../../host/tool-grants.ts";
import { LedgerActor } from "../../ledger-profile.ts";
import { LedgerResult } from "../../ledger-result.ts";

/** Twitch numeric IDs, not mutable login names, identify accounts and channel owners. */
export const twitchUserIdSchema = z
  .string()
  .regex(/^[1-9]\d*$/)
  .max(32)
  .brand<"TwitchUserId">();
/** Parsed Twitch identity ID used on both sides of channel authorization checks. */
export type TwitchUserId = z.infer<typeof twitchUserIdSchema>;

/** This server-only assertion comes from Twitch validation, never a client-selected Ledger profile. */
export type TwitchTokenIdentity = {
  readonly userId: TwitchUserId;
  readonly login: string;
  readonly scopes: readonly string[];
  readonly expiresInSeconds: number;
};

/** A channel the install's Twitch tools serve: today only the host owner's. */
export type TwitchChannelOwner = { readonly userId: TwitchUserId; readonly login: string };

/**
 * Who the Twitch tools serve and act for: the host owner and paired members. Read on every check, so a grant change
 * or revocation applies immediately. Implemented by `HostRoster` (packages/domain/src/host/host-roster.ts).
 */
export type TwitchRoster = {
  /** The owner or a paired member; null for any other Twitch account. */
  actor(userId: TwitchUserId): LedgerResult<LedgerActor | null>;
  /** Channels whose calls and giveaways this install collects (empty before the owner signs in). */
  channels(): LedgerResult<readonly TwitchChannelOwner[]>;
};

/** A verified Twitch account linked to the install's owner or a paired member. */
export type TwitchIdentity = TwitchTokenIdentity & { readonly actor: LedgerActor };

export const TwitchIdentity = {
  /** Links only the owner or a paired member; every other account fails closed. */
  link(token: TwitchTokenIdentity, roster: TwitchRoster): LedgerResult<TwitchIdentity> {
    const actor = roster.actor(token.userId);
    if (!actor.ok) return actor;
    if (!actor.value)
      return LedgerResult.error(
        "access_denied",
        "This Twitch account is not this install's owner or a paired member. Ask the owner for an invite; no account was linked.",
      );
    return LedgerResult.ok({ ...token, actor: actor.value });
  },
  /** The channel's own broadcaster always; anyone else needs `grant` on this install. */
  can(
    identity: Pick<TwitchIdentity, "userId" | "actor">,
    channelOwnerId: TwitchUserId,
    grant: ToolGrant,
  ): boolean {
    return identity.userId === channelOwnerId || LedgerActor.can(identity.actor, grant);
  },
  canManagePool(
    identity: Pick<TwitchIdentity, "userId" | "actor">,
    channelOwnerId: TwitchUserId,
  ): boolean {
    return TwitchIdentity.can(identity, channelOwnerId, "calls");
  },
} as const;

/** Enrollment check for collectors and services; a roster read failure counts as not enrolled. */
export function enrolledChannel(roster: TwitchRoster, channel: TwitchUserId): boolean {
  const channels = roster.channels();
  return channels.ok && channels.value.some((owner) => owner.userId === channel);
}
