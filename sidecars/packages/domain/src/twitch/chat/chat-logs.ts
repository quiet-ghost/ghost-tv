import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import type { TwitchUserId } from "../auth/twitch-identity";
import { twitchChatMessageSchema } from "./twitch-chat";
import type { TwitchChatMessage, TwitchChatRedaction } from "./twitch-chat";
import { chatLoggingSchema } from "./chat-preferences";
import type { ChatLogLimit } from "./chat-preferences";
import type { LedgerResult } from "../../ledger-result";

export const chatLogQuerySchema = z.strictObject({
  channelId: twitchUserIdSchema.optional(),
  user: z.string().trim().toLowerCase().max(25).default(""),
  query: z.string().trim().max(300).default(""),
  before: z.coerce.number().int().positive().max(Number.MAX_SAFE_INTEGER).optional(),
});
export type ChatLogQuery = z.infer<typeof chatLogQuerySchema>;
export const chatLogStatusSchema = z.object({
  policy: chatLoggingSchema,
  generation: z.number().int().nonnegative(),
  messages: z.number().int().nonnegative(),
  /** Stored size as `ChatLogSize.row` estimates it, which the limit is enforced against. */
  bytes: z.number().int().nonnegative(),
  /** The oldest saved message's receive time; null when nothing is saved. */
  oldestAt: z.iso.datetime().nullable(),
  /** The size the saved logs are held to now (for `disk`, what fits while keeping 2 GB of the volume free). */
  limitBytes: z.number().int().nonnegative(),
  /** Free space on the data volume when last measured; null when unknown (an in-memory database). */
  freeBytes: z.number().int().nonnegative().nullable(),
  gaps: z.number().int().nonnegative(),
  lastGapAt: z.iso.datetime().nullable(),
  blocked: z.boolean(),
});
export type ChatLogStatus = z.infer<typeof chatLogStatusSchema>;
export const chatLogPageSchema = z.object({
  status: chatLogStatusSchema,
  entries: z
    .array(z.object({ cursor: z.number().int().positive(), message: twitchChatMessageSchema }))
    .max(50),
  next: z.number().int().positive().nullable(),
});
export type ChatLogPage = z.infer<typeof chatLogPageSchema>;

/**
 * Earlier messages of a channel, before the oldest one the client shows: `beforeId` is that message's ID (found in the
 * saved logs, it pins the page exactly), `beforeAt` its receive time (used when the logs do not have it).
 */
export const chatHistoryQuerySchema = z.strictObject({
  beforeId: z.string().min(1).max(128).optional(),
  beforeAt: z.iso.datetime().optional(),
  limit: z.coerce.number().int().min(1).max(500).default(200),
});
export type ChatHistoryQuery = z.infer<typeof chatHistoryQuerySchema>;
/** Whether recent-messages.robotty.de filled in a page: turned off, not needed, read, or unavailable this time. */
export const chatHistoryRecentSchema = z.enum(["off", "not_needed", "loaded", "unavailable"]);
export type ChatHistoryRecent = z.infer<typeof chatHistoryRecentSchema>;
export const chatHistoryPageSchema = z.object({
  channelId: twitchUserIdSchema,
  /** Oldest first, each older than the message the page was asked before. */
  messages: z.array(twitchChatMessageSchema).max(1300),
  /** Whether older saved messages remain; false is the start of saved history. */
  more: z.boolean(),
  recent: chatHistoryRecentSchema,
});
export type ChatHistoryPage = z.infer<typeof chatHistoryPageSchema>;
/** Saved messages of one channel before a point, oldest first, and whether older ones remain. */
export type ChatLogHistory = {
  readonly messages: readonly TwitchChatMessage[];
  readonly more: boolean;
};
/** Where a history page ends: before this saved message (by ID), else before this receive time; neither is newest. */
export type ChatLogBefore = { readonly messageId: string | null; readonly at: string | null };

const mebibyte = 1024 * 1024;
const gibibyte = 1024 * mebibyte;
const fixedLimits = {
  "256mb": 256 * mebibyte,
  "1gb": gibibyte,
  "5gb": 5 * gibibyte,
  "20gb": 20 * gibibyte,
} as const;

/**
 * How saved logs are sized. A row counts its JSON payload, its text twice (the text column and the full-text index's
 * postings, which run close to the text's own size) and a fixed 256-byte estimate for the row record and its four
 * B-tree index entries; the limit is enforced against the sum, so the database file stays near it (SQLite reuses
 * freed pages rather than shrinking the file).
 */
export const ChatLogSize = {
  rowOverhead: 256,
  /** Room `disk` keeps free on the data volume. */
  reserve: 2 * gibibyte,
  /** `disk` without a known free figure (an in-memory database) is held to the largest fixed size. */
  unknownDisk: fixedLimits["20gb"],
  /** Rows deleted per trimming statement. */
  trimBatch: 2000,
  row(payload: string, text: string): number {
    const encoder = new TextEncoder();
    return (
      encoder.encode(payload).byteLength +
      2 * encoder.encode(text).byteLength +
      ChatLogSize.rowOverhead
    );
  },
  /**
   * The bytes `limit` allows now, given what is stored (`used`) and the room left for it (`free`): under `disk`, what is
   * stored plus the free space beyond the 2 GB reserve, or less than stored once the reserve is cut into.
   */
  limitBytes(limit: ChatLogLimit, used: number, free: number | null): number {
    if (limit !== "disk") return fixedLimits[limit];
    if (free === null) return ChatLogSize.unknownDisk;
    return Math.max(0, used + free - ChatLogSize.reserve);
  },
} as const;

export type ChatLogEntry = {
  readonly actor: TwitchUserId;
  readonly generation: number;
  readonly message: TwitchChatMessage;
};
/** Saved public-chat logs are actor-owned; provider redaction is distinct from a user's archive purge. */
export type ChatLogStore = {
  status(actor: TwitchUserId): LedgerResult<ChatLogStatus>;
  append(entries: readonly ChatLogEntry[], at: string): LedgerResult<void>;
  redact(event: TwitchChatRedaction, at: string): LedgerResult<void>;
  gap(actor: TwitchUserId, at: string): LedgerResult<void>;
  search(actor: TwitchUserId, input: ChatLogQuery, at: string): LedgerResult<ChatLogPage>;
  /** Up to `limit` saved messages of `channel` before `before` (the newest when empty), oldest first. */
  history(
    actor: TwitchUserId,
    channel: TwitchUserId,
    before: ChatLogBefore,
    limit: number,
    at: string,
  ): LedgerResult<ChatLogHistory>;
  clear(actor: TwitchUserId): LedgerResult<void>;
  /** Deletes one channel's saved messages for the actor; the generation stays, so other channels keep capturing. */
  clearChannel(actor: TwitchUserId, channel: TwitchUserId): LedgerResult<void>;
  prune(at: string): LedgerResult<void>;
};
