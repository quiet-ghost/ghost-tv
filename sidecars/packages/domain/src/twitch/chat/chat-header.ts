import { z } from "zod";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import { LedgerResult } from "../../ledger-result";
import { chatWorkspaceLimits } from "./chat-workspace";

export const chatHeaderLimits = {
  /** IDs per Helix streams or users request (Helix's most); a status read batches its channels by this many. */
  batch: 100,
  /** The most channels one status read covers: every added channel (`chatWorkspaceLimits.channels`) and the rest. */
  channels: 1000,
  /** Chatters per page; Helix's largest page. */
  chatters: 1000,
  /** Moderator and VIP pages read per list (100 each), for the owner's own channel. */
  rolePages: 5,
  /** Avatars kept, by user ID. */
  avatars: 1000,
} as const;

/** A Twitch profile image on Twitch's own image CDN, the only host the client draws from. */
export const chatAvatarUrlSchema = z
  .string()
  .max(512)
  .regex(/^https:\/\/static-cdn\.jtvnw\.net\/[a-zA-Z0-9_./-]+$/);

/** A channel's broadcast while it is live. */
export const chatChannelLiveSchema = z.object({
  viewers: z.number().int().nonnegative(),
  startedAt: z.iso.datetime({ offset: true }),
  title: z.string().max(400),
  category: z.string().max(200),
});

/** One chat channel's header facts: its avatar (when Twitch has one) and its broadcast while live. */
export const ownerChatChannelStatusSchema = z.object({
  userId: twitchUserIdSchema,
  avatarUrl: chatAvatarUrlSchema.nullable(),
  live: chatChannelLiveSchema.nullable(),
});
export type OwnerChatChannelStatus = z.infer<typeof ownerChatChannelStatusSchema>;

/** Every chat channel's status (`GET /api/chat/status`), in the channel list's order. */
export const ownerChatStatusSchema = z.object({
  channels: z.array(ownerChatChannelStatusSchema).max(chatHeaderLimits.channels),
  fetchedAt: z.iso.datetime(),
});
export type OwnerChatStatus = z.infer<typeof ownerChatStatusSchema>;

/**
 * A channel's public chat modes (`GET /api/chat/modes/:channelId`), which Twitch shows any signed-in viewer: slow
 * mode's wait in seconds and followers-only's minimum follow age in minutes (`null` while off). Shield Mode and the
 * pinned message are visible only to the channel's moderators, through moderation.
 */
export const ownerChatModesSchema = z.object({
  channelId: twitchUserIdSchema,
  slowSeconds: z.number().int().nonnegative().nullable(),
  followerMinutes: z.number().int().nonnegative().nullable(),
  subscribers: z.boolean(),
  emotes: z.boolean(),
  unique: z.boolean(),
  fetchedAt: z.iso.datetime(),
});
export type OwnerChatModes = z.infer<typeof ownerChatModesSchema>;

export const chatChatterRoleSchema = z.enum(["broadcaster", "moderator", "vip", "viewer"]);
export type ChatChatterRole = z.infer<typeof chatChatterRoleSchema>;
const chatter = z.object({
  userId: twitchUserIdSchema,
  login: z.string().max(25),
  name: z.string().min(1).max(100),
});
const page = {
  channelId: twitchUserIdSchema,
  /** Everyone Twitch counts in chat, which may exceed the page. */
  total: z.number().int().nonnegative(),
  /** The next page's cursor, or none at the end. */
  cursor: z.string().max(2048).nullable(),
  fetchedAt: z.iso.datetime(),
};

/**
 * A page of the people connected to a channel's chat (`GET /api/chat/chatters/:channelId`), which Twitch shows only to
 * the broadcaster and moderators. On the owner's own channel every chatter's role comes from Twitch's moderator and
 * VIP lists (`listed`); elsewhere Twitch lists those only to the broadcaster, so roles are not given (`unlisted`).
 */
