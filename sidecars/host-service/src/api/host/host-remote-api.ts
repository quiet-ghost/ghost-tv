import { Hono } from "hono";
import { z } from "zod";
import type { HostRemote, HostRemoteStatus } from "@ghost-stream/domain/host/host-remote.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

const startRequest = z.object({ acceptNotice: z.boolean().default(false) });

const respond = (result: LedgerResult<HostRemoteStatus>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);

/** Owner-only hosting control: status with the consent notice, start (accepting it once) and stop. */
export function createHostRemoteApi(remote: HostRemote | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Only the install's owner can start or stop hosting. Nothing was changed.",
      });
    await next();
  });
  if (!remote) {
    app.all("*", () =>
      ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Hosting needs the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID). Nothing was changed.",
      }),
    );
    return app;
  }
  app.get("/", () => respond(remote.status()));
  app.post("/", async (context) => {
    const body = startRequest.safeParse(await context.req.json().catch(() => ({})));
    if (!body.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Send { acceptNotice: true } after showing the remote-access notice.",
      });
    return respond(await remote.start(body.data.acceptNotice));
  });
  app.delete("/", async () => respond(await remote.stop()));
  return app;
}
