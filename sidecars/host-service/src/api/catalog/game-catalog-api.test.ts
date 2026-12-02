import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { gameCatalogSearchSchema } from "@ghost-stream/domain/catalog/game-catalog.ts";
import { bonusGameSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("loads verified search-result artwork and provider metadata once and reuses the catalog cache", async () => {
  const database = createLocalLedger(":memory:");
  let requests = 0;
  const game = bonusGameSchema.parse({
    key: "rainbet:123",
    source: "catalog",
    title: "Fixture Slot",
    provider: "Fixture Studio",
    imageUrl: "https://assets.rbgcdn.com/fixture.webp",
  });
  await database.ledger.catalog.refresh(["fixture-slot"], "2026-09-21T00:00:00Z");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-21T00:00:00Z"),
    catalogSource: {
      index: async () => LedgerResult.ok(["fixture-slot"]),
      game: async () => {
        requests += 1;
        return LedgerResult.ok(game);
      },
    },
  });
  try {
    for (let index = 0; index < 2; index += 1) {
      const response = await app.request("/api/hunts/catalog/game?slug=fixture-slot");
      expect(response.status).toBe(200);
      expect(bonusGameSchema.parse(await response.json())).toEqual(game);
    }
    expect(requests).toBe(1);
    expect((await app.request("/api/hunts/catalog/game?slug=https://example.com")).status).toBe(
      400,
    );
  } finally {
    database.close();
  }
});

it("automatically indexes Rainbet slots independently of imports and pages through the entire catalog", async () => {
  const database = createLocalLedger(":memory:");
  let indexRequests = 0;
  const slugs = Array.from(
    { length: 125 },
    (_, index) => `provider-slot-${String(index).padStart(3, "0")}`,
  );
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline") },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-19T12:00:00Z"),
    catalogSource: {
      index: async () => {
        indexRequests += 1;
        return LedgerResult.ok(slugs);
      },
      game: async () => LedgerResult.error("catalog_unavailable", "Metadata unused in index test"),
    },
  });
  try {
    const first = gameCatalogSearchSchema.parse(
      await (await app.request("/api/hunts/catalog")).json(),
    );
    expect(first.catalogSize).toBe(125);
    expect(first.items).toHaveLength(60);
    const second = gameCatalogSearchSchema.parse(
      await (await app.request("/api/hunts/catalog?page=2")).json(),
    );
    const third = gameCatalogSearchSchema.parse(
      await (await app.request("/api/hunts/catalog?page=3")).json(),
    );
    expect([...first.items, ...second.items, ...third.items].map((item) => item.slug)).toEqual(
      slugs,
    );
    const search = gameCatalogSearchSchema.parse(
      await (await app.request("/api/hunts/catalog?query=slot%20124&page=9")).json(),
    );
    expect(search.items.map((item) => item.slug)).toEqual(["provider-slot-124"]);
    expect(indexRequests).toBe(1);
  } finally {
    database.close();
  }
});

it("public catalog search does not depend on imported-history availability", async () => {
  const database = createLocalLedger(":memory:");
  await database.ledger.catalog.refresh(["fixture-slot"], "2026-09-20T00:00:00Z");
  const app = createLedgerApi({
    ledger: {
      ...database.ledger,
      hunts: {
        ...database.ledger.hunts,
        playedGames: async () =>
          LedgerResult.error("storage_unavailable", "Imported history unavailable"),
      },
    },
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-20T00:00:00Z"),
  });
  try {
    const response = await app.request("/api/hunts/catalog?query=slot");
    expect(response.status).toBe(200);
    expect(gameCatalogSearchSchema.parse(await response.json()).items[0]?.slug).toBe(
      "fixture-slot",
    );
    // Only the owner's workspace exists; naming another is invalid input.
    expect((await app.request("/api/hunts/played-games?profile=ghost")).status).toBe(400);
  } finally {
    database.close();
  }
});
