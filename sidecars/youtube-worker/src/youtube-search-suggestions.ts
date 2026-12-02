import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { ProviderFailure, ProviderUnavailable, type SessionExpired } from "./worker-errors.js";
import { SearchSuggestions } from "./worker-protocol.js";
import { NetworkFetch, createYouTubeFetch, fromSdk } from "./youtube-fetch.js";

/** YouTube's autocomplete endpoint, as YouTube.js's `getSearchSuggestions` calls it. */
const SUGGESTIONS_URL = "https://suggestqueries-clients6.youtube.com/complete/search";
/** `window.google.ac.h(["query", [["suggestion", 0, [...]], ...], {...}])`. */
const SuggestionsReply = Schema.TupleWithRest(Schema.Tuple([
  Schema.String,
  Schema.Array(Schema.TupleWithRest(Schema.Tuple([Schema.String]), [Schema.Unknown])),
]), [Schema.Unknown]);
const decodeReply = Schema.decodeUnknownOption(Schema.fromJsonString(SuggestionsReply));
const decodeSuggestions = Schema.decodeUnknownEffect(SearchSuggestions);

/**
 * What YouTube's search box would suggest. Never credentialed: the endpoint is another origin,
 * so the session's cookies stay out of it (YouTube.js's own method sends them, which the fetch
 * guard refuses).
 */
export class YouTubeSuggestions extends Context.Service<YouTubeSuggestions, {
  readonly suggest: (query: string) => Effect.Effect<SearchSuggestions, ProviderUnavailable | ProviderFailure | SessionExpired>;
}>()("ghost-tv/worker/YouTubeSuggestions") {
  static readonly layer = Layer.effect(YouTubeSuggestions, Effect.gen(function* () {
    const network = yield* NetworkFetch;
    const fetchYouTube = createYouTubeFetch(network.fetch);

    const suggest = Effect.fn("YouTubeSuggestions.suggest")(function* (query: string) {
      const url = new URL(SUGGESTIONS_URL);
      // Without `oe` the reply is ISO-8859-1, which `Response.text()` would misread.
      url.search = new URLSearchParams({ client: "youtube", ds: "yt", gs_ri: "youtube", oe: "utf-8", q: query }).toString();
      const response = yield* fromSdk(() => fetchYouTube(url));
      if (!response.ok) {
        return yield* new ProviderUnavailable({
          message: `YouTube's search suggestions failed (HTTP ${response.status}). `
            + (response.status === 429 ? "YouTube is rate-limiting requests; suggestions return once it stops. " : "")
            + "Search still works: press Enter.",
        });
      }
      const text = decodeAs(response.headers.get("content-type"), yield* fromSdk(() => response.arrayBuffer()));
      const reply = decodeReply(text.slice(text.indexOf("(") + 1, text.lastIndexOf(")")));
      if (Option.isNone(reply)) {
        return yield* new ProviderUnavailable({
          message: "YouTube returned search suggestions in an unsupported format. Search still works; the catalog adapter needs an update.",
        });
      }
      const seen = new Set<string>();
      const suggestions: string[] = [];
      for (const [raw] of reply.value[1]) {
        const suggestion = raw.trim().slice(0, 200);
        if (!suggestion || seen.has(suggestion.toLowerCase())) continue;
        seen.add(suggestion.toLowerCase());
        suggestions.push(suggestion);
        if (suggestions.length === 10) break;
      }
      return yield* decodeSuggestions({ kind: "search_suggestions", query, suggestions }).pipe(
        Effect.mapError((cause) => new ProviderFailure({ cause })),
      );
    });

    return YouTubeSuggestions.of({ suggest });
  }));
}

/** `bytes` in the charset `contentType` declares, UTF-8 when it names none this runtime knows. */
function decodeAs(contentType: string | null, bytes: ArrayBuffer): string {
  const charset = /charset=([^;\s]+)/i.exec(contentType ?? "")?.[1] ?? "utf-8";
  try {
    return new TextDecoder(charset).decode(bytes);
  } catch {
    return new TextDecoder().decode(bytes);
  }
}
