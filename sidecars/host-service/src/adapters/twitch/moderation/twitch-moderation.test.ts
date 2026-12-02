import { expect, it } from "bun:test";
import { z } from "zod";
import { createTwitchModerationSource } from "./twitch-moderation";
import { TwitchModeration } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { TwitchModerationCommand } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";

const actor = twitchUserIdSchema.parse("101");
const channel = twitchUserIdSchema.parse("202");
const target = twitchUserIdSchema.parse("303");
const account: TwitchAuthorizedAccount = {
  identity: {
    userId: actor,
    actor: LedgerActor.owner,
    login: "ghost",
    scopes: TwitchModeration.requestedScopes,
    expiresInSeconds: 3600,
  },
  tokens: { accessToken: "ghost-token", refreshToken: "ghost-refresh" },
  account: {
    userId: actor,
    login: "ghost",
    scopes: [...TwitchModeration.requestedScopes],
    expiresAt: 1000,
    validatedAt: 0,
    revision: "c8fb1d77-bf5c-4c03-ab65-ece51cdd782d",
    tokens: { nonce: "ab".repeat(12), ciphertext: "ab".repeat(32) },
  },
};
const settings = {
  broadcaster_id: channel,
  slow_mode: false,
  slow_mode_wait_time: null,
  follower_mode: false,
  follower_mode_duration: null,
  subscriber_mode: false,
  emote_mode: false,
  unique_chat_mode: false,
};
const jsonSchema = z.record(z.string(), z.json());

it("maps each moderation action to its documented endpoint using only the acting moderator's token and ID", async () => {
  const requests: { url: URL; method: string; body: z.infer<typeof jsonSchema> | null }[] = [];
  const source = createTwitchModerationSource(
    async (request) => {
      expect(request.headers.get("Authorization")).toBe("Bearer ghost-token");
      const url = new URL(request.url);
      const text = await request.text();
      const body = text ? jsonSchema.parse(JSON.parse(text)) : null;
      requests.push({ url, method: request.method, body });
      if (url.pathname.endsWith("/moderation/channels")) {
        expect(url.searchParams.get("user_id")).toBe(actor);
        return Response.json({ data: [{ broadcaster_id: channel }], pagination: {} });
      }
      if (url.pathname.endsWith("/automod/message")) {
        expect(body?.["user_id"]).toBe(actor);
        return new Response(null, { status: 204 });
      }
      expect(url.searchParams.get("moderator_id")).toBe(actor);
      expect(url.searchParams.get("broadcaster_id")).toBe(channel);
      if (url.pathname.endsWith("/chat/settings")) return Response.json({ data: [settings] });
      if (url.pathname.endsWith("/shield_mode"))
        return Response.json({ data: [{ is_active: body?.["is_active"] }] });
      if (url.pathname.endsWith("/unban_requests"))
        return Response.json({
          data: [
            { id: "request-1", broadcaster_id: channel, status: url.searchParams.get("status") },
          ],
        });
      if (
        url.pathname.endsWith("/suspicious_users") ||
        url.pathname.endsWith("/warnings") ||
        (url.pathname.endsWith("/bans") && request.method === "POST")
      )
        return Response.json({
          data: [{ broadcaster_id: channel, moderator_id: actor, user_id: target }],
        });
      return new Response(null, { status: 204 });
    },
    "app",
    () => 1000,
  );
  expect(await source.role(account, channel)).toEqual({ ok: true, value: "moderator" });
  const commands: TwitchModerationCommand[] = [
    { kind: "delete", messageId: "message-1" },
    { kind: "clear" },
    { kind: "ban", userId: target, reason: "Spam" },
    { kind: "timeout", userId: target, seconds: 600, reason: "Spam" },
    { kind: "unban", userId: target },
    { kind: "warn", userId: target, reason: "Read rules" },
    { kind: "announcement", message: "Welcome", color: "primary" },
    { kind: "pin", messageId: "message-1", duration: { kind: "seconds", seconds: 300 } },
    { kind: "update_pin", messageId: "message-1", duration: { kind: "stream" } },
    { kind: "unpin", messageId: "message-1" },
    { kind: "slow", setting: { kind: "on", seconds: 10 } },
    { kind: "followers", setting: { kind: "off" } },
    { kind: "delay", setting: { kind: "on", seconds: 4 } },
    { kind: "subscribers", enabled: true },
    { kind: "emotes_only", enabled: false },
    { kind: "unique", enabled: true },
    { kind: "automod", messageId: "held-1", decision: "ALLOW" },
    { kind: "shield", enabled: true },
    { kind: "unban_request", requestId: "request-1", decision: "approved", reason: "Reviewed" },
    { kind: "suspicious", userId: target, status: "RESTRICTED" },
    { kind: "suspicious", userId: target, status: "NO_TREATMENT" },
  ];
  for (const command of commands)
    expect((await source.act(account, channel, command)).ok).toBe(true);
  const bans = requests.filter(
    (request) => request.url.pathname.endsWith("/bans") && request.method === "POST",
  );
  expect(bans[0]?.body).toEqual({ data: { user_id: target, reason: "Spam" } });
  expect(bans[1]?.body).toEqual({ data: { user_id: target, duration: 600, reason: "Spam" } });
  const pins = requests.filter((request) => request.url.pathname.endsWith("/pins"));
  expect(pins.map((request) => request.method)).toEqual(["PUT", "PATCH", "DELETE"]);
  expect(pins[0]?.url.searchParams.get("duration_seconds")).toBe("300");
  expect(pins[1]?.url.searchParams.has("duration_seconds")).toBe(false);
  expect(requests.find((request) => request.body?.["follower_mode"] === false)?.body).toEqual({
    follower_mode: false,
  });
});

