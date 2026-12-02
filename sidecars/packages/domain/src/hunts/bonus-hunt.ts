import { z } from "zod";
import { BetMoney, currencySchema, LedgerDecimal, moneyUnitsSchema } from "../bet-money";
import { exportDateSchema } from "../ledger/bet-record";
import { FxQuote } from "../fx/fx-report";
import { ledgerProfileIdSchema } from "../ledger-profile";
import type { LedgerProfileId } from "../ledger-profile";
import { ledgerFailureSchema } from "../ledger-result";

const multiplierText = z
  .string()
  .trim()
  .max(32)
  .regex(/^\d+(?:\.\d+)?$/)
  .refine(
    (value) => new LedgerDecimal(value).lte(Number.MAX_SAFE_INTEGER),
    "Multiplier is too large.",
  );
const amountInput = z
  .string()
  .trim()
  .transform((value, context) => {
    const parsed = BetMoney.parse(value);
    if (parsed.ok) return parsed.value;
    context.addIssue({ code: "custom", message: parsed.error.message });
    return z.NEVER;
  });

/** Bonus badges describe the collected variant; they never change the charged stake. */
export const bonusBadgeSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("none") }),
  z.object({ kind: z.literal("super") }),
  z.object({ kind: z.literal("five-scatter") }),
  z.object({ kind: z.literal("custom"), label: z.string().trim().min(1).max(40) }),
]);
/** Only verified Rainbet artwork hosts can cross into private or public hunt renderers. */
export const bonusGameImageUrlSchema = z
  .string()
  .max(2000)
  .regex(/^https:\/\/(?:assets\.rbgcdn\.com|usercontent\.cc)\//)
  .nullable();
/** A selected game's snapshot preserves names even when the catalog changes. */
export const bonusGameSchema = z.object({
  key: z.string().min(1).max(700),
  source: z.enum(["catalog", "imported", "manual"]),
  title: z.string().trim().min(1).max(250),
  provider: z.string().trim().min(1).max(150),
  imageUrl: bonusGameImageUrlSchema,
});
/** Forecast evidence is owner-specific and saved with the hunt, including real zero results. */
export const bonusForecastSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("history"),
    expectedX: multiplierText,
    samples: z.number().int().positive(),
    asOf: z.iso.datetime(),
  }),
  z.object({ kind: z.literal("fallback"), expectedX: multiplierText }),
  z.object({ kind: z.literal("unavailable") }),
]);
/** Explicit results keep unopened bonuses separate from a recorded zero payout. */
export const bonusEntrySchema = z.object({
  id: z.uuid(),
  game: bonusGameSchema,
  currency: currencySchema,
  stakeUnits: moneyUnitsSchema.refine((amount) => amount > 0, "Bet size must be positive."),
  badge: bonusBadgeSchema,
  note: z.string().max(1000),
  collectedAt: z.iso.datetime(),
  result: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("unopened") }),
    z.object({
      kind: z.literal("opened"),
      payoutUnits: moneyUnitsSchema,
      recordedAt: z.iso.datetime(),
    }),
  ]),
  forecast: bonusForecastSchema,
});
/** Canonical hunt payload; array order is the persisted opening queue. */
export const bonusHuntSchema = z
  .object({
    id: z.uuid(),
    profileId: ledgerProfileIdSchema,
    title: z.string().trim().min(1).max(120),
    currency: currencySchema,
    startTargetUnits: moneyUnitsSchema,
    fallbackExpectedX: multiplierText.nullable(),
    createdAt: z.iso.datetime(),
    updatedAt: z.iso.datetime(),
    revision: z.number().int().nonnegative(),
    lastResultEntryId: z.uuid().nullable().default(null),
    phase: z.discriminatedUnion("kind", [
      z.object({ kind: z.literal("collecting"), resumeEntryId: z.uuid().nullable().default(null) }),
      z.object({ kind: z.literal("opening"), currentEntryId: z.uuid() }),
      z.object({ kind: z.literal("completed"), closedAt: z.iso.datetime() }),
      z.object({ kind: z.literal("archived"), closedAt: z.iso.datetime() }),
    ]),
    entries: z.array(bonusEntrySchema).max(500),
    fx: z.object({ asOf: exportDateSchema, quotes: z.array(FxQuote.schema).max(18) }),
  })
  .superRefine((hunt, context) => {
    const phase = hunt.phase;
    if (new Set(hunt.entries.map((entry) => entry.id)).size !== hunt.entries.length)
      context.addIssue({ code: "custom", message: "Bonus entry IDs must be unique." });
    if (
      hunt.lastResultEntryId !== null &&
      !hunt.entries.some(
        (entry) => entry.id === hunt.lastResultEntryId && entry.result.kind === "opened",
      )
    )
      context.addIssue({
        code: "custom",
        message: "Previous result must identify an opened bonus in this hunt.",
      });
    if (
      phase.kind === "opening" &&
      !hunt.entries.some((entry) => entry.id === phase.currentEntryId)
    )
      context.addIssue({
        code: "custom",
        message: "Opening position must identify a bonus in this hunt.",
      });
    if (
      phase.kind === "collecting" &&
      phase.resumeEntryId !== null &&
      !hunt.entries.some(
        (entry) => entry.id === phase.resumeEntryId && entry.result.kind === "unopened",
      )
    )
      context.addIssue({
        code: "custom",
        message: "Resuming the hunt must identify an unopened bonus in this collection.",
      });
    if (
      hunt.phase.kind === "completed" &&
      (!hunt.entries.length || hunt.entries.some((entry) => entry.result.kind === "unopened"))
    )
      context.addIssue({
        code: "custom",
        message: "Complete every bonus before finishing the hunt.",
      });
  });
