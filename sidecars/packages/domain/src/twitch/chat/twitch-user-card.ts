import { z } from "zod";
import type { LedgerResult } from "../../ledger-result.ts";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth.ts";
import { twitchUserIdSchema } from "../auth/twitch-identity.ts";
import type { TwitchUserId } from "../auth/twitch-identity.ts";
import { chatChannelLoginSchema } from "./chat-workspace.ts";
import type { TwitchChatMessage } from "./twitch-chat.ts";

/**
 * The owner's user card for one user in one channel: who they are and how they relate to that channel. Every part is
 * read with the owner's own token and is independently `ready` or `unavailable` with the reason; nothing unknown is
 * shown as a zero or a "no".
 */
export const twitchUserCardReasonSchema = z.enum([
  /** The owner does not moderate this channel, so Twitch shares nothing about its viewers. */
  "not_moderator",
  /** Twitch shares this with the channel's broadcaster only. */
  "broadcaster_only",
  /** The owner's Twitch sign-in lacks a scope this read needs. */
  "missing_scope",
  /** Inferred from chat badges, and the user has not written in the chat kept since connecting. */
  "no_chat_message",
  /** Does not apply to this user, such as the broadcaster following their own channel. */
  "not_applicable",
  /** Twitch has no such user (deleted or suspended accounts are not returned). */
  "not_found",
  /** Twitch refused or failed the read, or it was rate limited. */
  "twitch_error",
]);
export type TwitchUserCardReason = z.infer<typeof twitchUserCardReasonSchema>;

const part = <T extends z.ZodType>(value: T) =>
  z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("ready"), value }),
    z.object({
      kind: z.literal("unavailable"),
      reason: twitchUserCardReasonSchema,
      message: z.string().max(500),
    }),
  ]);
type Part<T> =
  | { readonly kind: "ready"; readonly value: T }
  | {
      readonly kind: "unavailable";
      readonly reason: TwitchUserCardReason;
      readonly message: string;
    };

const at = z.iso.datetime({ offset: true });
export const twitchUserProfileSchema = z.object({
  login: chatChannelLoginSchema,
  displayName: z.string().min(1).max(100),
  /** Only Twitch's own image CDN; anything else is dropped. */
  profileImageUrl: z
    .string()
    .max(2048)
    .regex(/^https:\/\/static-cdn\.jtvnw\.net\/[\w./%-]+$/)
    .nullable(),
  createdAt: at,
  broadcasterType: z.enum(["partner", "affiliate", "none"]),
});
export type TwitchUserProfile = z.infer<typeof twitchUserProfileSchema>;
export const twitchUserFollowSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("following"), since: at }),
  z.object({ kind: z.literal("not_following") }),
]);
export type TwitchUserFollow = z.infer<typeof twitchUserFollowSchema>;
export const twitchSubTierSchema = z.enum(["tier_1", "tier_2", "tier_3"]);
export type TwitchSubTier = z.infer<typeof twitchSubTierSchema>;
const months = z.number().int().positive().max(10_000).nullable();
export const twitchSubGifterSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("anonymous") }),
  z.object({
    kind: z.literal("user"),
    userId: twitchUserIdSchema,
    login: chatChannelLoginSchema,
    name: z.string().min(1).max(100),
  }),
]);
export type TwitchSubGifter = z.infer<typeof twitchSubGifterSchema>;
export const twitchUserSubscriptionSchema = z.discriminatedUnion("kind", [
  /** Twitch says they do not subscribe (the owner's own channel). */
  z.object({ kind: z.literal("none") }),
  /** Twitch's subscription record (the owner's own channel); `months` comes from their latest chat badge. */
  z.object({
    kind: z.literal("subscribed"),
    tier: twitchSubTierSchema,
    gifter: twitchSubGifterSchema.nullable(),
    months,
  }),
  /**
   * Another channel: their latest kept message carried a subscriber or founder badge. The badge version names tiers 2
   * and 3 only; a lower version leaves `tier` unknown.
   */
  z.object({ kind: z.literal("badge"), tier: twitchSubTierSchema.nullable(), months }),
]);
export type TwitchUserSubscription = z.infer<typeof twitchUserSubscriptionSchema>;
/** A role in the channel: read from Twitch (the owner's own channel) or from their latest chat badges. */
export const twitchUserRoleSchema = z.object({
  value: z.boolean(),
  source: z.enum(["twitch", "chat_badge"]),
});
/** Moderator and VIP share one part type. */
export const twitchUserRolePartSchema = part(twitchUserRoleSchema);
export const twitchUserBanSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("none") }),
  z.object({
    kind: z.literal("banned"),
    since: at,
    reason: z.string().max(500).nullable(),
    moderator: z.string().max(100).nullable(),
  }),
  z.object({
    kind: z.literal("timed_out"),
    since: at,
    until: at,
    reason: z.string().max(500).nullable(),
    moderator: z.string().max(100).nullable(),
  }),
]);
export type TwitchUserBan = z.infer<typeof twitchUserBanSchema>;
export const twitchUserCardSchema = z.object({
  channelId: twitchUserIdSchema,
  userId: twitchUserIdSchema,
  /** Whether the user is this channel's broadcaster. */
  broadcaster: z.boolean(),
  profile: part(twitchUserProfileSchema),
  follow: part(twitchUserFollowSchema),
  subscription: part(twitchUserSubscriptionSchema),
  moderator: twitchUserRolePartSchema,
  vip: twitchUserRolePartSchema,
  ban: part(twitchUserBanSchema),
  /** When Twitch was read for this card (a cached card keeps its time). */
  readAt: z.iso.datetime(),
});
export type TwitchUserCard = z.infer<typeof twitchUserCardSchema>;

