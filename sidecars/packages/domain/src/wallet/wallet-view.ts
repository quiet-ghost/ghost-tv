import { z } from "zod";
import { LedgerDecimal, currencySchema } from "../bet-money.ts";
import type { Currency } from "../bet-money.ts";
import { LedgerCurrency } from "../display/ledger-currency.ts";
import { ledgerToneSchema } from "../ledger/ledger-view.ts";
import { WalletLedger, walletKindSchema, walletSettingsSchema } from "./wallet-ledger.ts";
import type { WalletRecord, WalletSettings } from "./wallet-ledger.ts";
import { WalletReport } from "./wallet-report.ts";

export const walletTotalsViewSchema = z.object({
  deposits: z.string(),
  withdrawals: z.string(),
  rewards: z.string(),
  gamingPnl: z.string(),
  gamingTone: ledgerToneSchema,
  /** Gaming result plus cash rewards, when rewards count as cash. */
  rewardsInclusive: z.string().nullable(),
  netFunding: z.string(),
  /** Closing − opening + withdrawals − deposits, when balances and coverage are complete. */
  balanceResult: z.string().nullable(),
  difference: z.string().nullable(),
});

/** One wallet movement ready to list; `amount` keeps every exported decimal. */
export const walletMovementViewSchema = z.object({
  id: z.string(),
  kind: walletKindSchema,
  type: z.string(),
  status: z.string(),
  amount: z.string(),
  currency: currencySchema,
  /** The export's Updated At, the wallet timing proxy (exact posting time is unspecified). */
  at: z.string(),
  /** How it moved, or null for an internal credit. The external side is provenance, never counted again. */
  transfer: z.object({ method: z.string(), external: z.string().nullable() }).nullable(),
  /** Whether it counts as cash in the totals (complete, and a cash reward type for rewards). */
  counted: z.boolean(),
});

export const walletMovementsPageSize = 50;

/** Which movements `/api/wallet/view` lists: a kind, text matched against type/ID/currency/status, and a 1-based page. */
export const walletMovementQuerySchema = z.object({
  kind: z.enum(["all", ...walletKindSchema.options]).default("all"),
  search: z.string().max(200).default(""),
  page: z.coerce.number().int().positive().max(1_000_000).default(1),
});
export type WalletMovementQuery = z.infer<typeof walletMovementQuerySchema>;

/**
 * The account view (`/api/wallet/view`): funding and balance checks formatted by the service, the saved settings for
 * the balance form, and one page of the period's movements. Missing balances or coverage stay null, never zero.
 */
export const walletViewSchema = z.object({
  /** "2026-11-06 – 2026-11-10" for a balance window, otherwise "All imported history". */
  period: z.string(),
  combined: z.discriminatedUnion("kind", [
    z.object({
      kind: z.literal("ready"),
      /** The headline: gaming result, plus cash rewards once they are confirmed as cash. */
      headline: z.object({ label: z.string(), amount: z.string(), tone: ledgerToneSchema }),
      totals: walletTotalsViewSchema,
    }),
    z.object({ kind: z.literal("unavailable"), message: z.string() }),
  ]),
  native: z.array(z.object({ currency: z.string(), totals: walletTotalsViewSchema })),
  /** Pending or unclassified movements in the period; balance checks wait until there are none. */
  unresolved: z.number().int().nonnegative(),
  balanceReady: z.boolean(),
  coverage: z.object({
    /** "Imported", "None confirmed through 2026-11-10" or "Not confirmed". */
    withdrawals: z.string(),
    cashRewards: z.boolean(),
  }),
  settings: walletSettingsSchema,
  /** Currencies the balance form starts with: those with activity or saved balances, else USD. */
  balanceCurrencies: z.array(currencySchema),
  imported: z.object({
    deposits: z.number().int().nonnegative(),
    withdrawals: z.number().int().nonnegative(),
    rewards: z.number().int().nonnegative(),
  }),
  movements: z.object({
    rows: z.array(walletMovementViewSchema),
    /** Movements matching the query. */
    total: z.number().int().nonnegative(),
    /** Movements in the period before the kind and search filters. */
    inPeriod: z.number().int().nonnegative(),
    page: z.number().int().positive(),
    pageSize: z.number().int().positive(),
  }),
});
export type WalletView = z.infer<typeof walletViewSchema>;

/** "rakeback" becomes "Rakeback", for list titles. */
const capitalized = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

const exact = (value: string, currency: Currency) =>
  LedgerCurrency.format(value, currency, Math.max(2, new LedgerDecimal(value).decimalPlaces()));

