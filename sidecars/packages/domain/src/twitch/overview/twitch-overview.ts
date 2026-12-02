import { z } from "zod";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { enrolledChannel, TwitchIdentity, twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchRoster, TwitchUserId } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { LedgerCache } from "../../ledger-cache";

/** Offline channels have no current viewer count or broadcast start time. */
export const twitchOverviewSchema = z.object({
  channelId: twitchUserIdSchema,
  login: z.string().regex(/^[a-zA-Z0-9_]{1,25}$/),
  name: z.string().min(1).max(100),
  title: z.string().max(1000),
  category: z.string().max(200),
  language: z.string().max(30),
  broadcast: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("offline") }),
    z.object({
      kind: z.literal("live"),
      viewers: z.number().int().nonnegative(),
      startedAt: z.iso.datetime({ offset: true }),
    }),
  ]),
  fetchedAt: z.iso.datetime(),
});
export type TwitchOverview = z.infer<typeof twitchOverviewSchema>;

/** Read-only Helix projection; the requesting person's grant stays server-side. */
export type TwitchOverviewSource = {
  load(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<Omit<TwitchOverview, "fetchedAt">>>;
};

/** Authorized, account-bound snapshots coalesce polling without opening another EventSub socket. */
export function createTwitchOverviewService(
  source: TwitchOverviewSource,
  roster: TwitchRoster,
  now: () => number,
) {
  type Cached = { result: LedgerResult<TwitchOverview>; expires: number };
  const cache = LedgerCache.create<Cached>(16, 16, () => 1);
  const pending = new Map<string, Promise<LedgerResult<TwitchOverview>>>();
  return {
    async snapshot(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
    ): Promise<LedgerResult<TwitchOverview>> {
      if (
        !enrolledChannel(roster, channel) ||
        !TwitchIdentity.canManagePool(account.identity, channel)
      )
        return LedgerResult.error(
          "access_denied",
          "Choose one of your authorized Twitch channels to view its overview.",
        );
      const key = `${account.identity.userId}/${account.account.revision}/${channel}`;
      const known = cache.get(key);
      if (known && known.expires > now()) return known.result;
      const loading = pending.get(key);
      if (loading) return loading;
      const request = source
        .load(account, channel)
        .then((result): LedgerResult<TwitchOverview> => {
          const snapshot = result.ok
            ? LedgerResult.ok({ ...result.value, fetchedAt: new Date(now()).toISOString() })
            : result;
          cache.set(key, { result: snapshot, expires: now() + 30_000 });
          return snapshot;
        })
        .finally(() => pending.delete(key));
      pending.set(key, request);
      return request;
    },
  };
}
export type TwitchOverviewService = ReturnType<typeof createTwitchOverviewService>;

/**
 * Standalone mode: this device's owner reads any channel's public stream data with their own token (their channel,
 * or the channel of a workspace they joined). A host never reads it for a member, whose token it never holds.
 */
export function createOwnerOverview(dependencies: {
  readonly source: TwitchOverviewSource;
  readonly account: () => Promise<LedgerResult<TwitchAuthorizedAccount>>;
  readonly now: () => number;
}) {
  type Cached = { result: LedgerResult<TwitchOverview>; expires: number };
  const cache = LedgerCache.create<Cached>(16, 16, () => 1);
  const pending = new Map<string, Promise<LedgerResult<TwitchOverview>>>();
  return {
    async snapshot(channel: TwitchUserId): Promise<LedgerResult<TwitchOverview>> {
      const known = cache.get(channel);
      if (known && known.expires > dependencies.now()) return known.result;
      const loading = pending.get(channel);
      if (loading) return loading;
      const request = (async (): Promise<LedgerResult<TwitchOverview>> => {
        const account = await dependencies.account();
        if (!account.ok) return account;
        const result = await dependencies.source.load(account.value, channel);
        const snapshot = result.ok
          ? LedgerResult.ok({
              ...result.value,
              fetchedAt: new Date(dependencies.now()).toISOString(),
            })
          : result;
        cache.set(channel, { result: snapshot, expires: dependencies.now() + 30_000 });
        return snapshot;
      })().finally(() => pending.delete(channel));
      pending.set(channel, request);
      return request;
    },
  };
}
export type OwnerOverview = ReturnType<typeof createOwnerOverview>;
