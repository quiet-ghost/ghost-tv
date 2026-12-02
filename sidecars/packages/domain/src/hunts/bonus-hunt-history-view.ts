import { z } from "zod";
import { BetMoney, LedgerDecimal, currencySchema } from "../bet-money.ts";
import { BonusHuntFormat } from "../display/bonus-hunt-format.ts";
import { formatExportDay } from "../display/ledger-format.ts";
import { ledgerToneSchema } from "../ledger/ledger-view.ts";
import type { BonusHunt } from "./bonus-hunt.ts";
import { BonusHuntReport } from "./bonus-hunt-report.ts";
import { bonusHuntPageSize } from "./bonus-hunt-store.ts";
import type { BonusHuntPage } from "./bonus-hunt-store.ts";

/** One saved hunt as a history row (`bonus-hunts.tsx`), every amount formatted by the service. */
export const bonusHuntHistoryItemSchema = z.object({
  id: z.uuid(),
  title: z.string(),
  /** The reference-rate date, such as `Nov 10, 2026`. */
  date: z.string(),
  currency: currencySchema,
  status: z.enum(["collecting", "opening", "completed", "archived"]),
  /** Opened of collected, such as `3 / 12`. */
  opened: z.string(),
  startCost: z.string(),
  winnings: z.string(),
  pnl: z.string(),
  /** Null while the hunt has unvalued currencies. */
  pnlTone: ledgerToneSchema.nullable(),
});
export type BonusHuntHistoryItem = z.infer<typeof bonusHuntHistoryItemSchema>;

/** A page of saved hunts, newest first after the active one (`GET /api/hunts/history`). */
export const bonusHuntHistoryViewSchema = z.object({
  items: z.array(bonusHuntHistoryItemSchema),
  /** The active hunt's ID, whichever page it is on. */
  activeId: z.uuid().nullable(),
  total: z.number().int().nonnegative(),
  page: z.number().int().positive(),
  pages: z.number().int().positive(),
  canEdit: z.boolean(),
});
export type BonusHuntHistoryView = z.infer<typeof bonusHuntHistoryViewSchema>;

const item = (hunt: BonusHunt): BonusHuntHistoryItem => {
  const report = BonusHuntReport.build(hunt);
  const pnl = report.pnl;
  return {
    id: hunt.id,
    title: hunt.title,
    date: `${formatExportDay(hunt.fx.asOf)}, ${hunt.fx.asOf.slice(0, 4)}`,
    currency: hunt.currency,
    status: hunt.phase.kind,
    opened: `${report.opened} / ${hunt.entries.length}`,
    startCost: BonusHuntFormat.money(BetMoney.text(hunt.startTargetUnits), hunt.currency),
    winnings: BonusHuntFormat.money(report.winnings, hunt.currency),
    pnl: BonusHuntFormat.money(pnl, hunt.currency),
    pnlTone:
      pnl === null
        ? null
        : new LedgerDecimal(pnl).isZero()
          ? "even"
          : new LedgerDecimal(pnl).isNegative()
            ? "loss"
            : "profit",
  };
};

export const BonusHuntHistoryView = {
  build(page: BonusHuntPage, canEdit: boolean): BonusHuntHistoryView {
    return bonusHuntHistoryViewSchema.parse({
      items: page.items.map(item),
      activeId: page.active?.id ?? null,
      total: page.total,
      page: page.page,
      pages: Math.max(1, Math.ceil(page.total / bonusHuntPageSize)),
      canEdit,
    });
  },
} as const;
