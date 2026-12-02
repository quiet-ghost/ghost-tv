import { Hono } from "hono";
import { hostPreferencesUpdateSchema } from "@ghost-stream/domain/host/host-preferences.ts";
import type {
  HostPreferences,
  HostPreferencesStore,
} from "@ghost-stream/domain/host/host-preferences.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

const respond = (result: LedgerResult<HostPreferences>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);

/**
 * Owner-only install preferences: which optional tools this install shows, and how its Home page is arranged. Members
 * never see or change them.
 */
export function createHostPreferencesApi(store: HostPreferencesStore | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "Only the install's owner can read or change its preferences. Nothing was changed.",
      });
    await next();
  });
  if (!store) {
    app.all("*", () =>
      ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Install preferences need the standalone ghost-stream service. Nothing was changed.",
      }),
    );
    return app;
  }
  app.get("/", () => respond(store.read()));
  app.put("/", async (context) => {
    const body = hostPreferencesUpdateSchema.safeParse(await context.req.json().catch(() => null));
    if (!body.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Send { expectedRevision } with the revision last read, and any of enabledTools (known tools only), homeLayouts (1 to 5 layouts with distinct names of 1 to 32 characters, a split from 0.45 to 0.8, each Home panel at most once, an active index within them) quickActions (known actions, each at most once) and recentEmotes (up to 24 distinct emote names). Nothing was changed.",
      });
    return respond(store.write(body.data));
  });
  return app;
}
