import * as Effect from "effect/Effect";
import { ProviderUnavailable, type ProviderFailure, type SessionExpired } from "./worker-errors.js";

/** YouTube's acknowledgement of one playback's history write. */
export type HistoryAccepted = { kind: "history_accepted"; video_id: string };

/** Watch-history writes for one signed-in session. */
export type YouTubeHistory = {
  readonly record: (videoId: string, playbackId: string) => Effect.Effect<HistoryAccepted, ProviderUnavailable>;
  readonly clear: () => void;
};

/** One attempt per playback, including uncertain failures; never blindly retry account writes. */
export function createYouTubeHistory(
  addToHistory: (videoId: string) => Effect.Effect<Response, ProviderFailure | SessionExpired>,
): YouTubeHistory {
  const attempts = new Map<string, { videoId: string; accepted: boolean }>();
  const record = Effect.fnUntraced(function* (videoId: string, playbackId: string) {
    const previous = attempts.get(playbackId);
    if (previous) {
      if (previous.accepted && previous.videoId === videoId) return accepted(videoId);
      return yield* historyFailure();
    }
    if (attempts.size >= 1024) {
      return yield* new ProviderUnavailable({
        message: "This session reached the history safety limit. Reconnect to continue syncing new playback.",
      });
    }
    attempts.set(playbackId, { videoId, accepted: false });
    // Any failure, the session's expiry included, leaves the outcome unknown: never retried.
    const response = yield* addToHistory(videoId).pipe(
      Effect.catch(() => historyFailure()),
      Effect.catchDefect(() => historyFailure()),
    );
    if (!response.ok) return yield* historyFailure();
    attempts.set(playbackId, { videoId, accepted: true });
    return accepted(videoId);
  });
  return { clear: () => attempts.clear(), record };
}

function accepted(videoId: string): HistoryAccepted {
  return { kind: "history_accepted", video_id: videoId };
}

function historyFailure(): Effect.Effect<never, ProviderUnavailable> {
  return Effect.fail(new ProviderUnavailable({
    message: "The history update failed or its outcome is unknown. It will not be retried automatically. Check YouTube history.",
  }));
}
