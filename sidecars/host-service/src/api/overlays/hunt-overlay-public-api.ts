import { Hono } from "hono";
import { compress } from "hono/compress";
import { HuntOverlay, huntOverlayStateSchema } from "@ghost-stream/domain/overlays/hunt-overlay.ts";
import { huntOverlaySecretSchema } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";
import type { HuntOverlayCredentials } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";
import type { HuntOverlayStore } from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Public source app exposes one read capability and never resolves a dashboard actor. */
export function createHuntOverlayPublicApi(
  store: HuntOverlayStore,
  credentials: HuntOverlayCredentials,
) {
  const app = new Hono();
  app.use("*", async (context, next) => {
    context.header("Cache-Control", "no-store");
    context.header("Referrer-Policy", "no-referrer");
    context.header("X-Content-Type-Options", "nosniff");
    await next();
  });
  app.onError(() =>
    ledgerFailureResponse({
      code: "request_failed",
      message: "The stream source could not be loaded. Retry shortly; hunt data is preserved.",
    }),
  );
  app.use("/state", compress());
  app.get("/state", async (context) => {
    if (new URL(context.req.url).search)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "This source does not accept profile or hunt selectors.",
      });
    const authorization = context.req.header("Authorization") ?? "";
    const secret = huntOverlaySecretSchema.safeParse(
      authorization.startsWith("Bearer ") ? authorization.slice(7) : null,
    );
    if (!secret.success)
      return ledgerFailureResponse({
        code: "overlay_link_invalid",
        message: "This overlay link is unavailable. Copy the current link from Widgets.",
      });
    const digest = await credentials.digest(secret.data);
    if (!digest.ok) return ledgerFailureResponse(digest.error);
    const snapshot = await store.readAuthorizedSnapshot(digest.value);
    return snapshot.ok
      ? context.json(huntOverlayStateSchema.parse(HuntOverlay.project(snapshot.value)))
      : ledgerFailureResponse(snapshot.error);
  });
  return app;
}
