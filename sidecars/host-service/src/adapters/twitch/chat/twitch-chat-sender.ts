import { z } from "zod";
import type {
  TwitchSendInput,
  TwitchSendResult,
} from "@ghost-stream/domain/twitch/auth/twitch-auth.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const sendResponse = z.object({
  data: z
    .array(
      z.object({
        message_id: z.string().default(""),
        is_sent: z.boolean(),
        drop_reason: z
          .object({ code: z.string().max(256), message: z.string().max(2048) })
          .nullable()
          .optional(),
      }),
    )
    .length(1),
});

/** Sends one chat message as `actor` with their own token. Ambiguous deliveries are reported, never resent. */
export function createTwitchChatSender(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
) {
  return {
    async send(
      accessToken: string,
      actor: TwitchUserId,
      input: TwitchSendInput,
    ): Promise<LedgerResult<TwitchSendResult>> {
      try {
        type SendMessageBody = {
          broadcaster_id: string;
          sender_id: string;
          message: string;
          reply_parent_message_id?: string;
        };
        const payload: SendMessageBody = {
          broadcaster_id: input.channelId,
          sender_id: actor,
          message: input.message,
        };
        if (input.replyTo) payload.reply_parent_message_id = input.replyTo;
        const response = await fetcher(
          new Request("https://api.twitch.tv/helix/chat/messages", {
            method: "POST",
            redirect: "error",
            signal: AbortSignal.timeout(10_000),
            headers: {
              Authorization: `Bearer ${accessToken}`,
              "Client-Id": clientId,
              "Content-Type": "application/json",
            },
            body: JSON.stringify(payload),
          }),
        );
        if (response.status === 401 || response.status === 403)
          return LedgerResult.error(
            "access_denied",
            "Twitch denied this account's message. Refresh the connection and check your channel permissions before trying again.",
          );
        if (!response.ok)
          return LedgerResult.error(
            "request_failed",
            "Twitch did not confirm the message. Check the channel before retrying; the message was not automatically resent.",
          );
        const parsed = sendResponse.safeParse(await response.json());
        const result = parsed.success ? parsed.data.data[0] : undefined;
        if (!result || (result.is_sent && !result.message_id))
          return LedgerResult.error(
            "request_failed",
            "Twitch returned an unreadable send receipt. Check the channel before retrying; the message was not automatically resent.",
          );
        return result.is_sent
          ? LedgerResult.ok({ kind: "sent", messageId: result.message_id })
          : LedgerResult.ok({
              kind: "dropped",
              code: result.drop_reason?.code ?? "unknown",
              message:
                result.drop_reason?.message ??
                "Twitch did not send this message and supplied no reason.",
            });
      } catch {
        return LedgerResult.error(
          "request_failed",
          "The Twitch send request was interrupted. Delivery is unknown; check the channel before retrying. No automatic resend was attempted.",
        );
      }
    },
  };
}
export type TwitchChatSender = ReturnType<typeof createTwitchChatSender>;
