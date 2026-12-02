import { z } from "zod";
import type { TwitchOverviewSource } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerCache } from "@ghost-stream/domain/ledger-cache.ts";
import type { TwitchAuthorizedAccount } from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";

const channelSchema = z.object({
  data: z
    .array(
      z.object({
        broadcaster_id: twitchUserIdSchema,
        broadcaster_login: z.string().regex(/^[a-zA-Z0-9_]{1,25}$/),
        broadcaster_name: z.string().min(1).max(100),
        title: z.string().max(1000),
        game_name: z.string().max(200),
        broadcaster_language: z.string().max(30),
      }),
    )
    .length(1),
});
const streamSchema = z.object({
  data: z
    .array(
      z.object({
        user_id: twitchUserIdSchema,
        type: z.literal("live"),
        viewer_count: z.number().int().nonnegative(),
        started_at: z.iso.datetime({ offset: true }),
      }),
    )
    .max(1),
});
const failed = () =>
  LedgerResult.error<never>(
    "request_failed",
    "Twitch stream data is unavailable. Refresh the overview to retry; live status is unknown.",
  );

/** Bounded Helix reads use existing user grants; stream/channel metadata needs no extra scopes. */
export function createTwitchOverviewSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
  now: () => number,
): TwitchOverviewSource {
  const cooldowns = LedgerCache.create<number>(3, 3, () => 1);
  const limited = (until: number) =>
    LedgerResult.error<never>(
      "twitch_rate_limited",
      `Twitch limited overview requests. Retry after ${Math.max(1, Math.ceil((until - now()) / 1000))} seconds; live status is unknown.`,
    );
  const read = async <T>(
    path: string,
    account: TwitchAuthorizedAccount,
    schema: z.ZodType<T>,
  ): Promise<LedgerResult<T>> => {
    const blocked = cooldowns.get(account.identity.userId) ?? 0;
    if (blocked > now()) return limited(blocked);
    try {
      const response = await fetcher(
        new Request(`https://api.twitch.tv/helix/${path}`, {
          headers: { Authorization: `Bearer ${account.tokens.accessToken}`, "Client-Id": clientId },
          signal: AbortSignal.timeout(10_000),
          redirect: "error",
        }),
      );
      if (!response.ok || !response.body) {
        await response.body?.cancel();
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
          cooldowns.set(account.identity.userId, until);
          return limited(until);
        }
        return failed();
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder("utf-8", { fatal: true });
      const chunks: string[] = [];
      let size = 0;
      try {
        for (;;) {
          const chunk = await reader.read();
          if (chunk.done) break;
          size += chunk.value.byteLength;
          if (size > 64 * 1024) {
            await reader.cancel();
            return failed();
          }
          chunks.push(decoder.decode(chunk.value, { stream: true }));
        }
        chunks.push(decoder.decode());
      } finally {
        reader.releaseLock();
      }
      const parsed = schema.safeParse(JSON.parse(chunks.join("")));
      return parsed.success ? LedgerResult.ok(parsed.data) : failed();
    } catch {
      return failed();
    }
  };
  return {
    async load(account, channel) {
      const [metadata, live] = await Promise.all([
        read(`channels?broadcaster_id=${channel}`, account, channelSchema),
        read(`streams?user_id=${channel}`, account, streamSchema),
      ]);
      if (!metadata.ok) return metadata;
      if (!live.ok) return live;
      const info = metadata.value.data[0];
      const stream = live.value.data[0];
      if (!info || info.broadcaster_id !== channel || (stream && stream.user_id !== channel))
        return failed();
      return LedgerResult.ok({
        channelId: channel,
        login: info.broadcaster_login,
        name: info.broadcaster_name,
        title: info.title,
        category: info.game_name,
        language: info.broadcaster_language,
        broadcast: stream
          ? { kind: "live", viewers: stream.viewer_count, startedAt: stream.started_at }
          : { kind: "offline" },
      });
    },
  };
}