/** A Twitch subscription record for the owner's own channel. */
export type TwitchUserSubscriptionRecord = {
  readonly tier: TwitchSubTier;
  readonly gifter: TwitchSubGifter | null;
};

/** Helix reads for the card, always with the given account's own token. The owner-channel reads use its own ID. */
export type TwitchUserCardSource = {
  /** Get Users; `null` when Twitch returns no such user. */
  profile(
    account: TwitchAuthorizedAccount,
    userId: TwitchUserId,
  ): Promise<LedgerResult<TwitchUserProfile | null>>;
  /** Get Channel Followers filtered to the user; Twitch answers only the broadcaster or a moderator. */
  follow(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    userId: TwitchUserId,
  ): Promise<LedgerResult<TwitchUserFollow>>;
  /** Get Broadcaster Subscriptions in the account's own channel; `null` when they do not subscribe. */
  subscription(
    account: TwitchAuthorizedAccount,
    userId: TwitchUserId,
  ): Promise<LedgerResult<TwitchUserSubscriptionRecord | null>>;
  /** Get Moderators in the account's own channel. */
  moderator(account: TwitchAuthorizedAccount, userId: TwitchUserId): Promise<LedgerResult<boolean>>;
  /** Get VIPs in the account's own channel. */
  vip(account: TwitchAuthorizedAccount, userId: TwitchUserId): Promise<LedgerResult<boolean>>;
  /** Get Banned Users in the account's own channel (Twitch's ban list is the broadcaster's alone). */
  ban(account: TwitchAuthorizedAccount, userId: TwitchUserId): Promise<LedgerResult<TwitchUserBan>>;
};

/** The owner's role in a channel, verified with their own token. */
export type TwitchUserCardRole = (
  account: TwitchAuthorizedAccount,
  channel: TwitchUserId,
) => Promise<LedgerResult<"broadcaster" | "moderator" | "viewer">>;

/** Scopes each read needs; either scope of a pair is enough. */
const scopes = {
  follow: ["moderator:read:followers"],
  subscription: ["channel:read:subscriptions"],
  moderator: ["moderation:read", "channel:manage:moderators"],
  vip: ["channel:read:vips", "channel:manage:vips"],
  ban: ["moderation:read", "moderator:manage:banned_users"],
} as const satisfies Record<string, readonly string[]>;
type ScopedRead = keyof typeof scopes;

/** How long a card's Twitch reads are reused, and how many cards are kept. */
export const twitchUserCardLimits = { cacheMs: 30_000, cached: 200 } as const;

const unavailable = <T>(reason: TwitchUserCardReason, message: string): Part<T> => ({
  kind: "unavailable",
  reason,
  message,
});
const settled = <T, U>(result: LedgerResult<T>, map: (value: T) => Part<U>): Part<U> =>
  result.ok ? map(result.value) : unavailable("twitch_error", result.error.message);
