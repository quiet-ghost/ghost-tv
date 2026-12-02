import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { chatHeaderLimits } from "@ghost-stream/domain/twitch/chat/chat-header.ts";
import type { ChatHeaderSource } from "@ghost-stream/domain/twitch/chat/chat-header.ts";

/** The largest Helix answer read: a full chatters page is about 100 KiB. */
const maxBytes = 512 * 1024;
const cursor = z.object({ cursor: z.string().max(2048).optional() });
const streamsPage = z.object({
  data: z
    .array(
      z.object({
        user_id: twitchUserIdSchema,
        type: z.string(),
        viewer_count: z.number().int().nonnegative(),
        started_at: z.iso.datetime({ offset: true }),
        title: z.string().max(400),
        game_name: z.string().max(200),
      }),
    )
    .max(chatHeaderLimits.channels),
});
const usersPage = z.object({
  data: z
    .array(z.object({ id: twitchUserIdSchema, profile_image_url: z.string().max(512) }))
    .max(chatHeaderLimits.channels),
});
const settingsPage = z.object({
  data: z
    .array(
      z.object({
        broadcaster_id: twitchUserIdSchema,
        slow_mode: z.boolean(),
        slow_mode_wait_time: z.number().int().nonnegative().nullable(),
        follower_mode: z.boolean(),
        follower_mode_duration: z.number().int().nonnegative().nullable(),
        subscriber_mode: z.boolean(),
        emote_mode: z.boolean(),
        unique_chat_mode: z.boolean(),
      }),
    )
    .length(1),
});
const chattersPage = z.object({
  data: z
    .array(
      z.object({
        user_id: twitchUserIdSchema,
        user_login: z.string().max(25),
        user_name: z.string().max(100),
      }),
    )
    .max(chatHeaderLimits.chatters),
  pagination: cursor,
  total: z.number().int().nonnegative(),
});
const rolePage = z.object({
  data: z.array(z.object({ user_id: twitchUserIdSchema })).max(100),
  pagination: cursor,
});

/** A repeated ID parameter, at most Helix's 100. */
const ids = (name: string, users: readonly TwitchUserId[]) =>
  new URLSearchParams(users.slice(0, chatHeaderLimits.channels).map((id) => [name, id]));

/**
 * The chat header's Helix reads, each with the owner's own token and the public client ID. Reads are never retried
 * automatically; a rate-limited read says when to try again.
 */
