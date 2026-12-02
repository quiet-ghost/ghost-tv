import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { twitchEventTimeSchema, twitchEventOrderSchema } from "../events/twitch-channel-event";

/** A private channel pool bounds entrants/fences independently of the smaller game-call pool. */
export const giveawayLimits = {
  entrants: 5000,
  bots: 50,
  messages: 20,
  queue: 500,
  page: 50,
} as const;
export const giveawayBotLoginSchema = z
  .string()
  .trim()
  .toLowerCase()
  .regex(/^[a-z0-9_]{1,25}$/);
const giveawayKeywordSchema = z
  .string()
  .trim()
  .min(1)
  .max(100)
  .refine((value) => !/[\p{C}\r\n]/u.test(value), "Use a single-line keyword.");
export const giveawayBotSchema = z.object({
  userId: twitchUserIdSchema,
  login: giveawayBotLoginSchema,
});
export type GiveawayBot = z.infer<typeof giveawayBotSchema>;
export const giveawayCoverageSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("complete") }),
  z.object({
    kind: z.literal("gap"),
    at: twitchEventTimeSchema,
    reason: z.enum(["connection", "restart", "capacity", "overload", "storage"]),
  }),
]);
export type GiveawayGap = Extract<z.infer<typeof giveawayCoverageSchema>, { kind: "gap" }>;
/** Current API/domain pools require this state; older persisted pools are upgraded by storage. */
export const giveawayModerationStateSchema = z.enum(["tracking", "capacity_exceeded"]);
export const giveawayPoolSchema = z.object({
  channelId: twitchUserIdSchema,
  revision: z.number().int().nonnegative(),
  moderation: giveawayModerationStateSchema,
  collection: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("stopped") }),
    z.object({
      kind: z.literal("active"),
      poolId: z.uuid(),
      keyword: giveawayKeywordSchema,
      openedAt: twitchEventTimeSchema,
      acceptAfter: twitchEventTimeSchema,
    }),
  ]),
  bots: z.array(giveawayBotSchema).max(giveawayLimits.bots),
  focus: z.object({ drawId: z.uuid(), userId: twitchUserIdSchema }).nullable(),
  coverage: giveawayCoverageSchema,
});
export type GiveawayPool = z.infer<typeof giveawayPoolSchema>;
export const giveawayExpectedSchema = z.object({
  revision: z.number().int().nonnegative(),
  poolId: z.uuid().nullable(),
});
export const giveawayCommandSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("start"),
    keyword: giveawayKeywordSchema,
    botLogins: z
      .array(giveawayBotLoginSchema)
      .max(giveawayLimits.bots)
      .transform((values) => [...new Set(values)]),
  }),
  z.strictObject({ kind: z.literal("reset") }),
  z.strictObject({ kind: z.literal("draw") }),
  z.strictObject({ kind: z.literal("reroll") }),
  z.strictObject({ kind: z.literal("reconnect") }),
]);
export type GiveawayCommand = z.infer<typeof giveawayCommandSchema>;
/** Every operator command carries a durable retry ID; entrants do not increment the control revision. */
export const giveawayInputSchema = z.strictObject({
  operationId: z.uuid(),
  expected: giveawayExpectedSchema,
  command: giveawayCommandSchema,
});
export type GiveawayInput = z.infer<typeof giveawayInputSchema>;
const candidateSchema = z.object({
  userId: twitchUserIdSchema,
  name: z.string().min(1).max(100),
  enteredAt: twitchEventTimeSchema,
});
export type GiveawayCandidate = z.infer<typeof candidateSchema>;
export const giveawayMessageSchema = z.object({
  id: z.string().min(1).max(128),
  at: twitchEventTimeSchema,
  text: z.string().max(4096),
});
export const giveawayDrawSummarySchema = z.object({
  id: z.uuid(),
  poolId: z.uuid(),
  channelId: twitchUserIdSchema,
  actorId: twitchUserIdSchema,
  keyword: giveawayKeywordSchema,
  drawnAt: twitchEventTimeSchema,
  winner: candidateSchema,
  candidateCount: z.number().int().min(1).max(giveawayLimits.entrants),
  coverage: giveawayCoverageSchema,
  outcome: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("pending") }),
    z.object({
      kind: z.literal("claimed"),
      at: twitchEventTimeSchema,
      messageId: z.string().min(1).max(128),
    }),
    z.object({ kind: z.literal("rerolled"), at: twitchEventTimeSchema, replacementId: z.uuid() }),
    z.object({ kind: z.literal("reset"), at: twitchEventTimeSchema }),
    z.object({ kind: z.literal("disqualified"), at: twitchEventTimeSchema }),
  ]),
});
export type GiveawayDrawSummary = z.infer<typeof giveawayDrawSummarySchema>;
export const giveawayDrawSchema = giveawayDrawSummarySchema
  .extend({
    candidates: z.array(candidateSchema).min(1).max(giveawayLimits.entrants),
    messages: z.array(giveawayMessageSchema).max(giveawayLimits.messages),
    lastMessage: twitchEventOrderSchema.nullable(),
  })
  .refine(
    (draw) =>
      draw.candidates.length === draw.candidateCount &&
      new Set(draw.candidates.map((entry) => entry.userId)).size === draw.candidateCount &&
      draw.candidates.some((entry) => entry.userId === draw.winner.userId),
  );
