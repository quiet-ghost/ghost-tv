import { Hono } from "hono";
import { compress } from "hono/compress";
import { z } from "zod";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type {
  GiveawayActor,
  GiveawayService,
} from "@ghost-stream/domain/twitch/giveaways/giveaway-service.ts";
import { giveawayInputSchema } from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import { ledgerFailureResponse } from "../../ledger-failure-response";

const invalid = (message: string) => ledgerFailureResponse({ code: "invalid_input", message });

/**
 * Who is acting: the browser's Twitch session under /api/twitch/giveaways, or the listener's ledger actor under
 * /api/giveaways on the standalone host. Null means signed out. `write` asks for a freshly verified identity.
 */
export type GiveawayActorResolver = (input: {
  readonly actor: LedgerActor;
  readonly request: Request;
  readonly write: boolean;
}) => Promise<LedgerResult<GiveawayActor | null>>;

type Context = {
  Variables: { actor: LedgerActor; giveawayActor: GiveawayActor; giveawayChannel: TwitchUserId };
};

const signedOut = () =>
  ledgerFailureResponse({
    code: "access_denied",
    message: "Sign in with Twitch to manage giveaways.",
  });

/** Protected private routes expose configured, role-verified giveaway channels and bounded pages. */
export function createGiveawayApi(service: GiveawayService, identify: GiveawayActorResolver) {
  const app = new Hono<Context>();
  app.use("*", compress());
  const resolve = (context: {
    get(key: "actor"): LedgerActor;
    req: { raw: Request; method: string };
  }) =>
    identify({
      actor: context.get("actor"),
      request: context.req.raw,
      write: context.req.method !== "GET",
    });
  app.get("/", async (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Giveaway channel discovery does not accept actor selectors.");
    const actor = await resolve(context);
    if (!actor.ok) return ledgerFailureResponse(actor.error);
    if (!actor.value) return signedOut();
    const channels = await service.channels(actor.value);
    return channels.ok ? context.json(channels.value) : ledgerFailureResponse(channels.error);
  });
  app.use("/:channelId/*", async (context, next) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success) return invalid("Choose a valid configured Twitch channel.");
    const actor = await resolve(context);
    if (!actor.ok) return ledgerFailureResponse(actor.error);
    if (!actor.value) return signedOut();
    context.set("giveawayActor", actor.value);
    context.set("giveawayChannel", channel.data);
    await next();
  });
  app.get("/:channelId", async (context) => {
    const query = z
      .strictObject({
        page: z.coerce.number().int().min(1).max(100000).default(1),
        historyPage: z.coerce.number().int().min(1).max(100000).default(1),
      })
      .safeParse(context.req.query());
    if (!query.success)
      return invalid("Choose valid giveaway pages; actor selectors are not accepted.");
    const result = await service.snapshot(
      context.get("giveawayActor"),
      context.get("giveawayChannel"),
      query.data.page,
      query.data.historyPage,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId/commands", async (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Giveaway actions do not accept query selectors.");
    const input = giveawayInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid(
        "Check the keyword, bot usernames, action, and current giveaway revision. The operator comes from your Twitch session.",
      );
    const result = await service.act(
      context.get("giveawayActor"),
      context.get("giveawayChannel"),
      input.data,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}
