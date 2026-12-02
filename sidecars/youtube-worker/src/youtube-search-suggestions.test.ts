import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { CatalogReply, YouTubeCatalog, type CatalogRequest } from "./youtube-catalog.js";
import { NetworkFetch } from "./youtube-fetch.js";

/** A catalog whose network is `reply`, recording each request it sees. */
function fixtureCatalog(reply: (request: Request) => Response) {
  const seen: Request[] = [];
  const fetchRequest: typeof fetch = async (input, init) => {
    const request = new Request(input, init);
    seen.push(request);
    return reply(request);
  };
  return Effect.map(catalogOver(fetchRequest), (catalog) => ({ catalog, seen }));
}

type Catalog = YouTubeCatalog["Service"];

/** A catalog of its own over `fetchRequest`, its state kept across this test's requests. */
function catalogOver(fetchRequest: typeof fetch): Effect.Effect<Catalog> {
  return Effect.service(YouTubeCatalog).pipe(Effect.provide(YouTubeCatalog.layerFromNetwork.pipe(
    Layer.provide(NetworkFetch.layerWith(fetchRequest)))));
}

/** The reply the app reads for `request`. */
function execute(catalog: Catalog, request: CatalogRequest) {
  return Effect.map(catalog.execute(request), (reply) => CatalogReply.toResponse(request.id, reply));
}


/** A JSON value, as a fixture writes the autocomplete reply. */
type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

const jsonp = (body: Json) => new Response(`window.google.ac.h(${JSON.stringify(body)})`,
  { headers: { "content-type": "text/javascript; charset=utf-8" } });

describe("search suggestions", () => {
  it.effect("asks YouTube's autocomplete without credentials and keeps its order", () => Effect.gen(function* () {
    const { catalog, seen } = yield* fixtureCatalog(() => jsonp(["lofi",
      [["lofi hip hop", 0, [512]], ["lofi girl", 0, [512]], ["  Lofi Hip Hop ", 0], ["lofi café ☕", 0]],
      { k: 1, q: "x" }]));
    const result = yield* execute(catalog, { id: "1", method: "search_suggestions", query: "lofi" });
    expect(result).toEqual({ id: "1", ok: true, result: { kind: "search_suggestions", query: "lofi",
      suggestions: ["lofi hip hop", "lofi girl", "lofi café ☕"] } });
    expect(seen).toHaveLength(1);
    const [request] = seen;
    if (!request) throw new Error("Expected one request");
    const url = new URL(request.url);
    expect(url.origin).toBe("https://suggestqueries-clients6.youtube.com");
    expect(url.searchParams.get("q")).toBe("lofi");
    expect(request.headers.has("Cookie")).toBe(false);
    expect(request.headers.has("Authorization")).toBe(false);
  }));

  it.effect("asks for UTF-8 and still reads a reply in the Latin-1 YouTube sends by default", () => Effect.gen(function* () {
    const latin1 = Uint8Array.from([...'window.google.ac.h(["caf",[["café music",0]]])'].map((c) => c.charCodeAt(0)));
    const { catalog, seen } = yield* fixtureCatalog(() => new Response(latin1,
      { headers: { "content-type": "text/javascript; charset=ISO-8859-1" } }));
    const result = yield* execute(catalog, { id: "1", method: "search_suggestions", query: "caf" });
    expect(result.ok && result.result).toEqual({ kind: "search_suggestions", query: "caf", suggestions: ["café music"] });
    expect(seen.map((r) => new URL(r.url).searchParams.get("oe"))).toEqual(["utf-8"]);
  }));

  it.effect("caps the list at ten and drops blank and overlong entries' excess", () => Effect.gen(function* () {
    const many = Array.from({ length: 30 }, (_, i) => [`query ${i}`, 0]);
    const { catalog } = yield* fixtureCatalog(() => jsonp(["q", [["   ", 0], ["x".repeat(300), 0], ...many]]));
    const result = yield* execute(catalog, { id: "1", method: "search_suggestions", query: "q" });
    if (!result.ok || result.result.kind !== "search_suggestions") throw new Error("Expected suggestions");
    expect(result.result.suggestions).toHaveLength(10);
    expect(result.result.suggestions[0]).toBe("x".repeat(200));
  }));

  it.effect.each([
    { failure: "an HTTP failure", reply: () => new Response("synthetic-provider-detail", { status: 429 }), message: "HTTP 429" },
    { failure: "an unexpected body", reply: () => new Response("<html>synthetic-provider-detail</html>"), message: "unsupported format" },
    { failure: "the wrong shape", reply: () => jsonp({ synthetic: "synthetic-provider-detail" }), message: "unsupported format" },
  ])("reports $failure without echoing the provider's reply", ({ reply, message }) => Effect.gen(function* () {
    const { catalog } = yield* fixtureCatalog(reply);
    const result = yield* execute(catalog, { id: "1", method: "search_suggestions", query: "q" });
    expect(result.ok).toBe(false);
    expect(!result.ok && result.error.message).toContain(message);
    expect(JSON.stringify(result)).not.toContain("synthetic-provider-detail");
  }));
});
