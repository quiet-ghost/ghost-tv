import { Hono } from "hono";
import type { TwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import type { TwitchOverviewService } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { createTwitchFeatureGuard } from "./twitch-feature-guard";
import type { TwitchFeatureContext } from "./twitch-feature-guard";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Stream metadata remains behind individual Twitch session and configured-channel authorization. */
export function createTwitchOverviewApi(
  runtime: { readonly auth: TwitchAuthService },
  service: TwitchOverviewService,
  cookie: string,
) {
  const app = new Hono<TwitchFeatureContext>();
  app.use("/:channelId/*", createTwitchFeatureGuard(runtime.auth, cookie));
  app.get("/:channelId", async (context) => {
    const result = await service.snapshot(
      context.get("twitchAccount"),
      context.get("twitchChannel"),
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}
