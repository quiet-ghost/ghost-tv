import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { ProviderFailure, ProviderUnavailable } from "./worker-errors.js";
import { createYouTubeHistory } from "./youtube-history.js";

describe("YouTube history writes", () => {
  it.effect("submits each playback at most once and preserves the acknowledgement", () => Effect.gen(function* () {
    const submitted: string[] = [];
    const history = createYouTubeHistory((videoId) => Effect.sync(() => {
      submitted.push(videoId);
      return new Response(null, { status: 204 });
    }));
    const first = yield* history.record("dQw4w9WgXcQ", "playback-one");
    expect(first).toEqual({ kind: "history_accepted", video_id: "dQw4w9WgXcQ" });
    expect(yield* history.record("dQw4w9WgXcQ", "playback-one")).toEqual(first);
    expect(submitted).toEqual(["dQw4w9WgXcQ"]);
  }));

  it.effect.each(["failure", "defect"] as const)("never automatically retries a write whose outcome is unknown (%s)", (kind) =>
    Effect.gen(function* () {
      let attempts = 0;
      const raw = new Error("Raw secret session details must not reach the UI");
      const history = createYouTubeHistory(() => Effect.suspend(() => {
        attempts += 1;
        return kind === "failure" ? Effect.fail(new ProviderFailure({ cause: raw })) : Effect.die(raw);
      }));
      yield* Effect.flip(history.record("dQw4w9WgXcQ", "playback-one"));
      const repeated = yield* Effect.flip(history.record("dQw4w9WgXcQ", "playback-one"));
      expect(repeated).toBeInstanceOf(ProviderUnavailable);
      expect(attempts).toBe(1);
      expect(JSON.stringify(repeated)).not.toContain("Raw secret");
      expect(repeated.message).not.toContain("Raw secret");
    }));
});
