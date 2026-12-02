import { Hono } from "hono";
import { compress } from "hono/compress";
import { z } from "zod";
import type { TwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import type { ChatEmoteService } from "@ghost-stream/domain/twitch/chat/chat-emote-service.ts";
import type { TwitchModerationService } from "@ghost-stream/domain/twitch/moderation/twitch-moderation-service.ts";
import { twitchModerationCommandSchema } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import { createTwitchFeatureGuard } from "./twitch-feature-guard";
import type { TwitchFeatureContext } from "./twitch-feature-guard";
import { ledgerFailureResponse } from "../ledger-failure-response";
import type { TwitchBadgeService } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";

type IdentityRuntime = {
  readonly auth: TwitchAuthService;
};
const invalid = (message: string) => ledgerFailureResponse({ code: "invalid_input", message });
/** Badge metadata is public artwork, but the route still requires the verified workspace identity. */
export function createTwitchBadgeApi(
  runtime: IdentityRuntime,
  service: TwitchBadgeService,
  cookie: string,
) {
  const app = new Hono<TwitchFeatureContext>();
  app.use("*", compress());
  app.use("/:channelId/*", createTwitchFeatureGuard(runtime.auth, cookie));
  app.get("/:channelId", async (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Badge requests accept only the selected channel, not actor selectors.");
    const result = await service.catalogue(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}
/** Public provider metadata and private native entitlements share the authenticated channel boundary. */
export function createChatEmoteApi(
  runtime: IdentityRuntime,
  service: ChatEmoteService,
  cookie: string,
) {
  const app = new Hono<TwitchFeatureContext>();
  app.use("*", compress());
  app.use("/:channelId/*", createTwitchFeatureGuard(runtime.auth, cookie));
  app.use("*", async (context, next) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Emote endpoints do not accept acting-user or profile selectors.");
    await next();
  });
  app.get("/:channelId", async (context) => {
    const result = await service.catalogue(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId/refresh", async (context) => {
    if ((await context.req.text()).trim())
      return invalid(
        "Emote refresh takes no request body; it always uses your own Twitch account.",
      );
    const result = await service.catalogue(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
      true,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}

/** Private moderation has no public-chat or overlay endpoint and cannot borrow pool-owner credentials. */
export function createTwitchModerationApi(
  runtime: IdentityRuntime,
  service: TwitchModerationService,
  cookie: string,
) {
  const app = new Hono<TwitchFeatureContext>();
  app.use("*", compress());
  app.use("/:channelId/*", createTwitchFeatureGuard(runtime.auth, cookie));
  app.use("*", async (context, next) => {
    if (!context.req.path.endsWith("/requests") && Object.keys(context.req.query()).length)
      return invalid("Moderation endpoints do not accept acting-user or profile selectors.");
    await next();
  });
  app.get("/:channelId", async (context) => {
    const result = await service.snapshot(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId/actions", async (context) => {
    const command = twitchModerationCommandSchema.safeParse(
      await context.req.json().catch(() => null),
    );
    if (!command.success)
      return invalid(
        "Check the moderation action, target, and units. Acting-user fields are not accepted; no Twitch action was sent.",
      );
    const result = await service.act(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
      command.data,
    );
    return result.ok ? context.json({ ok: true }) : ledgerFailureResponse(result.error);
  });
  app.get("/:channelId/requests", async (context) => {
    const query = z
      .strictObject({ after: z.string().min(1).max(2048).optional() })
      .safeParse(context.req.query());
    if (!query.success)
      return invalid("Use a valid unban-request cursor; actor selectors are not accepted.");
    const result = await service.unbanRequests(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
      query.data.after ?? null,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/:channelId/reconnect", async (context) => {
    if ((await context.req.text()).trim())
      return invalid("Private-feed reconnect takes no request body.");
    const result = await service.reconnect(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
    );
    return result.ok ? context.json({ ok: true }) : ledgerFailureResponse(result.error);
  });
  return app;
}
