import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerCache } from "@ghost-stream/domain/ledger-cache.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import { giveawayBotLoginSchema } from "@ghost-stream/domain/twitch/giveaways/giveaway.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { GiveawaySource } from "@ghost-stream/domain/twitch/giveaways/giveaway-source.ts";
import { createTwitchModerationSource } from "../moderation/twitch-moderation";

const usersSchema = z.object({
  data: z.array(z.object({ id: twitchUserIdSchema, login: giveawayBotLoginSchema })).max(50),
});
const sentSchema = z.object({
  data: z
    .array(
      z.object({
        message_id: z.string().max(128).default(""),
        is_sent: z.boolean(),
        drop_reason: z
          .object({ message: z.string().max(1000), code: z.string().max(128) })
          .nullish(),
      }),
    )
    .length(1),
});

/** Explicit bot resolution and owner chat writes use bounded Helix payloads and never retry uncertain announcements. */
export function createTwitchGiveawaySource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
  now: () => number,
): GiveawaySource {
  const roles = createTwitchModerationSource(fetcher, clientId, now);
  const cooldowns = LedgerCache.create<number>(3, 3, () => 1);
  const request = async <T>(
    account: TwitchAuthorizedAccount,
    path: string,
    method: "GET" | "POST",
    body: string | null,
    schema: z.ZodType<T>,
  ): Promise<LedgerResult<T>> => {
    const until = cooldowns.get(account.identity.userId) ?? 0;
    if (until > now())
      return LedgerResult.error(
        "twitch_rate_limited",
        `Twitch rate limit is active for this account. Wait ${Math.ceil((until - now()) / 1000)} seconds; no request was sent.`,
      );
    try {
      const options: RequestInit = {
        method,
        redirect: "error",
        signal: AbortSignal.timeout(10_000),
        headers: {
          Authorization: `Bearer ${account.tokens.accessToken}`,
          "Client-Id": clientId,
          "Content-Type": "application/json",
        },
      };
      if (method === "POST") options.body = body;
      const response = await fetcher(new Request(`https://api.twitch.tv/helix/${path}`, options));
      if (!response.ok || !response.body) {
        await response.body?.cancel();
        if (response.status === 429) {
          const retry = Number(response.headers.get("Retry-After"));
          const reset = Number(response.headers.get("Ratelimit-Reset")) * 1000;
          const delay =
            Number.isFinite(retry) && retry > 0
              ? retry * 1000
              : Number.isFinite(reset) && reset > now()
                ? reset - now()
                : 60_000;
          cooldowns.set(
            account.identity.userId,
            now() + Math.min(3_600_000, Math.max(1000, delay)),
          );
          return LedgerResult.error(
            "twitch_rate_limited",
            "Twitch rejected this giveaway request at its rate limit. The request was not automatically retried.",
          );
        }
        if (response.status === 401 || response.status === 403)
          return LedgerResult.error(
            "access_denied",
            "Twitch denied this account's giveaway request. Reconnect the relevant account and check its permissions.",
          );
        return LedgerResult.error(
          "request_failed",
          "Twitch did not confirm the giveaway request. Check chat before announcing manually; saved giveaway results are preserved.",
        );
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder("utf-8", { fatal: true });
      const chunks: string[] = [];
      let bytes = 0;
      try {
        for (;;) {
          const next = await reader.read();
          if (next.done) break;
          bytes += next.value.byteLength;
          if (bytes > 64 * 1024) {
            await reader.cancel();
            return LedgerResult.error(
              "request_failed",
              "Twitch returned an oversized giveaway response. Delivery is unconfirmed; check chat before posting manually.",
            );
          }
          chunks.push(decoder.decode(next.value, { stream: true }));
        }
        chunks.push(decoder.decode());
      } finally {
        reader.releaseLock();
      }
      const parsed = schema.safeParse(JSON.parse(chunks.join("")));
      return parsed.success
        ? LedgerResult.ok(parsed.data)
        : LedgerResult.error(
            "request_failed",
            "Twitch returned an unreadable giveaway response. Check chat before announcing manually; no automatic retry was attempted.",
          );
    } catch {
      return LedgerResult.error(
        "request_failed",
        "The Twitch giveaway request was interrupted. Delivery is unknown; check chat before announcing manually. No automatic retry was attempted.",
      );
    }
  };
  return {
    role: roles.role,
    async bots(account, logins) {
      if (!logins.length) return LedgerResult.ok([]);
      const query = new URLSearchParams(logins.map((login) => ["login", login]));
      const response = await request(account, `users?${query}`, "GET", null, usersSchema);
      if (!response.ok) return response;
      const users = response.value.data;
      if (
        users.length !== logins.length ||
        new Set(users.map((user) => user.login)).size !== logins.length ||
        users.some((user) => !logins.includes(user.login))
      )
        return LedgerResult.error(
          "invalid_input",
          "One or more bot usernames could not be resolved on Twitch. Check the configured names before opening entries.",
        );
      return LedgerResult.ok(users.map((user) => ({ userId: user.id, login: user.login })));
    },
    async announce(owner, channel, text) {
      if (owner.identity.userId !== channel || !owner.identity.scopes.includes("user:write:chat"))
        return LedgerResult.error(
          "access_denied",
          "Giveaway announcements require the broadcaster's own chat-write grant.",
        );
      const result = await request(
        owner,
        "chat/messages",
        "POST",
        JSON.stringify({ broadcaster_id: channel, sender_id: channel, message: text }),
        sentSchema,
      );
      if (!result.ok) return result;
      const receipt = result.value.data[0];
      if (!receipt || (receipt.is_sent && !receipt.message_id))
        return LedgerResult.error(
          "request_failed",
          "Twitch returned no announcement receipt. Check chat; the saved draw was not repeated.",
        );
      return receipt.is_sent
        ? LedgerResult.ok({ kind: "sent", messageId: receipt.message_id })
        : LedgerResult.ok({
            kind: "dropped",
            code: receipt.drop_reason?.code ?? "unknown",
            message: receipt.drop_reason?.message ?? "Twitch supplied no delivery reason.",
          });
    },
  };
}
