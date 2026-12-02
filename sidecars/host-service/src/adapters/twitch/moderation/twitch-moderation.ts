import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import {
  TwitchModeration,
  twitchChatSettingsSchema,
  twitchPinnedMessageSchema,
  twitchUnbanPageSchema,
} from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { TwitchModerationSource } from "@ghost-stream/domain/twitch/moderation/twitch-moderation.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const rolePage = z.object({
  data: z.array(z.object({ broadcaster_id: z.string() })).max(100),
  pagination: z.object({ cursor: z.string().max(2048).optional() }),
});
const pinPage = z.object({
  data: z
    .array(
      z.object({
        message_id: z.string(),
        broadcaster_id: z.string(),
        sender_user_name: z.string(),
        message: z.object({ text: z.string() }),
        ends_at: z.string().nullable(),
      }),
    )
    .max(1),
});
const unbanPage = z.object({
  data: z
    .array(
      z.object({
        id: z.string(),
        broadcaster_id: z.string(),
        user_id: z.string(),
        user_name: z.string(),
        text: z.string(),
        created_at: z.string(),
      }),
    )
    .max(20),
  pagination: z.object({ cursor: z.string().max(2048).optional() }),
});
const scopeFailure = (scope: string) =>
  LedgerResult.error<never>(
    "access_denied",
    `Reconnect your own Twitch account with ${scope} permission to use this control.`,
  );
const broadcasterFailure = () =>
  LedgerResult.error<never>(
    "access_denied",
    "Only the broadcaster's own sign-in can change moderators, VIPs, raids and stream markers. No action was sent.",
  );
const parameters = (account: TwitchAuthorizedAccount, channel: TwitchUserId) =>
  new URLSearchParams({ broadcaster_id: channel, moderator_id: account.identity.userId });

