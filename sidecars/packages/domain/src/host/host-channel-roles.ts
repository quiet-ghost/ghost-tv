import type { LedgerActor } from "../ledger-profile.ts";
import { LedgerResult } from "../ledger-result.ts";
import type { TwitchAuthorizedAccount } from "../twitch/auth/twitch-auth.ts";
import type { TwitchUserId } from "../twitch/auth/twitch-identity.ts";

export type HostChannelRole = "broadcaster" | "moderator" | "viewer";

/** Bounded so a flood of distinct lookups cannot grow memory; paired members are far fewer. */
const maxCachedRoles = 128;

/**
 * Members' real Twitch role in the owner's channel, read with the owner's token because member tokens never reach the
 * host. Callers choose how fresh a role must be: commands use 0 (always ask Twitch), streams accept a minute.
 */
export function createHostChannelRoles(dependencies: {
  readonly owner: { account(force?: boolean): Promise<LedgerResult<TwitchAuthorizedAccount>> };
  readonly moderatorOf: (
    broadcaster: TwitchAuthorizedAccount,
    userId: TwitchUserId,
  ) => Promise<LedgerResult<boolean>>;
  readonly now: () => number;
}) {
  const cache = new Map<
    TwitchUserId,
    { readonly moderator: boolean; readonly checkedAt: number }
  >();
  return {
    async role(actor: LedgerActor, maxAgeMs: number): Promise<LedgerResult<HostChannelRole>> {
      if (actor.role === "owner") return LedgerResult.ok("broadcaster");
      const known = cache.get(actor.userId);
      if (known && dependencies.now() - known.checkedAt < maxAgeMs)
        return LedgerResult.ok(known.moderator ? "moderator" : "viewer");
      const owner = await dependencies.owner.account();
      if (!owner.ok) return owner;
      const moderator = await dependencies.moderatorOf(owner.value, actor.userId);
      if (!moderator.ok) return moderator;
      cache.delete(actor.userId);
      cache.set(actor.userId, { moderator: moderator.value, checkedAt: dependencies.now() });
      for (const oldest of cache.keys()) {
        if (cache.size <= maxCachedRoles) break;
        cache.delete(oldest);
      }
      return LedgerResult.ok(moderator.value ? "moderator" : "viewer");
    },
  };
}

export type HostChannelRoles = ReturnType<typeof createHostChannelRoles>;
