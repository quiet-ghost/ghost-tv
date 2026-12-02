import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { twitchBadgeIdentitySchema } from "./twitch-chat-badges";
import type { TwitchUserId } from "../auth/twitch-identity";
import type { TwitchAuthorizedAccount } from "../auth/twitch-auth";
import type { LedgerResult } from "../../ledger-result";

/** Only native emotes receive image URLs; all other incoming content stays escaped text. */
export const twitchMessagePartSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("text"), text: z.string().max(4096) }),
  z.object({ kind: z.literal("literal"), text: z.string().max(4096) }),
  z.object({ kind: z.literal("mention"), userId: twitchUserIdSchema, text: z.string().max(4096) }),
  z.object({
    kind: z.literal("emote"),
    text: z.string().max(256),
    id: z
      .string()
      .regex(/^[a-zA-Z0-9_-]+$/)
      .max(256),
    animated: z.boolean(),
  }),
]);
/**
 * A badge on one message. `months` is EventSub's badge `info` for `subscriber`/`founder` badges: the sender's
 * cumulative subscribed months in that channel. Older saved messages lack it.
 */
/** The longest parent text a reply keeps; the line above a reply shows only its start. */
export const replyTextLimit = 500;

/** The message a reply answers: who wrote it and, when the source gives them, their login and text. */
export const twitchChatReplySchema = z.object({
  messageId: z.string().min(1).max(128),
  userId: twitchUserIdSchema.nullable(),
  name: z.string().min(1).max(100),
  login: z.string().min(1).max(100).optional(),
  text: z.string().max(replyTextLimit).optional(),
});
export type TwitchChatReply = z.infer<typeof twitchChatReplySchema>;

/** A reply as a chat source writes it, before the message is validated. */
export type TwitchChatReplyInput = z.input<typeof twitchChatReplySchema>;

/** What a chat source knows of a reply's parent; empty or missing login and text are left out. */
export type TwitchChatReplySource = {
  readonly messageId: string;
  readonly userId: string | null;
  readonly name: string;
  readonly login: string | null | undefined;
  readonly text: string | null | undefined;
};

/** A reply as chat keeps it, its parent text cut to `replyTextLimit`. */
export function twitchChatReply(source: TwitchChatReplySource): TwitchChatReplyInput {
  const reply: TwitchChatReplyInput = {
    messageId: source.messageId,
    userId: source.userId,
    name: source.name,
  };
  if (source.login) reply.login = source.login;
  if (source.text) reply.text = source.text.slice(0, replyTextLimit);
  return reply;
}

export const twitchMessageBadgeSchema = twitchBadgeIdentitySchema.extend({
  months: z.number().int().positive().max(10_000).optional(),
});
/** Twitch's announcement colours, lowercased; `primary` is the channel's own accent. */
export const twitchAnnouncementColorSchema = z.enum([
  "primary",
  "blue",
  "green",
  "orange",
  "purple",
]);
export type TwitchAnnouncementColor = z.infer<typeof twitchAnnouncementColorSchema>;
/** The `channel.chat.notification` kinds chat draws as their own rows; any other kind is `other`. */
export const twitchChatNoticeTypeSchema = z.enum([
  "sub",
  "resub",
  "sub_gift",
  "community_sub_gift",
  "gift_paid_upgrade",
  "prime_paid_upgrade",
  "pay_it_forward",
  "raid",
  "unraid",
  "bits_badge_tier",
  "charity_donation",
  "watch_streak",
  "modiversary",
  "gifted_drops_summary",
  "other",
]);
export type TwitchChatNoticeType = z.infer<typeof twitchChatNoticeTypeSchema>;
/**
 * A Twitch chat notification (`channel.chat.notification`): Twitch's own sentence for it (`system`), drawn as a compact
 * row, with the chatter's message (a resub's or an announcement's) as the message text. Shared-chat variants carry
 * the plain kind; the message's `source` names the other channel.
 */
