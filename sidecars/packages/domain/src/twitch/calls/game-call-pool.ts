import { z } from "zod";
import { twitchUserIdSchema } from "../auth/twitch-identity";
import { rainbetSlotSlugSchema } from "../../catalog/game-catalog";
import {
  twitchEventTimeSchema as gameCallTimeSchema,
  twitchEventOrderSchema as orderSchema,
} from "../events/twitch-channel-event";
import type { TwitchChannelMessage } from "../events/twitch-channel-event";
/** Exact catalogue matches enrich calls; unindexed names use stable normalized custom identities. */
export const gameCallGameSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("catalog"),
    key: z.string().min(1).max(750),
    slug: rainbetSlotSlugSchema,
    title: z.string().min(1).max(250),
    provider: z.string().min(1).max(150),
  }),
  z.object({
    kind: z.literal("custom"),
    key: z.string().min(1).max(750),
    title: z.string().min(1).max(120),
  }),
]);
export type GameCallGame = z.infer<typeof gameCallGameSchema>;
const pendingSchema = z.object({
  id: z.string().min(1).max(128),
  submitted: z.string().min(1).max(120),
  candidates: z.array(gameCallGameSchema).max(5),
});
const originSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("chat") }),
  z.object({ kind: z.literal("operator"), actorId: twitchUserIdSchema }),
]);
const callerSchema = z.object({
  id: twitchUserIdSchema,
  name: z.string().max(100),
  origin: originSchema.default({ kind: "chat" }),
});
const acceptedSchema = z.object({
  game: gameCallGameSchema,
  submitted: z.string().max(120),
  messageId: z.string().min(1).max(128),
  origin: originSchema.default({ kind: "chat" }),
});
const deferredSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("accepted"), value: acceptedSchema }),
  z.object({ kind: z.literal("pending"), value: pendingSchema }),
]);
export const gameCallViewerSchema = z.object({
  id: twitchUserIdSchema,
  name: z.string().min(1).max(100),
  latest: orderSchema.nullable(),
  moderation: z.object({ kind: z.enum(["allowed", "banned"]), order: orderSchema }).nullable(),
  accepted: acceptedSchema.nullable(),
  pending: pendingSchema.nullable(),
  // A newer message stays ineligible until a delayed unban proves it was sent after that unban.
  deferred: deferredSchema.nullable().default(null),
});
export const gameCallCollectionSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("paused") }),
  z.object({ kind: z.literal("listening"), openedAt: gameCallTimeSchema }),
]);
const gapReasonSchema = z.enum([
  "restart",
  "connection",
  "overload",
  "capacity",
  "storage",
  "catalog",
]);
export type GameCallGapReason = z.infer<typeof gapReasonSchema>;
const healthSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("complete") }),
  z.object({
    kind: z.literal("incomplete"),
    reason: gapReasonSchema,
    since: gameCallTimeSchema,
    gaps: z.number().int().positive(),
  }),
]);
export const gameCallAliasSchema = z.object({
  name: z.string().min(1).max(120),
  game: gameCallGameSchema,
});
/** A round has at most 500 viewer records, including ordering tombstones; only Clear removes those fences. */
export const gameCallPoolSchema = z.object({
  channelId: twitchUserIdSchema,
  roundId: z.uuid(),
  roundStartedAt: gameCallTimeSchema,
  revision: z.number().int().nonnegative(),
  generation: z.number().int().nonnegative(),
  collection: gameCallCollectionSchema,
  health: healthSchema,
  viewers: z.array(gameCallViewerSchema).max(500),
  aliases: z.array(gameCallAliasSchema).max(200),
  excluded: z.array(gameCallGameSchema).max(500),
});
export type GameCallPool = z.infer<typeof gameCallPoolSchema>;
export type GameCallViewer = z.infer<typeof gameCallViewerSchema>;
export const gameCallExpectedSchema = z.object({
  roundId: z.uuid(),
  revision: z.number().int().nonnegative(),
});
export type GameCallExpected = z.infer<typeof gameCallExpectedSchema>;
/** Each candidate receives one slot in the draw regardless of supporter count. */
export const gameCallCandidateSchema = z.object({
  game: gameCallGameSchema,
  supporters: z.number().int().positive(),
  callers: z.array(callerSchema).min(1).max(500),
});
const receiptSchema = z.object({
  operationId: z.uuid(),
  channelId: twitchUserIdSchema,
  roundId: z.uuid(),
  actorId: twitchUserIdSchema,
  expectedRevision: z.number().int().nonnegative(),
  revision: z.number().int().positive(),
  drawnAt: gameCallTimeSchema,
  coverage: healthSchema,
  candidates: z.array(gameCallCandidateSchema).min(1).max(500),
  winner: gameCallCandidateSchema,
});
export const gameCallReceiptSchema = receiptSchema.refine(
  (receipt) =>
    receipt.candidates.some((entry) => entry.game.key === receipt.winner.game.key) &&
    new Set(receipt.candidates.map((entry) => entry.game.key)).size === receipt.candidates.length,
  "A draw must contain unique games and a winner from its candidates.",
);
export type GameCallReceipt = z.infer<typeof gameCallReceiptSchema>;
export const gameCallReceiptSummarySchema = receiptSchema
  .omit({ candidates: true })
  .extend({ candidateCount: z.number().int().positive() });
export type GameCallReceiptSummary = z.infer<typeof gameCallReceiptSummarySchema>;

export type GameCallMatch =
  | { readonly kind: "matched"; readonly game: GameCallGame }
  | { readonly kind: "unmatched"; readonly candidates: readonly GameCallGame[] };