const missing = (account: TwitchAuthorizedAccount, read: ScopedRead): Part<never> | null =>
  scopes[read].some((scope) => account.identity.scopes.includes(scope))
    ? null
    : unavailable(
        "missing_scope",
        `Your Twitch sign-in lacks ${scopes[read].join(" or ")}. Use Update Twitch permissions to show this.`,
      );

type BadgeSubscription = Extract<TwitchUserSubscription, { kind: "badge" }>;

/** The subscription their latest kept message's subscriber or founder badge shows; `null` without one. */
function badgeSubscription(latest: TwitchChatMessage): BadgeSubscription | null {
  const badge = latest.badges.find(
    (entry) => entry.setId === "subscriber" || entry.setId === "founder",
  );
  if (!badge) return null;
  const version = Number(badge.version);
  const tier = version >= 3000 ? "tier_3" : version >= 2000 ? "tier_2" : null;
  return {
    kind: "badge",
    tier: badge.setId === "subscriber" ? tier : null,
    months: badge.months ?? null,
  };
}

const ready = <T>(value: T): Part<T> => ({ kind: "ready", value });
type RolePart = Part<z.infer<typeof twitchUserRoleSchema>>;
const fromTwitch = (found: Part<boolean>): RolePart =>
  found.kind === "ready"
    ? { kind: "ready", value: { value: found.value, source: "twitch" } }
    : found;

const badged = (latest: TwitchChatMessage | null, setId: string): Part<boolean> =>
  latest
    ? { kind: "ready", value: latest.badges.some((badge) => badge.setId === setId) }
    : unavailable(
        "no_chat_message",
        "They have not written in the chat kept since connecting, so their badges are unknown.",
      );

/** What Twitch said for one card; badge-derived parts are recomputed from the latest message on every read. */
type Reads = {
  readonly at: number;
  readonly role: LedgerResult<"broadcaster" | "moderator" | "viewer">;
  readonly profile: Part<TwitchUserProfile>;
  readonly follow: Part<TwitchUserFollow>;
  /** Only read in the owner's own channel. */
  readonly own: {
    readonly subscription: Part<TwitchUserSubscriptionRecord | null>;
    readonly moderator: Part<boolean>;
    readonly vip: Part<boolean>;
    readonly ban: Part<TwitchUserBan>;
  } | null;
};

export type TwitchUserCardService = {
  /** The card for `userId` in `channel`; `latest` is their latest kept message there. `fresh` skips the cache. */
  card(
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    userId: TwitchUserId,
    latest: TwitchChatMessage | null,
    fresh: boolean,
  ): Promise<TwitchUserCard>;
};

