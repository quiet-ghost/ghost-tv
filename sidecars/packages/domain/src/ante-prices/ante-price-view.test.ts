import { expect, it } from "bun:test";
import { AntePriceView, antePriceViewSchema } from "./ante-price-view";
import { AntePrices, antePriceEvidenceSchema } from "./ante-prices";
import type { AntePriceEvidence } from "./ante-prices";

const source = {
  label: "Synthetic game rules",
  kind: "provider",
  url: "https://example.com/rules",
  checkedOn: "2026-09-21",
  quote: "Synthetic cost fixture.",
} as const;

const evidence: AntePriceEvidence[] = [
  antePriceEvidenceSchema.parse({
    slug: "fixture-priced-game",
    title: "Priced Game",
    provider: "Fixture",
    pricing: {
      kind: "documented",
      coverage: "partial",
      options: [
        { label: "Ante", multiplier: "1.25" },
        { label: "Super Spin", multiplier: "100" },
      ],
      source,
      note: "Synthetic.",
    },
  }),
  antePriceEvidenceSchema.parse({
    slug: "fixture-plain-game",
    title: "Plain Game",
    provider: "Fixture",
    pricing: { kind: "none", source, note: "Synthetic." },
  }),
];

const page = AntePrices.page(
  {
    items: [
      { slug: "fixture-priced-game", game: null },
      { slug: "fixture-plain-game", game: null },
      { slug: "fixture-unknown-game", game: null },
    ],
    refreshedAt: "2026-09-21T12:00:00.000Z",
  },
  evidence,
  { query: "", provider: "", page: 1 },
  [],
);

it("prices every documented mode from the stake in the chosen currency, keeping every significant digit", () => {
  const view = antePriceViewSchema.parse(
    AntePriceView.build(page, { stake: ".85", currency: "ARS" }),
  );
  expect(view.stake).toEqual({ kind: "valid", text: "AR$0.85" });
  // Partial coverage adds one column for the modes not yet verified.
  expect(view.columns).toEqual(["Boost 1 · ARS", "Boost 2 · ARS", "Boost 3 · ARS"]);
  const [priced, plain, unknown] = view.rows;
  expect(priced?.evidence).toBe("priced");
  expect(priced?.multipliers).toBe("1.25× / 100×");
  expect(priced?.cells).toEqual([
    { kind: "priced", label: "Ante", price: { kind: "shown", text: "AR$1.0625" } },
    { kind: "priced", label: "Super Spin", price: { kind: "shown", text: "AR$85.00" } },
    { kind: "undocumented", label: null, reason: "" },
  ]);
  expect(priced?.url).toBe("https://rainbet.com/casino/slots/fixture-priced-game");
  expect(plain?.multipliers).toBe("N/A");
  expect(plain?.cells.every((cell) => cell.kind === "not-available")).toBe(true);
  expect(unknown?.evidence).toBe("undocumented");
  expect(unknown?.title).toBe("Fixture Unknown Game");
  expect(view.summary).toBe("1 priced · 1 without boosts · 1 Undocumented · 3 indexed games");
  expect(view.matches).toBe("Reviewed games first · 3 matches");
  expect(view.pages).toBe(1);
});

it("keeps the table but prices nothing when the stake is unusable or a price leaves the supported range", () => {
  const invalid = AntePriceView.build(page, { stake: "0", currency: "USD" });
  expect(invalid.stake.kind).toBe("invalid");
  expect(invalid.rows[0]?.cells[0]).toEqual({
    kind: "priced",
    label: "Ante",
    price: { kind: "no-stake" },
  });
  const huge = AntePriceView.build(page, { stake: "900000000000", currency: "USD" });
  expect(huge.stake.kind).toBe("valid");
  expect(huge.rows[0]?.cells[1]).toMatchObject({ price: { kind: "out-of-range" } });
});

it("says ante prices come in a data pack when no evidence is loaded, still listing every indexed game", () => {
  const unpriced = AntePrices.page(
    {
      items: [
        { slug: "fixture-priced-game", game: null },
        { slug: "fixture-unknown-game", game: null },
      ],
      refreshedAt: null,
    },
    [],
    { query: "", provider: "", page: 1 },
    [],
  );
  const view = AntePriceView.build(unpriced, { stake: "1", currency: "USD" });
  expect(view.summary).toBe("Ante prices come in a data pack (coming later) · 2 indexed games");
  expect(view.rows.map((row) => row.evidence)).toEqual(["undocumented", "undocumented"]);
});

it("explains an empty table by whether the catalog has games yet", () => {
  const empty = AntePrices.page(
    { items: [], refreshedAt: null },
    evidence,
    { query: "", provider: "", page: 1 },
    [],
  );
  expect(AntePriceView.build(empty, { stake: "1", currency: "USD" }).empty).toBe(
    "No indexed games yet. Refresh the catalog to load Rainbet slots.",
  );
  expect(AntePriceView.build(page, { stake: "1", currency: "USD" }).empty).toBe(
    "No matching games. Try another name or provider.",
  );
});
