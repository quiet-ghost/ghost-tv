import Papa from "papaparse";
import { z } from "zod";
import { currencySchema, LedgerDecimal } from "../bet-money";
import { exportDateSchema, exportTimestampSchema } from "../ledger/bet-record";
import { LedgerResult } from "../ledger-result";
import type { ImportMetadata } from "../ledger/bet-import";

/** RB amounts remain decimal text; external crypto precision never passes through JS numbers. */
export const walletAmountSchema = z
  .string()
  .regex(/^\d{1,16}(?:\.\d{1,8})?$/)
  .transform((value) => new LedgerDecimal(value).toFixed());
export const walletKindSchema = z.enum(["deposit", "reward", "withdrawal"]);
export type WalletKind = z.infer<typeof walletKindSchema>;
export const walletRecordSchema = z.object({
  id: z.string().min(1).max(200),
  kind: walletKindSchema,
  type: z.string().min(1).max(100),
  status: z.string().min(1).max(60),
  amount: walletAmountSchema,
  currency: currencySchema,
  updatedAt: exportTimestampSchema,
  transfer: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("none") }),
    z.object({
      kind: z.literal("transfer"),
      method: z.string().min(1).max(100),
      external: z.union([
        z.null(),
        z.object({ amount: walletAmountSchema, currency: z.string().min(1).max(30) }),
      ]),
    }),
  ]),
});
export type WalletRecord = z.infer<typeof walletRecordSchema>;
export const walletSummarySchema = z.object({
  added: z.number().int(),
  updated: z.number().int(),
  unchanged: z.number().int(),
  stale: z.number().int(),
  rows: z.number().int(),
});
export type WalletSummary = z.infer<typeof walletSummarySchema>;
// An omitted currency is unknown, not zero; existing USD/ARS/JPY snapshots remain valid.
const balancesSchema = z.partialRecord(currencySchema, walletAmountSchema);
export const walletSettingsSchema = z.object({
  withdrawals: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("unknown") }),
    z.object({ kind: z.literal("none-through"), date: exportDateSchema }),
    z.object({ kind: z.literal("imported") }),
  ]),
  rewardsAreCash: z.boolean(),
  balances: z.union([
    z.null(),
    z
      .object({
        from: exportDateSchema,
        to: exportDateSchema,
        opening: balancesSchema,
        closing: balancesSchema,
        completeCoverage: z.boolean(),
      })
      .refine((value) => value.from <= value.to, "Opening date must precede closing date.")
      .refine(
        (value) => currencySchema.options.some((currency) => value.opening[currency] !== undefined),
        "Enter opening and closing balances for at least one currency.",
      )
      .refine(
        (value) =>
          currencySchema.options.every(
            (currency) =>
              (value.opening[currency] !== undefined) === (value.closing[currency] !== undefined),
          ),
        "Enter both opening and closing balances for each included currency; leave both blank if unknown.",
      ),
  ]),
});
export type WalletSettings = z.infer<typeof walletSettingsSchema>;
export const walletWorkspaceSchema = z.object({
  records: z.array(walletRecordSchema),
  settings: walletSettingsSchema,
  imports: z.array(
    z.object({
      hash: z.string(),
      filename: z.string(),
      importedAt: z.string(),
      kind: walletKindSchema,
      summary: walletSummarySchema,
    }),
  ),
});
export type WalletWorkspace = z.infer<typeof walletWorkspaceSchema>;
/** Import audit reads exclude transactions, balance settings, and financial calculations. */
export const walletImportHistorySchema = walletWorkspaceSchema.pick({ imports: true }).extend({
  counts: z.object({
    deposit: z.number().int().nonnegative(),
    withdrawal: z.number().int().nonnegative(),
    reward: z.number().int().nonnegative(),
  }),
});
/** Owner scope is mandatory for every wallet read and write. */
export interface WalletStore {
  workspace(owner: string): Promise<LedgerResult<WalletWorkspace>>;
  imports(owner: string): Promise<LedgerResult<z.infer<typeof walletImportHistorySchema>>>;
  merge(
    owner: string,
    records: readonly WalletRecord[],
    metadata: ImportMetadata | null,
  ): Promise<LedgerResult<WalletSummary>>;
  settings(owner: string, settings: WalletSettings): Promise<LedgerResult<WalletSettings>>;
}
const rewardTypes = new Set([
  "calendar_reward",
  "rank_up_reward",
  "daily_reward",
  "rakeback",
  "weekly_reward",
  "monthly_reward",
]);
const common = ["ID", "Status", "Type", "Amount", "Currency", "Updated At"];
/** Accepts only inspected layouts; unknown reward categories remain visible but unresolved. */
export const WalletLedger = {
  defaults(): WalletSettings {
    return { withdrawals: { kind: "unknown" }, rewardsAreCash: false, balances: null };
  },
  isCashCandidate(record: WalletRecord): boolean {
    return record.kind !== "reward" || rewardTypes.has(record.type);
  },
  parse(text: string, kind: WalletKind): LedgerResult<WalletRecord[]> {
    if (new TextEncoder().encode(text).length > 20 * 1024 * 1024)
      return LedgerResult.error(
        "invalid_input",
        "Wallet export exceeds 20 MiB. Choose a smaller date range.",
      );
    const parsed = Papa.parse<string[]>(text, {
      delimiter: ",",
      skipEmptyLines: "greedy",
      dynamicTyping: false,
    });
    const [header, ...rows] = parsed.data;
    const expected =
      kind === "reward" ? common : [...common, "Method", "External Amount", "External Currency"];
    if (
      parsed.errors.length ||
      !header ||
      header.length !== expected.length ||
      new Set(header).size !== expected.length ||
      expected.some((key) => !header.includes(key))
    )
      return LedgerResult.error(
        "invalid_input",
        `Unrecognized ${kind} export. Expected columns: ${expected.join(", ")}. No wallet records changed. Withdrawal layouts must match these fields; provide a sample if different.`,
      );
    if (!rows.length || rows.length > 100_000)
      return LedgerResult.error("invalid_input", "Choose a wallet export with 1–100,000 records.");
    const records = new Map<string, WalletRecord>();
    for (const [index, cells] of rows.entries()) {
      if (cells.length !== header.length)
        return LedgerResult.error(
          "invalid_input",
          `Wallet CSV row ${index + 2} has the wrong field count.`,
        );
      const row = Object.fromEntries(header.map((key, offset) => [key, cells[offset]]));
      if (
        (kind !== "reward" && row.Type !== kind) ||
        (kind === "reward" && (row.Type === "deposit" || row.Type === "withdrawal"))
      )
        return LedgerResult.error(
          "invalid_input",
          `Wallet CSV row ${index + 2} does not match the selected import type.`,
        );
      const parsedRecord = walletRecordSchema.safeParse({
        id: row.ID,
        kind,
        type: row.Type,
        status: row.Status,
        amount: row.Amount,
        currency: row.Currency,
        updatedAt: row["Updated At"]?.replaceAll("/", "-"),
        transfer:
          kind === "reward"
            ? { kind: "none" }
            : {
                kind: "transfer",
                method: row.Method,
                external:
                  row["External Amount"] || row["External Currency"]
                    ? { amount: row["External Amount"], currency: row["External Currency"] }
                    : null,
              },
      });
      if (!parsedRecord.success)
        return LedgerResult.error(
          "invalid_input",
          `Wallet CSV row ${index + 2}: ${parsedRecord.error.issues[0]?.message ?? "Invalid record"}. Existing data is preserved.`,
        );
      const previous = records.get(parsedRecord.data.id);
      if (previous && JSON.stringify(previous) !== JSON.stringify(parsedRecord.data))
        return LedgerResult.error(
          "import_conflict",
          "The wallet export repeats an ID with conflicting values. Export a consistent history and retry.",
        );
      records.set(parsedRecord.data.id, parsedRecord.data);
    }
    return LedgerResult.ok([...records.values()]);
  },
  plan(
    existing: readonly WalletRecord[],
    incoming: readonly WalletRecord[],
  ): LedgerResult<{ summary: WalletSummary; writes: WalletRecord[] }> {
    const byId = new Map(existing.map((record) => [record.id, record]));
    const summary: WalletSummary = {
      added: 0,
      updated: 0,
      unchanged: 0,
      stale: 0,
      rows: incoming.length,
    };
    const writes: WalletRecord[] = [];
    for (const record of incoming) {
      const previous = byId.get(record.id);
      if (previous && previous.kind !== record.kind)
        return LedgerResult.error(
          "import_conflict",
          "A transaction ID occurs in different wallet categories. Resolve its identity before importing; nothing changed.",
        );
      if (!previous) {
        summary.added++;
        writes.push(record);
      } else if (JSON.stringify(previous) === JSON.stringify(record)) summary.unchanged++;
      else if (record.updatedAt < previous.updatedAt) summary.stale++;
      else if (record.updatedAt === previous.updatedAt)
        return LedgerResult.error(
          "import_conflict",
          "A wallet transaction has conflicting values at the same update time. No changes were saved; obtain a corrected export.",
        );
      else {
        summary.updated++;
        writes.push(record);
      }
      byId.set(record.id, previous && previous.updatedAt > record.updatedAt ? previous : record);
    }
    return LedgerResult.ok({ summary, writes });
  },
} as const;
