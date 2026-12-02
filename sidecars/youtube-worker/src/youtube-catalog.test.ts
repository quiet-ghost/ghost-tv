import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { CatalogReply, YouTubeCatalog } from "./youtube-catalog.js";
import { NetworkFetch, createYouTubeFetch } from "./youtube-fetch.js";

/** A network that must not be reached. */
const offline: typeof fetch = async () => { throw new Error("The network must not be reached."); };

describe("account and credential boundaries", () => {
  it.effect("rejects history writes without a signed-in session", () => Effect.gen(function* () {
    const catalog = yield* YouTubeCatalog;
    const reply = yield* catalog.execute({
      id: "1", method: "history", video_id: "dQw4w9WgXcQ",
      playback_id: "example_playback_12345", seconds_played: 5,
    });
    const result = CatalogReply.toResponse("1", reply);
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.error.code).toBe("account_required");
  }).pipe(Effect.provide(YouTubeCatalog.layerFromNetwork.pipe(Layer.provide(NetworkFetch.layerWith(offline))))));

  it("refuses to forward cookies to another origin", async () => {
    const guarded = createYouTubeFetch(async () => {
      throw new Error("The real fetch must never be reached for a forbidden origin.");
    });
    await expect(guarded("https://example.com/", { headers: { Cookie: "SAPISID=secret" } }))
      .rejects.toThrow("outside the allowed YouTube origin");
  });

  it("prevents redirects even for a permitted authenticated request", async () => {
    const guarded = createYouTubeFetch(async (_input, init) => {
      expect(init?.redirect).toBe("error");
      return new Response(null, { status: 204 });
    });
    const response = await guarded("https://www.youtube.com/youtubei/v1/browse", {
      headers: { Cookie: "SAPISID=secret" },
    });
    expect(response.status).toBe(204);
  });
});