/** Shared parsed hunt types contain exact native money, never formatted display amounts. */
export type BonusHunt = z.infer<typeof bonusHuntSchema>;
/** One collected bonus, including its original currency and saved forecast evidence. */
export type BonusEntry = z.infer<typeof bonusEntrySchema>;
/** Catalog, imported, or manually named game selected for a bonus. */
export type BonusGame = z.infer<typeof bonusGameSchema>;
/** One optional bonus variant, used for historical forecast matching. */
export type BonusBadge = z.infer<typeof bonusBadgeSchema>;
/** A forecast baseline cannot be inferred from ordinary imported bet multipliers. */
export type BonusForecast = z.infer<typeof bonusForecastSchema>;

/** Creation accepts decimal text and an explicit hunt calendar date. */
export const createBonusHuntSchema = z.object({
  title: z.string().trim().min(1).max(120),
  currency: currencySchema,
  startTarget: amountInput,
  date: exportDateSchema,
  fallbackExpectedX: multiplierText.nullable(),
});
/** Parsed creation input; target has already been converted to exact units. */
export type CreateBonusHunt = z.infer<typeof createBonusHuntSchema>;
/** New bonus input validates precision before domain transitions run. */
export const bonusEntryInputSchema = z.object({
  game: bonusGameSchema,
  currency: currencySchema,
  stake: amountInput.refine((value) => value > 0, "Bet size must be positive."),
  badge: bonusBadgeSchema,
  note: z.string().max(1000),
});
/** Owner commands are revision-guarded by the storage boundary. */
export const bonusHuntCommandSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("add"), entry: bonusEntryInputSchema }),
  z.object({ kind: z.literal("edit"), entryId: z.uuid(), entry: bonusEntryInputSchema }),
  z.object({ kind: z.literal("remove"), entryId: z.uuid() }),
  z.object({ kind: z.literal("order"), entryIds: z.array(z.uuid()).max(500) }),
  z.object({ kind: z.literal("start") }),
  z.object({ kind: z.literal("collect") }),
  z.object({ kind: z.literal("select"), entryId: z.uuid() }),
  z.object({ kind: z.literal("payout"), entryId: z.uuid(), payout: amountInput }),
  z.object({
    kind: z.literal("settings"),
    title: z.string().trim().min(1).max(120),
    startTarget: amountInput,
    fallbackExpectedX: multiplierText.nullable(),
  }),
  z.object({ kind: z.literal("finish") }),
  z.object({ kind: z.literal("archive") }),
  z.object({ kind: z.literal("reopen") }),
  z.object({ kind: z.literal("rates") }),
]);
/** Typed lifecycle command after boundary parsing. */
export type BonusHuntCommand = z.infer<typeof bonusHuntCommandSchema>;
/** Browser command payloads use native decimal text, parsed into units at the API boundary. */
export type BonusHuntCommandInput = z.input<typeof bonusHuntCommandSchema>;
/** Page responses include explicit edit capability rather than borrowing import permissions. */
export const bonusHuntPageSchema = z.object({
  items: z.array(bonusHuntSchema),
  active: bonusHuntSchema.nullable(),
  total: z.number().int().nonnegative(),
  page: z.number().int().positive(),
  canEdit: z.boolean(),
});
/** A collected bonus can be saved even if optional automatic FX loading fails visibly. */
export const bonusHuntMutationSchema = z.object({
  hunt: bonusHuntSchema,
  warning: ledgerFailureSchema.nullable(),
});

/** Hunt constructors preserve profile identity and keep time/IDs injected. */
export const BonusHunt = {
  create(input: CreateBonusHunt, profileId: LedgerProfileId, id: string, now: string): BonusHunt {
    return bonusHuntSchema.parse({
      id,
      profileId,
      title: input.title,
      currency: input.currency,
      startTargetUnits: input.startTarget,
      fallbackExpectedX: input.fallbackExpectedX,
      createdAt: now,
      updatedAt: now,
      revision: 0,
      phase: { kind: "collecting" },
      entries: [],
      fx: { asOf: input.date, quotes: [] },
    });
  },
  active(hunt: BonusHunt): boolean {
    return hunt.phase.kind === "collecting" || hunt.phase.kind === "opening";
  },
  badgeKey(badge: BonusBadge): string {
    return badge.kind === "custom" ? `custom:${badge.label}` : badge.kind;
  },
  badgeLabel(badge: BonusBadge): string {
    return badge.kind === "super"
      ? "Super"
      : badge.kind === "five-scatter"
        ? "5 scatter"
        : badge.kind === "custom"
          ? badge.label
          : "Regular";
  },
  gameKey(provider: string, title: string): string {
    return JSON.stringify([provider, title]);
  },
} as const;
