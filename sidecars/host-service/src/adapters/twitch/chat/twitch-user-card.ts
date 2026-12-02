import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import {
  twitchSubGifterSchema,
  twitchUserProfileSchema,
} from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";
import type {
  TwitchSubTier,
  TwitchUserCardSource,
} from "@ghost-stream/domain/twitch/chat/twitch-user-card.ts";

/** Twitch's anonymous gifter account. */
const anonymousGifter = "274598607";
/** Card reads filter to one user, so answers are small. */
const maxBytes = 64 * 1024;
const tiers = { "1000": "tier_1", "2000": "tier_2", "3000": "tier_3" } as const satisfies Record<
  string,
  TwitchSubTier
>;

const usersPage = z.object({
  data: z
    .array(
      z.object({
        id: z.string(),
        login: z.string(),
        display_name: z.string(),
        profile_image_url: z.string(),
        broadcaster_type: z.string(),
        created_at: z.string(),
      }),
    )
    .max(1),
});
const followersPage = z.object({
  data: z
    .array(z.object({ user_id: z.string(), followed_at: z.iso.datetime({ offset: true }) }))
    .max(1),
});
const subscriptionsPage = z.object({
  data: z
    .array(
      z.object({
        broadcaster_id: z.string(),
        user_id: z.string(),
        tier: z.enum(["1000", "2000", "3000"]),
        is_gift: z.boolean(),
        gifter_id: z.string(),
        gifter_login: z.string(),
        gifter_name: z.string(),
      }),
    )
    .max(1),
});
const usersOnly = z.object({ data: z.array(z.object({ user_id: z.string() })).max(1) });
const bannedPage = z.object({
  data: z
    .array(
      z.object({
        user_id: z.string(),
        expires_at: z.string(),
        created_at: z.iso.datetime({ offset: true }),
        reason: z.string(),
        moderator_name: z.string(),
      }),
    )
    .max(1),
});

const unexpected = () =>
  LedgerResult.error<never>("request_failed", "Twitch answered about another user.");

/**
 * The user card's Helix reads with the owner's own token and the public client. Requests go only to Twitch's fixed
 * origin, filtered to one user; they are reads, so a failure is reported, never retried.
 */
