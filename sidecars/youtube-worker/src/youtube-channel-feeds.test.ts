import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { CatalogReply, YouTubeCatalog, type CatalogRequest } from "./youtube-catalog.js";
import { NetworkFetch } from "./youtube-fetch.js";

/** A network that must not be reached. */
const offline: typeof fetch = async () => { throw new Error("The network must not be reached."); };

/** A JSON value, as a fixture writes InnerTube's reply. */
type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

const channelId = "UCabcdefghijklmnopqrstuv";
const account = { actions: [{ accountSectionListRenderer: { contents: [
  { accountItemSectionRenderer: { contents: [{ accountItem: {
    accountName: { simpleText: "Fixture account" }, isSelected: true,
  } }] } },
] } }] };

function video(number: number, live = false) {
  return { videoRenderer: { videoId: String(number).padStart(11, "0"),
    title: { simpleText: `Video ${number}` },
    ownerText: { runs: [{ text: "Fixture channel" }] },
    thumbnailOverlays: [{ thumbnailOverlayTimeStatusRenderer: {
      text: { simpleText: live ? "LIVE" : "1:00" }, style: live ? "LIVE" : "DEFAULT",
    } }],
  } };
}

function short(number: number) {
  const id = `short${String(number).padStart(6, "0")}`;
  return { shortsLockupViewModel: {
    entityId: `shorts-shelf-item-${id}`, accessibilityText: `Short ${number}`,
    thumbnailViewModel: { thumbnailViewModel: { image: { sources: [
      { url: `https://i.ytimg.com/vi/${id}/sardefault.jpg`, width: 405, height: 720 },
    ] } } },
    onTap: { innertubeCommand: { reelWatchEndpoint: { videoId: id } } },
    menuOnTap: {}, indexInCollection: number,
    overlayMetadata: { primaryText: { content: `Short ${number}` }, secondaryText: { content: `${number}K views` } },
  } };
}

function shortsShelf(...numbers: number[]) {
  return { richSectionRenderer: { content: { richShelfRenderer: { title: { runs: [{ text: "Shorts" }] },
    contents: numbers.map((number) => ({ richItemRenderer: { content: short(number) } })) } } } };
}

function channel(number: number) {
  return { channelRenderer: { channelId: `UC${String(number).padStart(22, "0")}`,
    title: { simpleText: `Channel ${number}` } } };
}

function page(items: Json[], continuation?: string) {
  return { contents: { twoColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: {
    title: "Videos", selected: true,
    endpoint: { commandMetadata: { webCommandMetadata: { url: `/channel/${channelId}/videos` } },
      browseEndpoint: { browseId: channelId } },
    content: { sectionListRenderer: { contents: [{ itemSectionRenderer: { contents: [
      ...items, ...(continuation ? [{ continuationItemRenderer: {
        continuationEndpoint: { continuationCommand: { token: continuation } },
      } }] : []),
    ] } }] } },
  } }] } } };
}

function fixtureCatalog(reply: (request: { browseId?: string | undefined;
  continuation?: string | undefined; params?: string | undefined }) => Response | Json) {
  const fetchRequest: typeof fetch = async (input, init) => {
    const request = new Request(input, init);
    if (new URL(request.url).pathname.endsWith("/config")) return Response.json({});
    if (request.url.includes("accounts_list")) return Response.json(account);
    const data = reply(decodeBrowse(await request.text()));
    return data instanceof Response ? data : Response.json(data);
  };
  return catalogOver(fetchRequest);
}

/** What the fixture reads of an InnerTube request body. */
const decodeBrowse = Schema.decodeUnknownSync(Schema.fromJsonString(Schema.Struct({ browseId: Schema.optionalKey(Schema.String),
  continuation: Schema.optionalKey(Schema.String), params: Schema.optionalKey(Schema.String) })));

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

function connect(catalog: Catalog) {
  return Effect.map(execute(catalog, { id: "1", method: "connect", cookie: "SAPISID=synthetic-fixture",
    account_index: 0, history_sync: false }), (reply) => expect(reply.ok).toBe(true));
}

