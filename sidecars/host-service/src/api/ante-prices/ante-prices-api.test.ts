import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import {
  antePriceEvidenceSchema,
  antePricePageSchema,
} from "@ghost-stream/domain/ante-prices/ante-prices.ts";
import type { AntePriceEvidence } from "@ghost-stream/domain/ante-prices/ante-prices.ts";
import { antePriceViewSchema } from "@ghost-stream/domain/ante-prices/ante-price-view.ts";
import { GameProvider } from "@ghost-stream/domain/catalog/game-provider.ts";
import { bonusGameSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("filters providers across the entire index and returns cached covers without resolving every game", async () => {
  const database = createLocalLedger(":memory:");
  let detailRequests = 0;
  const slugs = [
    ...Array.from({ length: 80 }, (_, index) => `other-studio-slot-${index}`),
    "studio-one-moon-light",
    "studio-one-moon-shadow",
    "studio-one-extra-moon",
    "unknown-maker-slot",
  ];
  await database.ledger.catalog.refresh(slugs, "2026-09-21T12:00:00Z");
  const game = bonusGameSchema.parse({
    key: "rainbet:1",
    source: "catalog",
    title: "Moon Light",
    provider: "Studio One",
    imageUrl: "https://assets.rbgcdn.com/moon-light.webp",
  });
  await database.ledger.catalog.resolve("studio-one-moon-light", game);
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(member()),
    now: () => new Date("2026-09-21T12:00:00Z"),
    catalogSource: {
      index: async () => LedgerResult.ok(slugs),
      providers: async () =>
        LedgerResult.ok(
          ["Other Studio", "Studio One", "Studio One Extra"].map(GameProvider.fromName),
        ),
      game: async () => {
        detailRequests += 1;
        return LedgerResult.error(
          "catalog_unavailable",
          "Only visible covers should request details",
        );
      },
    },
  });
  try {
    const response = await app.request("/api/ante-prices?provider=Studio%20One&query=moon&page=9");
    expect(response.status).toBe(200);
    const page = antePricePageSchema.parse(await response.json());
    expect(page.items.map((entry) => entry.slug)).toEqual([
      "studio-one-moon-light",
      "studio-one-moon-shadow",
    ]);
    expect(page.items[0]?.game).toEqual(game);
    expect(page.items[1]?.title).toBe("moon shadow");
    expect(page.items.every((entry) => entry.provider === "Studio One")).toBe(true);
    expect(page.providers).toEqual([
      "Other Studio",
      "Studio One",
      "Studio One Extra",
      "Unclassified",
    ]);
    expect(page.page).toBe(1);
    expect(page.catalogSize).toBe(84);
    expect(detailRequests).toBe(0);
  } finally {
    database.close();
  }
});

const source = {
  label: "Synthetic game rules",
  kind: "provider",
  url: "https://example.com/rules",
  checkedOn: "2026-09-21",
  quote: "Synthetic cost fixture.",
} as const;
/** Synthetic evidence standing in for the ante data pack; no real game pricing is asserted. */
const evidence: AntePriceEvidence[] = [
  {
    slug: "studio-one-cowboy",
    title: "Cowboy",
    provider: "Studio One",
    pricing: {
      kind: "documented",
      coverage: "partial",
      options: [
        { label: "Boost", multiplier: "3" },
        { label: "Super boost", multiplier: "75" },
      ],
      source,
      note: "Synthetic.",
    },
  },
  {
    slug: "studio-one-sixes",
    title: "Sixes",
    provider: "Studio One",
    pricing: {
      kind: "documented",
      coverage: "complete",
      options: [
        { label: "Boost", multiplier: "10" },
        { label: "Super boost", multiplier: "50" },
      ],
      unpricedModes: [{ label: "Lucky Locks", reason: "No fixed multiple." }],
      source,
      note: "Synthetic.",
    },
  },
  {
    slug: "studio-one-plain",
    title: "Plain",
    provider: "Studio One",
    pricing: { kind: "none", source, note: "Synthetic." },
  },
].map((record) => antePriceEvidenceSchema.parse(record));

/** Without `anteEvidence` the API uses the evidence the app ships. */
const appWith = (
  database: ReturnType<typeof createLocalLedger>,
  slugs: string[],
  anteEvidence?: readonly AntePriceEvidence[],
) => {
  const dependencies = {
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(member()),
    now: () => new Date("2026-09-21T12:00:00Z"),
    catalogSource: {
      index: async () => LedgerResult.ok(slugs),
      providers: async () => LedgerResult.ok([GameProvider.fromName("Studio One")]),
      game: async () => LedgerResult.error("catalog_unavailable", "No detail requests expected"),
    },
  };
  return anteEvidence
    ? createLedgerApi({ ...dependencies, anteEvidence })
    : createLedgerApi(dependencies);
};

it("joins injected evidence by exact slug, ranks priced games first and keeps similar names unknown", async () => {
  const database = createLocalLedger(":memory:");
  const slugs = ["studio-one-plain", "studio-one-cowboy", "studio-one-sixes", "other-sixes"];
  await database.ledger.catalog.refresh(slugs, "2026-09-21T12:00:00Z");
  const app = appWith(database, slugs, evidence);
  try {
    const response = await app.request("/api/ante-prices");
    expect(response.status).toBe(200);
    const page = antePricePageSchema.parse(await response.json());
    expect(page.documentedCount).toBe(2);
    expect(page.noModesCount).toBe(1);
    expect(page.evidenceCount).toBe(3);
    expect(
      page.items.map((entry) => [
        entry.slug,
        entry.pricing.kind === "documented"
          ? entry.pricing.options.map((option) => option.multiplier)
          : entry.pricing.kind,
      ]),
    ).toEqual([
      ["studio-one-cowboy", ["3", "75"]],
      ["studio-one-sixes", ["10", "50"]],
      ["studio-one-plain", "none"],
      ["other-sixes", "unknown"],
    ]);
    const sixes = page.items[1]?.pricing;
    if (sixes?.kind === "documented")
      expect(sixes.unpricedModes.map((mode) => mode.label)).toEqual(["Lucky Locks"]);
  } finally {
    database.close();
  }
});