/** All query/body actor fields come from the validated account. Mutations are never retried automatically. */
export function createTwitchModerationSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
  now: () => number,
): TwitchModerationSource {
  const cooldowns = new Map<string, number>();
  const request = async <T>(
    account: TwitchAuthorizedAccount,
    method: string,
    path: string,
    query: URLSearchParams,
    body: string | null,
    schema: z.ZodType<T>,
    expectedStatus = 200,
  ): Promise<LedgerResult<T>> => {
    const actor = account.identity.userId;
    const key = `${actor}:${path}`;
    for (const [id, expiry] of cooldowns) if (expiry <= now()) cooldowns.delete(id);
    const blocked = Math.max(cooldowns.get(actor) ?? 0, cooldowns.get(key) ?? 0);
    if (blocked > now())
      return LedgerResult.error(
        "twitch_rate_limited",
        `Twitch rate limit is active. Retry after ${Math.ceil((blocked - now()) / 1000)} seconds; no action was sent.`,
      );
    try {
      const response = await fetcher(
        new Request(`https://api.twitch.tv/helix/${path}?${query}`, {
          method,
          redirect: "error",
          signal: AbortSignal.timeout(10_000),
          headers: {
            Authorization: `Bearer ${account.tokens.accessToken}`,
            "Client-Id": clientId,
            "Content-Type": "application/json",
          },
          body,
        }),
      );
      if (response.status === 429) {
        const seconds = Number(response.headers.get("Retry-After"));
        const reset = Number(response.headers.get("Ratelimit-Reset")) * 1000;
        const delay =
          Number.isFinite(seconds) && seconds > 0
            ? seconds * 1000
            : Number.isFinite(reset) && reset > now()
              ? reset - now()
              : 60_000;
        const until = now() + Math.min(3_600_000, Math.max(1000, delay));
        cooldowns.set(response.headers.get("Ratelimit-Remaining") === "0" ? actor : key, until);
        return LedgerResult.error(
          "twitch_rate_limited",
          `Twitch rejected this request at its rate limit. Retry after ${Math.ceil((until - now()) / 1000)} seconds; no automatic retry was attempted.`,
        );
      }
      if (response.status === 401 || response.status === 403)
        return LedgerResult.error(
          "access_denied",
          "Twitch denied this action or read. Check your channel role, granted scopes, and target restrictions; another person's token was not used.",
        );
      if (response.status === 404)
        return LedgerResult.error(
          "not_found",
          "Twitch could not find that message, user, or request. Refresh the channel state before trying again.",
        );
      if (response.status === 400 || response.status === 409 || response.status === 422)
        return LedgerResult.error(
          "invalid_input",
          "Twitch rejected this action or the target state changed. Refresh the channel state and check the target and values before trying again.",
        );
      if (response.status !== expectedStatus)
        return LedgerResult.error(
          "request_failed",
          "Twitch did not confirm the request. Check the channel before retrying a mutation; no automatic retry was attempted.",
        );
      const parsed = schema.safeParse(response.status === 204 ? null : await response.json());
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : LedgerResult.error(
            "request_failed",
            "Twitch returned an unexpected receipt. Refresh the channel to check the outcome before retrying.",
          );
    } catch {
      return LedgerResult.error(
        "request_failed",
        "The Twitch request was interrupted. A mutation may have completed; check the channel before retrying. No automatic retry was attempted.",
      );
    }
  };
  return {
    async moderatorOf(broadcaster, userId) {
      if (!broadcaster.identity.scopes.includes("moderator:read:moderators"))
        return LedgerResult.error(
          "access_denied",
          "The owner's Twitch sign-in lacks moderator:read:moderators, so moderators cannot be verified. The owner should use Update Twitch permissions; nothing was allowed.",
        );
      const result = await request(
        broadcaster,
        "GET",
        "moderation/moderators",
        new URLSearchParams({ broadcaster_id: broadcaster.identity.userId, user_id: userId }),
        null,
        z.object({ data: z.array(z.object({ user_id: z.string() })).max(1) }),
      );
      return result.ok
        ? LedgerResult.ok(result.value.data.some((entry) => entry.user_id === userId))
        : result;
    },
    async role(account, channel) {
      if (account.identity.userId === channel) return LedgerResult.ok("broadcaster");
      if (!account.identity.scopes.includes("user:read:moderated_channels"))
        return scopeFailure("user:read:moderated_channels");
      const cursors = new Set<string>();
      let after: string | null = null;
      for (let page = 0; page < 10; page++) {
        const query = new URLSearchParams({ user_id: account.identity.userId, first: "100" });
        if (after) query.set("after", after);
        const result = await request(account, "GET", "moderation/channels", query, null, rolePage);
        if (!result.ok) return result;
        if (result.value.data.some((entry) => entry.broadcaster_id === channel))
          return LedgerResult.ok("moderator");
        after = result.value.pagination.cursor ?? null;
        if (!after) return LedgerResult.ok("viewer");
        if (cursors.has(after)) break;
        cursors.add(after);
      }
      return LedgerResult.error(
        "request_failed",
        "Twitch moderator-channel lookup exceeded its bounded pagination window. Channel authority could not be verified; no private data or actions were allowed.",
      );
    },
    async settings(account, channel) {
      const result = await request(
        account,
        "GET",
        "chat/settings",
        parameters(account, channel),
        null,
        z.object({
          data: z
            .array(twitchChatSettingsSchema.extend({ broadcaster_id: z.literal(channel) }))
            .length(1),
        }),
      );
      const settings = result.ok ? result.value.data[0] : null;
      return !result.ok
        ? result
        : settings
          ? LedgerResult.ok(twitchChatSettingsSchema.parse(settings))
          : LedgerResult.error(
              "request_failed",
              "Twitch did not return chat settings. Refresh the moderation panel.",
            );
    },
    async pinned(account, channel) {
      if (!TwitchModeration.readable(account.identity.scopes).includes("pins"))
        return scopeFailure("moderator:manage:chat_messages");
      const result = await request(
        account,
        "GET",
        "chat/pins",
        parameters(account, channel),
        null,
        pinPage,
      );
      if (!result.ok) return result;
      const pin = result.value.data[0];
      if (!pin) return LedgerResult.ok(null);
      if (pin.broadcaster_id !== channel)
        return LedgerResult.error(
          "request_failed",
          "Twitch returned a pin for another channel. Refresh the panel; it was not displayed.",
        );
      const parsed = twitchPinnedMessageSchema.safeParse({
        id: pin.message_id,
        name: pin.sender_user_name,
        text: pin.message.text,
        endsAt: pin.ends_at,
      });
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : LedgerResult.error(
            "request_failed",
            "Twitch returned malformed pinned-message data. Refresh the panel; it was not displayed.",
          );
    },
    async shield(account, channel) {
      if (!TwitchModeration.readable(account.identity.scopes).includes("shield"))
        return scopeFailure("moderator:manage:shield_mode");
      const result = await request(
        account,
        "GET",
        "moderation/shield_mode",
        parameters(account, channel),
        null,
        z.object({ data: z.tuple([z.object({ is_active: z.boolean() })]) }),
      );
      return result.ok ? LedgerResult.ok(result.value.data[0].is_active) : result;
    },
    async unbanRequests(account, channel, cursor) {
      if (!TwitchModeration.readable(account.identity.scopes).includes("unban_requests"))
        return scopeFailure("moderator:manage:unban_requests");
      const query = parameters(account, channel);
      query.set("status", "pending");
      query.set("first", "20");
      if (cursor) query.set("after", cursor);
      const result = await request(
        account,
        "GET",
        "moderation/unban_requests",
        query,
        null,
        unbanPage,
      );
      if (!result.ok) return result;
      if (result.value.data.some((entry) => entry.broadcaster_id !== channel))
        return LedgerResult.error(
          "request_failed",
          "Twitch returned requests for another channel; they were not displayed.",
        );
      const parsed = twitchUnbanPageSchema.safeParse({
        requests: result.value.data.map((entry) => ({
          id: entry.id,
          userId: entry.user_id,
          name: entry.user_name,
          text: entry.text,
          createdAt: entry.created_at,
        })),
        cursor: result.value.pagination.cursor ?? null,
      });
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : LedgerResult.error(
            "request_failed",
            "Twitch returned malformed unban requests. Refresh the panel; they were not displayed.",
          );
    },
    async act(account, channel, command) {
      const scope = TwitchModeration.scope(command.kind);
      if (!account.identity.scopes.includes(scope)) return scopeFailure(scope);
      const query = parameters(account, channel);
      const empty = async (method: string, path: string, body: string | null = null) => {
        const result = await request(account, method, path, query, body, z.null(), 204);
        return result.ok ? LedgerResult.ok(undefined) : result;
      };
      const echo = async (
        method: string,
        path: string,
        body: string | null,
        target: TwitchUserId,
      ) => {
        const result = await request(
          account,
          method,
          path,
          query,
          body,
          z.object({
            data: z.tuple([
              z.object({
                broadcaster_id: z.literal(channel),
                moderator_id: z.literal(account.identity.userId),
                user_id: z.literal(target),
              }),
            ]),
          }),
        );
        return result.ok ? LedgerResult.ok(undefined) : result;
      };
      const settings = async (body: string) => {
        const result = await request(
          account,
          "PATCH",
          "chat/settings",
          query,
          body,
          z.object({
            data: z.tuple([
              twitchChatSettingsSchema.extend({ broadcaster_id: z.literal(channel) }),
            ]),
          }),
        );
        return result.ok ? LedgerResult.ok(undefined) : result;
      };
      switch (command.kind) {
        case "delete":
          query.set("message_id", command.messageId);
          return empty("DELETE", "moderation/chat");
        case "clear":
          return empty("DELETE", "moderation/chat");
        case "ban":
          return echo(
            "POST",
            "moderation/bans",
            JSON.stringify({ data: { user_id: command.userId, reason: command.reason } }),
            command.userId,
          );
        case "timeout":
          return echo(
            "POST",
            "moderation/bans",
            JSON.stringify({
              data: { user_id: command.userId, duration: command.seconds, reason: command.reason },
            }),
            command.userId,
          );
        case "unban":
          query.set("user_id", command.userId);
          return empty("DELETE", "moderation/bans");
        case "warn":
          return echo(
            "POST",
            "moderation/warnings",
            JSON.stringify({ data: { user_id: command.userId, reason: command.reason } }),
            command.userId,
          );
        case "announcement":
          return empty(
            "POST",
            "chat/announcements",
            JSON.stringify({ message: command.message, color: command.color }),
          );
        case "pin":
        case "update_pin":
        case "unpin": {
          query.set("message_id", command.messageId);
          if (command.kind !== "unpin" && command.duration.kind === "seconds")
            query.set("duration_seconds", String(command.duration.seconds));
          return empty(
            command.kind === "pin" ? "PUT" : command.kind === "update_pin" ? "PATCH" : "DELETE",
            "chat/pins",
          );
        }
        case "slow":
          return settings(
            JSON.stringify(
              command.setting.kind === "on"
                ? { slow_mode: true, slow_mode_wait_time: command.setting.seconds }
                : { slow_mode: false },
            ),
          );
        case "followers":
          return settings(
            JSON.stringify(
              command.setting.kind === "on"
                ? { follower_mode: true, follower_mode_duration: command.setting.minutes }
                : { follower_mode: false },
            ),
          );
        case "delay":
          return settings(
            JSON.stringify(
              command.setting.kind === "on"
                ? {
                    non_moderator_chat_delay: true,
                    non_moderator_chat_delay_duration: command.setting.seconds,
                  }
                : { non_moderator_chat_delay: false },
            ),
          );
        case "subscribers":
          return settings(JSON.stringify({ subscriber_mode: command.enabled }));
        case "emotes_only":
          return settings(JSON.stringify({ emote_mode: command.enabled }));
        case "unique":
          return settings(JSON.stringify({ unique_chat_mode: command.enabled }));
        case "automod": {
          query.delete("broadcaster_id");
          query.delete("moderator_id");
          return empty(
            "POST",
            "moderation/automod/message",
            JSON.stringify({
              user_id: account.identity.userId,
              msg_id: command.messageId,
              action: command.decision,
            }),
          );
        }
        case "shield": {
          const result = await request(
            account,
            "PUT",
            "moderation/shield_mode",
            query,
            JSON.stringify({ is_active: command.enabled }),
            z.object({ data: z.tuple([z.object({ is_active: z.literal(command.enabled) })]) }),
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
        case "unban_request": {
          query.set("unban_request_id", command.requestId);
          query.set("status", command.decision);
          query.set("resolution_text", command.reason);
          const result = await request(
            account,
            "PATCH",
            "moderation/unban_requests",
            query,
            null,
            z.object({
              data: z.tuple([
                z.object({
                  id: z.literal(command.requestId),
                  broadcaster_id: z.literal(channel),
                  status: z.literal(command.decision),
                }),
              ]),
            }),
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
        case "suspicious": {
          if (command.status === "NO_TREATMENT") {
            query.set("user_id", command.userId);
            return echo("DELETE", "moderation/suspicious_users", null, command.userId);
          }
          return echo(
            "POST",
            "moderation/suspicious_users",
            JSON.stringify({ user_id: command.userId, status: command.status }),
            command.userId,
          );
        }
        case "add_moderator":
        case "remove_moderator":
        case "add_vip":
        case "remove_vip": {
          if (channel !== account.identity.userId) return broadcasterFailure();
          const roles = new URLSearchParams({ broadcaster_id: channel, user_id: command.userId });
          const result = await request(
            account,
            command.kind.startsWith("add") ? "POST" : "DELETE",
            command.kind.endsWith("vip") ? "channels/vips" : "moderation/moderators",
            roles,
            null,
            z.null(),
            204,
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
        case "raid": {
          if (channel !== account.identity.userId) return broadcasterFailure();
          const result = await request(
            account,
            "POST",
            "raids",
            new URLSearchParams({
              from_broadcaster_id: channel,
              to_broadcaster_id: command.userId,
            }),
            null,
            z.object({ data: z.tuple([z.object({ created_at: z.string() })]) }),
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
        case "cancel_raid": {
          if (channel !== account.identity.userId) return broadcasterFailure();
          const result = await request(
            account,
            "DELETE",
            "raids",
            new URLSearchParams({ broadcaster_id: channel }),
            null,
            z.null(),
            204,
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
        case "shoutout": {
          const result = await request(
            account,
            "POST",
            "chat/shoutouts",
            new URLSearchParams({
              from_broadcaster_id: channel,
              to_broadcaster_id: command.userId,
              moderator_id: account.identity.userId,
            }),
            null,
            z.null(),
            204,
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
        case "marker": {
          if (channel !== account.identity.userId) return broadcasterFailure();
          const result = await request(
            account,
            "POST",
            "streams/markers",
            new URLSearchParams(),
            JSON.stringify({ user_id: channel, description: command.description }),
            z.object({ data: z.tuple([z.object({ id: z.string() })]) }),
          );
          return result.ok ? LedgerResult.ok(undefined) : result;
        }
      }
    },
  };
}
