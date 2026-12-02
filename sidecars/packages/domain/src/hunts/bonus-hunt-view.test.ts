import { expect, it } from "bun:test";
import { bonusHuntSchema } from "./bonus-hunt";
import { BonusHuntView } from "./bonus-hunt-view";

const now = "2026-09-19T12:00:00.000Z";
type EntryResult =
  | { kind: "unopened" }
  | { kind: "opened"; payoutUnits: number; recordedAt: string };
type EntryBadge = { kind: "none" } | { kind: "super" };
const entry = (
  id: string,
  stakeUnits: number,
  result: EntryResult,
  badge: EntryBadge = { kind: "none" },
) => ({
  id,
  stakeUnits,
  result,
  badge,
  game: {
    key: "fixture",
    source: "manual",
    title: "Fixture",
    provider: "Provider",
    imageUrl: null,
  },
  currency: "USD",
  note: "",
  collectedAt: now,
  forecast: { kind: "fallback", expectedX: "100" },
});
const hunt = bonusHuntSchema.parse({
  id: "00000000-0000-4000-8000-000000000000",
  profileId: "owner",
  title: "Mixed stakes",
  currency: "USD",
  startTargetUnits: 10_000_000,
  fallbackExpectedX: "100",
  createdAt: now,
  updatedAt: now,
  revision: 3,
  phase: { kind: "opening", currentEntryId: "00000000-0000-4000-8000-000000000002" },
  fx: { asOf: "2026-09-19", quotes: [] },
  entries: [
    entry("00000000-0000-4000-8000-000000000001", 10_000, {
      kind: "opened",
      payoutUnits: 1_000_000,
      recordedAt: now,
    }),
    entry("00000000-0000-4000-8000-000000000002", 20_500, { kind: "unopened" }, { kind: "super" }),
  ],
});

it("formats every amount for display and keeps command identities exact", () => {
  const view = BonusHuntView.build(hunt);
  expect(view).toMatchObject({
    id: hunt.id,
    revision: 3,
    phase: { kind: "opening", currentEntryId: "00000000-0000-4000-8000-000000000002" },
    settings: { startTarget: "1000", fallbackExpectedX: "100" },
    summary: {
      startTarget: "$1,000.00",
      winnings: "$100.00",
      pnl: "−$900.00",
      totalX: "100.00×",
      collected: 2,
      opened: 1,
      remaining: 1,
    },
  });
  expect(view.entries[0]).toMatchObject({
    stake: "$1.00",
    payout: "$100.00",
    multiplier: "100.00×",
  });
  expect(view.entries[1]).toMatchObject({
    stake: "$2.05",
    stakeText: "2.05",
    payout: null,
    badge: "Super",
    opened: false,
  });
});

it("carries each bonus's saved game, badge, native payout and forecast baseline", () => {
  const view = BonusHuntView.build(hunt);
  expect(view.entries[0]).toMatchObject({
    game: { source: "manual", title: "Fixture", provider: "Provider" },
    variant: { kind: "none" },
    convertedStake: "$1.00",
    nativePayout: "$100.00",
    baseline: "Baseline: 100.00× from this hunt's fallback.",
  });
  expect(view.entries[1]).toMatchObject({ variant: { kind: "super" }, nativePayout: null });
  expect(view.rates).toEqual([]);
});

const [first, second, third] = [
  "00000000-0000-4000-8000-00000000000a",
  "00000000-0000-4000-8000-00000000000b",
  "00000000-0000-4000-8000-00000000000c",
];
const mixed = bonusHuntSchema.parse({
  ...hunt,
  currency: "USD",
  phase: { kind: "collecting", resumeEntryId: null },
  fx: {
    asOf: "2026-09-19",
    quotes: [
      {
        provider: "BCRA",
        currency: "ARS",
        date: "2026-09-18",
        usdRate: "1000",
        fetchedAt: now,
      },
    ],
  },
  entries: [
    {
      ...entry(first, 20_000, { kind: "unopened" }, { kind: "super" }),
      game: { key: "z", source: "manual", title: "Zeus", provider: "P", imageUrl: null },
      collectedAt: "2026-09-19T12:02:00.000Z",
    },
    {
      // AR$500 is $0.50 at the saved rate: the smallest stake once converted.
      ...entry(second, 5_000_000, {
        kind: "opened",
        payoutUnits: 100_000_000,
        recordedAt: now,
      }),
      currency: "ARS",
      game: { key: "a", source: "manual", title: "Aztec", provider: "P", imageUrl: null },
      forecast: { kind: "history", expectedX: "42.5", samples: 3, asOf: now },
      collectedAt: "2026-09-19T12:01:00.000Z",
    },
    {
      ...entry(third, 10_000, { kind: "unopened" }),
      game: { key: "m", source: "manual", title: "Medusa", provider: "P", imageUrl: null },
      forecast: { kind: "unavailable" },
      collectedAt: "2026-09-19T12:00:00.000Z",
    },
  ],
});

it("offers the dashboard's opening orders, comparing stakes at the hunt's saved rates", () => {
  const view = BonusHuntView.build(mixed);
  expect(view.orders).toEqual({
    collected: [third, second, first],
    name: [second, third, first],
    stakeAscending: [second, third, first],
    stakeDescending: [first, third, second],
    supersLast: [second, third, first],
  });
  expect(view.entries[1]).toMatchObject({
    stake: "AR$500.00",
    convertedStake: "$0.50",
    payout: "$10.00",
    nativePayout: "AR$10,000.00",
    baseline: "Baseline: 42.50× from 3 matching bonuses in completed hunts.",
  });
  expect(view.entries[2]?.baseline).toBe("No bonus forecast baseline yet.");
  expect(view.rates).toEqual([
    { currency: "ARS", text: "$1 USD = AR$1,000.0000 ARS · BCRA · 2026-09-18" },
  ]);
});

it("withholds stake orders while a bonus's currency has no saved rate", () => {
  const view = BonusHuntView.build(
    bonusHuntSchema.parse({ ...mixed, fx: { asOf: "2026-09-19", quotes: [] } }),
  );
  expect(view.orders.stakeAscending).toBeNull();
  expect(view.orders.stakeDescending).toBeNull();
  expect(view.entries[1]?.convertedStake).toBe("—");
});
