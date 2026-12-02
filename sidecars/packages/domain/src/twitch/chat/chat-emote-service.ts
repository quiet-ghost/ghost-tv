import { LedgerCache } from "../../ledger-cache";
import { LedgerResult } from "../../ledger-result";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchChatAccess } from "./chat-workspace";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { ChatEmote, ChatEmoteCatalogue, ChatEmoteSet, ChatEmoteSource } from "./chat-emotes";

type CachedSet = { readonly expiresAt: number; readonly value: ChatEmoteSet };

/** Global/channel metadata is shared; native entitlements are keyed by acting user and channel. Failures stay explicit. */
export function createChatEmoteService(
  source: ChatEmoteSource,
  access: Pick<TwitchChatAccess, "authorize">,
  now: () => number,
) {
  const cache = LedgerCache.create<CachedSet>(32, 35000, (entry) => entry.value.emotes.length + 1);
  const inflight = new Map<string, Promise<ChatEmoteSet>>();
  const refreshes = new Map<string, number>();
  const load = (
    key: string,
    provider: ChatEmote["provider"],
    scope: ChatEmote["scope"],
    work: () => Promise<LedgerResult<readonly ChatEmote[]>>,
  ): Promise<ChatEmoteSet> => {
    const pending = inflight.get(key);
    if (pending) return pending;
    const saved = cache.get(key);
    if (saved && saved.expiresAt > now()) return Promise.resolve(saved.value);
    const task = work()
      .then((result): ChatEmoteSet => {
        const value: ChatEmoteSet = result.ok
          ? {
              emotes: result.value,
              status: { provider, scope, state: { kind: "ready", count: result.value.length } },
            }
          : {
              emotes: [],
              status: {
                provider,
                scope,
                state: { kind: "unavailable", message: result.error.message },
              },
            };
        cache.set(key, { value, expiresAt: now() + (result.ok ? 300_000 : 30_000) });
        return value;
      })
      .finally(() => inflight.delete(key));
    inflight.set(key, task);
    return task;
  };
  return {
    async catalogue(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
      refresh = false,
    ): Promise<LedgerResult<ChatEmoteCatalogue>> {
      const permitted = access.authorize(account.identity, channel);
      if (!permitted.ok) return permitted;
      for (const [key, expires] of refreshes) if (expires <= now()) refreshes.delete(key);
      const ownerKey = `${account.identity.userId}:${channel}`;
      const nativeKey = `${ownerKey}:${account.identity.scopes.includes("user:read:emotes")}`;
      const providers = ["7tv", "bttv", "ffz"] as const;
      if (refresh) {
        if ((refreshes.get(ownerKey) ?? 0) > now())
          return LedgerResult.error(
            "request_failed",
            "An emote refresh was requested recently. Wait 15 seconds before refreshing again.",
          );
        refreshes.set(ownerKey, now() + 15_000);
        cache.delete(nativeKey);
        for (const provider of providers) {
          cache.delete(`${provider}:global`);
          cache.delete(`${provider}:${channel}`);
        }
      }
      const sets = await Promise.all([
        load(nativeKey, "twitch", "user", () => source.native(account, channel)),
        ...providers.flatMap((provider) => [
          load(`${provider}:global`, provider, "global", () => source.thirdParty(provider, null)),
          load(`${provider}:${channel}`, provider, "channel", () =>
            source.thirdParty(provider, channel),
          ),
        ]),
      ]);
      return LedgerResult.ok({
        channelId: channel,
        emotes: sets.flatMap((set) => [...set.emotes]),
        providers: sets.map((set) => set.status),
      });
    },
  };
}
export type ChatEmoteService = ReturnType<typeof createChatEmoteService>;
