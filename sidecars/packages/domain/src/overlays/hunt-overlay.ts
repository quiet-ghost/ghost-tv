import { z } from "zod";
import { BetMoney, currencySchema, LedgerDecimal } from "../bet-money";
import { bonusBadgeSchema, bonusGameImageUrlSchema } from "../hunts/bonus-hunt";
import type { BonusEntry, BonusHunt } from "../hunts/bonus-hunt";
import { BonusHuntReport } from "../hunts/bonus-hunt-report";
import { HuntOverlaySettings, huntOverlayMetricSchema } from "./hunt-overlay-settings";

const decimal = z
  .string()
  .max(512)
  .regex(/^-?\d+(?:\.\d+)?$/);
const count = z.number().int().min(0).max(500);
const entryDetails = z.object({
  id: z.uuid(),
  position: z.number().int().min(1).max(500),
  title: z.string().min(1).max(250),
  provider: z.string().min(1).max(150),
  imageUrl: bonusGameImageUrlSchema,
  badge: bonusBadgeSchema,
  currency: currencySchema,
  stake: decimal,
});
const openedEntry = entryDetails.extend({
  result: z.object({ kind: z.literal("opened"), payout: decimal, multiplier: decimal }),
});
const entrySchema = z.union([
  openedEntry,
  entryDetails.extend({ result: z.object({ kind: z.literal("unopened") }) }),
]);
const metricValue = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("count"), value: count }),
  z.object({ kind: z.literal("estimate-count"), value: z.string().max(512).regex(/^\d+$/) }),
  z.object({ kind: z.literal("money"), value: decimal, currency: currencySchema }),
  z.object({ kind: z.literal("multiplier"), value: decimal }),
  z.object({
    kind: z.literal("unavailable"),
    reason: z.enum(["no-results", "no-remaining", "missing-rates", "missing-forecast"]),
  }),
]);
const sectionSchema = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("opening"),
    focus: z.discriminatedUnion("kind", [
      z.object({ kind: z.literal("collecting") }),
      z.object({ kind: z.literal("completed") }),
      z.object({ kind: z.literal("archived") }),
      z.object({ kind: z.literal("opening"), current: entrySchema, next: entrySchema.nullable() }),
    ]),
  }),
  z.object({ kind: z.literal("previous-result"), entry: openedEntry.nullable() }),
  z.object({
    kind: z.literal("highlights"),
    bestWin: z.object({ entry: openedEntry, amount: decimal, currency: currencySchema }).nullable(),
    bestMultiplier: openedEntry.nullable(),
  }),
  z.object({
    kind: z.literal("games"),
    offset: count,
    total: count,
    currentEntryId: z.uuid().nullable(),
    rows: z.array(entrySchema).max(12),
    scroll: z
      .discriminatedUnion("kind", [
        z.object({ kind: z.literal("fixed") }),
        z.object({ kind: z.literal("collecting"), entries: z.array(entrySchema).max(500) }),
        z.object({ kind: z.literal("results"), entries: z.array(entrySchema).max(500) }),
      ])
      .default({ kind: "fixed" }),
  }),
]);
/** Explicit public DTO excludes notes, identities, historical evidence, and credential metadata. */
export const huntOverlayStateSchema = z.object({
  revision: z.number().int().nonnegative(),
  settings: HuntOverlaySettings.schema,
  display: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("empty") }),
    z.object({
      kind: z.literal("hunt"),
      huntId: z.uuid(),
      huntRevision: z.number().int().nonnegative(),
      title: z.string().min(1).max(120),
      phase: z.enum(["collecting", "opening", "completed", "archived"]),
      currency: currencySchema,
      missingCurrencies: z.array(currencySchema).max(18),
      metrics: z.array(z.object({ key: huntOverlayMetricSchema, value: metricValue })).max(16),
      sections: z.array(sectionSchema).max(4),
    }),
  ]),
});
/** Parsed source state contains display data only. */
export type HuntOverlayState = z.infer<typeof huntOverlayStateSchema>;
/** A public game row carries explicit native currency and distinguishes an opened zero. */
export type HuntOverlayEntry = z.infer<typeof entrySchema>;
/** Only opened entries can be used as previous results and highlights. */
export type HuntOverlayOpenedEntry = z.infer<typeof openedEntry>;
/** Source cards and queue sections form an exhaustive presentation union. */
export type HuntOverlaySection = z.infer<typeof sectionSchema>;
/** The internal snapshot is never serialized directly into a public response. */
export type HuntOverlaySnapshot = {
  readonly revision: number;
  readonly settings: HuntOverlaySettings;
  readonly hunt: BonusHunt | null;
};
type OverlayMetric = z.infer<typeof metricValue>;
type MetricKey = z.infer<typeof huntOverlayMetricSchema>;
type MissingReason = Extract<OverlayMetric, { kind: "unavailable" }>["reason"];

function projectEntry(entry: BonusEntry, index: number): HuntOverlayEntry {
  const details = {
    id: entry.id,
    position: index + 1,
    title: entry.game.title,
    provider: entry.game.provider,
    imageUrl: entry.game.imageUrl,
    badge: entry.badge,
    currency: entry.currency,
    stake: BetMoney.text(entry.stakeUnits),
  };
  return entry.result.kind === "unopened"
    ? { ...details, result: { kind: "unopened" } }
    : {
        ...details,
        result: {
          kind: "opened",
          payout: BetMoney.text(entry.result.payoutUnits),
          multiplier: new LedgerDecimal(entry.result.payoutUnits).div(entry.stakeUnits).toFixed(4),
        },
      };
}

