import { Hono } from "hono";
import { z } from "zod";
import type { WorkspaceJoin } from "@ghost-stream/domain/host/host-workspaces.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

const joinRequest = z.object({ inviteUrl: z.string().max(2048) });

const respond = <T>(result: LedgerResult<T>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);

/**
 * Owner-only: other installs this device joined as a member (`/api/workspaces`). Mounted on the owner listener only;
 * sessions leave this API only toward this device's own client.
 */
export function createWorkspacesApi(join: WorkspaceJoin | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Only this device's owner can join or open other workspaces. Nothing was changed.",
      });
    await next();
  });
  if (!join) {
    app.all("*", () =>
      ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Joining workspaces needs the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID). Nothing was changed.",
      }),
    );
    return app;
  }
  app.get("/", () => respond(join.list()));
  app.get("/join", async () => respond(await join.status()));
  app.post("/join", async (context) => {
    const body = joinRequest.safeParse(await context.req.json().catch(() => null));
    if (!body.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Paste the invite link the host shared.",
      });
    return respond(await join.start(body.data.inviteUrl));
  });
  app.get("/:id/session", async (context) => respond(await join.session(context.req.param("id"))));
  app.delete("/:id", async (context) => respond(await join.leave(context.req.param("id"))));
  return app;
}