const system = z.string().max(1000);
// One variant per kind (rather than an enum-typed discriminator) so the client contract gets a tagged enum.
export const twitchChatNoticeSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("announcement"), color: twitchAnnouncementColorSchema, system }),
  z.object({ type: z.literal("sub"), system }),
  z.object({ type: z.literal("resub"), system }),
  z.object({ type: z.literal("sub_gift"), system }),
  z.object({ type: z.literal("community_sub_gift"), system }),
  z.object({ type: z.literal("gift_paid_upgrade"), system }),
  z.object({ type: z.literal("prime_paid_upgrade"), system }),
  z.object({ type: z.literal("pay_it_forward"), system }),
  z.object({ type: z.literal("raid"), system }),
  z.object({ type: z.literal("unraid"), system }),
  z.object({ type: z.literal("bits_badge_tier"), system }),
  z.object({ type: z.literal("charity_donation"), system }),
  z.object({ type: z.literal("watch_streak"), system }),
  z.object({ type: z.literal("modiversary"), system }),
  z.object({ type: z.literal("gifted_drops_summary"), system }),
  z.object({ type: z.literal("other"), system }),
]);
export type TwitchChatNotice = z.infer<typeof twitchChatNoticeSchema>;
/**
 * How Twitch marked a chat message (`message_type`): a channel-points highlight or sub-only message, a first-time
 * chatter's intro, or a power-up. Plain messages carry none.
 */
export const twitchChatStyleSchema = z.enum([
  "highlighted",
  "sub_only",
  "intro",
  "effect",
  "gigantified",
]);
export type TwitchChatStyle = z.infer<typeof twitchChatStyleSchema>;
export const twitchChatIncomingSchema = z.object({
  id: z.string().min(1).max(128),
  channelId: twitchUserIdSchema,
  userId: twitchUserIdSchema,
  name: z.string().min(1).max(100),
  login: z
    .string()
    .regex(/^[a-z0-9_]+$/)
    .max(25),
  text: z.string().max(4096),
  color: z
    .string()
    .regex(/^#[a-fA-F0-9]{6}$/)
    .nullable(),
  badges: z.array(twitchMessageBadgeSchema).max(30),
  parts: z.array(twitchMessagePartSchema).max(500),
  /**
   * The message this one replies to. `login` and `text` (the parent's text, cut to `replyTextLimit`) are absent in
   * messages saved before they were kept.
   */
  reply: twitchChatReplySchema.nullable(),
  source: z.object({ channelId: twitchUserIdSchema, name: z.string().min(1).max(100) }).nullable(),
  /** Absent for a plain message; saved logs from before these fields read as plain. */
  style: twitchChatStyleSchema.optional(),
  /** Bits cheered with the message. */
  bits: z.number().int().positive().max(10_000_000).optional(),
  /** The channel-points custom reward redeemed with the message. */
  rewardId: z.string().min(1).max(128).optional(),
  /** A notification row (sub, raid, announcement…) rather than a chat line. */
  notice: twitchChatNoticeSchema.optional(),
});
export type TwitchChatIncoming = z.infer<typeof twitchChatIncomingSchema>;
export const twitchChatMessageSchema = twitchChatIncomingSchema.extend({
  receivedAt: z.iso.datetime(),
});
export type TwitchChatMessage = z.infer<typeof twitchChatMessageSchema>;
const chatUser = {
  userId: twitchUserIdSchema,
  login: z
    .string()
    .regex(/^[a-z0-9_]+$/)
    .max(25),
  name: z.string().min(1).max(100),
};
const modReason = z.string().max(500).nullable();
/** What a moderator did, as `channel.moderate` reports it where this person moderates (with the duration and reason). */
export const twitchChatModeratedSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("timeout"),
    ...chatUser,
    seconds: z.number().int().positive().max(1_209_600),
    moderator: z.string().max(100),
    reason: modReason,
  }),
  z.object({
    kind: z.literal("ban"),
    ...chatUser,
    moderator: z.string().max(100),
    reason: modReason,
  }),
]);
export type TwitchChatModerated = z.infer<typeof twitchChatModeratedSchema>;
const lineHead = { id: z.string().min(1).max(128), at: z.iso.datetime() };
/**
 * A moderation event in a channel's chat, kept beside its messages: a deleted message (still kept, so moderators see
 * what was removed), a user's or the whole chat's messages cleared, and timeouts and bans with their details.
 */
