import { z } from "zod";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChatAccess } from "./chat-workspace";
import { LedgerCache } from "../../ledger-cache";
import { LedgerResult } from "../../ledger-result";

export const twitchBadgeIdentitySchema = z.object({
  setId: z.string().min(1).max(100),
  version: z.string().min(1).max(100),
});
export const twitchBadgeImageSchema = z
  .string()
  .regex(/^https:\/\/static-cdn\.jtvnw\.net\/badges\/v1\/[a-zA-Z0-9_-]+\/[123]$/);
export const twitchChatBadgeSchema = twitchBadgeIdentitySchema.extend({
  title: z.string().min(1).max(250),
  imageUrl: twitchBadgeImageSchema,
});
export type TwitchChatBadge = z.infer<typeof twitchChatBadgeSchema>;
export const twitchBadgeCatalogueSchema = z.object({
  badges: z.array(twitchChatBadgeSchema).max(6000),
  unavailable: z.array(z.enum(["global", "channel"])).max(2),
});
export type TwitchBadgeCatalogue = z.infer<typeof twitchBadgeCatalogueSchema>;
export type TwitchBadgeSource = {
  load(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId | null,
  ): Promise<LedgerResult<readonly TwitchChatBadge[]>>;
};

/** Twitch badge identity is set + version; channel versions override globals without guessing subscriber tiers. */
export const TwitchChatBadges = {
  key(badge: z.infer<typeof twitchBadgeIdentitySchema>): string {
    return `${badge.setId}/${badge.version}`;
  },
  merge(
    global: readonly TwitchChatBadge[],
    channel: readonly TwitchChatBadge[],
  ): TwitchChatBadge[] {
    return [
      ...new Map(
        [...global, ...channel].map((badge) => [TwitchChatBadges.key(badge), badge]),
      ).values(),
    ];
  },
} as const;

/** Public badge art is shared after the API's authenticated channel guard, capped at 18k cached versions. */
export function createTwitchBadgeService(
  source: TwitchBadgeSource,
  access: Pick<TwitchChatAccess, "authorize">,
  now: () => number,
) {
  type Cached = { result: LedgerResult<readonly TwitchChatBadge[]>; expires: number };
  const cache = LedgerCache.create<Cached>(8, 18_000, (entry) =>
    entry.result.ok ? entry.result.value.length : 1,
  );
  const pending = new Map<string, Promise<LedgerResult<readonly TwitchChatBadge[]>>>();
  const load = (account: TwitchAuthorizedAccount, channel: TwitchUserId | null) => {
    const key = channel ?? "global";
    const known = cache.get(key);
    if (known && known.expires > now()) return Promise.resolve(known.result);
    const loading = pending.get(key);
    if (loading) return loading;
    const request = source
      .load(account, channel)
      .then((result) => {
        cache.set(key, { result, expires: now() + (result.ok ? 3_600_000 : 30_000) });
        return result;
      })
      .finally(() => pending.delete(key));
    pending.set(key, request);
    return request;
  };
  return {
    async catalogue(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
    ): Promise<LedgerResult<TwitchBadgeCatalogue>> {
      const permitted = access.authorize(account.identity, channel);
      if (!permitted.ok) return permitted;
      const [global, local] = await Promise.all([load(account, null), load(account, channel)]);
      const unavailable: TwitchBadgeCatalogue["unavailable"] = [];
      if (!global.ok) unavailable.push("global");
      if (!local.ok) unavailable.push("channel");
      return LedgerResult.ok({
        badges: TwitchChatBadges.merge(global.ok ? global.value : [], local.ok ? local.value : []),
        unavailable,
      });
    },
  };
}
export type TwitchBadgeService = ReturnType<typeof createTwitchBadgeService>;
