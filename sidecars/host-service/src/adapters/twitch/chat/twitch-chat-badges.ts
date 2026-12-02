import { z } from "zod";
import { twitchBadgeImageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import type { TwitchBadgeSource } from "@ghost-stream/domain/twitch/chat/twitch-chat-badges.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const responseSchema = z
  .object({
    data: z
      .array(
        z.object({
          set_id: z.string().min(1).max(100),
          versions: z
            .array(
              z.object({
                id: z.string().min(1).max(100),
                title: z.string().min(1).max(250),
                image_url_2x: twitchBadgeImageSchema,
              }),
            )
            .max(1000),
        }),
      )
      .max(3000),
  })
  .refine((body) => body.data.reduce((count, entry) => count + entry.versions.length, 0) <= 3000);
const failed = () =>
  LedgerResult.error<never>(
    "request_failed",
    "Twitch badge artwork is unavailable. Chat continues; badge metadata will retry later.",
  );

/** Helix badge reads use the requesting user's token; no extra scopes or broadcaster fallback are needed. */
export function createTwitchBadgeSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): TwitchBadgeSource {
  return {
    async load(account, channel) {
      try {
        const endpoint = channel ? `chat/badges?broadcaster_id=${channel}` : "chat/badges/global";
        const response = await fetcher(
          new Request(`https://api.twitch.tv/helix/${endpoint}`, {
            headers: {
              Authorization: `Bearer ${account.tokens.accessToken}`,
              "Client-Id": clientId,
            },
            signal: AbortSignal.timeout(10_000),
            redirect: "error",
          }),
        );
        if (!response.ok || !response.body) {
          await response.body?.cancel();
          return failed();
        }
        const reader = response.body.getReader();
        const decoder = new TextDecoder("utf-8", { fatal: true });
        let bytes = 0;
        const chunks: string[] = [];
        try {
          for (;;) {
            const chunk = await reader.read();
            if (chunk.done) break;
            bytes += chunk.value.byteLength;
            if (bytes > 4 * 1024 * 1024) {
              await reader.cancel();
              return failed();
            }
            chunks.push(decoder.decode(chunk.value, { stream: true }));
          }
          chunks.push(decoder.decode());
        } finally {
          reader.releaseLock();
        }
        const parsed = responseSchema.safeParse(JSON.parse(chunks.join("")));
        if (!parsed.success) return failed();
        return LedgerResult.ok(
          parsed.data.data.flatMap((set) =>
            set.versions.map((version) => ({
              setId: set.set_id,
              version: version.id,
              title: version.title,
              imageUrl: version.image_url_2x,
            })),
          ),
        );
      } catch {
        return failed();
      }
    },
  };
}
