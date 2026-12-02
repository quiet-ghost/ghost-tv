import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { ProviderFailure, SessionExpired } from "./worker-errors.js";

/** The network: global `fetch` in the worker, a fixture in tests. Never logs its inputs. */
export class NetworkFetch extends Context.Service<NetworkFetch, { readonly fetch: typeof fetch }>()(
  "ghost-tv/worker/NetworkFetch",
) {
  static readonly layer = Layer.succeed(NetworkFetch, NetworkFetch.of({ fetch: (input, init) => fetch(input, init) }));

  /** A network that answers with `fetchRequest`. */
  static layerWith(fetchRequest: typeof fetch): Layer.Layer<NetworkFetch> {
    return Layer.succeed(NetworkFetch, NetworkFetch.of({ fetch: fetchRequest }));
  }
}

/** Restrict credentialed requests to YouTube and refuse redirects; never log fetch inputs. */
export function createYouTubeFetch(fetchRequest: typeof fetch = fetch): typeof fetch {
  return async (input, init) => {
    const request = new Request(input, init);
    if (request.headers.has("Cookie") || request.headers.has("Authorization")) {
      if (new URL(request.url).origin !== "https://www.youtube.com") {
        throw new Error("Refused a credentialed request outside the allowed YouTube origin.");
      }
    }
    return fetchRequest(request, { signal: AbortSignal.timeout(20_000), redirect: "error" });
  };
}

/**
 * YouTube.js work (async or not) with its failures as values: the session's own expiry, which
 * its fetch throws, or anything else as a ProviderFailure whose cause never leaves the worker.
 */
export function fromSdk<A>(run: () => A | Promise<A>): Effect.Effect<A, ProviderFailure | SessionExpired> {
  return Effect.tryPromise({
    try: async () => run(),
    catch: (cause) => cause instanceof SessionExpired ? cause : new ProviderFailure({ cause }),
  });
}
