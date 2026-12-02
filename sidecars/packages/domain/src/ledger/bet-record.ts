import { z } from "zod";
import { currencySchema, moneyUnitsSchema } from "../bet-money";

function isExportTimestamp(value: string): boolean {
  const date = new Date(`${value.replace(" ", "T")}Z`);
  return (
    !Number.isNaN(date.getTime()) && date.toISOString().slice(0, 19).replace("T", " ") === value
  );
}

/** Calendar validation uses UTC only as a parser; values remain timezone-unspecified wall time. */
export const exportTimestampSchema = z
  .string()
  .regex(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/)
  .refine(isExportTimestamp, "Invalid calendar date or time in the export.");

/** Report dates share the export's wall-clock date boundaries. */
export const exportDateSchema = z
  .string()
  .regex(/^\d{4}-\d{2}-\d{2}$/)
  .refine((value) => isExportTimestamp(`${value} 00:00:00`), "Invalid report date.");

/** Status is preserved verbatim; only complete records enter financial metrics. */
export const betStatusSchema = z.enum(["complete", "pending", "rollback"]);

/** Source IDs are opaque; the export contains both UUID and numeric-shaped identifiers. */
export const betRecordSchema = z
  .object({
    id: z.string().min(1).max(200),
    game: z.string().trim().min(1).max(300),
    provider: z.string().trim().min(1).max(200),
    amountUnits: moneyUnitsSchema.refine(
      (value) => value > 0,
      "Zero-stake records need a funding classification before inclusion in this importer.",
    ),
    payoutUnits: moneyUnitsSchema,
    multiplier: z.string().regex(/^\d+(?:\.\d+)?$/),
    currency: currencySchema,
    status: betStatusSchema,
    createdAt: exportTimestampSchema,
    updatedAt: exportTimestampSchema,
  })
  .refine((bet) => bet.updatedAt >= bet.createdAt, "Updated At precedes Created At.");

/** A validated source record, with amounts expressed as exact fixed-point units. */
export type BetRecord = Readonly<z.infer<typeof betRecordSchema>>;

/** Canonical comparison excludes importer metadata and owner assignment. */
export const BetRecord = {
  equals(left: BetRecord, right: BetRecord): boolean {
    return (
      left.id === right.id &&
      left.game === right.game &&
      left.provider === right.provider &&
      left.amountUnits === right.amountUnits &&
      left.payoutUnits === right.payoutUnits &&
      left.multiplier === right.multiplier &&
      left.currency === right.currency &&
      left.status === right.status &&
      left.createdAt === right.createdAt &&
      left.updatedAt === right.updatedAt
    );
  },
} as const;
