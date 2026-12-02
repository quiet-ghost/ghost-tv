import { z } from "zod";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { chatChannelLoginSchema } from "@ghost-stream/domain/twitch/chat/chat-workspace.ts";
import type { TwitchWhisperEventSource } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import type { EventSubAttachment, EventSubSessions } from "../eventsub/eventsub-session";

const whisperEvent = z.object({
  from_user_id: twitchUserIdSchema,
  from_user_login: chatChannelLoginSchema,
  from_user_name: z.string().min(1).max(100),
  to_user_id: twitchUserIdSchema,
  whisper_id: z.string().min(1).max(128),
  // Twitch accepts up to 10,000 characters between people who whispered before; the inbox clips what it keeps.
  whisper: z.object({ text: z.string().max(20_000) }),
});
const instant = z
  .string()
  .max(64)
  .transform((value, context) => {
    const at = Date.parse(value);
    if (!Number.isFinite(at)) {
      context.addIssue({ code: "custom", message: "not a time" });
      return z.NEVER;
    }
    return new Date(at).toISOString();
  });

/**
 * The owner's received whispers (`user.whisper.message` v1, `user_id` = the owner) as one consumer of the owner's
 * shared EventSub session. A refusal, revocation or unreadable payload fails only this consumer, which subscribes
 * again with backoff; a lost socket reports a gap.
 */
export function createTwitchWhisperEvents(sessions: EventSubSessions): TwitchWhisperEventSource {
  return {
    connect(input) {
      const attachment: EventSubAttachment = sessions.session().attach({
        name: "whispers",
        require: "all",
        retry: true,
        subscriptions: [
          { type: "user.whisper.message", version: "1", condition: { user_id: input.userId } },
        ],
        token: input.token,
        onState: (state) =>
          input.onState(state.kind === "live" ? { kind: "live" } : { kind: state.kind }),
        onNotification(notification) {
          const event = whisperEvent.safeParse(notification.event);
          const at = instant.safeParse(notification.timestamp);
          if (!event.success || !at.success) {
            attachment.fail("unavailable");
            return;
          }
          input.onWhisper({
            id: event.data.whisper_id,
            from: {
              userId: event.data.from_user_id,
              login: event.data.from_user_login,
              name: event.data.from_user_name,
            },
            to: event.data.to_user_id,
            text: event.data.whisper.text,
            at: at.data,
          });
        },
      });
      return { close: () => attachment.close() };
    },
  };
}
