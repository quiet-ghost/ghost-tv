import { z } from "zod";
import { LedgerDecimal } from "../bet-money.ts";
import { BonusHuntFormat } from "../display/bonus-hunt-format.ts";
import { LedgerCurrency } from "../display/ledger-currency.ts";
import { formatLedgerAmount } from "../display/ledger-format.ts";
import type { HuntOverlayEntry, HuntOverlaySection, HuntOverlayState } from "./hunt-overlay.ts";
import { huntOverlayMetricLabels } from "./hunt-overlay-settings.ts";

/** One game card on the overlay: an eyebrow label, the game (or a status line), its value and stake. */
export const huntOverlayCardSchema = z.object({
  label: z.string(),
  /** The game title, or a status ("Collecting bonuses") when there is no game. */
  title: z.string(),
  /** The letter shown on the art tile; null when the card has no game. */
  initial: z.string().nullable(),
  badge: z.string().nullable(),
  value: z.string().nullable(),
  bet: z.string().nullable(),
  detail: z.string().nullable(),
});
export type HuntOverlayCard = z.infer<typeof huntOverlayCardSchema>;

export const huntOverlayRowSchema = z.object({
  position: z.number().int().positive(),
  title: z.string(),
  badge: z.string().nullable(),
  bet: z.string(),
  payout: z.string().nullable(),
  multiplier: z.string().nullable(),
  current: z.boolean(),
});

/**
 * The OBS overlay ready to draw (`POST /api/hunt-overlay/preview/view`): the appearance settings and every value as
 * the overlay itself words and formats it (`apps/overlay/src/hunt-overlay.tsx`), so the desktop preview matches the
 * browser source without computing money. Games show the window the overlay starts on; it scrolls from there.
 */
export const huntOverlayViewSchema = z.object({
  /** True when nothing is on stream and a fictional hunt fills the preview. */
  sample: z.boolean(),
  colors: z.object({
    background: z.string(),
    panel: z.string(),
    text: z.string(),
    muted: z.string(),
    accent: z.string(),
  }),
  opacity: z.number(),
  textScale: z.number(),
  rowCount: z.number().int().positive(),
  display: z.discriminatedUnion("kind", [
    z.object({ kind: z.literal("empty") }),
    z.object({
      kind: z.literal("hunt"),
      title: z.string(),
      metrics: z.array(z.object({ label: z.string(), value: z.string() })),
      missingRates: z.string().nullable(),
      sections: z.array(
        z.discriminatedUnion("kind", [
          /** Half width: the current game or the previous win. */
          z.object({ kind: z.literal("card"), card: huntOverlayCardSchema }),
          /** Full width: best win and best multiplier. */
          z.object({ kind: z.literal("pair"), cards: z.array(huntOverlayCardSchema).length(2) }),
          z.object({
            kind: z.literal("games"),
            rows: z.array(huntOverlayRowSchema),
            footer: z.string(),
          }),
        ]),
      ),
    }),
  ]),
});
export type HuntOverlayView = z.infer<typeof huntOverlayViewSchema>;
type ViewSection = Extract<HuntOverlayView["display"], { kind: "hunt" }>["sections"][number];

const native = (value: string, entry: HuntOverlayEntry) =>
  `${LedgerCurrency.format(value, entry.currency, Math.max(2, new LedgerDecimal(value).decimalPlaces()))} ${entry.currency}`;

const badge = (entry: HuntOverlayEntry) =>
  entry.badge.kind === "none"
    ? null
    : entry.badge.kind === "custom"
      ? entry.badge.label
      : entry.badge.kind === "super"
        ? "Super"
        : "5 scatter";

function card(
  label: string,
  entry: HuntOverlayEntry | null,
  value: string,
  detail: string | null = null,
): HuntOverlayCard {
  return entry
    ? {
        label,
        title: entry.title,
        initial: entry.title.slice(0, 1),
        badge: badge(entry),
        value,
        bet: `Bet ${native(entry.stake, entry)}`,
        detail,
      }
    : { label, title: value, initial: null, badge: null, value: null, bet: null, detail };
}

