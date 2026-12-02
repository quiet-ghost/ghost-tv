import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import type { TwitchWhisperSource } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { createTwitchChatChannels } from "../chat/twitch-chat-channels";

const helixError = z.object({ message: z.string().max(500) });
const unconfirmed =
  "Twitch did not confirm the whisper, so it may or may not have arrived. Check with the recipient before sending again; it was not resent.";

/** Twitch's own reason, when its error body has one. */
async function reason(response: Response): Promise<string> {
  const text = await response.text().catch(() => "");
  if (text.length > 4096) return "";
  try {
    const parsed = helixError.safeParse(JSON.parse(text));
    return parsed.success ? parsed.data.message : "";
  } catch {
    return "";
  }
}

/** What a refused Send Whisper means for the owner, from Twitch's status and reason. Every one was not sent. */
function refusal(status: number, twitch: string): LedgerResult<never> {
  const said = twitch ? ` (Twitch: “${twitch}”)` : "";
  const lower = twitch.toLowerCase();
  switch (status) {
    case 400:
      return LedgerResult.error(
        "invalid_input",
        `Twitch rejected the whisper${said}. Change the message; nothing was sent.`,
      );
    case 401:
      return lower.includes("phone")
        ? LedgerResult.error(
            "access_denied",
            "Twitch only sends whispers from accounts with a verified phone number. Add one in Twitch's Security and Privacy settings; nothing was sent.",
          )
        : LedgerResult.error(
            "access_denied",
            `Twitch refused your sign-in for whispers${said}. Sign in again (Settings → Twitch account); nothing was sent.`,
          );
    case 403:
      return LedgerResult.error(
        "access_denied",
        `Twitch did not deliver it: the recipient does not accept whispers from you (turned off, blocked, or strangers blocked), or your account may not send whispers${said}. Nothing was sent.`,
      );
    case 404:
      return LedgerResult.error(
        "not_found",
        `Twitch could not find that user, or the account is suspended${said}. Nothing was sent.`,
      );
    case 429:
      return LedgerResult.error(
        "twitch_rate_limited",
        "Twitch's whisper limit was reached: at most 40 different people a day, 3 whispers a second and 100 a minute. Wait before sending more; this one was not sent.",
      );
    default:
      return LedgerResult.error("request_failed", unconfirmed);
  }
}

/**
 * Helix for whispers with the owner's own token: users by login (the chat lookup), and Send Whisper. A send is one
 * request, never retried; only a 204 counts as sent (Twitch may still drop one silently, as its docs say).
 */
export function createTwitchWhisperSource(
  fetcher: (request: Request) => Promise<Response>,
  clientId: string,
): TwitchWhisperSource {
  const users = createTwitchChatChannels(fetcher, clientId);
  return {
    async user(account, login) {
      const found = await users.resolve(account, { kind: "login", value: login });
      if (!found.ok) return found;
      const user = found.value[0];
      return user && user.login && found.value.length === 1
        ? LedgerResult.ok({ userId: user.userId, login: user.login, name: user.name })
        : LedgerResult.error(
            "not_found",
            `No Twitch user is called ${login}. Check the spelling; nothing was sent.`,
          );
    },
    async send(account, to, text) {
      const query = new URLSearchParams({ from_user_id: account.identity.userId, to_user_id: to });
      let response: Response;
      try {
        response = await fetcher(
          new Request(`https://api.twitch.tv/helix/whispers?${query}`, {
            method: "POST",
            redirect: "error",
            signal: AbortSignal.timeout(10_000),
            headers: {
              Authorization: `Bearer ${account.tokens.accessToken}`,
              "Client-Id": clientId,
              "Content-Type": "application/json",
            },
            body: JSON.stringify({ message: text }),
          }),
        );
      } catch {
        return LedgerResult.error("request_failed", unconfirmed);
      }
      if (response.status === 204) {
        await response.body?.cancel();
        return LedgerResult.ok(undefined);
      }
      return refusal(response.status, await reason(response));
    },
  };
}
