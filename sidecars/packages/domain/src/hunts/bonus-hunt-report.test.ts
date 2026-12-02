import { expect, it } from "bun:test";
import { bonusHuntSchema } from "./bonus-hunt";
import { BonusHuntReport } from "./bonus-hunt-report";
import { BonusHuntCommand } from "./bonus-hunt-command";
import { moneyUnitsSchema } from "../bet-money";

const now = "2026-09-19T12:00:00.000Z";
const huntInput = {
  id: "00000000-0000-4000-8000-000000000000",
  profileId: "owner",
  title: "Mixed stakes",
  currency: "USD",
  startTargetUnits: 10_000_000,
  fallbackExpectedX: "100",
  createdAt: now,
  updatedAt: now,
  revision: 0,
  phase: { kind: "collecting" },
  fx: { asOf: "2026-09-19", quotes: [] },
};
const entries = [
  {
    id: "00000000-0000-4000-8000-000000000001",
    stakeUnits: 10_000,
    result: { kind: "opened", payoutUnits: 1_000_000, recordedAt: now },
  },
  {
    id: "00000000-0000-4000-8000-000000000002",
    stakeUnits: 20_000,
    result: { kind: "opened", payoutUnits: 4_000_000, recordedAt: now },
  },
  { id: "00000000-0000-4000-8000-000000000003", stakeUnits: 20_000, result: { kind: "unopened" } },
].map((entry) => ({
  ...entry,
  game: {
    key: "fixture",
    source: "manual",
    title: "Fixture",
    provider: "Provider",
    imageUrl: null,
  },
  currency: "USD",
  badge: { kind: "none" },
  note: "",
  collectedAt: now,
  forecast: { kind: "fallback", expectedX: "100" },
}));

it("separates descriptive bonus averages from remaining stake-weighted break-even", () => {
  const report = BonusHuntReport.build(bonusHuntSchema.parse({ ...huntInput, entries }));
  expect(report).toMatchObject({
    opened: 2,
    remaining: 1,
    winnings: "500.0000",
    pnl: "-500.0000",
    currentAverage: "250.0000",
    totalX: "300.0000",
    currentAverageX: "150.0000",
    requiredX: "250.0000",
    projectedWinnings: "700.0000",
    additionalBonuses: "2",
  });
});

it("converts a USD bonus to ARS with the same factor for stake and payout", () => {
  const entry = entries[0];
  if (!entry) throw new Error("Missing test bonus");
  const hunt = bonusHuntSchema.parse({
    ...huntInput,
    currency: "ARS",
    startTargetUnits: 20_000_000,
    entries: [
      {
        ...entry,
        stakeUnits: 2000,
        result: { kind: "opened", payoutUnits: 300_000, recordedAt: now },
      },
    ],
    fx: {
      asOf: "2026-09-19",
      quotes: [
        { provider: "BCRA", currency: "ARS", date: "2026-09-18", usdRate: "1000", fetchedAt: now },
      ],
    },
  });
  const report = BonusHuntReport.build(hunt);
  expect(report.winnings).toBe("30000.0000");
  expect(report.rows[0]).toMatchObject({ stake: "200", payout: "30000", multiplier: "150.0000" });
  expect(report.requiredX).toBeNull();
  const missing = BonusHuntReport.build({ ...hunt, fx: { ...hunt.fx, quotes: [] } });
  expect(missing.winnings).toBeNull();
  expect(missing.rows[0]?.multiplier).toBe("150.0000");
  expect(missing.missingCurrencies).toEqual(["ARS"]);
});

it("selects multiplier extrema before display rounding", () => {
  const first = entries[0];
  const second = entries[1];
  if (!first || !second) throw new Error("Missing extrema fixtures");
  const report = BonusHuntReport.build(
    bonusHuntSchema.parse({
      ...huntInput,
      entries: [
        {
          ...first,
          stakeUnits: 100_000,
          result: { kind: "opened", payoutUnits: 100_004, recordedAt: now },
        },
        {
          ...second,
          stakeUnits: 100_000,
          result: { kind: "opened", payoutUnits: 100_003, recordedAt: now },
        },
      ],
    }),
  );
  expect(report.highestMultiplier?.entryId).toBe(first.id);
  expect(report.lowestMultiplier?.entryId).toBe(second.id);
});

