import { Hono } from "hono";
import { getCookie } from "hono/cookie";
import { z } from "zod";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { TwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  chatChannelLoginSchema,
  chatSettingsCommandSchema,
} from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { ChatWorkspaceService } from "@ghost-stream/domain/twitch/chat/chat-workspace-service.ts";
import { ledgerFailureResponse } from "../../ledger-failure-response";
import { chatLogQuerySchema } from "@ghost-stream/domain/twitch/chat/chat-logs.ts";

type ChatContext = { Variables: { actor: LedgerActor; chatAccount: TwitchAuthorizedAccount } };
const invalid = (message: string) => ledgerFailureResponse({ code: "invalid_input", message });
/** Self-only channel/preferences routes derive ownership exclusively from the verified Twitch session. */
export function createChatWorkspaceApi(
  runtime: { readonly auth: TwitchAuthService },
  workspace: ChatWorkspaceService,
  cookie: string,
) {
  const app = new Hono<ChatContext>();
  app.use("*", async (context, next) => {
    const account = await runtime.auth.session(
      getCookie(context, cookie),
      context.req.method !== "GET",
    );
    if (!account.ok) return ledgerFailureResponse(account.error);
    if (!account.value)
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Sign in with Twitch before opening chat customization.",
      });
    const expected = context.req.header("X-Twitch-User");
    if (expected && expected !== account.value.identity.userId)
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "The signed-in Twitch account changed. Refresh Chat before editing settings or logs.",
      });
    context.set("chatAccount", account.value);
    await next();
  });
  app.get("/workspace", async (context) => {
    const result = await workspace.snapshot(context.get("chatAccount"));
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.post("/channels", async (context) => {
    const input = z
      .strictObject({ login: chatChannelLoginSchema })
      .safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid("Enter a Twitch username of 1–25 letters, numbers or underscores.");
    const result = await workspace.join(context.get("chatAccount"), input.data.login);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.delete("/channels/:channelId", (context) => {
    const channel = twitchUserIdSchema.safeParse(context.req.param("channelId"));
    if (!channel.success) return invalid("Choose a monitored Twitch channel.");
    const result = workspace.leave(context.get("chatAccount"), channel.data);
    return result.ok ? context.json({ ok: true }) : ledgerFailureResponse(result.error);
  });
  app.put("/preferences", async (context) => {
    const input = chatSettingsCommandSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid(
        "Check chat settings and rule syntax. Preferences must stay within the displayed limits; invalid settings were not saved.",
      );
    const result = workspace.settings(
      context.get("chatAccount"),
      input.data.expectedRevision,
      input.data.preferences,
    );
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/logs", (context) => {
    const query = chatLogQuerySchema.safeParse(context.req.query());
    if (!query.success)
      return invalid(
        "Use valid channel/user/text log filters and a positive page cursor; actor selectors are not accepted.",
      );
    const result = workspace.logs(context.get("chatAccount"), query.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.delete("/logs", (context) => {
    if (Object.keys(context.req.query()).length)
      return invalid("Log clearing applies only to your own account and takes no selectors.");
    const result = workspace.clearLogs(context.get("chatAccount"));
    return result.ok ? context.json({ ok: true }) : ledgerFailureResponse(result.error);
  });
  return app;
}