export function createTwitchChatHeaderSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): ChatHeaderSource {
  const get = async <T>(
    account: TwitchAuthorizedAccount,
    path: string,
    query: URLSearchParams,
    schema: z.ZodType<T>,
  ): Promise<LedgerResult<T>> => {
    try {
      const response = await fetcher(
        new Request(`https://api.twitch.tv/helix/${path}?${query}`, {
          redirect: "error",
          signal: AbortSignal.timeout(10_000),
          headers: {
            Authorization: `Bearer ${account.tokens.accessToken}`,
            "Client-Id": clientId,
          },
        }),
      );
      if (response.status === 429) {
        await response.body?.cancel();
        const reset = Number(response.headers.get("Ratelimit-Reset"));
        const seconds = Number.isFinite(reset)
          ? Math.max(1, Math.ceil(reset - Date.now() / 1000))
          : 60;
        return LedgerResult.error(
          "twitch_rate_limited",
          `Twitch is rate limiting reads. Try again in about ${seconds} seconds.`,
        );
      }
      if (response.status === 401 || response.status === 403) {
        await response.body?.cancel();
        return LedgerResult.error(
          "access_denied",
          "Twitch refused this read for your sign-in: check your role in the channel and the permissions you granted.",
        );
      }
      if (!response.ok) {
        await response.body?.cancel();
        return LedgerResult.error(
          "request_failed",
          `Twitch answered ${response.status} for ${path}. Nothing changed; it is read again shortly.`,
        );
      }
      const body = await response.arrayBuffer();
      if (body.byteLength > maxBytes)
        return LedgerResult.error(
          "request_failed",
          `Twitch returned more than ${maxBytes / 1024} KiB for ${path}. Nothing was shown.`,
        );
      const parsed = schema.safeParse(JSON.parse(new TextDecoder().decode(body)));
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : LedgerResult.error(
            "request_failed",
            `Twitch returned unexpected data for ${path}. Nothing was shown; update ghost-stream if this continues.`,
          );
    } catch {
      return LedgerResult.error(
        "request_failed",
        `The Twitch read for ${path} was interrupted. Nothing changed; it is read again shortly.`,
      );
    }
  };
  return {
    async streams(account, channels) {
      if (!channels.length) return LedgerResult.ok(new Map());
      const query = ids("user_id", channels);
      query.set("first", "100");
      const read = await get(account, "streams", query, streamsPage);
      if (!read.ok) return read;
      return LedgerResult.ok(
        new Map(
          read.value.data
            .filter((stream) => stream.type === "live" && channels.includes(stream.user_id))
            .map((stream) => [
              stream.user_id,
              {
                viewers: stream.viewer_count,
                startedAt: stream.started_at,
                title: stream.title,
                category: stream.game_name,
              },
            ]),
        ),
      );
    },
    async avatars(account, users) {
      if (!users.length) return LedgerResult.ok(new Map());
      const read = await get(account, "users", ids("id", users), usersPage);
      if (!read.ok) return read;
      return LedgerResult.ok(
        new Map(
          read.value.data
            .filter((user) => users.includes(user.id) && user.profile_image_url !== "")
            .map((user) => [user.id, user.profile_image_url]),
        ),
      );
    },
    async modes(account, channel) {
      // Without moderator_id Twitch answers any signed-in viewer, leaving out only the moderators' chat delay.
      const read = await get(
        account,
        "chat/settings",
        new URLSearchParams({ broadcaster_id: channel }),
        settingsPage,
      );
      if (!read.ok) return read;
      const [settings] = read.value.data;
      if (!settings || settings.broadcaster_id !== channel)
        return LedgerResult.error(
          "request_failed",
          "Twitch returned chat settings for another channel. Nothing was shown.",
        );
      return LedgerResult.ok({
        channelId: channel,
        slowSeconds: settings.slow_mode ? (settings.slow_mode_wait_time ?? 0) : null,
        followerMinutes: settings.follower_mode ? (settings.follower_mode_duration ?? 0) : null,
        subscribers: settings.subscriber_mode,
        emotes: settings.emote_mode,
        unique: settings.unique_chat_mode,
      });
    },
    async chatters(account, channel, after) {
      if (!account.identity.scopes.includes("moderator:read:chatters"))
        return LedgerResult.error(
          "access_denied",
          "Your Twitch sign-in lacks moderator:read:chatters. Nothing was read.",
        );
      const query = new URLSearchParams({
        broadcaster_id: channel,
        moderator_id: account.identity.userId,
        first: String(chatHeaderLimits.chatters),
      });
      if (after) query.set("after", after);
      const read = await get(account, "chat/chatters", query, chattersPage);
      if (!read.ok) return read;
      return LedgerResult.ok({
        total: read.value.total,
        cursor: read.value.pagination.cursor ?? null,
        chatters: read.value.data.map((entry) => ({
          userId: entry.user_id,
          login: entry.user_login,
          name: entry.user_name || entry.user_login || entry.user_id,
        })),
      });
    },
    async roleList(account, list) {
      const path = list === "moderators" ? "moderation/moderators" : "channels/vips";
      const found = new Set<TwitchUserId>();
      let after: string | null = null;
      for (let page = 0; page < chatHeaderLimits.rolePages; page++) {
        const query = new URLSearchParams({
          broadcaster_id: account.identity.userId,
          first: "100",
        });
        if (after) query.set("after", after);
        const read = await get(account, path, query, rolePage);
        if (!read.ok) return read;
        for (const entry of read.value.data) found.add(entry.user_id);
        after = read.value.pagination.cursor ?? null;
        if (!after) break;
      }
      return LedgerResult.ok(found);
    },
  };
}
