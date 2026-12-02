import { z } from "zod";
import { currencySchema } from "../bet-money";
import { exportDateSchema } from "./bet-record";

const filterFields = {
  currency: currencySchema.default("USD"),
  sourceCurrency: z.enum(["all", ...currencySchema.options]).default("all"),
  from: z.union([z.literal(""), exportDateSchema]).default(""),
  to: z.union([z.literal(""), exportDateSchema]).default(""),
  provider: z.string().max(200).default(""),
  game: z.string().max(300).default(""),
  query: z.string().trim().max(100).default(""),
};
const reportFilterSchema = z
  .object(filterFields)
  .refine(
    (filter) => !filter.from || !filter.to || filter.from <= filter.to,
    "Start date must be on or before end date.",
  );

/** Source currency filters rows; display currency changes valuation without hiding bets. */
export type ReportFilter = Readonly<z.infer<typeof reportFilterSchema>>;

/** HTTP and browser filter state share one parser. */
export const ReportFilter = {
  schema: reportFilterSchema,
  sourceKey(filter: ReportFilter): string {
    return JSON.stringify([
      filter.sourceCurrency,
      filter.from,
      filter.to,
      filter.provider,
      filter.game,
      filter.query.trim().toLowerCase(),
    ]);
  },
} as const;

const historyFilterSchema = z
  .object({
    ...filterFields,
    page: z.coerce.number().int().min(1).max(100_000).default(1),
    status: z.enum(["all", "complete", "pending", "rollback"]).default("all"),
    sort: z
      .enum(["date", "game", "currency", "stake", "payout", "multiplier", "pnl", "status"])
      .default("date"),
    direction: z.enum(["asc", "desc"]).default("desc"),
  })
  .refine(
    (filter) => !filter.from || !filter.to || filter.from <= filter.to,
    "Start date must be on or before end date.",
  );

/** History pagination is bounded and source amounts always remain native. */
export type HistoryFilter = Readonly<z.infer<typeof historyFilterSchema>>;

/** History filters include pending and rolled-back records when status is all. */
export const HistoryFilter = { schema: historyFilterSchema, pageSize: 50 } as const;

const gameTimelineFilterSchema = z
  .object({
    ...filterFields,
    game: z.string().trim().min(1).max(300),
    provider: z.string().trim().min(1).max(200),
    fromBet: z.coerce.number().int().min(1).max(100_000).default(1),
    toBet: z.coerce.number().int().min(1).max(100_000).optional(),
  })
  .refine(
    (filter) => !filter.from || !filter.to || filter.from <= filter.to,
    "Start date must be on or before end date.",
  )
  .refine(
    (filter) => filter.toBet === undefined || filter.toBet >= filter.fromBet,
    "The last bet must be on or after the first bet.",
  );

/** Sequence ranges zoom the chart without resetting running totals from the selected date period. */
export type GameTimelineFilter = Readonly<z.infer<typeof gameTimelineFilterSchema>>;

/** Detailed timelines require one exact game/provider and bound the server's record workload. */
export const GameTimelineFilter = { schema: gameTimelineFilterSchema, maxBets: 100_000 } as const;
