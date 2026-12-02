import { z } from "zod";
import { BetRecord } from "./bet-record";
import { BetMoney, currencySchema } from "../bet-money";
import type { Currency } from "../bet-money";
import type { ParsedImport } from "./rainbet-csv";
import { LedgerResult } from "../ledger-result";

/** Import summaries describe merge effects, not an assumed lifetime history. */
export const importSummarySchema = z.object({
  rows: z.number().int().nonnegative(),
  inserted: z.number().int().nonnegative(),
  updated: z.number().int().nonnegative(),
  unchanged: z.number().int().nonnegative(),
  stale: z.number().int().nonnegative(),
  duplicateRows: z.number().int().nonnegative(),
  from: z.string(),
  to: z.string(),
  complete: z.number().int().nonnegative(),
  pending: z.number().int().nonnegative(),
  rollback: z.number().int().nonnegative(),
  currencies: z.array(
    z.object({
      currency: currencySchema,
      rows: z.number().int(),
      wagered: z.string(),
      returned: z.string(),
    }),
  ),
});

/** Money in previews includes all source statuses and is never presented as settled PnL. */
export type ImportSummary = z.infer<typeof importSummarySchema>;

/** Import provenance is supplied by the runtime, outside the pure merge policy. */
export type ImportMetadata = {
  readonly filename: string;
  readonly hash: string;
  readonly importedAt: string;
};

type ImportPlan = { readonly writes: readonly BetRecord[]; readonly summary: ImportSummary };

/** Exact owner-wide totals let adapters load only records whose IDs appear in the incoming file. */
export type BetImportBalances = ReadonlyMap<
  Currency,
  { readonly amount: bigint; readonly payout: bigint }
>;

function existingBalances(existing: readonly BetRecord[]): BetImportBalances {
  const balances = new Map<Currency, { amount: bigint; payout: bigint }>();
  for (const bet of existing) {
    const balance = balances.get(bet.currency) ?? { amount: 0n, payout: 0n };
    balance.amount += BigInt(bet.amountUnits);
    balance.payout += BigInt(bet.payoutUnits);
    balances.set(bet.currency, balance);
  }
  return balances;
}

/** Resolves duplicate/stale revisions before any database write can occur. */
export const BetImport = {
  plan(
    existing: readonly BetRecord[],
    input: ParsedImport,
    totals: BetImportBalances = existingBalances(existing),
  ): LedgerResult<ImportPlan> {
    const previous = new Map(existing.map((bet) => [bet.id, bet]));
    const balances = new Map([...totals].map(([currency, total]) => [currency, { ...total }]));
    const writes: BetRecord[] = [];
    let inserted = 0,
      updated = 0,
      unchanged = 0,
      stale = 0;
    for (const bet of input.bets) {
      const old = previous.get(bet.id);
      if (old && BetRecord.equals(old, bet)) {
        unchanged += 1;
        continue;
      }
      if (old && bet.updatedAt < old.updatedAt) {
        stale += 1;
        continue;
      }
      if (old && bet.updatedAt === old.updatedAt) {
        return LedgerResult.error(
          "import_conflict",
          "A bet has different values with the same Updated At timestamp. No records were changed. Review the overlapping exports before retrying.",
        );
      }
      if (old) {
        updated += 1;
        const balance = balances.get(old.currency);
        if (balance) {
          balance.amount -= BigInt(old.amountUnits);
          balance.payout -= BigInt(old.payoutUnits);
        }
      } else inserted += 1;
      const balance = balances.get(bet.currency) ?? { amount: 0n, payout: 0n };
      balance.amount += BigInt(bet.amountUnits);
      balance.payout += BigInt(bet.payoutUnits);
      balances.set(bet.currency, balance);
      writes.push(bet);
    }
    for (const balance of balances.values()) {
      if (
        balance.amount > BigInt(Number.MAX_SAFE_INTEGER) ||
        balance.payout > BigInt(Number.MAX_SAFE_INTEGER)
      ) {
        return LedgerResult.error(
          "invalid_input",
          "This import exceeds the ledger's exact monetary range. Existing records are preserved; review the source amounts.",
        );
      }
    }
    const currencies = new Map<Currency, { rows: number; amount: bigint; payout: bigint }>();
    let from = "",
      to = "",
      complete = 0,
      pending = 0,
      rollback = 0;
    for (const bet of input.bets) {
      if (!from || bet.createdAt < from) from = bet.createdAt;
      if (!to || bet.createdAt > to) to = bet.createdAt;
      if (bet.status === "complete") complete += 1;
      if (bet.status === "pending") pending += 1;
      if (bet.status === "rollback") rollback += 1;
      const currency = currencies.get(bet.currency) ?? { rows: 0, amount: 0n, payout: 0n };
      currency.rows += 1;
      currency.amount += BigInt(bet.amountUnits);
      currency.payout += BigInt(bet.payoutUnits);
      currencies.set(bet.currency, currency);
    }
    // Preview values also have to stay exact, even when an old export is ignored.
    for (const value of currencies.values()) {
      if (
        value.amount > BigInt(Number.MAX_SAFE_INTEGER) ||
        value.payout > BigInt(Number.MAX_SAFE_INTEGER)
      ) {
        return LedgerResult.error(
          "invalid_input",
          "Export totals exceed the supported exact monetary range. No records were changed.",
        );
      }
    }
    return LedgerResult.ok({
      writes,
      summary: {
        rows: input.bets.length,
        inserted,
        updated,
        unchanged,
        stale,
        duplicateRows: input.duplicateRows,
        from,
        to,
        complete,
        pending,
        rollback,
        currencies: [...currencies].map(([currency, value]) => ({
          currency,
          rows: value.rows,
          wagered: BetMoney.text(Number(value.amount)),
          returned: BetMoney.text(Number(value.payout)),
        })),
      },
    });
  },
} as const;
