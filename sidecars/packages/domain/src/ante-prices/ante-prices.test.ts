import { expect, it } from "bun:test";
import { AntePrices, anteOptionSchema, antePriceEvidenceSchema } from "./ante-prices";
import { antePriceEvidence } from "../reference-data/ante-prices/ante-price-evidence";

it("prices each ante against the original stake with exact decimal arithmetic", () => {
  const stake = AntePrices.stake(".85");
  expect(stake.ok).toBe(true);
  if (!stake.ok) return;
  const first = anteOptionSchema.parse({ label: "Boost", multiplier: "3" });
  const second = anteOptionSchema.parse({ label: "Enhanced boost", multiplier: "5" });
  expect(AntePrices.price(stake.value, first)).toEqual({ ok: true, value: "2.5500" });
  expect(AntePrices.price(stake.value, second)).toEqual({ ok: true, value: "4.2500" });
});

it("joins evidence by exact slug, ranks sourced games before pagination, and preserves all priced modes", () => {
  const evidence = antePriceEvidenceSchema.parse({
    slug: "fixture-reviewed-game",
    title: "Reviewed Game",
    provider: "Fixture",
    pricing: {
      kind: "documented",
      coverage: "complete",
      options: [
        { label: "Ante", multiplier: "1.25" },
        { label: "Super Spin 1", multiplier: "20" },
        { label: "Super Spin 2", multiplier: "100" },
      ],
      source: {
        label: "Synthetic game rules",
        kind: "provider",
        url: "https://example.com/rules",
        checkedOn: "2026-09-21",
        quote: "Synthetic cost fixture: 1.25x, 20x, and 100x the base stake.",
      },
      note: "Synthetic inventory; no real game pricing is asserted.",
    },
  });
  const inventory = {
    items: [
      ...Array.from({ length: 60 }, (_, index) => ({ slug: `aaa-game-${index}`, game: null })),
      { slug: "other-reviewed-game", game: null },
      { slug: "fixture-reviewed-game", game: null },
    ],
    refreshedAt: null,
  };
  const first = AntePrices.page(inventory, [evidence], { query: "", provider: "", page: 1 }, []);
  expect(first.documentedCount).toBe(1);
  expect(first.items).toHaveLength(60);
  expect(first.items[0]?.pricing).toEqual(evidence.pricing);
  expect(first.columnCount).toBe(3);
  expect(
    AntePrices.page(inventory, [evidence], { query: "", provider: "", page: 2 }, []).columnCount,
  ).toBe(3);
  const search = AntePrices.page(
    inventory,
    [evidence],
    { query: "REVIEWED GAME", provider: "", page: 9 },
    [],
  );
  expect(search.page).toBe(1);
  expect(search.total).toBe(2);
  expect(search.items[1]?.pricing).toEqual({ kind: "unknown" });
  const removed = AntePrices.page(
    { items: [], refreshedAt: null },
    [evidence],
    {
      query: "",
      provider: "",
      page: 1,
    },
    [],
  );
  expect(removed.documentedCount).toBe(0);
  expect(removed.items).toHaveLength(0);
});

