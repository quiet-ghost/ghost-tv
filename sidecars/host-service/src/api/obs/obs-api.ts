import { Hono } from "hono";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { obsConnectionInputSchema } from "@ghost-stream/domain/obs/obs-connection.ts";
import { obsCommandSchema } from "@ghost-stream/domain/obs/obs-monitor.ts";
import type { ObsMonitor } from "@ghost-stream/domain/obs/obs-monitor.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

type ObsApiContext = { Variables: { actor: LedgerActor } };

const invalidSettings = () =>
  ledgerFailureResponse({
    code: "invalid_input",
    message:
      "Enter the OBS host, a port from 1 to 65535, and the password choice. Nothing was saved.",
  });

/**
 * Owner-only (`/api/obs`): this device's OBS through its WebSocket server. Settings (`/connection`, the password is
 * accepted but never returned), a one-off `/connection/test`, stream health (`/status`) and `/commands`.
 */
export function createObsApi(monitor: ObsMonitor | null) {
  const app = new Hono<ObsApiContext>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message: "OBS controls are for this device's owner only. Nothing was read or changed.",
      });
    if (!monitor)
      return ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "OBS controls run in the standalone ghost-stream app (the compiled service); this checkout run leaves them off. Nothing was read or changed.",
      });
    await next();
  });
  if (!monitor) return app;
  app.get("/connection", (context) => {
    const result = monitor.settings();
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.put("/connection", async (context) => {
    const input = obsConnectionInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success) return invalidSettings();
    const result = await monitor.configure(input.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/connection/test", async (context) => {
    const input = obsConnectionInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success) return invalidSettings();
    const result = await monitor.test(input.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/status", async (context) => context.json(await monitor.status()));
  app.post("/commands", async (context) => {
    const command = obsCommandSchema.safeParse(await context.req.json().catch(() => null));
    if (!command.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Choose start, stop (confirmed) or a scene. Nothing was sent to OBS.",
      });
    const result = await monitor.command(command.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}
