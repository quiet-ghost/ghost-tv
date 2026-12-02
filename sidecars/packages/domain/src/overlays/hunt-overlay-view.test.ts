import { expect, it } from "bun:test";
import { createHuntOverlayPreview } from "./hunt-overlay-sample";
import { HuntOverlaySettings } from "./hunt-overlay-settings";
import { HuntOverlayView } from "./hunt-overlay-view";

it("words and formats the overlay exactly as the browser source does", () => {
  const view = HuntOverlayView.build(
    createHuntOverlayPreview(HuntOverlaySettings.defaults()),
    true,
  );
  if (view.display.kind !== "hunt") throw new Error("expected a hunt");
  expect(view.sample).toBe(true);
  expect(view.display.metrics.map((metric) => metric.label)).toEqual([
    "Start cost",
    "Winnings",
    "Total bonuses",
    "Remaining bonuses",
    "Run average",
    "Required average",
  ]);
  expect(view.display.metrics[1]?.value).toBe("$180.00");
  const [opening, previous, highlights, games] = view.display.sections;
  expect(opening).toMatchObject({
    kind: "card",
    card: {
      label: "Current game",
      title: "Sweet Bonanza",
      initial: "S",
      value: "Opening bonus",
      bet: "Bet $1.00 USD",
      detail: "Next · The Dog House · $1.50 USD",
    },
  });
  expect(previous).toMatchObject({
    kind: "card",
    card: { label: "Previous win", title: "Gates of Olympus", value: "$180.00 USD · 360.00×" },
  });
  expect(highlights?.kind).toBe("pair");
  expect(games).toMatchObject({ kind: "games", footer: "1–4 of 4 bonuses" });
  if (games?.kind !== "games") throw new Error("expected games");
  expect(games.rows[1]).toMatchObject({ position: 2, current: true, payout: null });
  expect(games.rows[0]).toMatchObject({ payout: "$180.00 USD", multiplier: "360.00×" });
});