export function createTwitchUserCardService(input: {
  readonly source: TwitchUserCardSource;
  readonly role: TwitchUserCardRole;
  readonly now: () => number;
}): TwitchUserCardService {
  const { source, now } = input;
  const cache = new Map<string, Reads>();
  const owned = async <T, U>(
    account: TwitchAuthorizedAccount,
    read: ScopedRead,
    request: () => Promise<LedgerResult<T>>,
    map: (value: T) => Part<U>,
  ): Promise<Part<U>> => missing(account, read) ?? settled(await request(), map);

  const read = async (
    account: TwitchAuthorizedAccount,
    channel: TwitchUserId,
    userId: TwitchUserId,
  ): Promise<Reads> => {
    const own = account.identity.userId === channel;
    const self = userId === channel;
    const [role, profile, ownReads] = await Promise.all([
      input.role(account, channel),
      source
        .profile(account, userId)
        .then((result) =>
          settled(result, (found) =>
            found
              ? ready(found)
              : unavailable<TwitchUserProfile>(
                  "not_found",
                  "Twitch returned no such user; the account may be deleted or suspended.",
                ),
          ),
        ),
      own
        ? Promise.all([
            self
              ? Promise.resolve(
                  unavailable<TwitchUserSubscriptionRecord | null>(
                    "not_applicable",
                    "A broadcaster does not subscribe to their own channel.",
                  ),
                )
              : owned(account, "subscription", () => source.subscription(account, userId), ready),
            self
              ? Promise.resolve(ready(false))
              : owned(account, "moderator", () => source.moderator(account, userId), ready),
            self
              ? Promise.resolve(ready(false))
              : owned(account, "vip", () => source.vip(account, userId), ready),
            self
              ? Promise.resolve(ready<TwitchUserBan>({ kind: "none" }))
              : owned(account, "ban", () => source.ban(account, userId), ready),
          ])
        : Promise.resolve(null),
    ]);
    const follow = self
      ? unavailable<TwitchUserFollow>(
          "not_applicable",
          "A broadcaster does not follow their own channel.",
        )
      : !role.ok
        ? unavailable<TwitchUserFollow>("twitch_error", role.error.message)
        : role.value === "viewer"
          ? unavailable<TwitchUserFollow>(
              "not_moderator",
              "Twitch shows who follows a channel only to its broadcaster and moderators.",
            )
          : await owned(account, "follow", () => source.follow(account, channel, userId), ready);
    return {
      at: now(),
      role,
      profile,
      follow,
      own: ownReads
        ? {
            subscription: ownReads[0],
            moderator: ownReads[1],
            vip: ownReads[2],
            ban: ownReads[3],
          }
        : null,
    };
  };

  const compose = (
    channel: TwitchUserId,
    userId: TwitchUserId,
    reads: Reads,
    latest: TwitchChatMessage | null,
  ): TwitchUserCard => {
    const badge = latest ? badgeSubscription(latest) : null;
    const subscription: Part<TwitchUserSubscription> = reads.own
      ? reads.own.subscription.kind === "unavailable"
        ? reads.own.subscription
        : reads.own.subscription.value
          ? {
              kind: "ready",
              value: {
                kind: "subscribed",
                ...reads.own.subscription.value,
                months: badge?.months ?? null,
              },
            }
          : { kind: "ready", value: { kind: "none" } }
      : badge
        ? ready(badge)
        : unavailable(
            "broadcaster_only",
            latest
              ? "Twitch shares subscriptions with the broadcaster only; their latest message here had no subscriber badge."
              : "Twitch shares subscriptions with the broadcaster only, and they have not written in the chat kept since connecting.",
          );
    const fromBadge = (setId: string): RolePart => {
      const found = badged(latest, setId);
      return found.kind === "ready"
        ? { kind: "ready", value: { value: found.value, source: "chat_badge" } }
        : found;
    };
    const ban: Part<TwitchUserBan> = reads.own
      ? reads.own.ban.kind === "ready" &&
        reads.own.ban.value.kind === "timed_out" &&
        Date.parse(reads.own.ban.value.until) <= now()
        ? { kind: "ready", value: { kind: "none" } }
        : reads.own.ban
      : reads.role.ok && reads.role.value === "viewer"
        ? unavailable("not_moderator", "You do not moderate this channel.")
        : unavailable(
            "broadcaster_only",
            "Twitch shares a channel's ban list with its broadcaster only.",
          );
    return {
      channelId: channel,
      userId,
      broadcaster: userId === channel,
      profile: reads.profile,
      follow: reads.follow,
      subscription,
      moderator: reads.own ? fromTwitch(reads.own.moderator) : fromBadge("moderator"),
      vip: reads.own ? fromTwitch(reads.own.vip) : fromBadge("vip"),
      ban,
      readAt: new Date(reads.at).toISOString(),
    };
  };

  return {
    async card(account, channel, userId, latest, fresh) {
      const key = `${account.identity.userId}:${channel}:${userId}`;
      const cached = cache.get(key);
      const reads =
        !fresh && cached && now() - cached.at < twitchUserCardLimits.cacheMs
          ? cached
          : await read(account, channel, userId);
      cache.delete(key);
      cache.set(key, reads);
      for (const [old, entry] of cache)
        if (
          cache.size > twitchUserCardLimits.cached ||
          now() - entry.at >= twitchUserCardLimits.cacheMs
        )
          cache.delete(old);
      return compose(channel, userId, reads, latest);
    },
  };
}

export const TwitchUserCard = {
  limits: twitchUserCardLimits,
  /** The scopes the card reads with, merged into the owner's requested scopes. */
  requestedScopes: [
    "moderator:read:followers",
    "channel:read:subscriptions",
    "channel:manage:moderators",
    "channel:manage:vips",
    "moderator:manage:banned_users",
  ],
} as const;
