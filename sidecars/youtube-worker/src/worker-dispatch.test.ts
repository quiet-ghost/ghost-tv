import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Result from "effect/Result";
import { BrowserSessions } from "./browser-session.js";
import { Keyring } from "./chromium-keyring.js";
import { type DispatchedRequest, WorkerRequests } from "./worker-dispatch.js";
import { InvalidRequest, ProviderUnavailable } from "./worker-errors.js";
import type { WorkerRequest } from "./worker-protocol.js";
import { YouTubeCatalog } from "./youtube-catalog.js";
import { NetworkFetch } from "./youtube-fetch.js";

const filters: Extract<WorkerRequest, { method: "search" }>["filters"] = {
  type: "video", upload_date: "all", duration: "all", prioritize: "relevance", features: [],
};

/** A network that must not be reached. */
const offline: typeof fetch = async () => { throw new Error("The network must not be reached."); };
const offlineCatalog = YouTubeCatalog.layerFromNetwork.pipe(Layer.provide(NetworkFetch.layerWith(offline)));
const keyring = Layer.succeed(Keyring, Keyring.of({ lookup: () => Effect.succeed({ kind: "absent" }) }));

/** The reply to `request` from a worker over `catalog`. */
function dispatch(request: DispatchedRequest, catalog: Layer.Layer<YouTubeCatalog>) {
  return Effect.flatMap(Effect.service(WorkerRequests), (requests) => requests.handle(request, () => Effect.void)).pipe(
    Effect.provide(WorkerRequests.layer.pipe(Layer.provide(Layer.mergeAll(catalog, BrowserSessions.layer.pipe(Layer.provide(keyring)))))),
  );
}

describe("worker dispatch", () => {
  it.effect("reports disconnected status without a network request", () => Effect.gen(function* () {
    expect(yield* dispatch({ id: "1", method: "status" }, offlineCatalog))
      .toEqual({ id: "1", ok: true, result: { kind: "status", account: "not_connected" } });
  }));

  it.effect("does not disguise an account-required failure as an empty home feed", () => Effect.gen(function* () {
    const result = yield* dispatch({ id: "2", method: "section", section: "home" }, offlineCatalog);
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.error.code).toBe("account_required");
  }));

  it.effect("preserves video metadata through the search response seam", () => Effect.gen(function* () {
    const videos = [{
      video_id: "dQw4w9WgXcQ", title: "Example video", author: "Example channel", duration: "3:33",
      thumbnail_url: "https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg", metadata: "1M views",
      channel_id: null, channel_avatar: "https://yt3.ggpht.com/example=s88",
    }];
    const result = yield* dispatch({ id: "3", method: "search", query: "example", filters },
      Layer.succeed(YouTubeCatalog, YouTubeCatalog.of({ execute: (request) => Effect.succeed({
        outcome: request.method === "search" && request.query === "example"
          ? Result.succeed({ kind: "video_page", videos, feed_id: "1", page: 0, continuation: null })
          : Result.fail(new InvalidRequest({ message: "Unexpected query." })),
      }) })));
    expect(result).toEqual({ id: "3", ok: true, result: { kind: "video_page", videos,
      feed_id: "1", page: 0, continuation: null } });
  }));

  it.effect("preserves provider failures instead of returning an empty search", () => Effect.gen(function* () {
    const error = { code: "provider_unavailable", message: "YouTube is unavailable. Retry later." };
    const result = yield* dispatch({ id: "4", method: "search", query: "example", filters },
      Layer.succeed(YouTubeCatalog, YouTubeCatalog.of({ execute: () => Effect.succeed({
        outcome: Result.fail(new ProviderUnavailable({ message: error.message })),
      }) })));
    expect(result).toEqual({ id: "4", ok: false, error });
  }));

  it.effect("sends a renewed session with the reply, failed or not", () => Effect.gen(function* () {
    const session_update = { cookie: "SAPISID=synthetic-renewed", account_index: 0, history_sync: false };
    const result = yield* dispatch({ id: "5", method: "section", section: "home" },
      Layer.succeed(YouTubeCatalog, YouTubeCatalog.of({ execute: () => Effect.succeed({
        outcome: Result.fail(new ProviderUnavailable({ message: "Unavailable." })), session_update,
      }) })));
    expect(result).toEqual({ id: "5", ok: false, error: { code: "provider_unavailable", message: "Unavailable." }, session_update });
  }));
});
