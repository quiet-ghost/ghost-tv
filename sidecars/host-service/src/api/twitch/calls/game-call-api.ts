import { Hono } from "hono";
import { compress } from "hono/compress";
import { z } from "zod";
import {
  gameCallMutationSchema,
  gameCallDrawInputSchema,
} from "@ghost-stream/domain/twitch/calls/game-call-pool.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type {
  TwitchIdentity,
  TwitchUserId,
} from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { GameCallService } from "@ghost-stream/domain/twitch/calls/game-call-service.ts";
import { ledgerFailureResponse } from "../../ledger-failure-response";

type Context = {
  Variables: { actor: LedgerActor; twitchIdentity: TwitchIdentity; callChannel: TwitchUserId };
};
const invalid = (message: string) => ledgerFailureResponse({ code: "invalid_input", message });

/**
 * Who is calling: the browser's Twitch session under /api/twitch/calls, or the listener's ledger actor under
 * /api/calls on the standalone host. Null means signed out. `write` asks for a freshly verified identity.
 */
export type CallIdentityResolver = (input: {
  readonly actor: LedgerActor;
  readonly request: Request;
  readonly write: boolean;
}) => Promise<LedgerResult<TwitchIdentity | null>>;

/** Pool routes; mount where the caller's identity can be resolved (see `CallIdentityResolver`). */
export function createGameCallApi(calls: GameCallService, identify: CallIdentityResolver) {
  const app = new Hono<Context>();
  app.use("*", compress());
  app.use("/:channelId/*", async (context, next) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success) return invalid("Choose a configured Twitch channel.");
    const identity = await identify({
      actor: context.get("actor"),
      request: context.req.raw,
      write: context.req.method !== "GET",
    });
    if (!identity.ok) return ledgerFailureResponse(identity.error);
    if (!identity.value)
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Sign in with Twitch before managing game calls.",
      });
    context.set("twitchIdentity", identity.value);
    context.set("callChannel", channel.data);
    await next();
  });
  app.get("/:channelId", async (context) => {
    const query = z
      .strictObject({
        gamePage: z.coerce.number().int().min(1).max(1000).default(1),
        pendingPage: z.coerce.number().int().min(1).max(1000).default(1),
        callPage: z.coerce.number().int().min(1).max(1000).default(1),
      })
      .safeParse(context.req.query());
    if (!query.success)
      return invalid("Choose valid game and review pages; actor selectors are not accepted.");
    const result = await calls.snapshot(
      context.get("twitchIdentity"),
      context.get("callChannel"),
      query.data.gamePage,
      query.data.pendingPage,
      query.data.callPage,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId", async (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Pool mutations do not accept query selectors.");
    const input = gameCallMutationSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid(
        "Choose a valid pool action and its current round/revision. Refresh the pool and retry.",
      );
    const result = await calls.change(
      context.get("twitchIdentity"),
      context.get("callChannel"),
      input.data.expected,
      input.data.command,
    );
    return result.ok
      ? context.json({ revision: result.value.revision })
      : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId/draw", async (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Draws do not accept query selectors.");
    const input = gameCallDrawInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid("A draw requires a unique operation ID and the current round/revision.");
    const result = await calls.draw(
      context.get("twitchIdentity"),
      context.get("callChannel"),
      input.data.expected,
      input.data.operationId,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/:channelId/catalog", async (context) => {
    const query = z
      .strictObject({ q: z.string().trim().max(120).default("") })
      .safeParse(context.req.query());
    if (!query.success) return invalid("Search the catalogue with up to 120 characters.");
    const result = await calls.search(
      context.get("twitchIdentity"),
      context.get("callChannel"),
      query.data.q,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId/catalog/refresh", async (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Catalogue refresh does not accept query selectors.");
    const result = await calls.refreshCatalog(
      context.get("twitchIdentity"),
      context.get("callChannel"),
    );
    return result.ok ? context.json({ count: result.value }) : ledgerFailureResponse(result.error);
  });
  return app;
}
