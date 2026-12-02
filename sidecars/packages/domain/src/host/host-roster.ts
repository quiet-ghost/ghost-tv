import { LedgerActor } from "../ledger-profile.ts";
import { LedgerResult } from "../ledger-result.ts";
import type {
  TwitchChannelOwner,
  TwitchRoster,
  TwitchUserId,
} from "../twitch/auth/twitch-identity.ts";
import type { HostMember, HostMemberStore } from "./host-members.ts";
import { HostOwnerRecord } from "./host-owner.ts";
import type { HostOwner, HostOwnerStore } from "./host-owner.ts";

/** The install's Twitch roster, read from the owner and member stores on every call. */
export const HostRoster = {
  /** The owner stays the owner after signing out of Twitch: the install still belongs to them. */
  fromStores(owner: HostOwnerStore, members: HostMemberStore): TwitchRoster {
    const claimed = (): LedgerResult<HostOwner | null> => {
      const current = owner.record();
      if (!current.ok) return current;
      return LedgerResult.ok(current.value ? HostOwnerRecord.owner(current.value) : null);
    };
    return {
      actor(userId) {
        const current = claimed();
        if (!current.ok) return current;
        if (current.value?.userId === userId) return LedgerResult.ok(LedgerActor.owner);
        const member = members.read(userId);
        if (!member.ok) return member;
        return LedgerResult.ok(
          member.value ? LedgerActor.member(member.value.userId, member.value.grants) : null,
        );
      },
      channels() {
        const current = claimed();
        if (!current.ok) return current;
        return LedgerResult.ok(
          current.value ? [{ userId: current.value.userId, login: current.value.login }] : [],
        );
      },
    };
  },
  /** A fixed roster for fixtures and tests. */
  fixed(
    owner: HostOwner | null,
    members: readonly Pick<HostMember, "userId" | "grants">[],
  ): TwitchRoster {
    return {
      actor(userId: TwitchUserId) {
        if (owner?.userId === userId) return LedgerResult.ok(LedgerActor.owner);
        const member = members.find((entry) => entry.userId === userId);
        return LedgerResult.ok(member ? LedgerActor.member(member.userId, member.grants) : null);
      },
      channels() {
        const channels: TwitchChannelOwner[] = owner ? [owner] : [];
        return LedgerResult.ok(channels);
      },
    };
  },
} as const;
