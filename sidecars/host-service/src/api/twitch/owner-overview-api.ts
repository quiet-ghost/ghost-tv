import { Hono } from "hono";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { OwnerOverview } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/**
 * Owner-only (`/api/overview/:channelId`): a channel's stream status read with this device owner's own token. Members
 * reach a host through its remote listener and get their overview from their own service instead.
 */
export function createOwnerOverviewApi(overview: OwnerOverview | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.get("/:channelId", async (context) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "Stream status is read with your own Twitch sign-in on your own device. Nothing was read.",
      });
    if (!overview)
      return ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Stream status needs the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID).",
      });
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success)
      return ledgerFailureResponse({ code: "invalid_input", message: "Choose a Twitch channel." });
    const result = await overview.snapshot(channel.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}
