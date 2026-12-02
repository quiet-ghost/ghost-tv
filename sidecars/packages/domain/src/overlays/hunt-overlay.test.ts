import { expect, it } from "bun:test";
import { bonusHuntSchema } from "../hunts/bonus-hunt";
import { HuntOverlay, huntOverlayStateSchema } from "./hunt-overlay";
import { HuntOverlaySettings } from "./hunt-overlay-settings";

const now = "2026-09-20T12:00:00.000Z";
const hunt = bonusHuntSchema.parse({
  id: "00000000-0000-4000-8000-000000000000",
  profileId: "owner",
  title: "Sunday hunt",
  currency: "USD",
  startTargetUnits: 10_000_000,
  fallbackExpectedX: null,
  createdAt: now,
  updatedAt: now,
  revision: 4,
  phase: { kind: "opening", currentEntryId: "00000000-0000-4000-8000-000000000003" },
  lastResultEntryId: "00000000-0000-4000-8000-000000000002",
  fx: { asOf: "2026-09-20", quotes: [] },
  entries: [100, 400, null].map((payout, index) => ({
    id: `00000000-0000-4000-8000-${String(index + 1).padStart(12, "0")}`,
    game: {
      key: `private-key-${index}`,
      source: "manual",
      title: `Game ${index + 1}`,
      provider: "Provider",
      imageUrl: null,
    },
    currency: "USD",
    stakeUnits: index === 0 ? 10_000 : 20_000,
    badge: { kind: "none" },
    note: "private-note",
    collectedAt: now,
    forecast: { kind: "history", expectedX: "100", samples: 99, asOf: now },
    result:
      payout === null
        ? { kind: "unopened" }
        : { kind: "opened", payoutUnits: payout * 10_000, recordedAt: now },
  })),
});

it("projects exact hunt figures, current game, and latest result without private aggregate data", () => {
  const state = HuntOverlay.project({
    revision: 2,
    settings: HuntOverlaySettings.defaults(),
    hunt,
  });
  expect(huntOverlayStateSchema.safeParse(state).success).toBe(true);
  if (state.display.kind !== "hunt") throw new Error("Expected visible hunt");
  expect(state.display.metrics).toContainEqual({
    key: "winnings",
    value: { kind: "money", value: "500.0000", currency: "USD" },
  });
  expect(state.display.metrics).toContainEqual({
    key: "run-average-x",
    value: { kind: "multiplier", value: "150.0000" },
  });
  expect(state.display.metrics).toContainEqual({
    key: "required-x",
    value: { kind: "multiplier", value: "250.0000" },
  });
  expect(state.display.sections.find((section) => section.kind === "opening")).toMatchObject({
    focus: { kind: "opening", current: { title: "Game 3" }, next: null },
  });
  expect(
    state.display.sections.find((section) => section.kind === "previous-result"),
  ).toMatchObject({ entry: { title: "Game 2", result: { kind: "opened", payout: "400.0000" } } });
  const serialized = JSON.stringify(state);
  for (const privateValue of [
    "private-note",
    "private-key",
    "profileId",
    "recordedAt",
    "samples",
    "quotes",
    "fallbackExpectedX",
  ])
    expect(serialized).not.toContain(privateValue);
});

it("omits hidden sections and metrics, preserves native multipliers when FX is missing", () => {
  const settings = HuntOverlaySettings.schema.parse({
    ...HuntOverlaySettings.defaults(),
    metrics: ["winnings", "run-average-x"],
    sections: [],
  });
  const state = HuntOverlay.project({ revision: 0, settings, hunt: { ...hunt, currency: "ARS" } });
  if (state.display.kind !== "hunt") throw new Error("Expected visible hunt");
  expect(state.display.sections).toEqual([]);
  expect(state.display.metrics).toEqual([
    { key: "winnings", value: { kind: "unavailable", reason: "missing-rates" } },
    { key: "run-average-x", value: { kind: "multiplier", value: "150.0000" } },
  ]);
  expect(state.display.missingCurrencies).toEqual(["ARS"]);
});

it("keeps zero results distinct from unopened and leaves completed required averages unavailable", () => {
  const completed = bonusHuntSchema.parse({
    ...hunt,
    phase: { kind: "completed", closedAt: now },
    entries: hunt.entries.map((entry) => ({
      ...entry,
      result: { kind: "opened", payoutUnits: 0, recordedAt: now },
    })),
  });
  const state = HuntOverlay.project({
    revision: 0,
    settings: HuntOverlaySettings.defaults(),
    hunt: completed,
  });
  if (state.display.kind !== "hunt") throw new Error("Expected visible hunt");
  expect(state.display.metrics).toContainEqual({
    key: "required-x",
    value: { kind: "unavailable", reason: "no-remaining" },
  });
  expect(
    state.display.sections.find((section) => section.kind === "previous-result"),
  ).toMatchObject({
    entry: { result: { kind: "opened", payout: "0.0000", multiplier: "0.0000" } },
  });
  expect(
    HuntOverlay.project({ revision: 1, settings: HuntOverlaySettings.defaults(), hunt: null })
      .display,
  ).toEqual({ kind: "empty" });
});

it("supplies a display-only collection lineup for scrolling and locks the opening window to its current bonus", () => {
  const template = hunt.entries[0];
  if (!template) throw new Error("Missing lineup fixture");
  const entries = Array.from({ length: 8 }, (_, index) => ({
    ...template,
    id: `00000000-0000-4000-8000-${String(index + 1).padStart(12, "0")}`,
    game: { ...template.game, title: `Queue ${index + 1}` },
    result: { kind: "unopened" as const },
  }));
  const collection = bonusHuntSchema.parse({
    ...hunt,
    entries,
    lastResultEntryId: null,
    phase: { kind: "collecting" },
  });
  const settings = { ...HuntOverlaySettings.defaults(), rowCount: 3 };
  const preview = HuntOverlay.project({ revision: 0, settings, hunt: collection });
  if (preview.display.kind !== "hunt") throw new Error("Missing collecting display");
  const games = preview.display.sections.find((section) => section.kind === "games");
  if (!games || games.kind !== "games") throw new Error("Missing game section");
  expect(games.rows).toHaveLength(3);
  expect(games.scroll.kind).toBe("collecting");
  if (games.scroll.kind !== "collecting") throw new Error("Collecting lineup is not scrollable");
  expect(games.scroll.entries.map((entry) => entry.position)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  expect(JSON.stringify(games.scroll)).not.toContain("private-note");
  expect(JSON.stringify(games.scroll)).not.toContain("forecast");
  const current = entries[4];
  if (!current) throw new Error("Missing selected opening entry");
  const opening = HuntOverlay.project({
    revision: 0,
    settings,
    hunt: bonusHuntSchema.parse({
      ...collection,
      phase: { kind: "opening", currentEntryId: current.id },
    }),
  });
  if (opening.display.kind !== "hunt") throw new Error("Missing opening display");
  const locked = opening.display.sections.find((section) => section.kind === "games");
  if (!locked || locked.kind !== "games") throw new Error("Missing locked game section");
  expect(locked.scroll).toEqual({ kind: "fixed" });
  expect(locked.currentEntryId).toBe(current.id);
  expect(locked.rows.map((entry) => entry.position)).toEqual([4, 5, 6]);
});