export function createTwitchUserCardSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): TwitchUserCardSource {
  const get = async <T>(
    account: TwitchAuthorizedAccount,
    path: string,
    query: Record<string, string>,
    schema: z.ZodType<T>,
  ): Promise<LedgerResult<T>> => {
    try {
      const response = await fetcher(
        new Request(`https://api.twitch.tv/helix/${path}?${new URLSearchParams(query)}`, {
          redirect: "error",
          signal: AbortSignal.timeout(10_000),
          headers: {
            Authorization: `Bearer ${account.tokens.accessToken}`,
            "Client-Id": clientId,
          },
        }),
      );
      if (response.status !== 200) {
        await response.body?.cancel();
        return response.status === 429
          ? LedgerResult.error(
              "twitch_rate_limited",
              "Twitch is rate limiting reads right now. Reopen the card in a minute.",
            )
          : response.status === 401 || response.status === 403
            ? LedgerResult.error(
                "access_denied",
                "Twitch refused this read for your sign-in. Check your role in the channel and your Twitch permissions.",
              )
            : LedgerResult.error(
                "request_failed",
                `Twitch could not answer this read (HTTP ${response.status}). Reopen the card to try again.`,
              );
      }
      const body = await response.text();
      if (body.length > maxBytes)
        return LedgerResult.error("request_failed", "Twitch returned an oversized answer.");
      const parsed = schema.safeParse(JSON.parse(body));
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : LedgerResult.error("request_failed", "Twitch returned an unexpected answer.");
    } catch {
      return LedgerResult.error(
        "request_failed",
        "The Twitch read was interrupted. Check the connection and reopen the card.",
      );
    }
  };
  return {
    async profile(account, userId) {
      const result = await get(account, "users", { id: userId }, usersPage);
      if (!result.ok) return result;
      const user = result.value.data[0];
      if (!user) return LedgerResult.ok(null);
      if (user.id !== userId) return unexpected();
      const image = z
        .string()
        .regex(/^https:\/\/static-cdn\.jtvnw\.net\/[\w./%-]+$/)
        .safeParse(user.profile_image_url);
      const profile = twitchUserProfileSchema.safeParse({
        login: user.login,
        displayName: user.display_name,
        profileImageUrl: image.success ? image.data : null,
        createdAt: user.created_at,
        broadcasterType:
          user.broadcaster_type === "partner" || user.broadcaster_type === "affiliate"
            ? user.broadcaster_type
            : "none",
      });
      return profile.success
        ? LedgerResult.ok(profile.data)
        : LedgerResult.error("request_failed", "Twitch returned a malformed profile.");
    },
    async follow(account, channel, userId) {
      const result = await get(
        account,
        "channels/followers",
        { broadcaster_id: channel, user_id: userId },
        followersPage,
      );
      if (!result.ok) return result;
      const follow = result.value.data[0];
      if (!follow) return LedgerResult.ok({ kind: "not_following" });
      return follow.user_id === userId
        ? LedgerResult.ok({ kind: "following", since: follow.followed_at })
        : unexpected();
    },
    async subscription(account, userId) {
      const result = await get(
        account,
        "subscriptions",
        { broadcaster_id: account.identity.userId, user_id: userId },
        subscriptionsPage,
      );
      if (!result.ok) return result;
      const record = result.value.data[0];
      if (!record) return LedgerResult.ok(null);
      if (record.user_id !== userId || record.broadcaster_id !== account.identity.userId)
        return unexpected();
      if (!record.is_gift) return LedgerResult.ok({ tier: tiers[record.tier], gifter: null });
      if (record.gifter_id === anonymousGifter || !record.gifter_id)
        return LedgerResult.ok({ tier: tiers[record.tier], gifter: { kind: "anonymous" } });
      const gifter = twitchSubGifterSchema.safeParse({
        kind: "user",
        userId: record.gifter_id,
        login: record.gifter_login,
        name: record.gifter_name || record.gifter_login,
      });
      return gifter.success
        ? LedgerResult.ok({ tier: tiers[record.tier], gifter: gifter.data })
        : LedgerResult.error("request_failed", "Twitch returned a malformed gifter.");
    },
    async moderator(account, userId) {
      const result = await get(
        account,
        "moderation/moderators",
        { broadcaster_id: account.identity.userId, user_id: userId },
        usersOnly,
      );
      return result.ok
        ? LedgerResult.ok(result.value.data.some((entry) => entry.user_id === userId))
        : result;
    },
    async vip(account, userId) {
      const result = await get(
        account,
        "channels/vips",
        { broadcaster_id: account.identity.userId, user_id: userId },
        usersOnly,
      );
      return result.ok
        ? LedgerResult.ok(result.value.data.some((entry) => entry.user_id === userId))
        : result;
    },
    async ban(account, userId) {
      const result = await get(
        account,
        "moderation/banned",
        { broadcaster_id: account.identity.userId, user_id: userId },
        bannedPage,
      );
      if (!result.ok) return result;
      const entry = result.value.data[0];
      if (!entry) return LedgerResult.ok({ kind: "none" });
      if (entry.user_id !== userId) return unexpected();
      const facts = {
        since: entry.created_at,
        reason: entry.reason.trim() ? entry.reason.slice(0, 500) : null,
        moderator: entry.moderator_name ? entry.moderator_name.slice(0, 100) : null,
      };
      if (!entry.expires_at) return LedgerResult.ok({ kind: "banned", ...facts });
      const until = z.iso.datetime({ offset: true }).safeParse(entry.expires_at);
      return until.success
        ? LedgerResult.ok({ kind: "timed_out", ...facts, until: until.data })
        : LedgerResult.error("request_failed", "Twitch returned a malformed timeout.");
    },
  };
}