export const twitchChatModerationSchema = z.discriminatedUnion("kind", [
  z.object({ ...lineHead, kind: z.literal("delete"), messageId: z.string().min(1).max(128) }),
  z.object({ ...lineHead, kind: z.literal("clear_user"), ...chatUser }),
  z.object({ ...lineHead, kind: z.literal("clear") }),
  z.object({
    ...lineHead,
    kind: z.literal("timeout"),
    ...chatUser,
    seconds: z.number().int().positive().max(1_209_600),
    moderator: z.string().max(100),
    reason: modReason,
  }),
  z.object({
    ...lineHead,
    kind: z.literal("ban"),
    ...chatUser,
    moderator: z.string().max(100),
    reason: modReason,
  }),
]);
export type TwitchChatModeration = z.infer<typeof twitchChatModerationSchema>;
export const twitchChatEventSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("message"), message: twitchChatIncomingSchema }),
  z.object({
    kind: z.literal("delete"),
    channelId: twitchUserIdSchema,
    messageId: z.string().min(1).max(128),
  }),
  z.object({
    kind: z.literal("clear_user"),
    channelId: twitchUserIdSchema,
    ...chatUser,
  }),
  z.object({ kind: z.literal("clear"), channelId: twitchUserIdSchema }),
  /**
   * A timeout or ban the reader itself saw (IRC's `CLEARCHAT` carries the length but not who acted, so `moderator` is
   * empty). EventSub chat has no such event; there `channel.moderate` reports them where the owner moderates.
   */
  z.object({
    kind: z.literal("moderated"),
    channelId: twitchUserIdSchema,
    action: twitchChatModeratedSchema,
  }),
]);
export type TwitchChatEvent = z.infer<typeof twitchChatEventSchema>;
/** The events that remove messages, which saved logs redact. */
export type TwitchChatRedaction = Extract<
  TwitchChatEvent,
  { kind: "delete" | "clear_user" | "clear" }
>;
export const twitchChatStateSchema = z.enum([
  "connecting",
  "live",
  "gap",
  "unavailable",
  "revoked",
]);
export type TwitchChatState = z.infer<typeof twitchChatStateSchema>;
export const twitchChatSnapshotSchema = z.object({
  channelId: twitchUserIdSchema,
  epoch: z.uuid(),
  revision: z.number().int().nonnegative(),
  receivedCount: z.number().int().nonnegative(),
  retainedBytes: z
    .number()
    .int()
    .nonnegative()
    .max(1024 * 1024),
  state: twitchChatStateSchema,
  gaps: z.number().int().nonnegative(),
  messages: z.array(twitchChatMessageSchema).max(1000),
  /** Moderation in this channel, oldest first; only readers that keep moderated messages record it. */
  moderation: z.array(twitchChatModerationSchema).max(200).optional(),
});
export type TwitchChatSnapshot = z.infer<typeof twitchChatSnapshotSchema>;

/**
 * Every reader/channel is bounded by records and serialized bytes, independently of browser lifetime. A reader's
 * channels together keep at most `maxReaderBytes` (64 channels' worth of full buffers): past it, the channel holding
 * the most loses its oldest messages first, so quiet channels keep their history while many busy ones share the rest.
 */
export const TwitchChat = {
  maxMessages: 1000,
  maxChannelBytes: 1024 * 1024,
  maxMessageBytes: 32 * 1024,
  maxModeration: 200,
  maxReaderBytes: 64 * 1024 * 1024,
} as const;

/** What a chat source reports to its reader. */
export type TwitchChatSourceInput = {
  readonly userId: TwitchUserId;
  readonly channels: readonly TwitchUserId[];
  readonly account: (force: boolean) => Promise<LedgerResult<TwitchAuthorizedAccount>>;
  readonly onEvent: (event: TwitchChatEvent) => void;
  readonly onState: (channelId: TwitchUserId, state: TwitchChatState) => void;
  /**
   * The source cannot carry this channel (Twitch refused its subscriptions, or the source is full). Reported before the
   * matching `unavailable` state, so a hybrid reader can move the channel to another route first.
   */
  readonly onRefused?: (channelId: TwitchUserId) => void;
};
export type TwitchChatConnection = {
  update(channels: readonly TwitchUserId[]): void;
  close(): void;
};

/** One server-owned reader per verified user supplies all allowed channels and owns its shutdown. */
export type TwitchChatSource = {
  connect(input: TwitchChatSourceInput): TwitchChatConnection;
};