it("distinguishes absent modes in complete evidence from undocumented gaps and counts verified no-mode games", () => {
  const source = {
    label: "Synthetic checked configuration",
    kind: "provider",
    url: "https://example.com/rules",
    checkedOn: "2026-09-21",
    quote: "Synthetic fixture enumerates every recurring mode.",
  };
  const partial = antePriceEvidenceSchema.parse({
    slug: "fixture-partial",
    title: "Partial",
    provider: "Fixture",
    pricing: {
      kind: "documented",
      options: [{ label: "Ante", multiplier: "2" }],
      source,
      note: "",
    },
  });
  const complete = antePriceEvidenceSchema.parse({
    ...partial,
    slug: "fixture-complete",
    title: "Complete",
    pricing: { ...partial.pricing, coverage: "complete" },
  });
  const none = antePriceEvidenceSchema.parse({
    slug: "fixture-none",
    title: "None",
    provider: "Fixture",
    pricing: { kind: "none", source, note: "No recurring modes in the checked fixture." },
  });
  expect(AntePrices.mode(partial.pricing, 0)).toEqual({
    kind: "priced",
    option: { label: "Ante", multiplier: "2" },
  });
  expect(AntePrices.mode(partial.pricing, 1)).toEqual({
    kind: "undocumented",
    label: null,
    reason: "",
  });
  expect(AntePrices.mode(complete.pricing, 1)).toEqual({ kind: "not_available" });
  expect(AntePrices.mode(none.pricing, 0)).toEqual({ kind: "not_available" });
  expect(AntePrices.mode({ kind: "unknown" }, 0)).toEqual({
    kind: "undocumented",
    label: null,
    reason: "",
  });
  const namedUnknown = antePriceEvidenceSchema.parse({
    ...complete,
    pricing: {
      ...complete.pricing,
      options: [],
      unpricedModes: [{ label: "Extra Spin", reason: "Rules name the mode but omit its cost." }],
    },
  });
  expect(AntePrices.mode(namedUnknown.pricing, 0)).toEqual({
    kind: "undocumented",
    label: "Extra Spin",
    reason: "Rules name the mode but omit its cost.",
  });
  expect(AntePrices.mode(namedUnknown.pricing, 1)).toEqual({ kind: "not_available" });
  const page = AntePrices.page(
    {
      items: [
        { slug: partial.slug, game: null },
        { slug: complete.slug, game: null },
        { slug: none.slug, game: null },
        { slug: "fixture-unknown", game: null },
      ],
      refreshedAt: null,
    },
    [partial, complete, none],
    { query: "", provider: "", page: 1 },
    [],
  );
  expect(page.documentedCount).toBe(2);
  expect(page.noModesCount).toBe(1);
  expect(page.items[2]?.pricing.kind).toBe("none");
  expect(page.items[3]?.pricing.kind).toBe("unknown");
});

it("keeps fractional ante surcharges exact and rejects unsupported stakes rather than rounding", () => {
  const option = anteOptionSchema.parse({ label: "Double Chance", multiplier: "1.25" });
  const stake = AntePrices.stake("1.2344");
  expect(stake.ok).toBe(true);
  if (!stake.ok) return;
  expect(AntePrices.price(stake.value, option)).toEqual({ ok: true, value: "1.5430" });
  for (const input of ["0", "-1", ".", "1e3", "1,000", "0.00001", "900719925475"])
    expect(AntePrices.stake(input).ok).toBe(false);
  for (const input of [".0001", "900719925474.0991"]) {
    const parsed = AntePrices.stake(input);
    expect(parsed.ok).toBe(true);
    if (parsed.ok) expect(AntePrices.price(parsed.value, option).ok).toBe(false);
  }
});

it("ships no ante evidence: prices come in a separate data pack", () => {
  expect(antePriceEvidence).toEqual([]);
});

it("keeps a game with only named, unpriced modes out of both the priced and N/A counts", () => {
  const named = antePriceEvidenceSchema.parse({
    slug: "fixture-named-only",
    title: "Named Only",
    provider: "Fixture",
    pricing: {
      kind: "documented",
      coverage: "complete",
      options: [],
      unpricedModes: [
        { label: "Reel Respin", reason: "Priced by game state, not a fixed multiple." },
      ],
      source: {
        label: "Synthetic game rules",
        kind: "provider",
        url: "https://example.com/rules",
        checkedOn: "2026-09-21",
        quote: "Synthetic fixture names one mode without a fixed cost.",
      },
      note: "Synthetic.",
    },
  });
  const page = AntePrices.page(
    {
      items: [
        { slug: named.slug, game: null },
        { slug: "fixture-unreviewed", game: null },
      ],
      refreshedAt: null,
    },
    [named],
    { query: "", provider: "", page: 1 },
    [],
  );
  expect(page.documentedCount).toBe(0);
  expect(page.noModesCount).toBe(0);
  expect(page.evidenceCount).toBe(1);
  expect(page.columnCount).toBe(2);
  expect(page.items[0]?.pricing.kind).toBe("documented");
  expect(page.items[1]?.pricing).toEqual({ kind: "unknown" });
});
