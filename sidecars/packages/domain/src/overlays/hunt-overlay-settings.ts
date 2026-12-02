import { z } from "zod";

/** Only explicit hunt statistics can be published by the browser source. */
export const huntOverlayMetricSchema = z.enum([
  "start-cost",
  "winnings",
  "total",
  "remaining",
  "run-average-x",
  "required-x",
  "opened",
  "pnl",
  "break-even",
  "current-average",
  "required-average",
  "total-x",
  "lowest-x",
  "projected-winnings",
  "projected-pnl",
  "additional-bonuses",
]);
/** Source sections are bounded presentation choices, never executable customization. */
export const huntOverlaySectionKeySchema = z.enum([
  "opening",
  "previous-result",
  "highlights",
  "games",
]);
/** Public labels include the units and distinguish estimates from recorded results. */
export const huntOverlayMetricLabels = {
  "start-cost": "Start cost",
  winnings: "Winnings",
  total: "Total bonuses",
  remaining: "Remaining bonuses",
  "run-average-x": "Run average",
  "required-x": "Required average",
  opened: "Opened bonuses",
  pnl: "Hunt PnL",
  "break-even": "Still needed",
  "current-average": "Average win",
  "required-average": "Required win",
  "total-x": "Cumulative X",
  "lowest-x": "Lowest multiplier",
  "projected-winnings": "Estimated winnings",
  "projected-pnl": "Estimated PnL",
  "additional-bonuses": "Estimated extra bonuses",
} as const;
/** Section names are shared by the owner controls and public renderer. */
export const huntOverlaySectionLabels = {
  opening: "Current / next game",
  "previous-result": "Previous win",
  highlights: "Best win / multiplier",
  games: "Game list",
} as const;

const color = z.string().regex(/^#[\da-f]{6}$/i, "Choose a six-digit hex color.");
const settingsSchema = z.strictObject({
  colors: z.strictObject({
    background: color,
    panel: color,
    text: color,
    muted: color,
    accent: color,
  }),
  opacity: z.number().min(0).max(1),
  textScale: z.number().min(0.8).max(1.3),
  rowCount: z.number().int().min(3).max(12),
  metrics: z
    .array(huntOverlayMetricSchema)
    .max(16)
    .refine((items) => new Set(items).size === items.length, "Choose each statistic once."),
  sections: z
    .array(huntOverlaySectionKeySchema)
    .max(4)
    .refine((items) => new Set(items).size === items.length, "Choose each section once."),
});
/** Durable source appearance is independent of hunt and credential lifecycles. */
export type HuntOverlaySettings = z.infer<typeof settingsSchema>;
/** Fresh defaults prevent one owner's draft from mutating another owner's appearance. */
export const HuntOverlaySettings = {
  schema: settingsSchema,
  defaults(): HuntOverlaySettings {
    return {
      colors: {
        background: "#191724",
        panel: "#1f1d2e",
        text: "#e0def4",
        muted: "#908caa",
        accent: "#c4a7e7",
      },
      opacity: 0.96,
      textScale: 1,
      rowCount: 4,
      metrics: ["start-cost", "winnings", "total", "remaining", "run-average-x", "required-x"],
      sections: ["opening", "previous-result", "highlights", "games"],
    };
  },
} as const;
