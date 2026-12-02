import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { GameProvider } from "@ghost-stream/domain/catalog/game-provider.ts";
import {
  gamePickerCatalogSchema,
  gamePickerSpinSchema,
} from "@ghost-stream/domain/catalog/game-picker.ts";
import { bonusGameSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("filters multiple providers across the whole catalog, caches discovery, and invalidates changed metadata", async () => {
  const database = createLocalLedger(":memory:");
  let providerLoads = 0;
  let allowed = true;
  const slugs = [
    ...Array.from({ length: 80 }, (_, index) => `hacksaw-game-${index}`),
    ...Array.from({ length: 40 }, (_, index) => `pragmatic-play-game-${index}`),
    ...Array.from({ length: 5 }, (_, index) => `wazdan-game-${index}`),
  ];
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Unused source") },
    resolveActor: async () =>
      allowed ? LedgerResult.ok(member()) : LedgerResult.error("access_denied", "Sign in"),
    now: () => new Date("2026-09-20T12:00:00Z"),
    pickerRandom: () => 0,
    catalogSource: {
      index: async () => LedgerResult.ok(slugs),
      providers: async () => {
        providerLoads += 1;
        return LedgerResult.ok(
          ["Hacksaw", "Pragmatic Play", "VoltEnt (Wazdan)"].map(GameProvider.fromName),
        );
      },
      game: async () =>
        LedgerResult.error("catalog_unavailable", "No game details needed for drawing"),
    },
  });
  try {
    const catalog = gamePickerCatalogSchema.parse(
      await (await app.request("/api/game-picker")).json(),
    );
    expect(catalog.total).toBe(125);
    expect(catalog.eligibleCount).toBe(125);
    expect(catalog.preview).toHaveLength(24);
    const filtered = gamePickerCatalogSchema.parse(
      await (
        await app.request(
          `/api/game-picker?${new URLSearchParams([
            ["provider", "provider:Pragmatic Play"],
            ["provider", "provider:VoltEnt (Wazdan)"],
          ])}`,
        )
      ).json(),
    );
    expect(filtered.eligibleCount).toBe(45);
    expect(filtered.preview.every((game) => game.providerName !== "Hacksaw")).toBe(true);
    const spin = await app.request("/api/game-picker/spin", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        selection: {
          kind: "providers",
          keys: ["provider:Pragmatic Play", "provider:VoltEnt (Wazdan)"],
        },
        wheelSize: 12,
      }),
    });
    expect(spin.status).toBe(200);
    const draw = gamePickerSpinSchema.parse(await spin.json());
    expect(draw.eligibleCount).toBe(45);
    expect(draw.entries).toHaveLength(12);
    expect(draw.entries.every((game) => game.providerName !== "Hacksaw")).toBe(true);
    expect(providerLoads).toBe(1);
    await database.ledger.catalog.resolve(
      "hacksaw-game-0",
      bonusGameSchema.parse({
        key: "rainbet:1",
        source: "catalog",
        title: "Verified game",
        provider: "Pragmatic Play",
        imageUrl: null,
      }),
    );
    const updated = gamePickerCatalogSchema.parse(
      await (await app.request("/api/game-picker")).json(),
    );
    expect(updated.providers.find((provider) => provider.name === "Hacksaw")?.count).toBe(79);
    expect(updated.providers.find((provider) => provider.name === "Pragmatic Play")?.count).toBe(
      41,
    );
    await database.ledger.catalog.refresh([...slugs, "hacksaw-new-game"], "2026-09-20T12:01:00Z");
    const refreshed = gamePickerCatalogSchema.parse(
      await (await app.request("/api/game-picker")).json(),
    );
    expect(refreshed.total).toBe(126);
    expect(refreshed.providers.find((provider) => provider.name === "Hacksaw")?.count).toBe(80);
    expect((await app.request("/api/game-picker?provider=missing")).status).toBe(400);
    allowed = false;
    expect((await app.request("/api/game-picker")).status).toBe(403);
  } finally {
    database.close();
  }
});
