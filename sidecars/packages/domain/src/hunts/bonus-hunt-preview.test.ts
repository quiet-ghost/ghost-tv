import { expect, it } from "bun:test";
import { bonusHuntSchema } from "./bonus-hunt";
import { BonusHuntPreview } from "./bonus-hunt-preview";

const now = "2026-09-19T12:00:00.000Z";
const usd = "00000000-0000-4000-8000-000000000001";
const ars = "00000000-0000-4000-8000-000000000002";
const game = { key: "g", source: "manual", title: "Game", provider: "P", imageUrl: null };
const entry = (id: string, currency: string, stakeUnits: number) => ({
  id,
  game,
  currency,
  stakeUnits,
  badge: { kind: "none" },
  note: "",
  collectedAt: now,
  result: { kind: "unopened" },
  forecast: { kind: "unavailable" },
});
const quote = {
  provider: "BCRA",
  currency: "ARS",
  date: "2026-09-18",
  usdRate: "1000",
  fetchedAt: now,
};
const hunt = (quotes: (typeof quote)[]) =>
  bonusHuntSchema.parse({
    id: "00000000-0000-4000-8000-000000000000",
    profileId: "owner",
    title: "Preview",
    currency: "USD",
    startTargetUnits: 10_000_000,
    fallbackExpectedX: null,
    createdAt: now,
    updatedAt: now,
    revision: 1,
    phase: { kind: "opening", currentEntryId: usd },
    fx: { asOf: "2026-09-19", quotes },
    entries: [entry(usd, "USD", 4_000), entry(ars, "ARS", 4_000_000)],
  });

it("values a typed stake in another currency at the hunt's saved rate", () => {
  expect(
    BonusHuntPreview.build(hunt([quote]), { kind: "stake", currency: "ARS", amount: " 400 " }),
  ).toEqual({ ok: true, value: { multiplier: null, conversion: "$0.40 · saved hunt rate" } });
  expect(
    BonusHuntPreview.build(hunt([quote]), { kind: "stake", currency: "USD", amount: "1" }),
  ).toEqual({ ok: true, value: { multiplier: null, conversion: null } });
});

it("says a rate will be loaded when the stake cannot be valued yet", () => {
  for (const [quotes, amount] of [
    [[], "400"],
    [[quote], "4.00001"],
  ] as const)
    expect(
      BonusHuntPreview.build(hunt([...quotes]), { kind: "stake", currency: "ARS", amount }),
    ).toEqual({
      ok: true,
      value: {
        multiplier: null,
        conversion: "A reference rate will be loaded for ARS → USD when saved.",
      },
    });
});

it("shows a typed payout's multiplier and its value in the hunt's currency", () => {
  expect(
    BonusHuntPreview.build(hunt([quote]), { kind: "payout", entryId: usd, amount: "50" }),
  ).toEqual({ ok: true, value: { multiplier: "125.00×", conversion: null } });
  expect(
    BonusHuntPreview.build(hunt([quote]), { kind: "payout", entryId: ars, amount: "12000" }),
  ).toEqual({
    ok: true,
    value: { multiplier: "30.00×", conversion: "$12.00 at the saved hunt rate" },
  });
  expect(BonusHuntPreview.build(hunt([]), { kind: "payout", entryId: ars, amount: "" })).toEqual({
    ok: true,
    value: { multiplier: "—", conversion: "Payout will be valued in USD." },
  });
});

it("refuses a bonus that is not in the hunt", () => {
  const result = BonusHuntPreview.build(hunt([quote]), {
    kind: "payout",
    entryId: "00000000-0000-4000-8000-000000000009",
    amount: "1",
  });
  expect(result.ok ? null : result.error.code).toBe("not_found");
});
