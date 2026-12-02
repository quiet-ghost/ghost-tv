import { Hono } from "hono";
import { getCookie, setCookie, deleteCookie } from "hono/cookie";
import { parse as parseCookies } from "hono/utils/cookie";
import { bodyLimit } from "hono/body-limit";
import { streamSSE } from "hono/streaming";
import { z } from "zod";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { TwitchAuthService } from "@ghost-stream/domain/twitch/auth/twitch-auth-service.ts";
import { twitchSendInputSchema } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchChatService } from "@ghost-stream/domain/twitch/chat/twitch-chat-service.ts";
import type { GameCallService } from "@ghost-stream/domain/twitch/calls/game-call-service.ts";
import { createGameCallApi } from "./calls/game-call-api";
import { ledgerFailureResponse } from "../ledger-failure-response";
import type { ChatEmoteService } from "@ghost-stream/domain/twitch/chat/chat-emote-service.ts";
import type { TwitchModerationService } from "@ghost-stream/domain/twitch/moderation/twitch-moderation-service.ts";
import {
  createChatEmoteApi,
  createTwitchModerationApi,
  createTwitchBadgeApi,
} from "./twitch-enhancements-api";
import type { TwitchBadgeService } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import { TwitchChatFrame } from "@ghost-stream/domain/twitch/chat/twitch-chat-frame.ts";
import type { TwitchChatSnapshot } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type { TwitchOverviewService } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { createTwitchOverviewApi } from "./twitch-overview-api";
import { createGiveawayApi } from "./giveaways/giveaway-api";
import type { GiveawayService } from "@ghost-stream/domain/twitch/giveaways/giveaway-service.ts";
import { createChatWorkspaceApi } from "./chat/chat-workspace-api";
import type { ChatWorkspaceService } from "@ghost-stream/domain/twitch/chat/chat-workspace-service.ts";

/** Shared local Ledger access never supplies a Twitch person; Access mode additionally binds OAuth to its verified person. */
export type TwitchAuthRuntime = {
  readonly auth: TwitchAuthService;
  readonly chat?: TwitchChatService;
  readonly calls?: GameCallService;
  readonly emotes?: ChatEmoteService;
  readonly moderation?: TwitchModerationService;
  readonly badges?: TwitchBadgeService;
  readonly overview?: TwitchOverviewService;
  readonly giveaways?: GiveawayService;
  readonly workspace?: ChatWorkspaceService;
};
const callbackSchema = z.strictObject({
  state: z.string().length(64),
  code: z.string().min(1).max(2048),
  scope: z.string().max(8192).optional(),
});
const invalid = (message: string) => ledgerFailureResponse({ code: "invalid_input", message });