it("reorders an opening hunt without changing its current bonus or recorded results", () => {
  const current = entries[2]?.id;
  if (!current) throw new Error("Missing current bonus fixture");
  const hunt = bonusHuntSchema.parse({
    ...huntInput,
    entries,
    phase: { kind: "opening", currentEntryId: current },
  });
  const reordered = [
    current,
    ...hunt.entries.filter((entry) => entry.id !== current).map((entry) => entry.id),
  ];
  const result = BonusHuntCommand.apply(
    hunt,
    { kind: "order", entryIds: reordered },
    now,
    hunt.id,
    { kind: "unavailable" },
  );
  expect(result.ok).toBe(true);
  if (!result.ok) throw new Error(result.error.message);
  expect(result.value.phase).toEqual({ kind: "opening", currentEntryId: current });
  expect(result.value.entries.map((entry) => entry.id)).toEqual(reordered);
  expect(BonusHuntReport.build(result.value)).toMatchObject({
    winnings: "500.0000",
    opened: 2,
    remaining: 1,
  });
});

it("corrects a payout without jumping to an earlier unopened bonus", () => {
  const first = entries[0]?.id;
  const current = entries[2]?.id;
  if (!first || !current) throw new Error("Missing correction fixtures");
  const hunt = bonusHuntSchema.parse({
    ...huntInput,
    entries: entries.map((entry, index) =>
      index === 1 ? { ...entry, result: { kind: "unopened" } } : entry,
    ),
    phase: { kind: "opening", currentEntryId: current },
  });
  const result = BonusHuntCommand.apply(
    hunt,
    { kind: "payout", entryId: first, payout: moneyUnitsSchema.parse(123_456) },
    now,
    hunt.id,
    { kind: "unavailable" },
  );
  if (!result.ok) throw new Error(result.error.message);
  expect(result.value.phase).toEqual(hunt.phase);
  expect(BonusHuntReport.build(result.value)).toMatchObject({
    winnings: "12.3456",
    opened: 1,
    remaining: 2,
  });
});

it("tracks the latest saved result through zero corrections and queue changes", () => {
  const first = entries[0]?.id;
  const current = entries[2]?.id;
  if (!first || !current) throw new Error("Missing result fixtures");
  const hunt = bonusHuntSchema.parse({
    ...huntInput,
    entries,
    phase: { kind: "opening", currentEntryId: current },
  });
  expect(hunt.lastResultEntryId).toBeNull();
  const command = (input: Parameters<typeof BonusHuntCommand.apply>[1]) => {
    const result = BonusHuntCommand.apply(hunt, input, now, hunt.id, { kind: "unavailable" });
    if (!result.ok) throw new Error(result.error.message);
    return result.value;
  };
  const corrected = command({ kind: "payout", entryId: first, payout: moneyUnitsSchema.parse(0) });
  expect(corrected.lastResultEntryId).toBe(first);
  expect(corrected.phase).toEqual({ kind: "opening", currentEntryId: current });
  const reordered = BonusHuntCommand.apply(
    corrected,
    { kind: "order", entryIds: corrected.entries.map((entry) => entry.id).toReversed() },
    now,
    hunt.id,
    { kind: "unavailable" },
  );
  if (!reordered.ok) throw new Error(reordered.error.message);
  expect(reordered.value.lastResultEntryId).toBe(first);
  expect(BonusHuntReport.build(reordered.value).winnings).toBe("400.0000");
  expect(bonusHuntSchema.safeParse({ ...hunt, lastResultEntryId: current }).success).toBe(false);
});
