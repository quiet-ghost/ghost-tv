import { z } from "zod";
import { BetMoney, LedgerDecimal, currencySchema } from "../bet-money.ts";
import { BonusHuntFormat } from "../display/bonus-hunt-format.ts";
import { formatLedgerAmount } from "../display/ledger-format.ts";
import { LedgerCurrency } from "../display/ledger-currency.ts";
import { bonusBadgeSchema, bonusGameSchema } from "./bonus-hunt.ts";
import type { BonusBadge, BonusEntry, BonusForecast, BonusHunt } from "./bonus-hunt.ts";
import { BonusHuntReport } from "./bonus-hunt-report.ts";

const entryIdsSchema = z.array(z.uuid());

/** A notable bonus in the summary: the game and its formatted value. */
export const bonusHuntHighlightSchema = z.object({
  entryId: z.uuid(),
  game: z.string(),
  value: z.string(),
});
const highlightSchema = bonusHuntHighlightSchema.nullable();

/**
 * A hunt ready to show: identity and phase for commands, and every amount pre-formatted by the service, so clients
 * (the Rune app) never compute money (specs/standalone-host.md, Client/service contract).
 */
export const bonusHuntViewSchema = z.object({
  id: z.uuid(),
  title: z.string(),
  /** For display, such as `$ USD`. */
  currency: z.string(),
  /** The code the service accepts back, such as `USD`. */
  currencyCode: currencySchema,
  /** The calendar date whose reference rates value the hunt. */
  date: z.string(),
  revision: z.number().int().nonnegative(),
  phase: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("collecting"), resumeEntryId: z.uuid().nullable() }),
    z.object({ kind: z.literal("opening"), currentEntryId: z.uuid() }),
    z.object({ kind: z.literal("completed"), closedAt: z.iso.datetime() }),
    z.object({ kind: z.literal("archived"), closedAt: z.iso.datetime() }),
  ]),
  /** Editable settings, as the text a settings form starts from. */
  settings: z.object({ startTarget: z.string(), fallbackExpectedX: z.string().nullable() }),
  summary: z.object({
    startTarget: z.string(),
    winnings: z.string(),
    pnl: z.string(),
    breakEven: z.string(),
    requiredAverage: z.string(),
    requiredX: z.string(),
    currentAverage: z.string(),
    currentAverageX: z.string(),
    totalX: z.string(),
    projectedWinnings: z.string(),
    projectedPnl: z.string(),
    /** "~3 more bonuses to cover the target", or null when no forecast is possible. */
    outlook: z.string().nullable(),
    collected: z.number().int().nonnegative(),
    opened: z.number().int().nonnegative(),
    remaining: z.number().int().nonnegative(),
    recoveryPercent: z.number(),
    highestWin: highlightSchema,
    highestMultiplier: highlightSchema,
    lowestMultiplier: highlightSchema,
    /** Currencies without a reference rate for the hunt's date; their amounts stay unvalued. */
    missingCurrencies: z.array(z.string()),
  }),
  /** The reference rates saved with the hunt, one line each: "$1 USD = AR$1,000.0000 ARS · BCRA · 2026-11-09". */
  rates: z.array(z.object({ currency: currencySchema, text: z.string() })),
  /**
   * Opening orders the client can send back as an `order` command, worked out here because some compare money.
   * Stake orders are null while a bonus's currency has no rate.
   */
  orders: z.object({
    collected: entryIdsSchema,
    name: entryIdsSchema,
    stakeAscending: entryIdsSchema.nullable(),
    stakeDescending: entryIdsSchema.nullable(),
    supersLast: entryIdsSchema,
  }),
  entries: z.array(
    z.object({
      id: z.uuid(),
      title: z.string(),
      provider: z.string(),
      badge: z.string().nullable(),
      note: z.string(),
      /** The saved game and badge, sent back unchanged by an `edit` command. */
      game: bonusGameSchema,
      variant: bonusBadgeSchema,
      /** As collected, in its own currency (with its native text for editing). */
      stake: z.string(),
      stakeText: z.string(),
      /** The stake in the hunt's currency at its saved rates ("—" while unvalued). */
      convertedStake: z.string(),
      currency: currencySchema,
      /** In the hunt's currency. */
      payout: z.string().nullable(),
      /** As recorded, in the bonus's own currency. */
      nativePayout: z.string().nullable(),
      payoutText: z.string().nullable(),
      multiplier: z.string().nullable(),
      expected: z.string().nullable(),
      /** Where the expected multiplier comes from, as one sentence. */
      baseline: z.string(),
      opened: z.boolean(),
    }),
  ),
});
export type BonusHuntView = z.infer<typeof bonusHuntViewSchema>;

/** Exact amount as plain decimal text for editing: `2.0500` becomes `2.05`, `1000.0000` becomes `1000`. */
const editable = (units: number) => {
  const text = BetMoney.text(units);
  return text.includes(".") ? text.replace(/0+$/, "").replace(/\.$/, "") : text;
};

const badgeLabel = (badge: BonusBadge): string | null => {
  switch (badge.kind) {
    case "none":
      return null;
    case "super":
      return "Super";
    case "five-scatter":
      return "5 scatter";
    case "custom":
      return badge.label;
  }
};