it("maps the broadcaster's role, raid, Shoutout and marker commands to their Helix endpoints with the broadcaster's own token", async () => {
  const requests: { url: URL; method: string; body: z.infer<typeof jsonSchema> | null }[] = [];
  const source = createTwitchModerationSource(
    async (request) => {
      expect(request.headers.get("Authorization")).toBe("Bearer ghost-token");
      const url = new URL(request.url);
      const text = await request.text();
      requests.push({
        url,
        method: request.method,
        body: text ? jsonSchema.parse(JSON.parse(text)) : null,
      });
      if (url.pathname.endsWith("/raids") && request.method === "POST")
        return Response.json({ data: [{ created_at: "2026-11-10T12:00:00Z", is_mature: false }] });
      if (url.pathname.endsWith("/streams/markers"))
        return Response.json({ data: [{ id: "marker-1", position_seconds: 90 }] });
      return new Response(null, { status: 204 });
    },
    "app",
    () => 1000,
  );
  const commands: TwitchModerationCommand[] = [
    { kind: "add_moderator", userId: target },
    { kind: "remove_moderator", userId: target },
    { kind: "add_vip", userId: target },
    { kind: "remove_vip", userId: target },
    { kind: "raid", userId: target },
    { kind: "cancel_raid" },
    { kind: "shoutout", userId: target },
    { kind: "marker", description: "Max win" },
  ];
  for (const command of commands) expect((await source.act(account, actor, command)).ok).toBe(true);
  expect(
    requests.map(
      (request) => `${request.method} ${request.url.pathname}?${request.url.searchParams}`,
    ),
  ).toEqual([
    `POST /helix/moderation/moderators?broadcaster_id=${actor}&user_id=${target}`,
    `DELETE /helix/moderation/moderators?broadcaster_id=${actor}&user_id=${target}`,
    `POST /helix/channels/vips?broadcaster_id=${actor}&user_id=${target}`,
    `DELETE /helix/channels/vips?broadcaster_id=${actor}&user_id=${target}`,
    `POST /helix/raids?from_broadcaster_id=${actor}&to_broadcaster_id=${target}`,
    `DELETE /helix/raids?broadcaster_id=${actor}`,
    `POST /helix/chat/shoutouts?from_broadcaster_id=${actor}&to_broadcaster_id=${target}&moderator_id=${actor}`,
    "POST /helix/streams/markers?",
  ]);
  expect(requests.at(-1)?.body).toEqual({ user_id: actor, description: "Max win" });

  // In another broadcaster's channel only the Shoutout goes to Twitch; the others are the broadcaster's alone.
  const count = requests.length;
  for (const command of commands.filter((entry) => entry.kind !== "shoutout"))
    expect(await source.act(account, channel, command)).toMatchObject({
      ok: false,
      error: { code: "access_denied" },
    });
  expect(requests).toHaveLength(count);
  expect(TwitchModeration.actions(TwitchModeration.requestedScopes, "moderator")).not.toContain(
    "raid",
  );
  expect(TwitchModeration.actions(TwitchModeration.requestedScopes, "moderator")).toContain(
    "shoutout",
  );
  expect(TwitchModeration.actions(TwitchModeration.requestedScopes, "broadcaster")).toContain(
    "add_vip",
  );
});

