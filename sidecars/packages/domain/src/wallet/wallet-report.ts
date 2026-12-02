import { z } from "zod";
import { BetMoney, LedgerDecimal, currencySchema } from "../bet-money";
import type { ReportBucket } from "../ledger/ledger-report";
import { FxReport } from "../fx/fx-report";
import type { FxQuote } from "../fx/fx-report";
import { WalletLedger, walletWorkspaceSchema } from "./wallet-ledger";
import type { WalletRecord, WalletWorkspace } from "./wallet-ledger";

const totalsSchema = z.object({
  deposits: z.string(),
  withdrawals: z.string(),
  rewards: z.string(),
  gamingPnl: z.string(),
  rewardsInclusive: z.string().nullable(),
  netFunding: z.string(),
  balanceResult: z.string().nullable(),
  difference: z.string().nullable(),
});
export const walletReportSchema = z.object({
  workspace: walletWorkspaceSchema,
  native: z.array(totalsSchema.extend({ currency: currencySchema })),
  usd: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("ready"), totals: totalsSchema }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]),
  unresolved: z.number().int(),
  balanceReady: z.boolean(),
});
export type WalletReport = z.infer<typeof walletReportSchema>;

/** Account windows use full exported calendar days; no unverified timezone or cash FX is invented. */
export const WalletReport = {
  /** Movements inside the balance window's exported days, or every movement without a window. */
  periodRecords(workspace: WalletWorkspace): WalletRecord[] {
    const balances = workspace.settings.balances;
    return workspace.records.filter(
      (row) =>
        !balances ||
        (row.updatedAt.slice(0, 10) >= balances.from && row.updatedAt.slice(0, 10) <= balances.to),
    );
  },
  build(
    workspace: WalletWorkspace,
    bets: readonly ReportBucket[],
    quotes: readonly FxQuote[],
  ): WalletReport {
    const { settings } = workspace;
    const balances = settings.balances;
    const records = WalletReport.periodRecords(workspace);
    const unresolved = records.filter(
      (row) => row.status !== "complete" || !WalletLedger.isCashCandidate(row),
    ).length;
    const withdrawalCovered =
      settings.withdrawals.kind === "imported"
        ? workspace.imports.some((row) => row.kind === "withdrawal")
        : settings.withdrawals.kind === "none-through" &&
          balances !== null &&
          settings.withdrawals.date >= balances.to &&
          !records.some((row) => row.kind === "withdrawal");
    const currencies = currencySchema.options.filter(
      (currency) =>
        records.some((row) => row.currency === currency) ||
        bets.some((row) => row.currency === currency) ||
        balances?.opening[currency] !== undefined,
    );
    const balanceReady =
      balances !== null &&
      balances.completeCoverage &&
      withdrawalCovered &&
      unresolved === 0 &&
      currencies.every(
        (currency) =>
          balances.opening[currency] !== undefined && balances.closing[currency] !== undefined,
      );
    const sources = [
      ...bets,
      ...records.map((row) => ({
        currency: row.currency,
        date: row.updatedAt.slice(0, 10),
        status: row.status === "complete" ? ("complete" as const) : ("pending" as const),
      })),
    ];
    const fx = FxReport.prepare(sources, "USD", quotes);
    const totals = (currency: z.infer<typeof currencySchema> | "combined") => {
      let deposits = new LedgerDecimal(0),
        withdrawals = new LedgerDecimal(0),
        rewards = new LedgerDecimal(0),
        gaming = new LedgerDecimal(0);
      const factor = (source: z.infer<typeof currencySchema>, date: string) => {
        if (currency !== "combined") return new LedgerDecimal(source === currency ? 1 : 0);
        const value = fx.ok ? fx.value.factors.get(`${date}:${source}`) : undefined;
        if (!value) throw new Error("Wallet FX projection called without prepared factors.");
        return value;
      };
      for (const row of records) {
        if (row.status !== "complete" || !WalletLedger.isCashCandidate(row)) continue;
        const amount = new LedgerDecimal(row.amount).mul(
          factor(row.currency, row.updatedAt.slice(0, 10)),
        );
        if (row.kind === "deposit") deposits = deposits.plus(amount);
        else if (row.kind === "withdrawal") withdrawals = withdrawals.plus(amount);
        else rewards = rewards.plus(amount);
      }
      for (const row of bets)
        if (row.status === "complete")
          gaming = gaming.plus(
            new LedgerDecimal(BetMoney.text(row.payoutUnits))
              .minus(BetMoney.text(row.amountUnits))
              .mul(factor(row.currency, row.date)),
          );
      const inclusive = settings.rewardsAreCash ? gaming.plus(rewards) : null;
      const opening = currency === "combined" ? undefined : balances?.opening[currency];
      const closing = currency === "combined" ? undefined : balances?.closing[currency];
      const result =
        balanceReady && opening !== undefined && closing !== undefined
          ? new LedgerDecimal(closing).minus(opening).plus(withdrawals).minus(deposits)
          : null;
      return {
        deposits: deposits.toFixed(),
        withdrawals: withdrawals.toFixed(),
        rewards: rewards.toFixed(),
        gamingPnl: gaming.toFixed(),
        rewardsInclusive: inclusive?.toFixed() ?? null,
        netFunding: deposits.minus(withdrawals).toFixed(),
        balanceResult: result?.toFixed() ?? null,
        difference: result && inclusive ? result.minus(inclusive).toFixed() : null,
      };
    };
    return {
      workspace,
      native: currencies.map((currency) => ({ currency, ...totals(currency) })),
      usd: fx.ok
        ? { kind: "ready", totals: totals("combined") }
        : { kind: "unavailable", message: fx.error.message },
      unresolved,
      balanceReady,
    };
  },
} as const;