/** Browser-bound Authorization Code flow and explicit-account actions live behind Ledger access middleware. */
export function createTwitchAuthApi(runtime: TwitchAuthRuntime | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  const secure = runtime ? new URL(runtime.auth.connectionOrigin).protocol === "https:" : false;
  const sessionCookie = secure ? "__Secure-rb_twitch_session" : "rb_twitch_session_dev";
  const stateCookie = secure ? "__Secure-rb_twitch_state" : "rb_twitch_state_dev";
  const cookieOptions = { secure, httpOnly: true, sameSite: "Lax", path: "/api/twitch" } as const;
  let streams = 0;
  const regularBody = bodyLimit({
    maxSize: 8192,
    onError: () => invalid("Twitch requests must be smaller than 8 KiB."),
  });
  const preferencesBody = bodyLimit({
    maxSize: 128 * 1024,
    onError: () => invalid("Chat preferences must be smaller than 128 KiB."),
  });
  app.use("*", (context, next) =>
    context.req.path.endsWith("/chat/preferences")
      ? preferencesBody(context, next)
      : regularBody(context, next),
  );
  app.use("*", async (context, next) => {
    context.header("Cache-Control", "no-store");
    context.header("Referrer-Policy", "no-referrer");
    if (context.req.path.endsWith("/callback") || context.req.method !== "GET") {
      if (!runtime)
        return ledgerFailureResponse({
          code: "request_failed",
          message:
            "Twitch is not configured. Complete the private Twitch setup and restart the dev server.",
        });
      const origin = runtime.auth.connectionOrigin;
      if (
        new URL(context.req.url).host !== new URL(origin).host ||
        (context.req.method !== "GET" && context.req.header("Origin") !== origin)
      )
        return ledgerFailureResponse({
          code: "access_denied",
          message:
            "Open Chat at its configured connection URL before signing in or sending. This request origin is not allowed.",
        });
    }
    if (
      !context.req.path.endsWith("/callback") &&
      !context.req.path.endsWith("/events") &&
      !context.req.path.includes("/calls/") &&
      !context.req.path.includes("/moderation/") &&
      !context.req.path.includes("/giveaways/") &&
      !context.req.path.endsWith("/chat/logs") &&
      Object.keys(context.req.query()).length > 0
    )
      return invalid("Twitch endpoints do not accept a reporting profile or acting-user selector.");
    // A stale tab may assert the account it rendered; this is a fence, never an actor selector.
    const expected = context.req.header("X-Twitch-User");
    if (expected && runtime) {
      const account = await runtime.auth.session(getCookie(context, sessionCookie));
      if (!account.ok) return ledgerFailureResponse(account.error);
      if (!account.value || account.value.identity.userId !== expected)
        return ledgerFailureResponse({
          code: "access_denied",
          message: "The signed-in Twitch account changed. Refresh Chat before using this tab.",
        });
    }
    await next();
  });
  app.get("/status", async (context) => {
    if (!runtime) return context.json({ kind: "setup_required" });
    const secret = getCookie(context, sessionCookie);
    const result = await runtime.auth.status(secret);
    if (!result.ok) return ledgerFailureResponse(result.error);
    if (result.value.status.kind === "connected" && secret)
      setCookie(context, sessionCookie, secret, {
        ...cookieOptions,
        maxAge: result.value.sessionMaxAgeSeconds,
      });
    return context.json(result.value.status);
  });
  app.post("/connect", async (context) => {
    if (!runtime) return invalid("Twitch setup is required.");
    const result = await runtime.auth.begin();
    if (!result.ok) return ledgerFailureResponse(result.error);
    setCookie(context, stateCookie, result.value.cookie, { ...cookieOptions, maxAge: 600 });
    return context.json({ authorizationUrl: result.value.authorizationUrl });
  });
  app.get("/callback", async (context) => {
    if (!runtime) return invalid("Twitch setup is required.");
    const cookie = getCookie(context, stateCookie);
    deleteCookie(context, stateCookie, cookieOptions);
    const input = callbackSchema.safeParse(context.req.query());
    if (!input.success)
      return invalid(
        "Twitch sign-in was declined or returned an incomplete callback. Return to Chat and start sign-in again; no account was linked.",
      );
    const result = await runtime.auth.complete(input.data.state, cookie, input.data.code);
    if (!result.ok) return ledgerFailureResponse(result.error);
    if (runtime.calls) {
      const resumed = await runtime.calls.collector.resume("account_connected");
      if (!resumed.ok)
        console.error("game_call_resume_after_login_failure", { code: resumed.error.code });
    }
    if (runtime.giveaways) {
      const resumed = await runtime.giveaways.collector.resume("account_connected");
      if (!resumed.ok)
        console.error("giveaway_resume_after_login_failure", { code: resumed.error.code });
    }
    setCookie(context, sessionCookie, result.value, {
      ...cookieOptions,
      maxAge: runtime.auth.sessionLifetimeSeconds,
    });
    return context.redirect(`${runtime.auth.connectionOrigin}/?view=chat`, 303);
  });
  app.post("/logout", async (context) => {
    if (!runtime) return invalid("Twitch setup is required.");
    const result = await runtime.auth.logout(getCookie(context, sessionCookie));
    deleteCookie(context, sessionCookie, cookieOptions);
    return result.ok ? context.json({ ok: true }) : ledgerFailureResponse(result.error);
  });
  app.post("/disconnect", async (context) => {
    if (!runtime) return invalid("Twitch setup is required.");
    const result = await runtime.auth.disconnect(getCookie(context, sessionCookie));
    deleteCookie(context, sessionCookie, cookieOptions);
    return result.ok ? context.json({ ok: true }) : ledgerFailureResponse(result.error);
  });
  app.post("/messages", async (context) => {
    if (!runtime) return invalid("Twitch setup is required.");
    const input = twitchSendInputSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid(
        "Choose a channel and a message of 1–500 characters. The sending account comes from your Twitch session, not the request body.",
      );
    const result = await runtime.auth.send(getCookie(context, sessionCookie), input.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/events", async (context) => {
    if (!runtime?.chat) return invalid("Twitch chat streaming is not configured.");
    const query = z
      .strictObject({ channelId: twitchUserIdSchema.optional() })
      .safeParse(context.req.query());
    if (!query.success)
      return invalid("Choose one valid Twitch channel; actor selectors are not accepted.");
    const secret = getCookie(context, sessionCookie);
    const authorized = await runtime.auth.session(secret);
    if (!authorized.ok) return ledgerFailureResponse(authorized.error);
    if (!authorized.value)
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Sign in with Twitch before opening live chat.",
      });
    const monitored = runtime.chat.channels(authorized.value.identity);
    if (!monitored.ok) return ledgerFailureResponse(monitored.error);
    const channelIds = query.data.channelId ? [query.data.channelId] : monitored.value;
    for (const channel of channelIds) {
      const initial = runtime.chat.snapshot(authorized.value.identity, channel);
      if (!initial.ok) return ledgerFailureResponse(initial.error);
    }
    if (streams >= 64)
      return ledgerFailureResponse({
        code: "request_failed",
        message: "Too many chat views are open. Close unused chat tabs and retry.",
      });
    streams++;
    const chat = runtime.chat;
    return streamSSE(
      context,
      async (stream) => {
        const previous = new Map<string, TwitchChatSnapshot>();
        const pools = new Map<string, string>();
        let nextAuthorization = 0;
        let heartbeat = 0;
        let identity = authorized.value?.identity;
        const send = async (event: string, data: string) => {
          const deadline = Promise.withResolvers<void>();
          const timer = setTimeout(() => {
            stream.abort();
            deadline.reject(new Error("Chat stream write deadline exceeded"));
          }, 10_000);
          try {
            await Promise.race([stream.writeSSE({ event, data }), deadline.promise]);
          } finally {
            clearTimeout(timer);
          }
        };
        const validate = async () => {
          if (performance.now() < nextAuthorization) return true;
          const session = await runtime.auth.session(secret);
          if (!session.ok || !session.value) {
            await send("unavailable", "{}");
            return false;
          }
          identity = session.value.identity;
          nextAuthorization = performance.now() + 1000;
          return true;
        };
        try {
          if (!identity) return;
          await send("identity", JSON.stringify({ userId: identity.userId }));
          while (!stream.aborted) {
            if (!(await validate()) || !identity) return;
            const currentChannels = chat.channels(identity);
            if (!currentChannels.ok) {
              await send("unavailable", "{}");
              return;
            }
            const expectedChannels = query.data.channelId
              ? currentChannels.value.filter((id) => id === query.data.channelId)
              : currentChannels.value;
            if (
              expectedChannels.length !== channelIds.length ||
              channelIds.some((id) => !expectedChannels.includes(id))
            ) {
              await send("workspace", "{}");
              return;
            }
            for (const channel of channelIds) {
              if (!(await validate())) return;
              if (!identity) return;
              const snapshot = chat.snapshot(identity, channel);
              if (!snapshot.ok) {
                await send("unavailable", "{}");
                return;
              }
              const old = previous.get(channel);
              if (
                !old ||
                old.epoch !== snapshot.value.epoch ||
                old.revision !== snapshot.value.revision
              ) {
                await send(
                  "chat",
                  JSON.stringify(TwitchChatFrame.between(old ?? null, snapshot.value)),
                );
                previous.set(channel, snapshot.value);
              }
              if (runtime.calls) {
                const version = runtime.calls.version(identity, channel);
                if (!version.ok && version.error.code === "access_denied") continue;
                const serialized = JSON.stringify(
                  version.ok ? version.value : { kind: "unavailable", channelId: channel },
                );
                if (pools.get(channel) !== serialized) {
                  await send("pool", serialized);
                  pools.set(channel, serialized);
                }
              }
            }
            if (performance.now() >= heartbeat) {
              await send("heartbeat", "{}");
              heartbeat = performance.now() + 5000;
            }
            await stream.sleep(250);
          }
        } finally {
          streams--;
        }
      },
      async () => {
        console.error("twitch_browser_stream_failure");
      },
    );
  });
  app.post("/reconnect", async (context) => {
    if (!runtime?.chat) return invalid("Twitch chat is not configured.");
    const input = z
      .strictObject({ channelId: twitchUserIdSchema })
      .safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return invalid("Choose the current Twitch channel before reconnecting chat.");
    const account = await runtime.auth.session(getCookie(context, sessionCookie), true);
    if (!account.ok) return ledgerFailureResponse(account.error);
    if (!account.value)
      return ledgerFailureResponse({
        code: "access_denied",
        message: "Sign in with Twitch before reconnecting chat.",
      });
    const permitted = runtime.chat.snapshot(account.value.identity, input.data.channelId);
    if (!permitted.ok) return ledgerFailureResponse(permitted.error);
    runtime.chat.reconnect(account.value.identity);
    return context.json({ ok: true });
  });
  if (runtime?.calls)
    app.route(
      "/calls",
      createGameCallApi(runtime.calls, async ({ request, write }) => {
        const session = await runtime.auth.session(
          parseCookies(request.headers.get("Cookie") ?? "", sessionCookie)[sessionCookie],
          write,
        );
        return session.ok ? { ok: true, value: session.value?.identity ?? null } : session;
      }),
    );
  if (runtime?.overview)
    app.route("/overview", createTwitchOverviewApi(runtime, runtime.overview, sessionCookie));
  const giveaways = runtime?.giveaways;
  if (runtime && giveaways)
    app.route(
      "/giveaways",
      createGiveawayApi(giveaways, async ({ request, write }) => {
        const session = await runtime.auth.session(
          parseCookies(request.headers.get("Cookie") ?? "", sessionCookie)[sessionCookie],
          write,
        );
        if (!session.ok) return session;
        return { ok: true, value: session.value ? giveaways.actorFor(session.value) : null };
      }),
    );
  if (runtime?.workspace)
    app.route("/chat", createChatWorkspaceApi(runtime, runtime.workspace, sessionCookie));
  if (runtime?.badges)
    app.route("/badges", createTwitchBadgeApi(runtime, runtime.badges, sessionCookie));
  if (runtime?.emotes)
    app.route("/emotes", createChatEmoteApi(runtime, runtime.emotes, sessionCookie));
  if (runtime?.moderation)
    app.route("/moderation", createTwitchModerationApi(runtime, runtime.moderation, sessionCookie));
  return app;
}