const highlight = (value: BonusHuntReport["highestWin"], format: (text: string) => string) =>
  value ? { entryId: value.entryId, game: value.game, value: format(value.value) } : null;

const baseline = (forecast: BonusForecast): string => {
  switch (forecast.kind) {
    case "history":
      return `Baseline: ${BonusHuntFormat.multiplier(forecast.expectedX)} from ${forecast.samples} matching bonuses in completed hunts.`;
    case "fallback":
      return `Baseline: ${BonusHuntFormat.multiplier(forecast.expectedX)} from this hunt's fallback.`;
    case "unavailable":
      return "No bonus forecast baseline yet.";
  }
};

const ids = (entries: readonly BonusEntry[]) => entries.map((entry) => entry.id);
const supers = (entry: BonusEntry) => Number(entry.badge.kind === "super");

/** The dashboard's opening orders (`bonus-hunt-workspace.tsx`); sorts are stable, so ties keep the lineup order. */
const orders = (hunt: BonusHunt, report: BonusHuntReport): BonusHuntView["orders"] => {
  const stakes = new Map(report.rows.map((row) => [row.id, row.stake]));
  const byStake = (direction: 1 | -1) => {
    if (report.missingCurrencies.length) return null;
    return ids(
      hunt.entries.toSorted((left, right) => {
        const a = stakes.get(left.id);
        const b = stakes.get(right.id);
        return a != null && b != null ? new LedgerDecimal(a).cmp(b) * direction : 0;
      }),
    );
  };
  return {
    collected: ids(hunt.entries.toSorted((a, b) => a.collectedAt.localeCompare(b.collectedAt))),
    name: ids(hunt.entries.toSorted((a, b) => a.game.title.localeCompare(b.game.title))),
    stakeAscending: byStake(1),
    stakeDescending: byStake(-1),
    supersLast: ids(hunt.entries.toSorted((a, b) => supers(a) - supers(b))),
  };
};

export const BonusHuntView = {
  build(hunt: BonusHunt): BonusHuntView {
    const report = BonusHuntReport.build(hunt);
    const money = (value: string | null) => BonusHuntFormat.money(value, hunt.currency);
    const multiple = BonusHuntFormat.multiplier;
    const rows = new Map(report.rows.map((row) => [row.id, row]));
    return bonusHuntViewSchema.parse({
      id: hunt.id,
      title: hunt.title,
      currency: LedgerCurrency.label(hunt.currency),
      currencyCode: hunt.currency,
      date: hunt.fx.asOf,
      revision: hunt.revision,
      phase: hunt.phase,
      settings: {
        startTarget: editable(hunt.startTargetUnits),
        fallbackExpectedX: hunt.fallbackExpectedX,
      },
      summary: {
        startTarget: BonusHuntFormat.native(hunt.startTargetUnits, hunt.currency),
        winnings: money(report.winnings),
        pnl: money(report.pnl),
        breakEven: money(report.breakEven),
        requiredAverage: money(report.requiredAverage),
        requiredX: multiple(report.requiredX),
        currentAverage: money(report.currentAverage),
        currentAverageX: multiple(report.currentAverageX),
        totalX: multiple(report.totalX),
        projectedWinnings: money(report.projectedWinnings),
        projectedPnl: money(report.projectedPnl),
        outlook:
          report.additionalBonuses === null
            ? null
            : report.additionalBonuses === "0"
              ? "The forecast already covers the target."
              : `~${formatLedgerAmount(report.additionalBonuses, 0)} more bonuses to cover the target.`,
        collected: hunt.entries.length,
        opened: report.opened,
        remaining: report.remaining,
        recoveryPercent: report.recoveryPercent,
        highestWin: highlight(report.highestWin, money),
        highestMultiplier: highlight(report.highestMultiplier, multiple),
        lowestMultiplier: highlight(report.lowestMultiplier, multiple),
        missingCurrencies: report.missingCurrencies,
      },
      rates: hunt.fx.quotes.map((quote) => ({
        currency: quote.currency,
        text: `${LedgerCurrency.format("1", "USD", 0)} USD = ${LedgerCurrency.format(quote.usdRate, quote.currency, 4)} ${quote.currency} · ${quote.provider} · ${quote.date}`,
      })),
      orders: orders(hunt, report),
      entries: hunt.entries.map((entry) => {
        const row = rows.get(entry.id);
        const result = entry.result;
        return {
          id: entry.id,
          title: entry.game.title,
          provider: entry.game.provider,
          badge: badgeLabel(entry.badge),
          note: entry.note,
          game: entry.game,
          variant: entry.badge,
          stake: BonusHuntFormat.native(entry.stakeUnits, entry.currency),
          stakeText: editable(entry.stakeUnits),
          convertedStake: money(row?.stake ?? null),
          currency: entry.currency,
          payout: result.kind === "opened" ? money(row?.payout ?? null) : null,
          nativePayout:
            result.kind === "opened"
              ? BonusHuntFormat.native(result.payoutUnits, entry.currency)
              : null,
          payoutText: result.kind === "opened" ? editable(result.payoutUnits) : null,
          multiplier: row?.multiplier ? multiple(row.multiplier) : null,
          expected: row?.expectedPayout ? money(row.expectedPayout) : null,
          baseline: baseline(entry.forecast),
          opened: result.kind === "opened",
        };
      }),
    });
  },
} as const;
