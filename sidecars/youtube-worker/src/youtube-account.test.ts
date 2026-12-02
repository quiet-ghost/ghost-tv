import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { CatalogReply, YouTubeCatalog, type CatalogRequest } from "./youtube-catalog.js";
import { NetworkFetch } from "./youtube-fetch.js";
import { accountProfile } from "./youtube-session.js";

/** A JSON value, as a fixture writes InnerTube's reply. */
type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

function catalogWithAccount(accountItem: { [key: string]: Json }) {
  const fetchRequest: typeof fetch = async (input, init) => {
    const request = new Request(input, init);
    if (new URL(request.url).pathname.endsWith("/config")) return Response.json({});
    if (request.url.includes("accounts_list")) {
      return Response.json({ actions: [{ accountSectionListRenderer: { contents: [
        { accountItemSectionRenderer: { contents: [{ accountItem: { isSelected: true, ...accountItem } }] } },
      ] } }] });
    }
    throw new Error(`Unexpected request in the account fixture: ${request.url}`);
  };
  return catalogOver(fetchRequest);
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


const connect = { id: "1", method: "connect", cookie: "SAPISID=synthetic-fixture",
  account_index: 0, history_sync: false } as const;

describe("the connected account's profile", () => {
  it.effect("carries the handle and a larger avatar from the account switcher", () => Effect.gen(function* () {
    const result = yield* execute(yield* catalogWithAccount({
      accountName: { simpleText: "Fixture account" },
      channelHandle: { simpleText: "@fixture" },
      accountByline: { simpleText: "12 subscribers" },
      accountPhoto: { thumbnails: [{ url: "https://yt3.ggpht.com/photo=s40-c-k-c0x00ffffff-no-rj", width: 40, height: 40 }] },
    }), connect);
    expect(result.ok && result.result).toEqual({
      kind: "status", account: "connected", account_name: "Fixture account", account_handle: "@fixture",
      account_avatar: "https://yt3.ggpht.com/photo=s120-c-k-c0x00ffffff-no-rj", history_sync: false,
    });
  }));

  it.effect("leaves out a photo off YouTube's image hosts and a byline that isn't a handle", () => Effect.gen(function* () {
    const result = yield* execute(yield* catalogWithAccount({
      accountName: { simpleText: "No channel" },
      accountByline: { simpleText: "person@example.com" },
      accountPhoto: { thumbnails: [{ url: "https://lh3.example.com/photo=s40", width: 40, height: 40 }] },
    }), connect);
    expect(result.ok && result.result).toMatchObject({ account_handle: "", account_avatar: null });
  }));

  it("keeps URLs without a size, picks the widest photo and accepts protocol-relative ones", () => {
    expect(accountProfile({ account_photo: [] })).toEqual({ account_handle: "", account_avatar: null });
    expect(accountProfile({ channel_handle: { toString: () => " @me " }, account_photo: [
      { url: "//yt3.ggpht.com/small=s40", width: 40 }, { url: "//yt3.ggpht.com/big=s88", width: 88 },
    ] })).toEqual({ account_handle: "@me", account_avatar: "https://yt3.ggpht.com/big=s120" });
    expect(accountProfile({ account_photo: [{ url: "https://yt3.ggpht.com/plain", width: 40 }] }).account_avatar)
      .toBe("https://yt3.ggpht.com/plain");
  });
});