const tone = (value: string): z.infer<typeof ledgerToneSchema> => {
  const decimal = new LedgerDecimal(value);
  return decimal.isZero() ? "even" : decimal.isNegative() ? "loss" : "profit";
};

type WalletTotals = Omit<WalletReport["native"][number], "currency">;

const totals = (row: WalletTotals, currency: Currency) => {
  const money = (value: string) => LedgerCurrency.format(value, currency);
  const optional = (value: string | null) => (value === null ? null : money(value));
  return {
    deposits: money(row.deposits),
    withdrawals: money(row.withdrawals),
    rewards: money(row.rewards),
    gamingPnl: money(row.gamingPnl),
    gamingTone: tone(row.gamingPnl),
    rewardsInclusive: optional(row.rewardsInclusive),
    netFunding: money(row.netFunding),
    balanceResult: optional(row.balanceResult),
    difference: optional(row.difference),
  };
};

const withdrawalCoverage = (settings: WalletSettings) =>
  settings.withdrawals.kind === "none-through"
    ? `None confirmed through ${settings.withdrawals.date}`
    : settings.withdrawals.kind === "imported"
      ? "Imported"
      : "Not confirmed";

/** Matches the dashboard's movement search: type (with and without underscores), ID, currency and status. */
const matches = (row: WalletRecord, needle: string) =>
  `${row.type.replaceAll("_", " ")} ${row.type} ${row.id} ${row.currency} ${row.status}`
    .toLowerCase()
    .includes(needle);

const movement = (row: WalletRecord) => ({
  id: row.id,
  kind: row.kind,
  type: capitalized(row.type.replaceAll("_", " ")),
  status: row.status,
  amount: exact(row.amount, row.currency),
  currency: row.currency,
  at: row.updatedAt,
  transfer:
    row.transfer.kind === "none"
      ? null
      : {
          method: row.transfer.method,
          external: row.transfer.external
            ? `${row.transfer.external.amount} ${row.transfer.external.currency}`
            : null,
        },
  counted: row.status === "complete" && WalletLedger.isCashCandidate(row),
});

export const WalletView = {
  build(report: WalletReport, query: WalletMovementQuery): WalletView {
    const { workspace } = report;
    const { settings } = workspace;
    const imported = (kind: z.infer<typeof walletKindSchema>) =>
      workspace.records.filter((row) => row.kind === kind).length;
    const period = WalletReport.periodRecords(workspace).toSorted(
      (a, b) => b.updatedAt.localeCompare(a.updatedAt) || b.id.localeCompare(a.id),
    );
    const needle = query.search.trim().toLowerCase();
    const shown = period.filter(
      (row) => (query.kind === "all" || row.kind === query.kind) && matches(row, needle),
    );
    const page = Math.min(
      query.page,
      Math.max(1, Math.ceil(shown.length / walletMovementsPageSize)),
    );
    const saved = settings.balances;
    const balanceCurrencies = currencySchema.options.filter(
      (currency) =>
        report.native.some((row) => row.currency === currency) ||
        saved?.opening[currency] !== undefined,
    );
    const combined = report.usd;
    return walletViewSchema.parse({
      period: saved ? `${saved.from} – ${saved.to}` : "All imported history",
      combined:
        combined.kind === "ready"
          ? {
              kind: "ready",
              headline: {
                label: settings.rewardsAreCash ? "Gaming + cash rewards" : "Gaming PnL",
                amount: LedgerCurrency.format(
                  combined.totals.rewardsInclusive ?? combined.totals.gamingPnl,
                  "USD",
                ),
                tone: tone(combined.totals.rewardsInclusive ?? combined.totals.gamingPnl),
              },
              totals: totals(combined.totals, "USD"),
            }
          : combined,
      native: report.native.map((row) => ({
        currency: LedgerCurrency.label(row.currency),
        totals: totals(row, row.currency),
      })),
      unresolved: report.unresolved,
      balanceReady: report.balanceReady,
      coverage: { withdrawals: withdrawalCoverage(settings), cashRewards: settings.rewardsAreCash },
      settings,
      balanceCurrencies: balanceCurrencies.length ? balanceCurrencies : ["USD"],
      imported: {
        deposits: imported("deposit"),
        withdrawals: imported("withdrawal"),
        rewards: imported("reward"),
      },
      movements: {
        rows: shown
          .slice((page - 1) * walletMovementsPageSize, page * walletMovementsPageSize)
          .map(movement),
        total: shown.length,
        inPeriod: period.length,
        page,
        pageSize: walletMovementsPageSize,
      },
    });
  },
} as const;
