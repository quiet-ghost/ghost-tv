import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchStreamCommandSchema } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { OwnerStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { OwnerStreamLive } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";
import { createOwnerRewardsApi } from "./owner-rewards-api";

/** Open live streams per service; the desktop client needs one. */
const maxStreams = 4;

/** How the live stream paces itself: at most one snapshot per `frameMs`, a heartbeat every `heartbeatMs`. */
export type OwnerStreamPacing = { readonly frameMs: number; readonly heartbeatMs: number };
const defaultPacing: OwnerStreamPacing = { frameMs: 500, heartbeatMs: 15_000 };

/**
 * Owner-only (`/api/stream`): the owner's Stream Manager on their own channel, read and changed with their own Twitch
 * sign-in. Members never reach it; a host never acts on Twitch for anyone else. `/events` is an SSE stream of full
 * snapshots: the current one, then a new one whenever EventSub or a re-read changes it, at most two a second.
 */
export function createOwnerStreamApi(
  stream: OwnerStream | null,
  live: OwnerStreamLive | null = null,
  pacing: OwnerStreamPacing = defaultPacing,
) {
  let streams = 0;
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    if (context.get("actor").role !== "owner")
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "The stream manager acts on your own channel with your own Twitch sign-in, on your own device. Nothing was read or changed.",
      });
    await next();
  });
  if (!stream) {
    app.all("*", () =>
      ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "The stream manager needs the standalone ghost-stream service with Twitch sign-in configured (GHOST_STREAM_TWITCH_CLIENT_ID).",
      }),
    );
    return app;
  }
  app.route("/rewards", createOwnerRewardsApi(stream.rewards));
  app.get("/", async (context) => {
    const result = await stream.snapshot();
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/categories", async (context) => {
    const result = await stream.categories(context.req.query("query") ?? "");
    return result.ok
      ? context.json({ categories: result.value })
      : ledgerFailureResponse(result.error);
  });
  app.post("/actions", async (context) => {
    const command = twitchStreamCommandSchema.safeParse(await context.req.json().catch(() => null));
    if (!command.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: `Check the form: ${command.error.issues[0]?.message ?? "a field is invalid"}. Nothing was sent to Twitch.`,
      });
    const result = await stream.act(command.data);
    // Even a failed write may have happened, and not every change has an event: the live view reads Twitch again.
    live?.changed();
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/events", (context) => {
    if (!live)
      return ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Live stream updates need the standalone ghost-stream service with Twitch sign-in configured.",
      });
    if (streams >= maxStreams)
      return ledgerFailureResponse({
        code: "request_failed",
        message: "Too many stream manager views are open. Close one and retry.",
      });
    streams++;
    const watcher = live.watch();
    return streamSSE(
      context,
      async (sse) => {
        let sent = -1;
        let heartbeat = 0;
        try {
          while (!sse.aborted) {
            const view = watcher.view();
            if (view.result && view.revision !== sent) {
              if (!view.result.ok) {
                await sse.writeSSE({
                  event: "unavailable",
                  data: JSON.stringify({ message: view.result.error.message }),
                });
                return;
              }
              await sse.writeSSE({ event: "snapshot", data: JSON.stringify(view.result.value) });
              sent = view.revision;
            }
            if (performance.now() >= heartbeat) {
              await sse.writeSSE({ event: "heartbeat", data: "{}" });
              heartbeat = performance.now() + pacing.heartbeatMs;
            }
            await sse.sleep(pacing.frameMs);
          }
        } finally {
          watcher.release();
          streams--;
        }
      },
      async () => {
        console.error("owner_stream_events_failure");
      },
    );
  });
  return app;
}