it("searches the full ante catalog without imports and keeps unverified prices unknown", async () => {
  const database = createLocalLedger(":memory:");
  let indexRequests = 0;
  let allowed = true;
  const slugs = Array.from(
    { length: 125 },
    (_, index) => `fixture-slot-${String(index).padStart(3, "0")}`,
  );
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "FX is unused") },
    resolveActor: async () =>
      allowed
        ? LedgerResult.ok(member())
        : LedgerResult.error("access_denied", "Sign in to view ante prices."),
    now: () => new Date("2026-09-21T12:00:00Z"),
    catalogSource: {
      index: async () => {
        indexRequests += 1;
        return LedgerResult.ok(slugs);
      },
      game: async () => LedgerResult.error("catalog_unavailable", "Details are unused"),
      providers: async () => LedgerResult.ok([GameProvider.fromName("Fixture")]),
    },
  });
  try {
    const pages = [];
    for (const page of [1, 2, 3]) {
      const response = await app.request(`/api/ante-prices?page=${page}`);
      expect(response.status).toBe(200);
      pages.push(antePricePageSchema.parse(await response.json()));
    }
    expect(pages.flatMap((page) => page.items.map((item) => item.slug))).toEqual(slugs);
    expect(pages[0]?.documentedCount).toBe(0);
    expect(pages[0]?.evidenceCount).toBe(0);
    expect(pages[0]?.items[0]?.pricing).toEqual({ kind: "unknown" });
    const search = antePricePageSchema.parse(
      await (await app.request("/api/ante-prices?query=SLOT%20124&page=9")).json(),
    );
    expect(search.items.map((item) => item.slug)).toEqual(["fixture-slot-124"]);
    expect(search.page).toBe(1);
    expect(search.catalogSize).toBe(125);
    expect(indexRequests).toBe(1);
    expect((await app.request("/api/ante-prices?page=0")).status).toBe(400);
    expect((await app.request(`/api/ante-prices?query=${"x".repeat(101)}`)).status).toBe(400);
    allowed = false;
    expect((await app.request("/api/ante-prices")).status).toBe(403);
    expect((await app.request("/api/ante-prices/refresh", { method: "POST" })).status).toBe(403);
    expect(indexRequests).toBe(1);
  } finally {
    database.close();
  }
});

it("serves the ante table with service-calculated prices for a stake and currency", async () => {
  const database = createLocalLedger(":memory:");
  const slugs = ["studio-one-cowboy", "studio-one-sixes", "studio-one-unreviewed"];
  await database.ledger.catalog.refresh(slugs, "2026-09-21T12:00:00Z");
  const app = appWith(database, slugs, evidence);
  try {
    const response = await app.request(
      "/api/ante-prices/view?query=cowboy&stake=0.2&currency=EUR&provider=Studio%20One",
    );
    expect(response.status).toBe(200);
    const view = antePriceViewSchema.parse(await response.json());
    expect(view.stake).toEqual({ kind: "valid", text: "€0.20" });
    expect(view.rows.map((row) => row.slug)).toEqual(["studio-one-cowboy"]);
    expect(view.rows[0]?.multipliers).toBe("3× / 75×");
    expect(view.rows[0]?.cells.slice(0, 2)).toMatchObject([
      { kind: "priced", price: { kind: "shown", text: "€0.60" } },
      { kind: "priced", price: { kind: "shown", text: "€15.00" } },
    ]);
    expect(view.columns[0]).toBe("Boost 1 · EUR");
    const defaults = antePriceViewSchema.parse(
      await (await app.request("/api/ante-prices/view")).json(),
    );
    expect(defaults.currency).toBe("USD");
    expect(defaults.stake).toEqual({ kind: "valid", text: "$1.00" });
    expect(defaults.rows.map((row) => row.evidence)).toEqual(["priced", "priced", "undocumented"]);
    const unusable = antePriceViewSchema.parse(
      await (await app.request("/api/ante-prices/view?stake=abc")).json(),
    );
    expect(unusable.stake.kind).toBe("invalid");
    expect((await app.request("/api/ante-prices/view?currency=XYZ")).status).toBe(400);
  } finally {
    database.close();
  }
});

it("lists every indexed game unpriced and says a data pack is coming when no evidence ships", async () => {
  const database = createLocalLedger(":memory:");
  const slugs = ["studio-one-cowboy", "studio-one-unreviewed"];
  await database.ledger.catalog.refresh(slugs, "2026-09-21T12:00:00Z");
  const app = appWith(database, slugs);
  try {
    const view = antePriceViewSchema.parse(
      await (await app.request("/api/ante-prices/view")).json(),
    );
    expect(view.summary).toBe("Ante prices come in a data pack (coming later) · 2 indexed games");
    expect(view.rows.map((row) => row.evidence)).toEqual(["undocumented", "undocumented"]);
  } finally {
    database.close();
  }
});
