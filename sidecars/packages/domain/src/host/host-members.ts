import { z } from "zod";
import type { LedgerActor } from "../ledger-profile.ts";
import { LedgerResult } from "../ledger-result.ts";
import { twitchUserIdSchema } from "../twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "../twitch/auth/twitch-identity.ts";
import { ToolGrants, toolGrantsSchema } from "./tool-grants.ts";

/** Upper bound on paired members per install; keeps grant checks and the members list cheap. */
export const maxHostMembers = 50;

/** A paired Twitch identity and what the owner allowed it to do. `revision` guards concurrent grant changes. */
export const hostMemberSchema = z.object({
  userId: twitchUserIdSchema,
  login: z
    .string()
    .regex(/^[a-z0-9_]+$/)
    .max(25),
  grants: toolGrantsSchema,
  revision: z.number().int().nonnegative(),
  pairedAt: z.iso.datetime(),
});
export type HostMember = z.infer<typeof hostMemberSchema>;

export type HostMemberStore = {
  list(): LedgerResult<readonly HostMember[]>;
  read(userId: TwitchUserId): LedgerResult<HostMember | null>;
  /** Adds a newly paired member; `owner_conflict` if already paired or the member limit is reached. */
  add(member: HostMember): LedgerResult<void>;
  /** Replaces grants only from `expectedRevision`; returns the member at its next revision. */
  updateGrants(
    userId: TwitchUserId,
    expectedRevision: number,
    grants: ToolGrants,
  ): LedgerResult<HostMember>;
  /** Removes the member only from `expectedRevision`. */
  revoke(userId: TwitchUserId, expectedRevision: number): LedgerResult<void>;
};

const denied = (message: string) => LedgerResult.error<never>("access_denied", message);

export const HostMembers = {
  /**
   * Who may manage `target`: the owner always; a member holding `pairings.manage` only for members whose grants it
   * holds itself, and only granting what it holds. Nobody manages the owner, who is never a member.
   */
  authorize(actor: LedgerActor, target: HostMember, next: ToolGrants | null): LedgerResult<void> {
    if (actor.role === "owner") return LedgerResult.ok(undefined);
    if (!actor.grants.includes("pairings.manage"))
      return denied(
        "Managing pairings needs the pairings.manage grant. Ask the owner; nothing was changed.",
      );
    if (!ToolGrants.delegable(actor.grants, target.grants))
      return denied(
        `@${target.login} holds grants you do not have. Ask the owner to change this pairing; nothing was changed.`,
      );
    if (next !== null && !ToolGrants.delegable(actor.grants, next))
      return denied("You can only grant what you hold yourself. Nothing was changed.");
    return LedgerResult.ok(undefined);
  },
} as const;
