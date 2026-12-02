import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TwitchUserId } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { twitchChatMessageSchema } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import type { TwitchChatMessage } from "@ghost-stream/domain/twitch/chat/twitch-chat.ts";
import { IrcMessage } from "./irc/irc-message";
import { ircChatEvents } from "./irc/irc-chat-events";

/**
 * A channel's recent chat from recent-messages.robotty.de (what Chatterino uses), as raw IRC lines read with the IRC
 * reader's parser. It is public: no token or Twitch identity is ever sent, only the channel's login in the path.
 */
export type RecentMessagesSource = {
  read(channel: TwitchUserId, login: string): Promise<LedgerResult<readonly TwitchChatMessage[]>>;
};

export const recentMessagesLimits = {
  /** Lines asked for and read; the service keeps 800 per channel. */
  lines: 800,
  /** The largest response body read. */
  bytes: 2 * 1024 * 1024,
  timeoutMs: 8000,
} as const;
const userAgent = "ghost-stream/1.0 (chat history)";
const responseSchema = z.object({
  messages: z.array(z.string()).max(5000),
  error: z.string().nullable().optional(),
});

const unavailable = () =>
  LedgerResult.error<never>(
    "request_failed",
    "Recent chat could not be read from recent-messages.robotty.de. Saved history still shows; it is tried once more later.",
  );

async function boundedText(response: Response): Promise<LedgerResult<string>> {
  const length = Number(response.headers.get("content-length"));
  if (Number.isFinite(length) && length > recentMessagesLimits.bytes) return unavailable();
  if (!response.body) return unavailable();
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  const chunks: string[] = [];
  let bytes = 0;
  try {
    for (;;) {
      const chunk = await reader.read();
      if (chunk.done) break;
      bytes += chunk.value.byteLength;
      if (bytes > recentMessagesLimits.bytes) {
        await reader.cancel();
        return unavailable();
      }
      chunks.push(decoder.decode(chunk.value, { stream: true }));
    }
    chunks.push(decoder.decode());
    return LedgerResult.ok(chunks.join(""));
  } catch {
    return unavailable();
  } finally {
    reader.releaseLock();
  }
}

/** A line's receive time: Twitch's `tmi-sent-ts`, else the service's own `rm-received-ts` (milliseconds). */
function sentAt(message: IrcMessage): string | null {
  for (const name of ["tmi-sent-ts", "rm-received-ts"]) {
    const value = Number(message.tags.get(name));
    if (Number.isSafeInteger(value) && value > 0) return new Date(value).toISOString();
  }
  return null;
}

export const RecentMessages = {
  /**
   * The chat messages among `lines` for `channel`, oldest first: PRIVMSG and USERNOTICE rows as the IRC reader maps
   * them, without the ones Twitch deleted (`rm-deleted`) and without lines that do not read as chat.
   */
  parse(lines: readonly string[], channel: TwitchUserId): TwitchChatMessage[] {
    const users = new Map<string, TwitchUserId>();
    const messages: TwitchChatMessage[] = [];
    for (const line of lines.slice(-recentMessagesLimits.lines)) {
      const message = IrcMessage.parse(line);
      if (!message || message.tags.get("rm-deleted") === "1") continue;
      const at = sentAt(message);
      if (!at) continue;
      const read = ircChatEvents(message, channel, {
        userOf: (login) => users.get(login),
        channelName: () => undefined,
      });
      if (read.kind !== "events") continue;
      for (const event of read.events) {
        if (event.kind !== "message") continue;
        const parsed = twitchChatMessageSchema.safeParse({ ...event.message, receivedAt: at });
        if (!parsed.success) continue;
        messages.push(parsed.data);
        users.set(parsed.data.login, parsed.data.userId);
      }
    }
    return messages;
  },
} as const;

export function createRecentMessagesSource(
  fetcher: (request: Request) => Promise<Response>,
): RecentMessagesSource {
  return {
    async read(channel, login) {
      if (!twitchUserIdSchema.safeParse(channel).success || !/^[a-z0-9_]{1,25}$/.test(login))
        return LedgerResult.error("invalid_input", "Recent chat needs a channel's Twitch login.");
      try {
        const response = await fetcher(
          new Request(
            `https://recent-messages.robotty.de/api/v2/recent-messages/${login}?limit=${recentMessagesLimits.lines}`,
            {
              headers: { "User-Agent": userAgent, Accept: "application/json" },
              credentials: "omit",
              redirect: "error",
              signal: AbortSignal.timeout(recentMessagesLimits.timeoutMs),
            },
          ),
        );
        if (!response.ok) return unavailable();
        const text = await boundedText(response);
        if (!text.ok) return text;
        const body = responseSchema.safeParse(JSON.parse(text.value));
        if (!body.success) return unavailable();
        return LedgerResult.ok(RecentMessages.parse(body.data.messages, channel));
      } catch {
        return unavailable();
      }
    },
  };
}