export type GiveawayDraw = z.infer<typeof giveawayDrawSchema>;
export const giveawayWinnerSchema = giveawayDrawSummarySchema.extend({
  messages: z.array(giveawayMessageSchema).max(giveawayLimits.messages),
});
const announcementSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.enum(["none", "pending", "sending"]) }),
  z.object({ kind: z.literal("sent"), messageId: z.string() }),
  z.object({ kind: z.enum(["failed", "unknown"]), message: z.string().max(2048) }),
]);
export type GiveawayAnnouncement = z.infer<typeof announcementSchema>;
export const giveawayReceiptSchema = z.object({
  operationId: z.uuid(),
  actorId: twitchUserIdSchema,
  at: twitchEventTimeSchema,
  effect: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("started"), poolId: z.uuid() }),
    z.object({ kind: z.literal("reset") }),
    z.object({ kind: z.literal("drawn"), poolId: z.uuid(), drawId: z.uuid() }),
    z.object({ kind: z.literal("reconnected"), poolId: z.uuid() }),
  ]),
  announcement: announcementSchema,
});
export type GiveawayReceipt = z.infer<typeof giveawayReceiptSchema>;
export const giveawayEntrySchema = candidateSchema.extend({
  status: z.enum(["eligible", "winner", "banned", "reentry_required", "bot", "unverified"]),
});
export const giveawayDataSchema = z.object({
  pool: giveawayPoolSchema,
  entries: z.array(giveawayEntrySchema).max(giveawayLimits.page),
  page: z.number().int().positive(),
  entryTotal: z.number().int().nonnegative(),
  eligibleCount: z.number().int().nonnegative(),
  latest: giveawayWinnerSchema.nullable(),
  history: z.array(giveawayDrawSummarySchema).max(20),
  historyPage: z.number().int().positive(),
  drawTotal: z.number().int().nonnegative(),
  announcements: z.array(giveawayReceiptSchema).max(10),
});
export type GiveawayData = z.infer<typeof giveawayDataSchema>;
export const giveawayCollectorSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.enum(["idle", "connecting", "live"]) }),
  z.object({ kind: z.literal("unavailable"), message: z.string() }),
]);
export type GiveawayCollectorStatus = z.infer<typeof giveawayCollectorSchema>;
export const giveawaySnapshotSchema = giveawayDataSchema.extend({
  collector: giveawayCollectorSchema,
  observedAt: twitchEventTimeSchema,
});
export type GiveawaySnapshot = z.infer<typeof giveawaySnapshotSchema>;
/** Channel discovery uses real Twitch roles instead of the game-call administrator override. */
export const giveawayChannelsSchema = z.object({
  channels: z
    .array(
      z.object({
        channelId: twitchUserIdSchema,
        login: z.string().min(1).max(25),
        access: z.discriminatedUnion("kind", [
          z.object({ kind: z.literal("allowed"), role: z.enum(["broadcaster", "moderator"]) }),
          z.object({ kind: z.literal("unavailable"), message: z.string() }),
        ]),
      }),
    )
    .max(1),
});
export type GiveawayChannels = z.infer<typeof giveawayChannelsSchema>;

/** Exact whole-message matching intentionally does not use the game-call punctuation normalizer. */
export const Giveaway = {
  matches(keyword: string, message: string): boolean {
    return keyword.toLowerCase() === message.trim().toLowerCase();
  },
  expected(pool: GiveawayPool): z.infer<typeof giveawayExpectedSchema> {
    return {
      revision: pool.revision,
      poolId: pool.collection.kind === "active" ? pool.collection.poolId : null,
    };
  },
} as const;