function section(item: HuntOverlaySection, rowCount: number): ViewSection {
  switch (item.kind) {
    case "opening": {
      const focus = item.focus;
      if (focus.kind !== "opening")
        return {
          kind: "card",
          card: card(
            "Current game",
            null,
            focus.kind === "completed"
              ? "Hunt complete"
              : focus.kind === "archived"
                ? "Hunt archived"
                : "Collecting bonuses",
          ),
        };
      const done = focus.current.result.kind === "opened";
      return {
        kind: "card",
        card: card(
          "Current game",
          focus.current,
          done && !focus.next ? "All bonuses opened" : "Opening bonus",
          focus.next
            ? `Next · ${focus.next.title} · ${native(focus.next.stake, focus.next)}`
            : done
              ? "All payouts recorded"
              : "Last bonus in the opening queue",
        ),
      };
    }
    case "previous-result":
      return {
        kind: "card",
        card: card(
          "Previous win",
          item.entry,
          item.entry
            ? `${native(item.entry.result.payout, item.entry)} · ${BonusHuntFormat.multiplier(item.entry.result.multiplier)}`
            : "Waiting for a result",
        ),
      };
    case "highlights":
      return {
        kind: "pair",
        cards: [
          card(
            "Best win",
            item.bestWin?.entry ?? null,
            item.bestWin
              ? `${BonusHuntFormat.money(item.bestWin.amount, item.bestWin.currency)} ${item.bestWin.currency}`
              : "—",
          ),
          card(
            "Best multiplier",
            item.bestMultiplier,
            item.bestMultiplier
              ? BonusHuntFormat.multiplier(item.bestMultiplier.result.multiplier)
              : "—",
          ),
        ],
      };
    case "games": {
      const scrolling =
        item.scroll.kind !== "fixed" && item.scroll.entries.length > rowCount
          ? item.scroll.entries
          : null;
      // A scrolling lineup starts on its last window, as the overlay does.
      const shown = scrolling
        ? scrolling.slice(Math.max(0, scrolling.length - rowCount))
        : item.rows;
      return {
        kind: "games",
        rows: shown.map((entry) => ({
          position: entry.position,
          title: entry.title,
          badge: badge(entry),
          bet: native(entry.stake, entry),
          payout: entry.result.kind === "opened" ? native(entry.result.payout, entry) : null,
          multiplier:
            entry.result.kind === "opened"
              ? BonusHuntFormat.multiplier(entry.result.multiplier)
              : null,
          current: !scrolling && entry.id === item.currentEntryId,
        })),
        footer: !item.total
          ? "0 bonuses"
          : scrolling
            ? `${item.total} bonuses · ${item.scroll.kind === "results" ? "results" : "collecting"}`
            : `${item.offset + 1}–${item.offset + item.rows.length} of ${item.total} bonuses`,
      };
    }
  }
}

export const HuntOverlayView = {
  build(state: HuntOverlayState, sample: boolean): HuntOverlayView {
    const settings = state.settings;
    const display = state.display;
    return huntOverlayViewSchema.parse({
      sample,
      colors: settings.colors,
      opacity: settings.opacity,
      textScale: settings.textScale,
      rowCount: settings.rowCount,
      display:
        display.kind === "empty"
          ? { kind: "empty" }
          : {
              kind: "hunt",
              title: display.title,
              metrics: display.metrics.map(({ key, value }) => ({
                label: huntOverlayMetricLabels[key],
                value:
                  value.kind === "money"
                    ? BonusHuntFormat.money(value.value, value.currency)
                    : value.kind === "multiplier"
                      ? BonusHuntFormat.multiplier(value.value)
                      : value.kind === "count"
                        ? String(value.value)
                        : value.kind === "estimate-count"
                          ? formatLedgerAmount(value.value, 0)
                          : "—",
              })),
              missingRates: display.missingCurrencies.length
                ? `Missing ${display.missingCurrencies.join(", ")} rates · combined amounts unavailable`
                : null,
              sections: display.sections.map((item) => section(item, settings.rowCount)),
            },
    });
  },
} as const;