function opened(
  entries: readonly HuntOverlayEntry[],
  id: string | null,
): HuntOverlayOpenedEntry | null {
  const entry = entries.find((row) => row.id === id);
  return entry?.result.kind === "opened" ? { ...entry, result: entry.result } : null;
}

function multiplier(value: string | null, reason: MissingReason): OverlayMetric {
  return value === null
    ? { kind: "unavailable", reason }
    : { kind: "multiplier", value: new LedgerDecimal(value).toFixed(4) };
}

function projectMetric(key: MetricKey, hunt: BonusHunt, report: BonusHuntReport): OverlayMetric {
  const money = (value: string | null, reason: MissingReason = "missing-rates"): OverlayMetric =>
    value === null
      ? { kind: "unavailable", reason }
      : { kind: "money", value, currency: hunt.currency };
  const remainingReason = report.remaining === 0 ? "no-remaining" : "missing-rates";
  switch (key) {
    case "start-cost":
      return money(BetMoney.text(hunt.startTargetUnits));
    case "winnings":
      return money(report.winnings);
    case "total":
      return { kind: "count", value: hunt.entries.length };
    case "remaining":
      return { kind: "count", value: report.remaining };
    case "opened":
      return { kind: "count", value: report.opened };
    case "pnl":
      return money(report.pnl);
    case "break-even":
      return money(report.breakEven);
    case "run-average-x":
      return multiplier(report.currentAverageX, "no-results");
    case "required-x":
      return multiplier(report.requiredX, remainingReason);
    case "current-average":
      return money(report.currentAverage, report.opened === 0 ? "no-results" : "missing-rates");
    case "required-average":
      return money(report.requiredAverage, remainingReason);
    case "total-x":
      return multiplier(report.totalX, "no-results");
    case "lowest-x":
      return multiplier(report.lowestMultiplier?.value ?? null, "no-results");
    case "projected-winnings":
      return money(
        report.projectedWinnings,
        report.missingCurrencies.length ? "missing-rates" : "missing-forecast",
      );
    case "projected-pnl":
      return money(
        report.projectedPnl,
        report.missingCurrencies.length ? "missing-rates" : "missing-forecast",
      );
    case "additional-bonuses":
      return report.additionalBonuses === null
        ? {
            kind: "unavailable",
            reason: report.missingCurrencies.length ? "missing-rates" : "missing-forecast",
          }
        : { kind: "estimate-count", value: report.additionalBonuses };
  }
}

/** Projects a bounded, selected display using the tracker's authoritative calculations. */
export const HuntOverlay = {
  project(snapshot: HuntOverlaySnapshot): HuntOverlayState {
    const { settings, hunt, revision } = snapshot;
    if (!hunt) return { revision, settings, display: { kind: "empty" } };
    const report = BonusHuntReport.build(hunt);
    const entries = hunt.entries.map(projectEntry);
    const phase = hunt.phase;
    const currentIndex =
      phase.kind === "opening" ? entries.findIndex((row) => row.id === phase.currentEntryId) : -1;
    const current = entries[currentIndex];
    const offset = Math.min(
      Math.max(0, entries.length - settings.rowCount),
      phase.kind === "completed" ? entries.length : Math.max(0, currentIndex - 1),
    );
    const sections: HuntOverlaySection[] = [];
    for (const kind of settings.sections) {
      switch (kind) {
        case "opening": {
          const next = current
            ? ([...entries.slice(currentIndex + 1), ...entries.slice(0, currentIndex)].find(
                (row) => row.result.kind === "unopened",
              ) ?? null)
            : null;
          sections.push({
            kind,
            focus:
              phase.kind === "opening" && current
                ? { kind: "opening", current, next }
                : {
                    kind:
                      phase.kind === "completed"
                        ? "completed"
                        : phase.kind === "archived"
                          ? "archived"
                          : "collecting",
                  },
          });
          break;
        }
        case "previous-result":
          sections.push({ kind, entry: opened(entries, hunt.lastResultEntryId) });
          break;
        case "highlights": {
          const best = report.highestWin;
          const bestEntry = opened(entries, best?.entryId ?? null);
          sections.push({
            kind,
            bestWin:
              best && bestEntry
                ? {
                    entry: bestEntry,
                    amount: new LedgerDecimal(best.value).toFixed(4),
                    currency: hunt.currency,
                  }
                : null,
            bestMultiplier: opened(entries, report.highestMultiplier?.entryId ?? null),
          });
          break;
        }
        case "games":
          sections.push({
            kind,
            offset,
            total: entries.length,
            currentEntryId:
              phase.kind === "opening" && report.remaining > 0 ? phase.currentEntryId : null,
            rows: entries.slice(offset, offset + settings.rowCount),
            scroll:
              phase.kind === "collecting"
                ? { kind: "collecting", entries }
                : phase.kind === "completed" || phase.kind === "archived" || report.remaining === 0
                  ? { kind: "results", entries }
                  : { kind: "fixed" },
          });
          break;
      }
    }
    return {
      revision,
      settings,
      display: {
        kind: "hunt",
        huntId: hunt.id,
        huntRevision: hunt.revision,
        title: hunt.title,
        phase: phase.kind,
        currency: hunt.currency,
        missingCurrencies: report.missingCurrencies,
        metrics: settings.metrics.map((key) => ({ key, value: projectMetric(key, hunt, report) })),
        sections,
      },
    };
  },
} as const;