describe("subscription directory and channel feeds", () => {
  it.effect("retains an icon-only-badge video after 69 Home cards and continues the feed", () => Effect.gen(function* () {
    const iconOnlyVideo = { lockupViewModel: {
      contentId: "00000000069", contentType: "LOCKUP_CONTENT_TYPE_VIDEO",
      metadata: { lockupMetadataViewModel: { title: { content: "Icon-only badge fixture" },
        metadata: { contentMetadataViewModel: { metadataRows: [] } } } },
      contentImage: { thumbnailViewModel: { image: { sources: [] }, overlays: [
        { thumbnailOverlayBadgeViewModel: { thumbnailBadges: [
          { thumbnailBadgeViewModel: { badgeStyle: "THUMBNAIL_BADGE_STYLE_DEFAULT",
            icon: { sources: [{ clientResource: { imageName: "MUSIC_NOTE" } }] } } },
        ], position: "THUMBNAIL_OVERLAY_BADGE_POSITION_BOTTOM_END" } },
      ] } },
    } };
    const catalog = yield* fixtureCatalog((request) => request.continuation
      ? page([iconOnlyVideo, video(70)])
      : page(Array.from({ length: 69 }, (_, number) => video(number)), "home-after-69"));
    yield* connect(catalog);
    let result = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    let loaded = 0;
    for (let index = 0; index < 3; index++) {
      if (!result.ok || result.result.kind !== "video_page" || !result.result.continuation) throw new Error("Expected Home cursor");
      loaded += result.result.videos.length;
      result = yield* execute(catalog, { id: String(index + 3), method: "next_page", cursor: result.result.continuation });
    }
    expect(loaded).toBe(69);
    if (!result.ok || result.result.kind !== "video_page") throw new Error("Expected next Home page");
    expect(result.result.videos).toHaveLength(2);
    // The SDK groups mixed renderer types; this test concerns retaining both cards, not their order.
    expect(result.result.videos.map(item => item.title))
      .toEqual(expect.arrayContaining(["Icon-only badge fixture", "Video 70"]));
    expect(result.result.videos.find(item => item.video_id === "00000000069")?.duration).toBe("");
  }));
  it.effect.each([400, 429])("explains a rejected continuation without exposing its raw response (%s)", (status) => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog((request) => request.continuation
      ? Response.json({ error: { message: "synthetic-sensitive-provider-detail" } }, { status })
      : page([video(1)], "next"));
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected cursor");
    const failed = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    expect(!failed.ok && failed.error.message).toContain(`HTTP ${status}`);
    expect(JSON.stringify(failed)).not.toContain("synthetic-sensitive-provider-detail");
  }));
  it.effect("identifies a cookie-jar exception behind the generic next-page error without revealing its value", () => Effect.gen(function* () {
    let invalidUpdate = true;
    const catalog = yield* fixtureCatalog((request) => request.continuation
      ? Response.json(page([video(2)]), { headers: invalidUpdate ? {
        "Set-Cookie": "__Secure-YEC=synthetic-private-cookie-value; Domain=youtube.com; Path=/",
      } : {} })
      : page([video(1)], "next"));
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected cursor");
    const failed = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    expect(!failed.ok && failed.error.message).toContain("Diagnostic: cookie_prefix/tough-cookie:");
    expect(JSON.stringify(failed)).not.toContain("synthetic-private-cookie-value");
    invalidUpdate = false;
    const retried = yield* execute(catalog, { id: "4", method: "next_page", cursor: first.result.continuation });
    expect(retried.ok && retried.result.kind === "video_page" && retried.result.videos[0]?.title).toBe("Video 2");
  }));
  it.effect("preserves verified cookie renewal even when a continuation's video layout is unsupported", () => Effect.gen(function* () {
    const invalidVideo = { videoRenderer: { ...video(46).videoRenderer, videoId: "invalid-id" } };
    const catalog = yield* fixtureCatalog((request) => request.continuation ? Response.json({
      ...page([invalidVideo]), responseContext: { mainAppWebResponseContext: { loggedOut: false } },
    }, { headers: { "Set-Cookie": "SAPISID=synthetic-renewed-on-error; Domain=youtube.com; Path=/; Secure" } })
      : page([video(1)], "next"));
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected cursor");
    const failed = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    expect(failed.ok).toBe(false);
    expect(failed.session_update?.cookie).toContain("SAPISID=synthetic-renewed-on-error");
  }));
  it.effect("continues past a 45-video first batch to 90 unique Home videos", () => Effect.gen(function* () {
    let fetches = 0;
    const catalog = yield* fixtureCatalog((request) => {
      fetches++;
      if (request.continuation === "home-third") return page(Array.from({ length: 15 }, (_, n) => video(n + 75)));
      if (request.continuation === "home-second") return page(Array.from({ length: 30 }, (_, n) => video(n + 45)), "home-third");
      return page(Array.from({ length: 45 }, (_, n) => video(n)), "home-second");
    });
    yield* connect(catalog);
    let result = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    const identifiers = new Set<string>();
    const totals: number[] = [];
    for (let n = 0; n < 4; n++) {
      if (!result.ok || result.result.kind !== "video_page") throw new Error("Expected Home video page");
      for (const item of result.result.videos) identifiers.add(item.video_id);
      totals.push(identifiers.size);
      if (!result.result.continuation) break;
      result = yield* execute(catalog, { id: String(n + 3), method: "next_page", cursor: result.result.continuation });
    }
    expect(totals).toEqual([30, 45, 75, 90]);
    expect(fetches).toBe(3);
    expect(result.ok && result.result.kind === "video_page" && result.result.continuation).toBeNull();
  }));
  it.effect("does not hide an expired Home continuation as a retryable provider failure", () => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog((request) => request.continuation ? Response.json({
      responseContext: { mainAppWebResponseContext: { loggedOut: true } },
    }) : page(Array.from({ length: 45 }, (_, index) => video(index)), "home-next"));
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected Home cursor");
    expect(first.result.videos).toHaveLength(30);
    const tail = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    if (!tail.ok || tail.result.kind !== "video_page" || !tail.result.continuation) throw new Error("Expected buffered tail");
    expect(tail.result.videos).toHaveLength(15);
    const expired = yield* execute(catalog, { id: "4", method: "next_page", cursor: tail.result.continuation });
    expect(!expired.ok && expired.error.code).toBe("session_expired");
    const status = yield* execute(catalog, { id: "5", method: "status" });
    expect(status.ok && status.result).toEqual({ kind: "status", account: "not_connected" });
  }));
  it.effect("returns cookie renewal only over the private success envelope and classifies logout explicitly", () => Effect.gen(function* () {
    let expired = false;
    const catalog = yield* fixtureCatalog(() => expired ? Response.json({
      responseContext: { mainAppWebResponseContext: { loggedOut: true } },
    }) : Response.json(page([video(1)]), { headers: {
      "Set-Cookie": "SAPISID=synthetic-renewed; Domain=youtube.com; Path=/; Secure; HttpOnly",
    } }));
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    expect(first.ok && first.session_update?.cookie).toContain("SAPISID=synthetic-renewed");
    expired = true;
    const failed = yield* execute(catalog, { id: "3", method: "section", section: "home" });
    expect(!failed.ok && failed.error.code).toBe("session_expired");
    expect(JSON.stringify(failed)).not.toContain("synthetic-renewed");
    const status = yield* execute(catalog, { id: "4", method: "status" });
    expect(status.ok && status.result).toEqual({ kind: "status", account: "not_connected" });
  }));
  it.effect("keeps the Home rich-grid continuation through append-response pages", () => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog((request) => request.continuation ? {
      onResponseReceivedActions: [{ appendContinuationItemsAction: {
        continuationItems: [{ richItemRenderer: { content: video(2) } }],
      } }],
    } : { contents: { twoColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: {
      selected: true, title: "Home", content: { richGridRenderer: { contents: [
        { richItemRenderer: { content: video(1) } },
        { continuationItemRenderer: { continuationEndpoint: {
          continuationCommand: { token: "home-more" },
        } } },
      ] } },
    } }] } } });
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "home" });
    expect(first.ok && first.result.kind === "video_page" && first.result.continuation).toBeTruthy();
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected Home cursor");
    const next = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    expect(next.ok && next.result.kind === "video_page" && next.result.videos[0]?.title).toBe("Video 2");
  }));
  it.effect("pages every subscribed channel without replacing the video continuation", () => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog((request) => {
      if (request.browseId === "FEsubscriptions") return page([video(1)], "videos-next");
      if (request.browseId === "FEchannels") return page(Array.from({ length: 32 }, (_, i) => channel(i)), "channels-next");
      if (request.continuation === "channels-next") return page([channel(32)]);
      if (request.continuation === "videos-next") return page([video(2)]);
      throw new Error("Unexpected fixture request");
    });
    yield* connect(catalog);
    const videos = yield* execute(catalog, { id: "2", method: "section", section: "subscriptions" });
    const first = yield* execute(catalog, { id: "3", method: "subscription_channels" });
    expect(first.ok && first.result.kind === "channel_page" && first.result.channels).toHaveLength(30);
    if (!first.ok || first.result.kind !== "channel_page" || !first.result.continuation) throw new Error("Expected channel cursor");
    const second = yield* execute(catalog, { id: "4", method: "next_channel_page", cursor: first.result.continuation });
    expect(second.ok && second.result.kind === "channel_page" && second.result.channels).toHaveLength(2);
    if (!second.ok || second.result.kind !== "channel_page" || !second.result.continuation) throw new Error("Expected provider continuation");
    const third = yield* execute(catalog, { id: "5", method: "next_channel_page", cursor: second.result.continuation });
    expect(third.ok && third.result.kind === "channel_page" && third.result.channels).toHaveLength(1);
    if (!videos.ok || videos.result.kind !== "video_page" || !videos.result.continuation) throw new Error("Expected video cursor");
    const next = yield* execute(catalog, { id: "6", method: "next_page", cursor: videos.result.continuation });
    expect(next.ok && next.result.kind === "video_page" && next.result.videos[0]?.title).toBe("Video 2");
  }));

  it.effect("keeps Shorts shelves out of the Home and Subscriptions grids", () => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog(() => page([video(1), shortsShelf(1, 2), video(2)]));
    yield* connect(catalog);
    for (const section of ["home", "subscriptions"] as const) {
      const result = yield* execute(catalog, { id: "2", method: "section", section });
      expect(result.ok && result.result.kind === "video_page" && result.result.videos.map((item) => item.title))
        .toEqual(["Video 1", "Video 2"]);
    }
  }));

  it.effect("lists Home's and Subscriptions' Shorts once each, with vertical thumbnails and views", () => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog((request) => request.browseId === "FEsubscriptions"
      ? page([video(9), shortsShelf(2, 3)])
      : page([video(1), shortsShelf(1, 2)]));
    yield* connect(catalog);
    const result = yield* execute(catalog, { id: "2", method: "section", section: "shorts" });
    if (!result.ok || result.result.kind !== "video_page") throw new Error("Expected a Shorts page");
    expect(result.result.videos.map((item) => item.title)).toEqual(["Short 1", "Short 2", "Short 3"]);
    expect(result.result.videos[0]).toMatchObject({ video_id: "short000001", duration: "SHORTS", metadata: "1K views",
      thumbnail_url: "https://i.ytimg.com/vi/short000001/sardefault.jpg" });
    expect(result.result.continuation).toBeNull();
  }));

  it.effect("pages Home past Shorts-less pages for more Shorts, and ends after a dry run of pages", () => Effect.gen(function* () {
    const homePages = new Map([
      ["home-2", page([video(2)], "home-3")],
      ["home-3", page([video(3), shortsShelf(1, 4)], "home-4")],
      ["home-4", page([video(4)], "home-5")],
      ["home-5", page([video(5)], "home-6")],
      ["home-6", page([video(6)], "home-7")],
    ]);
    const continued: string[] = [];
    const catalog = yield* fixtureCatalog((request) => {
      if (request.continuation) {
        continued.push(request.continuation);
        return homePages.get(request.continuation) ?? page([video(99)]);
      }
      return request.browseId === "FEsubscriptions" ? page([video(9)]) : page([shortsShelf(1)], "home-2");
    });
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "shorts" });
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected a Shorts cursor");
    expect(first.result.videos.map((item) => item.title)).toEqual(["Short 1"]);
    const second = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    if (!second.ok || second.result.kind !== "video_page" || !second.result.continuation) throw new Error("Expected more Shorts");
    expect(second.result.videos.map((item) => item.title)).toEqual(["Short 4"]);
    const third = yield* execute(catalog, { id: "4", method: "next_page", cursor: second.result.continuation });
    expect(third.ok && third.result.kind === "video_page" && third.result).toMatchObject({ videos: [], continuation: null });
    expect(continued).toEqual(["home-2", "home-3", "home-4", "home-5"]);
  }));

  it.effect("refuses Shorts without a signed-in session", () => Effect.gen(function* () {
    const result = yield* execute(yield* catalogOver(offline), { id: "1", method: "section", section: "shorts" });
    expect(!result.ok && result.error.code).toBe("account_required");
  }));

  it.effect("asks YouTube again for every Home request instead of reusing the last feed", () => Effect.gen(function* () {
    let served = 0;
    const catalog = yield* fixtureCatalog(() => page([video(++served)]));
    yield* connect(catalog);
    const titles: string[] = [];
    for (const id of ["2", "3"]) {
      const result = yield* execute(catalog, { id, method: "section", section: "home" });
      if (result.ok && result.result.kind === "video_page") titles.push(...result.result.videos.map((item) => item.title));
    }
    expect(titles).toEqual(["Video 1", "Video 2"]);
  }));

  it.effect("live subscriptions exclude recordings on every continuation page", () => Effect.gen(function* () {
    const catalog = yield* fixtureCatalog((request) => request.continuation
      ? page([video(3), video(4, true)]) : page([video(1), video(2, true)], "live-next"));
    yield* connect(catalog);
    const first = yield* execute(catalog, { id: "2", method: "section", section: "live" });
    expect(first.ok && first.result.kind === "video_page" && first.result.videos.map((item) => item.title)).toEqual(["Video 2"]);
    if (!first.ok || first.result.kind !== "video_page" || !first.result.continuation) throw new Error("Expected live continuation");
    const next = yield* execute(catalog, { id: "3", method: "next_page", cursor: first.result.continuation });
    expect(next.ok && next.result.kind === "video_page" && next.result.videos.map((item) => item.title)).toEqual(["Video 4"]);
  }));

  it.effect("uses YouTube's live subscription chip when the feed provides one", () => Effect.gen(function* () {
    const requested: (string | undefined)[] = [];
    const chip = { feedFilterChipBarRenderer: { contents: [{ chipCloudChipRenderer: {
      text: { simpleText: "Live" }, isSelected: false,
      navigationEndpoint: { browseEndpoint: { browseId: "FEsubscriptions", params: "live-only" } },
    } }] } };
    const catalog = yield* fixtureCatalog((request) => {
      requested.push(request.params);
      return request.params === "live-only" ? page([video(2, true)]) : page([chip, video(1)]);
    });
    yield* connect(catalog);
    const result = yield* execute(catalog, { id: "2", method: "section", section: "live" });
    expect(requested).toContain("live-only");
    expect(result.ok && result.result.kind === "video_page" && result.result.videos[0]?.duration).toBe("LIVE");
  }));

  it.effect("defaults channel uploads to newest and applies real oldest/popular endpoint sorts", () => Effect.gen(function* () {
    const sorts = { sortFilterSubMenuRenderer: { subMenuItems: [
      { title: "Latest", selected: true, serviceEndpoint: { browseEndpoint: { browseId: channelId } } },
      { title: "Oldest", serviceEndpoint: { browseEndpoint: { browseId: channelId, params: "oldest" } } },
      { title: "Popular", serviceEndpoint: { browseEndpoint: { browseId: channelId, params: "popular" } } },
    ] } };
    const catalog = yield* fixtureCatalog((request) => page([sorts, video(request.params === "oldest" ? 1 : 9)]));
    const newest = yield* execute(catalog, { id: "1", method: "channel", channel_id: channelId, tab: "videos", sort: "newest" });
    expect(newest.ok && newest.result.kind === "video_page" && newest.result.sorting)
      .toEqual({ selected: "newest", options: ["newest", "oldest", "popular"] });
    const oldest = yield* execute(catalog, { id: "2", method: "channel", channel_id: channelId, tab: "videos", sort: "oldest" });
    expect(oldest.ok && oldest.result.kind === "video_page" && oldest.result.videos[0]?.title).toBe("Video 1");
  }));

  it.effect("uses the selected channel chip endpoint and does not pretend unavailable sorts exist", () => Effect.gen(function* () {
    const chips = { feedFilterChipBarRenderer: { contents: ["Latest", "Popular"].map((label) => ({
      chipCloudChipRenderer: { text: { simpleText: label }, isSelected: label === "Latest",
        navigationEndpoint: { browseEndpoint: { browseId: channelId, params: label } } },
    })) } };
    const catalog = yield* fixtureCatalog((request) => page([chips, video(request.params === "Popular" ? 50 : 1)]));
    const popular = yield* execute(catalog, { id: "1", method: "channel", channel_id: channelId, tab: "videos", sort: "popular" });
    expect(popular.ok && popular.result.kind === "video_page" && popular.result.videos[0]?.title).toBe("Video 50");
    expect(popular.ok && popular.result.kind === "video_page" && popular.result.sorting?.options).toEqual(["newest", "popular"]);
    const oldest = yield* execute(catalog, { id: "2", method: "channel", channel_id: channelId, tab: "videos", sort: "oldest" });
    expect(!oldest.ok && oldest.error.code).toBe("invalid_request");
  }));
});