export const ownerChattersPageSchema = z.discriminatedUnion("roles", [
  z.object({
    roles: z.literal("listed"),
    chatters: z
      .array(chatter.extend({ role: chatChatterRoleSchema }))
      .max(chatHeaderLimits.chatters),
    ...page,
  }),
  z.object({
    roles: z.literal("unlisted"),
    chatters: z.array(chatter).max(chatHeaderLimits.chatters),
    ...page,
  }),
]);
export type OwnerChattersPage = z.infer<typeof ownerChattersPageSchema>;

/** The new order of the channels the owner added (`PUT /api/chat/monitored/order`): every one of them, once. */
export const ownerChatMonitorOrderSchema = z.strictObject({
  channelIds: z.array(twitchUserIdSchema).max(chatWorkspaceLimits.channels),
});

export type ChatChatter = z.infer<typeof chatter>;
export type ChatChatterPage = {
  readonly total: number;
  readonly chatters: readonly ChatChatter[];
  readonly cursor: string | null;
};

/** Helix reads for the chat header, each with the owner's own token. */
export type ChatHeaderSource = {
  /** The live broadcasts among `channels` (at most 100). */
  streams(
    account: TwitchAuthorizedAccount,
    channels: readonly TwitchUserId[],
  ): Promise<LedgerResult<ReadonlyMap<TwitchUserId, z.infer<typeof chatChannelLiveSchema>>>>;
  /** Profile images of `users` (at most 100); a user without one is absent. */
  avatars(
    account: TwitchAuthorizedAccount,
    users: readonly TwitchUserId[],
  ): Promise<LedgerResult<ReadonlyMap<TwitchUserId, string>>>;
  /** The channel's public chat settings. */
  modes(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
  ): Promise<LedgerResult<Omit<OwnerChatModes, "fetchedAt">>>;
  /** A page of the channel's chatters; Twitch refuses anyone but its broadcaster and moderators. */
  chatters(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    cursor: string | null,
  ): Promise<LedgerResult<ChatChatterPage>>;
  /** The owner's own channel's moderators or VIPs, read with the broadcaster's token, bounded. */
  roleList(
    account: TwitchAuthorizedAccount,
    list: "moderators" | "vips",
  ): Promise<LedgerResult<ReadonlySet<TwitchUserId>>>;
};

/**
 * The added channels in a new order. The order must name exactly the channels added now, each once; anything else
 * means the list changed meanwhile, and nothing is reordered.
 */
export function reorderMonitored<T extends { readonly userId: TwitchUserId }>(
  current: readonly T[],
  order: readonly TwitchUserId[],
): LedgerResult<T[]> {
  const unique = new Set(order);
  const same =
    unique.size === order.length &&
    order.length === current.length &&
    current.every((channel) => unique.has(channel.userId));
  if (!same)
    return LedgerResult.error(
      "chat_conflict",
      "Your added channels changed while you were reordering them. Nothing moved; reload the list and drag again.",
    );
  const byId = new Map(current.map((channel) => [channel.userId, channel]));
  return LedgerResult.ok(order.flatMap((id) => byId.get(id) ?? []));
}

/** How long a status read is shared, so any number of open views polls Helix at most this often. */
const statusTtlMs = 30_000;
/** How long an avatar is kept before it is read again. */
const avatarTtlMs = 60 * 60_000;
/** How long the owner's moderator and VIP lists are kept for grouping chatters. */
const rolesTtlMs = 60_000;

/**
 * The chat header's reads: channels' live state and avatars (cached and shared), public chat modes, and chatters
 * grouped by role on the owner's own channel.
 */
