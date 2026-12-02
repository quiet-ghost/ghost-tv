import { z } from "zod";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { chatChannelLoginSchema } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { ChatChannelSource } from "@ghost-stream/domain/twitch/chat/chat-workspace-service.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const responseSchema = z.object({
  data: z
    .array(
      z.object({
        id: twitchUserIdSchema,
        login: chatChannelLoginSchema,
        display_name: z.string().min(1).max(100),
      }),
    )
    // Helix's Get Users answers at most 100 users per request.
    .max(100),
});

/** Public channel lookup uses the requesting user's grant and a fixed Helix origin, never arbitrary URLs. */
export function createTwitchChatChannels(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): ChatChannelSource {
  return {
    async resolve(account, query) {
      try {
        const params = new URLSearchParams(
          query.kind === "login" ? [["login", query.value]] : query.values.map((id) => ["id", id]),
        );
        const response = await fetcher(
          new Request(`https://api.twitch.tv/helix/users?${params}`, {
            redirect: "error",
            signal: AbortSignal.timeout(10_000),
            headers: {
              Authorization: `Bearer ${account.tokens.accessToken}`,
              "Client-Id": clientId,
            },
          }),
        );
        if (!response.ok || !response.body) {
          await response.body?.cancel();
          return LedgerResult.error(
            "request_failed",
            "Twitch channel lookup is unavailable. Check the username and retry shortly.",
          );
        }
        const reader = response.body.getReader();
        const chunks: Uint8Array[] = [];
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
                "Twitch returned oversized channel metadata. Retry later.",
              );
            }
            chunks.push(next.value);
          }
        } finally {
          reader.releaseLock();
        }
        const parsed = responseSchema.safeParse(JSON.parse(Buffer.concat(chunks).toString("utf8")));
        if (
          !parsed.success ||
          parsed.data.data.some((channel) =>
            query.kind === "login"
              ? channel.login !== query.value
              : !query.values.includes(channel.id),
          )
        )
          return LedgerResult.error(
            "request_failed",
            "Twitch returned unexpected channel metadata. No channel was added.",
          );
        return LedgerResult.ok(
          parsed.data.data.map((channel) => ({
            userId: channel.id,
            login: channel.login,
            name: channel.display_name,
          })),
        );
      } catch {
        return LedgerResult.error(
          "request_failed",
          "Could not resolve this Twitch channel. Check the connection and retry; monitored channels are preserved.",
        );
      }
    },
  };
}