it("honors Twitch rate limits, rejects missing scopes, and reports uncertain outcomes without leaking secrets or retrying", async () => {
  let now = 1000;
  let requests = 0;
  const source = createTwitchModerationSource(
    async () => {
      requests++;
      return new Response("private-provider-body", {
        status: 429,
        headers: { "Retry-After": "5", "Ratelimit-Remaining": "0" },
      });
    },
    "app",
    () => now,
  );
  const command: TwitchModerationCommand = { kind: "clear" };
  expect((await source.act(account, channel, command)).ok).toBe(false);
  expect((await source.act(account, channel, command)).ok).toBe(false);
  expect(requests).toBe(1);
  now += 5001;
  const result = await source.act(account, channel, command);
  expect(requests).toBe(2);
  expect(JSON.stringify(result)).not.toContain("private-provider-body");
  const unscoped = { ...account, identity: { ...account.identity, scopes: [] } };
  expect((await source.act(unscoped, channel, command)).ok).toBe(false);
  expect(requests).toBe(2);
  const interrupted = createTwitchModerationSource(
    async () => {
      requests++;
      throw new Error("ghost-token");
    },
    "app",
    () => now,
  );
  expect(JSON.stringify(await interrupted.act(account, channel, command))).not.toContain(
    "ghost-token",
  );
  expect(requests).toBe(3);
});

it("supports read-only pin, Shield, and unban-request consent without promoting it to write permission", async () => {
  const scopes = [
    "moderator:read:chat_messages",
    "moderator:read:shield_mode",
    "moderator:read:unban_requests",
  ];
  const readonlyAccount = {
    ...account,
    identity: { ...account.identity, scopes },
    account: { ...account.account, scopes },
  };
  let requests = 0;
  const source = createTwitchModerationSource(
    async (request) => {
      requests++;
      expect(request.method).toBe("GET");
      expect(request.headers.get("Authorization")).toBe("Bearer ghost-token");
      if (new URL(request.url).pathname.endsWith("/shield_mode"))
        return Response.json({ data: [{ is_active: false }] });
      return Response.json({ data: [], pagination: {} });
    },
    "app",
    () => 1000,
  );
  expect(await source.pinned(readonlyAccount, channel)).toEqual({ ok: true, value: null });
  expect(await source.shield(readonlyAccount, channel)).toEqual({ ok: true, value: false });
  expect(await source.unbanRequests(readonlyAccount, channel, null)).toEqual({
    ok: true,
    value: { requests: [], cursor: null },
  });
  expect(TwitchModeration.actions(scopes, "broadcaster")).toEqual([]);
  expect(
    (await source.act(readonlyAccount, channel, { kind: "unpin", messageId: "message-1" })).ok,
  ).toBe(false);
  expect(requests).toBe(3);
});

it("checks a member's moderator role with the broadcaster's own token and scope", async () => {
  const requests: Request[] = [];
  const source = createTwitchModerationSource(
    async (request) => {
      requests.push(request);
      return Response.json({
        data:
          new URL(request.url).searchParams.get("user_id") === "404" ? [{ user_id: "404" }] : [],
      });
    },
    "app",
    () => 1000,
  );
  const broadcaster = {
    ...account,
    identity: { ...account.identity, scopes: ["moderator:read:moderators"] },
  };
  expect(await source.moderatorOf(broadcaster, twitchUserIdSchema.parse("404"))).toEqual({
    ok: true,
    value: true,
  });
  expect(await source.moderatorOf(broadcaster, twitchUserIdSchema.parse("505"))).toEqual({
    ok: true,
    value: false,
  });
  const url = new URL(requests[0]?.url ?? "");
  expect(url.pathname).toBe("/helix/moderation/moderators");
  expect(url.searchParams.get("broadcaster_id")).toBe(actor);
  expect(requests[0]?.headers.get("Authorization")).toBe("Bearer ghost-token");
  expect(requests[0]?.headers.get("Client-Id")).toBe("app");

  const unscoped = await source.moderatorOf(
    { ...account, identity: { ...account.identity, scopes: [] } },
    twitchUserIdSchema.parse("404"),
  );
  expect(unscoped).toMatchObject({ ok: false, error: { code: "access_denied" } });
  expect(requests).toHaveLength(2);
});