export function createChatHeader(source: ChatHeaderSource, now: () => number) {
  let status: { key: string; value: OwnerChatStatus; expires: number } | null = null;
  const avatars = new Map<TwitchUserId, { url: string | null; expires: number }>();
  let roles: {
    owner: TwitchUserId;
    moderators: ReadonlySet<TwitchUserId>;
    vips: ReadonlySet<TwitchUserId>;
    expires: number;
  } | null = null;
  const remember = (user: TwitchUserId, url: string | null) => {
    avatars.delete(user);
    avatars.set(user, { url, expires: now() + avatarTtlMs });
    for (const oldest of avatars.keys()) {
      if (avatars.size <= chatHeaderLimits.avatars) break;
      avatars.delete(oldest);
    }
  };
  return {
    async status(
      account: TwitchAuthorizedAccount,
      channels: readonly TwitchUserId[],
    ): Promise<LedgerResult<OwnerChatStatus>> {
      const ids = channels.slice(0, chatHeaderLimits.channels);
      const key = `${account.identity.userId}:${ids.join(",")}`;
      if (status && status.key === key && status.expires > now())
        return LedgerResult.ok(status.value);
      const batches = (list: readonly TwitchUserId[]) =>
        Array.from({ length: Math.ceil(list.length / chatHeaderLimits.batch) }, (_, index) =>
          list.slice(index * chatHeaderLimits.batch, (index + 1) * chatHeaderLimits.batch),
        );
      const streams = new Map<TwitchUserId, z.infer<typeof chatChannelLiveSchema>>();
      for (const batch of batches(ids)) {
        const live = await source.streams(account, batch);
        if (!live.ok) return live;
        for (const [id, broadcast] of live.value) streams.set(id, broadcast);
      }
      const missing = ids.filter((id) => (avatars.get(id)?.expires ?? 0) <= now());
      for (const batch of batches(missing)) {
        const found = await source.avatars(account, batch);
        // Avatars are decoration: without them the tabs show initials, and the next read asks again.
        if (found.ok) for (const id of batch) remember(id, found.value.get(id) ?? null);
      }
      const value: OwnerChatStatus = {
        channels: ids.map((userId) => {
          const url = avatars.get(userId)?.url ?? null;
          return {
            userId,
            avatarUrl: chatAvatarUrlSchema.safeParse(url).success ? url : null,
            live: streams.get(userId) ?? null,
          };
        }),
        fetchedAt: new Date(now()).toISOString(),
      };
      status = { key, value, expires: now() + statusTtlMs };
      return LedgerResult.ok(value);
    },
    async modes(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
    ): Promise<LedgerResult<OwnerChatModes>> {
      const read = await source.modes(account, channel);
      return read.ok
        ? LedgerResult.ok({ ...read.value, fetchedAt: new Date(now()).toISOString() })
        : read;
    },
    async chatters(
      account: TwitchAuthorizedAccount,
      channel: TwitchUserId,
      cursor: string | null,
    ): Promise<LedgerResult<OwnerChattersPage>> {
      const read = await source.chatters(account, channel, cursor);
      if (!read.ok)
        return read.error.code === "access_denied"
          ? LedgerResult.error(
              "access_denied",
              "Twitch lists who is in chat only to the channel's broadcaster and moderators, and needs the moderator:read:chatters permission (Settings → Twitch account → sign in again).",
            )
          : read;
      const base = {
        channelId: channel,
        total: read.value.total,
        cursor: read.value.cursor,
        fetchedAt: new Date(now()).toISOString(),
      };
      const owner = account.identity.userId;
      if (channel !== owner)
        return LedgerResult.ok({ roles: "unlisted", chatters: [...read.value.chatters], ...base });
      if (!roles || roles.owner !== owner || roles.expires <= now()) {
        const moderators = await source.roleList(account, "moderators");
        if (!moderators.ok) return moderators;
        const vips = await source.roleList(account, "vips");
        if (!vips.ok) return vips;
        roles = {
          owner,
          moderators: moderators.value,
          vips: vips.value,
          expires: now() + rolesTtlMs,
        };
      }
      const known = roles;
      const roleOf = (user: TwitchUserId): ChatChatterRole => {
        if (user === owner) return "broadcaster";
        if (known.moderators.has(user)) return "moderator";
        return known.vips.has(user) ? "vip" : "viewer";
      };
      return LedgerResult.ok({
        roles: "listed",
        chatters: read.value.chatters.map((entry) => ({ ...entry, role: roleOf(entry.userId) })),
        ...base,
      });
    },
  } as const;
}
export type ChatHeader = ReturnType<typeof createChatHeader>;

/** Scopes the chat header adds to the owner's consent. */
export const ChatHeaderScopes = {
  requestedScopes: ["moderator:read:chatters"],
  feature: (scope: string) => (scope === "moderator:read:chatters" ? "the chatters list" : null),
} as const;
