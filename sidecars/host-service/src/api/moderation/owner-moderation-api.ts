import { Hono } from "hono";
import { z } from "zod";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchModerationCommandSchema } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { OwnerModeration } from "../../server/owner-twitch-runtime";
import { ledgerFailureResponse } from "../ledger-failure-response";

const respond = <T>(result: LedgerResult<T>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);
/** Twitch accepted the action; there is nothing else to return. */
const confirm = (result: LedgerResult<void>) =>
  result.ok ? Response.json({ ok: true }) : ledgerFailureResponse(result.error);

const channelOf = (raw: string) => twitchUserIdSchema.safeParse(raw);
const badChannel = () =>
  ledgerFailureResponse({ code: "invalid_input", message: "Choose a Twitch channel." });

/**
 * Owner-only moderation on this device's own service (`/api/moderation/:channelId`), always with the owner's own
 * token and fresh Twitch role. A host never moderates for a member; pool grants never authorize moderation.
 */
export function createOwnerModerationApi(moderation: OwnerModeration | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Moderation uses your own Twitch sign-in on your own device. No action was sent.",
      });
    if (!moderation)
      return ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Moderation needs the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID).",
      });
    await next();
  });
  if (!moderation) return app;
  app.get("/:channelId", async (context) => {
    const channel = channelOf(context.req.param("channelId"));
    return channel.success ? respond(await moderation.snapshot(channel.data)) : badChannel();
  });
  app.post("/:channelId/actions", async (context) => {
    const channel = channelOf(context.req.param("channelId"));
    if (!channel.success) return badChannel();
    const command = twitchModerationCommandSchema.safeParse(
      await context.req.json().catch(() => null),
    );
    if (!command.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Check the moderation action, target and units. No Twitch action was sent.",
      });
    return confirm(await moderation.act(channel.data, command.data));
  });
  app.get("/:channelId/requests", async (context) => {
    const channel = channelOf(context.req.param("channelId"));
    if (!channel.success) return badChannel();
    const query = z
      .strictObject({ after: z.string().min(1).max(2048).optional() })
      .safeParse(context.req.query());
    if (!query.success)
      return ledgerFailureResponse({ code: "invalid_input", message: "Use a valid page cursor." });
    return respond(await moderation.unbanRequests(channel.data, query.data.after ?? null));
  });
  app.post("/:channelId/reconnect", async (context) => {
    const channel = channelOf(context.req.param("channelId"));
    return channel.success ? confirm(await moderation.reconnect(channel.data)) : badChannel();
  });
  return app;
}
