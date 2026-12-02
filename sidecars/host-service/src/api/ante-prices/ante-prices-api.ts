import { Hono } from "hono";
import { AntePrices, antePriceQuerySchema } from "@ghost-stream/domain/ante-prices/ante-prices.ts";
import type {
  AntePriceEvidence,
  antePricePageSchema,
} from "@ghost-stream/domain/ante-prices/ante-prices.ts";
import {
  AntePriceView,
  antePriceViewQuerySchema,
} from "@ghost-stream/domain/ante-prices/ante-price-view.ts";
import type { GameCatalogStore } from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { GameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { z } from "zod";
import { ledgerFailureResponse } from "../ledger-failure-response";

const invalidFilter = {
  code: "invalid_input",
  message:
    "Search up to 100 characters, choose a provider from the catalog, and use a positive page number.",
} as const;

/** Authenticated catalog research is shared across profiles and requires no personal betting history. */
export function createAntePricesApi(
  store: GameCatalogStore,
  catalog: GameCatalogService,
  evidence: readonly AntePriceEvidence[],
) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  const page = async (
    filter: z.infer<typeof antePriceQuerySchema>,
  ): Promise<LedgerResult<z.infer<typeof antePricePageSchema>>> => {
    const initialized = await catalog.page("", 1);
    if (!initialized.ok) return initialized;
    const [inventory, providers] = await Promise.all([store.inventory(), catalog.providers()]);
    if (!providers.ok) return providers;
    if (!inventory.ok) return inventory;
    return LedgerResult.ok(AntePrices.page(inventory.value, evidence, filter, providers.value));
  };
  app.get("/", async (context) => {
    const filter = antePriceQuerySchema.safeParse(context.req.query());
    if (!filter.success) return ledgerFailureResponse(invalidFilter);
    const result = await page(filter.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  /** The same page with every charged price calculated and formatted for the chosen stake and currency. */
  app.get("/view", async (context) => {
    const query = antePriceViewQuerySchema.safeParse(context.req.query());
    if (!query.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: `${invalidFilter.message} Choose a supported stake currency and a stake of up to 32 characters.`,
      });
    const result = await page(query.data);
    return result.ok
      ? context.json(AntePriceView.build(result.value, query.data))
      : ledgerFailureResponse(result.error);
  });
  app.post("/refresh", async (context) => {
    const refreshed = await catalog.refresh();
    return refreshed.ok
      ? context.json({ count: refreshed.value })
      : ledgerFailureResponse(refreshed.error);
  });
  return app;
}
