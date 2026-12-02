import { Hono } from "hono";
import {
  GamePicker,
  gamePickerSelectionSchema,
  gamePickerSpinInputSchema,
} from "@ghost-stream/domain/catalog/game-picker.ts";
import type { GamePickerPool } from "@ghost-stream/domain/catalog/game-picker.ts";
import type {
  GameCatalogInventory,
  GameCatalogStore,
} from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { GameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import type { GameProvider } from "@ghost-stream/domain/catalog/game-provider.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";

const fail = (error: LedgerFailure) =>
  Response.json({ error }, { status: error.code === "invalid_input" ? 400 : 503 });

/** Authenticated public-catalog utility; spinning neither writes hunts nor reads personal betting history. */
export function createGamePickerApi(
  store: GameCatalogStore,
  catalog: GameCatalogService,
  readWord: () => number,
) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  let cached: {
    inventory: GameCatalogInventory;
    providers: readonly GameProvider[];
    pool: GamePickerPool;
  } | null = null;
  const pool = async (): Promise<LedgerResult<GamePickerPool>> => {
    const initialized = await catalog.page("", 1);
    if (!initialized.ok) return initialized;
    const [inventory, providers] = await Promise.all([store.inventory(), catalog.providers()]);
    if (!inventory.ok) return inventory;
    if (!providers.ok) return providers;
    if (cached?.inventory === inventory.value && cached.providers === providers.value)
      return LedgerResult.ok(cached.pool);
    const value = GamePicker.pool(
      inventory.value.items,
      providers.value,
      inventory.value.refreshedAt,
    );
    cached = { inventory: inventory.value, providers: providers.value, pool: value };
    return LedgerResult.ok(value);
  };
  app.get("/", async (context) => {
    const keys = context.req.queries("provider");
    const selection = gamePickerSelectionSchema.safeParse(
      keys ? { kind: "providers", keys } : { kind: "all" },
    );
    if (!selection.success)
      return fail({ code: "invalid_input", message: "Choose valid providers for the wheel." });
    const inventory = await pool();
    if (!inventory.ok) return fail(inventory.error);
    const result = GamePicker.describe(inventory.value, selection.data);
    return result.ok ? context.json(result.value) : fail(result.error);
  });
  app.post("/spin", async (context) => {
    const input = gamePickerSpinInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return fail({
        code: "invalid_input",
        message: "Select at least one provider or use All providers, then spin again.",
      });
    const inventory = await pool();
    if (!inventory.ok) return fail(inventory.error);
    const result = GamePicker.draw(
      inventory.value,
      input.data.selection,
      input.data.wheelSize,
      readWord,
      crypto.randomUUID(),
    );
    return result.ok ? context.json(result.value) : fail(result.error);
  });
  app.post("/refresh", async (context) => {
    const refreshed = await catalog.refresh();
    return refreshed.ok ? context.json({ count: refreshed.value }) : fail(refreshed.error);
  });
  return app;
}