export type GameCallSubmission = {
  readonly message: TwitchChannelMessage;
  readonly submitted: string;
  readonly roundId: string;
  readonly generation: number;
  readonly match: GameCallMatch;
};
export type GameCallDisposition =
  | { readonly kind: "accepted" | "pending" }
  | { readonly kind: "ignored"; readonly reason: "inactive" | "stale" | "banned" | "capacity" };
/** A cached catalogue index lets transactions reconcile old slugs without network I/O. */
export type GameCallCatalog = {
  readonly bySlug: ReadonlyMap<string, GameCallGame>;
  readonly byName: ReadonlyMap<string, readonly GameCallGame[]>;
  readonly games: readonly GameCallGame[];
};
const targetSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("catalog"), slug: rainbetSlotSlugSchema }),
  z.strictObject({ kind: z.literal("custom"), title: z.string().trim().min(1).max(120) }),
]);
export const gameCallCommandSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("manual"),
    messageId: z.string().min(1).max(128),
    target: targetSchema,
  }),
  z.strictObject({ kind: z.literal("start") }),
  z.strictObject({ kind: z.literal("stop") }),
  z.strictObject({ kind: z.literal("clear") }),
  z.strictObject({
    kind: z.literal("review"),
    viewerId: twitchUserIdSchema,
    proposalId: z.string().min(1).max(128),
    target: targetSchema,
    saveAlias: z.boolean(),
  }),
  z.strictObject({
    kind: z.literal("reject"),
    viewerId: twitchUserIdSchema,
    proposalId: z.string().min(1).max(128),
  }),
  z.strictObject({ kind: z.literal("remove"), viewerId: twitchUserIdSchema }),
  z.strictObject({ kind: z.literal("restore"), gameKey: z.string().min(1).max(750) }),
  z.strictObject({
    kind: z.literal("alias"),
    name: z.string().trim().min(1).max(120),
    target: targetSchema,
  }),
  z.strictObject({ kind: z.literal("unalias"), name: z.string().trim().min(1).max(120) }),
]);
export type GameCallCommand = z.infer<typeof gameCallCommandSchema>;
/** API targets resolve to authoritative game metadata before entering a storage transaction. */
export type GameCallAction =
  | Exclude<GameCallCommand, { kind: "review" | "alias" | "manual" }>
  | {
      readonly kind: "manual";
      readonly viewerId: z.infer<typeof twitchUserIdSchema>;
      readonly name: string;
      readonly messageId: string;
      readonly submitted: string;
      readonly actorId: z.infer<typeof twitchUserIdSchema>;
      readonly game: GameCallGame;
    }
  | {
      readonly kind: "review";
      readonly viewerId: z.infer<typeof twitchUserIdSchema>;
      readonly proposalId: string;
      readonly game: GameCallGame;
      readonly saveAlias: boolean;
    }
  | { readonly kind: "alias"; readonly name: string; readonly game: GameCallGame };
export const gameCallMutationSchema = z.strictObject({
  expected: gameCallExpectedSchema,
  command: gameCallCommandSchema,
});
export const gameCallDrawInputSchema = z.strictObject({
  expected: gameCallExpectedSchema,
  operationId: z.uuid(),
});
export const gameCallSnapshotSchema = z.object({
  channelId: twitchUserIdSchema,
  roundId: z.uuid(),
  revision: z.number().int().nonnegative(),
  collection: gameCallCollectionSchema,
  health: healthSchema,
  collector: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("idle") }),
    z.object({ kind: z.literal("connecting") }),
    z.object({ kind: z.literal("live") }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]),
  viewerCount: z.number().int().nonnegative(),
  eligibleCount: z.number().int().nonnegative(),
  catalogSize: z.number().int().nonnegative(),
  calls: z
    .array(
      z.object({
        viewerId: twitchUserIdSchema,
        name: z.string().max(100),
        game: gameCallGameSchema,
        excluded: z.boolean(),
      }),
    )
    .max(50),
  callPage: z.number().int().positive(),
  callTotal: z.number().int().nonnegative(),
  games: z
    .array(
      z.object({
        game: gameCallGameSchema,
        supporters: z.number().int().nonnegative(),
        callers: z.array(callerSchema).max(500),
        excluded: z.boolean(),
      }),
    )
    .max(50),
  gamePage: z.number().int().positive(),
  gameTotal: z.number().int().nonnegative(),
  pending: z
    .array(z.object({ viewerId: twitchUserIdSchema, name: z.string(), proposal: pendingSchema }))
    .max(50),
  pendingPage: z.number().int().positive(),
  pendingTotal: z.number().int().nonnegative(),
  aliases: z.array(gameCallAliasSchema).max(200),
  draws: z.array(gameCallReceiptSummarySchema).max(10),
});
export type GameCallSnapshot = z.infer<typeof gameCallSnapshotSchema>;
export type GameCallCollectorStatus = GameCallSnapshot["collector"];
/** Small public pool invalidations share the chat stream; snapshots remain paginated HTTP reads. */
export const gameCallVersionSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("unavailable"), channelId: twitchUserIdSchema }),
  z.object({ kind: z.literal("absent"), channelId: twitchUserIdSchema }),
  z.object({
    kind: z.literal("ready"),
    channelId: twitchUserIdSchema,
    roundId: z.uuid(),
    revision: z.number().int().nonnegative(),
    collector: z.enum(["idle", "connecting", "live", "unavailable"]),
  }),
]);
export type GameCallVersion = z.infer<typeof gameCallVersionSchema>;
