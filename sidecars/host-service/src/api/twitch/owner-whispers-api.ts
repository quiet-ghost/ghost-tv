import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  twitchWhisperRecheckMs,
  twitchWhisperSendSchema,
} from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import type { OwnerWhispers } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Open live inboxes per service; the desktop client needs one. */
const maxStreams = 4;

/** How the live inbox paces itself: at most one inbox per `frameMs`, a heartbeat every `heartbeatMs`. */
export type OwnerWhispersPacing = {
  readonly frameMs: number;
  readonly heartbeatMs: number;
  readonly recheckMs: number;
};
const defaultPacing: OwnerWhispersPacing = {
  frameMs: 500,
  heartbeatMs: 15_000,
  recheckMs: twitchWhisperRecheckMs,
};

const respond = <T>(result: LedgerResult<T>) =>
  result.ok ? Response.json(result.value) : ledgerFailureResponse(result.error);
const unknownUser = () =>
  ledgerFailureResponse({
    code: "invalid_input",
    message: "That is not a Twitch user ID. Open the conversation from the inbox.",
  });

/**
 * Owner-only (`/api/whispers`): the owner's whisper inbox with their own Twitch sign-in, on their own device. Members
 * never reach it. `GET /` is the inbox, `GET /:userId` a conversation, `POST /` sends (never retried),
 * `POST /:userId/read` marks one read, and `/events` is an SSE stream of the whole inbox whenever it changes.
 */
export function createOwnerWhispersApi(
  whispers: OwnerWhispers | null,
  pacing: OwnerWhispersPacing = defaultPacing,
) {
  let streams = 0;
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "Whispers use your own Twitch sign-in on your own device. Nothing was read or sent.",
      });
    await next();
  });
  if (!whispers) {
    app.all("*", () =>
      ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Whispers need the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID).",
      }),
    );
    return app;
  }
  app.get("/", async () => respond(await whispers.inbox()));
  app.post("/", async (context) => {
    const input = twitchWhisperSendSchema.safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: `Check the whisper: ${input.error.issues[0]?.message ?? "a field is invalid"}. Nothing was sent.`,
      });
    return respond(await whispers.send(input.data));
  });
  app.get("/events", (context) => {
    if (streams >= maxStreams)
      return ledgerFailureResponse({
        code: "request_failed",
        message: "Too many whisper views are open. Close one and retry.",
      });
    streams++;
    return streamSSE(
      context,
      async (sse) => {
        let sent = -1;
        let heartbeat = 0;
        let recheck = performance.now() + pacing.recheckMs;
        try {
          while (!sse.aborted) {
            // A new sign-in may have granted whispers; the receiver attaches on the next check.
            if (performance.now() >= recheck) {
              await whispers.start();
              recheck = performance.now() + pacing.recheckMs;
            }
            if (whispers.revision() !== sent) {
              const inbox = await whispers.inbox();
              if (!inbox.ok) {
                await sse.writeSSE({
                  event: "unavailable",
                  data: JSON.stringify({ message: inbox.error.message }),
                });
                return;
              }
              await sse.writeSSE({ event: "inbox", data: JSON.stringify(inbox.value) });
              sent = inbox.value.revision;
            }
            if (performance.now() >= heartbeat) {
              await sse.writeSSE({ event: "heartbeat", data: "{}" });
              heartbeat = performance.now() + pacing.heartbeatMs;
            }
            await sse.sleep(pacing.frameMs);
          }
        } finally {
          streams--;
        }
      },
      async () => {
        console.error("owner_whispers_events_failure");
      },
    );
  });
  app.get("/:userId", async (context) => {
    const userId = twitchUserIdSchema.safeParse(context.req.param("userId"));
    return userId.success ? respond(await whispers.conversation(userId.data)) : unknownUser();
  });
  app.post("/:userId/read", async (context) => {
    const userId = twitchUserIdSchema.safeParse(context.req.param("userId"));
    return userId.success ? respond(await whispers.read(userId.data)) : unknownUser();
  });
  return app;
}
