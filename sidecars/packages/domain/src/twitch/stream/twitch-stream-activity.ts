import { z } from "zod";
import type { TwitchUserId } from "../auth/twitch-identity";

export const twitchStreamActivityKinds = [
  "follow",
  "subscribe",
  "resubscribe",
  "gift",
  "cheer",
  "raid",
  "redemption",
  "hype_train",
] as const;
export const twitchStreamActivityKindSchema = z.enum(twitchStreamActivityKinds);
export type TwitchStreamActivityKind = z.infer<typeof twitchStreamActivityKindSchema>;

/** The longest user text an activity item keeps; longer text is cut with an ellipsis. */
export const twitchStreamActivityMessageLimit = 500;
/** How many activity items each owner channel keeps in memory, newest first. */
export const twitchStreamActivityLimit = 50;

/**
 * One thing that happened on the owner's channel, already in words: `actor` is the viewer's display name (`null` for an
 * anonymous gift or cheer, or a hype train), `detail` what they did ("Tier 1", "500 bits", a reward's title), `message`
 * their own text, if any. `id` is the EventSub message ID, which Twitch keeps when it delivers a message again.
 */
export const twitchStreamActivitySchema = z.object({
  id: z.string().min(1).max(128),
  kind: twitchStreamActivityKindSchema,
  at: z.iso.datetime(),
  actor: z.string().min(1).max(100).nullable(),
  detail: z.string().min(1).max(200),
  message: z.string().max(twitchStreamActivityMessageLimit).nullable(),
});
export type TwitchStreamActivity = z.infer<typeof twitchStreamActivitySchema>;

/** The latest activity per owner channel, in memory only: newest first, bounded, and each EventSub message once. */
export type TwitchStreamActivityLog = {
  /** Keeps `item` unless its message was already seen; `false` when nothing changed. */
  add(channelId: TwitchUserId, item: TwitchStreamActivity): boolean;
  list(channelId: TwitchUserId): readonly TwitchStreamActivity[];
};

const empty: readonly TwitchStreamActivity[] = [];

export function createTwitchStreamActivityLog(
  limit = twitchStreamActivityLimit,
): TwitchStreamActivityLog {
  let channel: TwitchUserId | null = null;
  let items: readonly TwitchStreamActivity[] = empty;
  /** Message IDs recently kept, including some already pushed out, so a late redelivery does not return. */
  let seen: string[] = [];
  return {
    add(channelId, item) {
      // A different owner signed in: the previous channel's activity is not theirs.
      if (channel !== channelId) {
        channel = channelId;
        items = empty;
        seen = [];
      }
      if (seen.includes(item.id)) return false;
      seen = [...seen.slice(-(limit * 4 - 1)), item.id];
      const at = Date.parse(item.at);
      // EventSub does not promise order: an item goes after everything newer or as new.
      const index = items.findIndex((held) => Date.parse(held.at) < at);
      const next = index === -1 ? [...items, item] : items.toSpliced(index, 0, item);
      const kept = next.slice(0, limit);
      if (!kept.includes(item)) return false;
      items = kept;
      return true;
    },
    list: (channelId) => (channel === channelId ? items : empty),
  };
}

const tiers = { "1000": "Tier 1", "2000": "Tier 2", "3000": "Tier 3" } as const;
const isTier = (tier: string): tier is keyof typeof tiers => tier in tiers;
const plural = (count: number, one: string, many: string) =>
  `${count.toLocaleString("en-US")} ${count === 1 ? one : many}`;

/** Trimmed `text` within `limit` UTF-16 units, cut on a character boundary with an ellipsis; `null` when empty. */
function bounded(text: string | null | undefined, limit: number): string | null {
  const trimmed = text?.trim() ?? "";
  if (trimmed.length === 0) return null;
  if (trimmed.length <= limit) return trimmed;
  let cut = "";
  for (const character of trimmed) {
    if (cut.length + character.length > limit - 1) break;
    cut += character;
  }
  return `${cut}…`;
}

/** How activity reads to the owner; the EventSub adapter turns Twitch's payloads into these words. */
export const TwitchStreamActivityText = {
  tier: (tier: string): string => (isTier(tier) ? tiers[tier] : "Subscription"),
  /** The viewer's own text, bounded, or `null` when there is none. */
  message: (text: string | null | undefined): string | null =>
    bounded(text, twitchStreamActivityMessageLimit),
  /** A display name or reward title within `limit`, or `null` when Twitch sent none. */
  bounded,
  plural,
} as const;
