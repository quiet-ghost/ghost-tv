import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import { Mixins, YTNodes, type Innertube } from "youtubei.js";
import { FeedPagination, type FeedFailure, type FeedPage, type FeedSource } from "./feed-pagination.js";
import {
  InvalidRequest, ProviderUnavailable, SessionExpired, WorkerFailure, type ProviderFailure,
} from "./worker-errors.js";
import {
  ChannelInfo, ChannelSummary, PlaylistSummary, STRICT, VideoDetails, VideoSummary,
  type ChannelSort, type FeedSorting, type SessionUpdate, type WorkerRequest, type WorkerResponse, type WorkerResult,
} from "./worker-protocol.js";
import { describeYouTubeFailure } from "./youtube-failure-diagnostic.js";
import { fromSdk } from "./youtube-fetch.js";
import { isLiveVideo } from "./youtube-live.js";
import { channelAvatarOf } from "./youtube-channel-avatar.js";
import { YouTubeSuggestions } from "./youtube-search-suggestions.js";
import { YouTubeSession } from "./youtube-session.js";
import { selectYouTubeAvatar, selectYouTubeThumbnail, youTubeImageOrNull } from "./youtube-thumbnails.js";

/** Requests the catalog answers; the dispatcher handles local ones (browser_session, browser_import) itself. */
export type CatalogRequest = Exclude<WorkerRequest, { method: "browser_session" | "browser_import" | "cancel" }>;

/**
 * A catalog request's outcome, its expected failures as values (never disguised as successful
 * empty account feeds), and the renewed session to save when YouTube renewed it.
 */
export type CatalogReply = {
  readonly outcome: Result.Result<WorkerResult, WorkerFailure>;
  readonly session_update?: SessionUpdate;
};

export const CatalogReply = {
  /** The reply envelope for request `id`. */
  toResponse(id: string, reply: CatalogReply): WorkerResponse {
    const response: WorkerResponse = Result.isSuccess(reply.outcome)
      ? { id, ok: true, result: reply.outcome.success }
      : { id, ok: false, error: WorkerFailure.toWire(reply.outcome.failure) };
    if (reply.session_update) response.session_update = reply.session_update;
    return response;
  },
} as const;

type ActiveFeed =
  | { kind: "video"; pager: FeedPagination<VideoSummary>; sorting: FeedSorting | undefined }
  | { kind: "playlist"; pager: FeedPagination<PlaylistSummary> };

/** Account/network boundary used by the dispatcher and its offline tests. */
export class YouTubeCatalog extends Context.Service<YouTubeCatalog, {
  readonly execute: (request: CatalogRequest) => Effect.Effect<CatalogReply>;
}>()("ghost-tv/worker/YouTubeCatalog") {
  static readonly layer = Layer.effect(YouTubeCatalog, Effect.gen(function* () {
    const youtube = yield* YouTubeSession;
    const suggestions = yield* YouTubeSuggestions;
    let feedSequence = 0;
    let activeFeed: ActiveFeed | undefined;
    let channelDirectory: FeedPagination<ChannelSummary> | undefined;
    const forgetFeeds = () => {
      activeFeed = undefined;
      channelDirectory = undefined;
    };

    function startPager(source: FeedSource<VideoSummary>, sorting?: FeedSorting): WorkerResult {
      const pager = new FeedPagination(source, String(++feedSequence));
      activeFeed = { kind: "video", pager, sorting };
      return videoPage(pager.first(), sorting);
    }

    function startVideos(feed: SdkFeed, sorting?: FeedSorting, keep: Keep = "all", owner?: string) {
      return Effect.suspend(() => Effect.fromResult(videoSource(feed, keep, owner)))
        .pipe(Effect.map((source) => startPager(source, sorting)));
    }

    function startPlaylists(feed: SdkFeed) {
      return Effect.suspend(() => Effect.fromResult(playlistSource(feed))).pipe(Effect.map((source) => {
        const pager = new FeedPagination(source, String(++feedSequence));
        activeFeed = { kind: "playlist", pager };
        return playlistPage(pager.first());
      }));
    }

    const respond = Effect.fnUntraced(function* (request: CatalogRequest) {
      switch (request.method) {
        case "status":
          return yield* youtube.status;
        case "disconnect":
          yield* youtube.signOut;
          forgetFeeds();
          return yield* youtube.status;
        case "history_preference":
          yield* youtube.setHistorySync(request.enabled);
          return { kind: "history_preference", enabled: request.enabled } satisfies WorkerResult;
        case "connect": {
          const status = yield* youtube.connect(request);
          forgetFeeds();
          return status;
        }
        case "search_suggestions":
          return yield* suggestions.suggest(request.query);
        case "search": {
          const session = yield* youtube.forPublicPages;
          const { filters } = request;
          const results = yield* fromSdk(() => session.search(request.query, { ...filters, features: [...filters.features] }));
          return filters.type === "playlist" ? yield* startPlaylists(results) : yield* startVideos(results);
        }
        case "next_page": {
          const current = activeFeed;
          if (!current) return yield* new InvalidRequest({ message: "This feed has expired. Refresh the page." });
          if (current.kind === "video") return videoPage(yield* current.pager.next(request.cursor), current.sorting);
          return playlistPage(yield* current.pager.next(request.cursor));
        }
        case "section": {
          const session = yield* youtube.signedIn;
          switch (request.section) {
            // Shorts shelves stay out of these grids: the Shorts section lists them.
            case "home": return yield* startVideos(yield* fromSdk(() => session.getHomeFeed()), undefined, "long_form");
            case "subscriptions": return yield* startVideos(yield* fromSdk(() => session.getSubscriptionsFeed()),
              { selected: "newest", options: ["newest"] }, "long_form");
            case "shorts": {
              // YouTube has no Shorts grid feed: its Shorts page is a player over an endless
              // sequence that names most entries by id alone. The Home and Subscriptions feeds'
              // Shorts shelves carry titles and views, and Home's later pages bring more shelves.
              const [home, subscriptions] = yield* fromSdk(() => Promise.all([session.getHomeFeed(), session.getSubscriptionsFeed()]));
              const source = yield* Effect.fromResult(shortsSource([home, subscriptions], home, new Set()));
              return startPager(source);
            }
            case "live": {
              const feed = yield* fromSdk(() => session.getSubscriptionsFeed());
              const filterable = new Mixins.FilterableFeed(session.actions, feed.page, true);
              const live = filterable.filters.find((label) => label.toLowerCase() === "live");
              return yield* startVideos(live ? yield* fromSdk(() => filterable.getFilteredFeed(live)) : feed,
                { selected: "newest", options: ["newest"] }, "live");
            }
            case "history": return yield* startVideos(yield* fromSdk(() => session.getHistory()));
            case "liked": return yield* startVideos(yield* fromSdk(() => session.getPlaylist("LL")));
            case "watch_later": return yield* startVideos(yield* fromSdk(() => session.getPlaylist("WL")));
            case "playlists": return yield* startPlaylists(yield* fromSdk(() => session.getPlaylists()));
          }
          break;
        }
        case "subscription_channels": {
          const session = yield* youtube.signedIn;
          const source = yield* Effect.fromResult(channelSource(yield* fromSdk(() => session.getChannelsFeed())));
          channelDirectory = new FeedPagination(source, String(++feedSequence));
          return channelPage(channelDirectory.first());
        }
        case "next_channel_page": {
          yield* youtube.signedIn;
          if (!channelDirectory) return yield* new InvalidRequest({ message: "Expand Subscriptions to reload its channels." });
          return channelPage(yield* channelDirectory.next(request.cursor));
        }
        case "channel": {
          const session = yield* youtube.forPublicPages;
          const channel = yield* fromSdk(() => session.getChannel(request.channel_id));
          const owner = request.channel_id;
          const empty = () => {
            activeFeed = undefined;
            return videoPage({ feed_id: String(++feedSequence), page: 0, continuation: null, items: [] });
          };
          switch (request.tab) {
            case "playlists":
              return channel.has_playlists ? yield* startPlaylists(yield* fromSdk(() => channel.getPlaylists())) : empty();
            case "shorts":
              return channel.has_shorts ? yield* startVideos(yield* fromSdk(() => channel.getShorts()), undefined, "all", owner) : empty();
            case "live":
            case "videos": {
              const has = request.tab === "live" ? channel.has_live_streams : channel.has_videos;
              if (!has) return empty();
              const tab = yield* fromSdk(() => request.tab === "live" ? channel.getLiveStreams() : channel.getVideos());
              // Latest / Popular / Oldest are chips (filters) on current layouts, sort menus on older ones.
              const filters = [
                ...tab.filters.map((label) => ({ label, source: "filter" } as const)),
                ...tab.sort_filters.map((label) => ({ label, source: "sort" } as const)),
              ];
              const available = filters.flatMap((item) => {
                const sort = channelSortLabel(item.label);
                return sort ? [{ ...item, sort }] : [];
              });
              const selected = available.find((item) => item.sort === request.sort);
              if (!selected && request.sort !== "newest") {
                return yield* new InvalidRequest({ message: "YouTube does not offer this sort for this channel. Choose another order." });
              }
              const sorted = !selected ? tab : yield* fromSdk(() => selected.source === "filter"
                ? new Mixins.FilterableFeed(tab.actions, tab.page, true).getFilteredFeed(selected.label)
                : tab.applySort(selected.label));
              const choices: ChannelSort[] = ["newest", "oldest", "popular"];
              return yield* startVideos(sorted, { selected: request.sort, options: choices.filter(
                (sort) => sort === "newest" || available.some((item) => item.sort === sort),
              ) }, "all", owner);
            }
          }
          break;
        }
        case "channel_info": {
          const session = yield* youtube.forPublicPages;
          const channel = yield* fromSdk(() => session.getChannel(request.channel_id));
          const header = channel.header?.is(YTNodes.PageHeader) ? channel.header.content : undefined;
          const rows = header?.metadata?.metadata_rows?.map((row) => (row.metadata_parts ?? [])
            .map((part) => part.text?.toString() ?? "").filter(Boolean)) ?? [];
          const parts = rows.flat();
          const handle = parts.find((p) => p.startsWith("@")) ?? "";
          const subscribers = parts.find((p) => /subscriber/i.test(p)) ?? "";
          const videoCount = parts.find((p) => /\bvideos?\b/i.test(p)) ?? "";
          const avatar = header?.image?.is?.(YTNodes.DecoratedAvatarView)
            ? header.image.avatar?.image?.[0]?.url : channel.metadata.avatar?.[0]?.url;
          const bannerImages = header?.banner?.image ?? [];
          const banner = bannerImages.toSorted((a, b) => b.width - a.width)[0]?.url;
          const tabs = ([
            ["videos", channel.has_videos], ["shorts", channel.has_shorts],
            ["live", channel.has_live_streams], ["playlists", channel.has_playlists],
          ] as const).filter(([, has]) => has).map(([tab]) => tab);
          const parsed = decodeChannelInfo({
            kind: "channel_info", channel_id: request.channel_id,
            title: (channel.metadata.title ?? header?.title?.text?.toString() ?? "").slice(0, 200),
            handle: handle.slice(0, 200), avatar_url: youTubeImageOrNull(avatar), banner_url: youTubeImageOrNull(banner),
            subscribers: subscribers.slice(0, 300), video_count: videoCount.slice(0, 300),
            description: (channel.metadata.description ?? "").slice(0, 2_000), tabs,
          });
          return Option.isSome(parsed) ? parsed.value : yield* WorkerFailure.unsupportedLayout();
        }
        case "video_details": {
          const session = yield* youtube.forPublicPages;
          const info = yield* fromSdk(() => session.getInfo(request.video_id));
          const owner = info.secondary_info?.owner;
          const views = info.primary_info?.view_count;
          const parsed = decodeVideoDetails({
            kind: "video_details", video_id: request.video_id,
            channel_id: channelIdOf(info.basic_info.channel_id ?? owner?.author?.id),
            channel_name: (owner?.author?.name ?? info.basic_info.author ?? "").slice(0, 200),
            channel_avatar: selectYouTubeAvatar(owner?.author?.thumbnails ?? []),
            subscribers: (owner?.subscriber_count?.toString() ?? "").slice(0, 300),
            views: (views?.view_count?.toString() ?? views?.short_view_count?.toString() ?? "").slice(0, 300),
            published: (info.primary_info?.relative_date?.toString() || info.primary_info?.published?.toString() || "").slice(0, 300),
            likes: info.basic_info.like_count ?? null,
            description: (info.secondary_info?.description?.toString() ?? "").slice(0, 10_000),
          });
          return Option.isSome(parsed) ? parsed.value : yield* WorkerFailure.unsupportedLayout();
        }
        case "playlist": {
          const session = yield* youtube.forPublicPages;
          return yield* startVideos(yield* fromSdk(() => session.getPlaylist(request.playlist_id)));
        }
        case "history": {
          const accepted = yield* youtube.recordHistory(request.video_id, request.playback_id);
          return accepted satisfies WorkerResult;
        }
      }
      return yield* Effect.die(new Error("A catalog request fell through its method's handler."));
    });

    const execute = Effect.fn("YouTubeCatalog.execute")(function* (request: CatalogRequest) {
      const before = request.method === "connect" ? request.cookie : yield* youtube.cookieHeader;
      const outcome = yield* respond(request).pipe(
        Effect.catchTag("ProviderFailure", (failure) => Effect.fail(providerUnavailable(request, failure.cause))),
        Effect.catchDefect((defect) => Effect.fail(providerUnavailable(request, defect))),
        Effect.result,
      );
      if (Result.isFailure(outcome) && outcome.failure instanceof SessionExpired && request.method !== "connect") {
        yield* youtube.signOut;
        forgetFeeds();
      }
      const update = Result.isSuccess(outcome) || request.method !== "connect" ? yield* youtube.renewal(before) : undefined;
      const reply: CatalogReply = update === undefined ? { outcome } : { outcome, session_update: update };
      return reply;
    });

    return YouTubeCatalog.of({ execute });
  }));

  /** The catalog with the YouTube session and suggestions it uses, over a `NetworkFetch`. */
  static readonly layerFromNetwork = YouTubeCatalog.layer.pipe(
    Layer.provide(Layer.mergeAll(YouTubeSession.layer, YouTubeSuggestions.layer)),
  );
}

/** Provider errors can contain cookies/headers. Only fixed recovery messages leave this boundary. */
function providerUnavailable(request: CatalogRequest, cause: unknown): ProviderUnavailable {
  return new ProviderUnavailable({
    message: request.method === "history"
      ? "The history update failed or its outcome is unknown. It will not be retried automatically. Check YouTube history."
      : "YouTube could not complete this request. Check your connection; the integration may need an update. "
        + `Diagnostic: ${describeYouTubeFailure(cause)}.`,
  });
}

type VideoNode = Awaited<ReturnType<Innertube["getHomeFeed"]>>["videos"][number];
type PlaylistNode = Awaited<ReturnType<Innertube["getPlaylists"]>>["playlists"][number];
type SdkFeed = {
  readonly videos: readonly VideoNode[];
  readonly playlists: readonly PlaylistNode[];
  readonly has_continuation: boolean;
  getContinuation: () => Promise<SdkFeed>;
};
/** A feed page's projection: its source, or the unsupported layout that stops it. */
type Projected<T> = Result.Result<T, ProviderUnavailable>;
type VideoPage = Extract<WorkerResult, { kind: "video_page" }>;
/** Which of a feed's videos it lists: Home and Subscriptions leave Shorts to the Shorts feed. */
type Keep = "all" | "live" | "long_form" | "shorts";
/** Home pages walked in one request without finding a new Short before the Shorts feed ends. */
const SHORTS_DRY_PAGES = 2;

const decodeVideo = Schema.decodeUnknownOption(VideoSummary, STRICT);
const decodePlaylist = Schema.decodeUnknownOption(PlaylistSummary, STRICT);
const decodeChannel = Schema.decodeUnknownOption(ChannelSummary, STRICT);
const decodeChannelInfo = Schema.decodeUnknownOption(ChannelInfo, STRICT);
const decodeVideoDetails = Schema.decodeUnknownOption(VideoDetails, STRICT);
/** A Shorts card's video id; the SDK types its tap endpoint payload as `any`. */
const isShortsVideoId = Schema.is(Schema.String);

function keeps(keep: Keep, live: boolean, short: boolean): boolean {
  switch (keep) {
    case "all": return true;
    case "live": return live;
    case "long_form": return !short;
    case "shorts": return short;
  }
}

/** A `UC…` channel id, or null for anything else (topic pages, missing authors). */
function channelIdOf(id: string | undefined): string | null {
  return id && /^UC[A-Za-z0-9_-]{22}$/.test(id) ? id : null;
}

/** The SDK node's video card fields, before `VideoSummary` decides they are complete;
 * undefined for nodes that are not video cards. */
function videoCandidate(item: VideoNode, live: boolean, owner: string | undefined) {
  if (item.is(YTNodes.Video, YTNodes.CompactVideo)) {
    return {
      video_id: item.video_id, title: item.title.toString(), author: item.author.name,
      channel_id: channelIdOf(item.author.id) ?? owner ?? null,
      duration: live ? "LIVE" : item.duration.text ?? "",
      thumbnail_url: selectYouTubeThumbnail(item.thumbnails, item.video_id),
      metadata: [item.short_view_count?.toString() ?? item.view_count?.toString(),
        item.published?.toString()].filter(Boolean).join(" · ").slice(0, 300),
    };
  }
  if (item.is(YTNodes.GridVideo)) {
    return {
      video_id: item.video_id, title: item.title.toString(), author: item.author.name,
      channel_id: channelIdOf(item.author.id) ?? owner ?? null,
      duration: live ? "LIVE" : item.duration?.toString() ?? "",
      thumbnail_url: selectYouTubeThumbnail(item.thumbnails, item.video_id),
      metadata: [item.views.toString(), item.published.toString()].filter(Boolean).join(" · ").slice(0, 300),
    };
  }
  if (item.is(YTNodes.PlaylistVideo)) {
    return {
      video_id: item.id, title: item.title.toString(), author: item.author.name,
      channel_id: channelIdOf(item.author.id) ?? owner ?? null,
      duration: live ? "LIVE" : item.duration.text,
      thumbnail_url: selectYouTubeThumbnail(item.thumbnails, item.id),
      metadata: item.video_info.toString().slice(0, 300),
    };
  }
  if (item.is(YTNodes.LockupView) && item.content_type === "VIDEO") {
    // A channel's own tabs list no channel name: the first row is the view count.
    const details = lockupMetadata(item);
    return {
      video_id: item.content_id, title: item.metadata?.title?.toString(),
      ...(owner ? { author: "", metadata: [details.author, details.metadata].filter(Boolean).join(" · ").slice(0, 300) } : details),
      duration: live ? "LIVE" : item.duration.text,
      thumbnail_url: lockupThumbnail(item, item.content_id),
      channel_id: owner ?? null,
    };
  }
  if (item.is(YTNodes.ShortsLockupView)) {
    const id = item.on_tap_endpoint?.payload?.["videoId"];
    if (!isShortsVideoId(id)) return undefined;
    // The vertical image is in the thumbnail view model; `thumbnail` is empty on current layouts.
    const images = [...(item.thumbnail ?? []), ...(item.thumbnail_view_model?.image ?? [])];
    return {
      video_id: id, title: item.overlay_metadata?.primary_text?.toString(), author: "",
      duration: "SHORTS", thumbnail_url: selectYouTubeThumbnail(images, id),
      metadata: item.overlay_metadata?.secondary_text?.toString() ?? "", channel_id: owner ?? null,
    };
  }
  return undefined;
}

/** The SDK node's playlist card fields, before `PlaylistSummary` decides they are complete;
 * undefined for nodes that are not playlist cards. */
function playlistCandidate(item: PlaylistNode) {
  if (item.is(YTNodes.Playlist, YTNodes.GridPlaylist)) {
    return {
      playlist_id: item.id, title: item.title.toString(),
      thumbnail_url: selectYouTubeThumbnail(item.thumbnails),
      metadata: item.video_count.toString().slice(0, 300),
    };
  }
  if (item.is(YTNodes.LockupView) && item.content_type === "PLAYLIST") {
    const details = lockupMetadata(item);
    return {
      playlist_id: item.content_id, title: item.metadata?.title?.toString(),
      thumbnail_url: lockupThumbnail(item),
      metadata: [details.author, details.metadata].filter(Boolean).join(" · ").slice(0, 300),
    };
  }
  return undefined;
}

function projectVideos(nodes: readonly VideoNode[], keep: Keep = "all", owner?: string): Projected<VideoSummary[]> {
  if (nodes.length > 1000) return Result.fail(WorkerFailure.unsupportedLayout());
  const videos: VideoSummary[] = [];
  let recognized = 0;
  for (const item of nodes) {
    const live = isLiveVideo(item);
    const candidate = videoCandidate(item, live, owner);
    if (candidate === undefined) continue;
    // A channel's own tabs show its avatar in the header, not on every card.
    const parsed = decodeVideo({ ...candidate, channel_avatar: owner ? null : channelAvatarOf(item) });
    if (Option.isNone(parsed)) return Result.fail(WorkerFailure.unsupportedLayout());
    recognized += 1;
    if (keeps(keep, live, item.is(YTNodes.ShortsLockupView))) videos.push(parsed.value);
  }
  if (nodes.length > 0 && recognized === 0) return Result.fail(WorkerFailure.unsupportedLayout());
  return Result.succeed(videos);
}

function projectPlaylists(nodes: readonly PlaylistNode[]): Projected<PlaylistSummary[]> {
  if (nodes.length > 1000) return Result.fail(WorkerFailure.unsupportedLayout());
  const playlists: PlaylistSummary[] = [];
  for (const item of nodes) {
    const candidate = playlistCandidate(item);
    if (candidate === undefined) continue;
    const parsed = decodePlaylist(candidate);
    if (Option.isNone(parsed)) return Result.fail(WorkerFailure.unsupportedLayout());
    playlists.push(parsed.value);
  }
  if (nodes.length > 0 && playlists.length === 0) return Result.fail(WorkerFailure.unsupportedLayout());
  return Result.succeed(playlists);
}

function videoSource(feed: SdkFeed, keep: Keep = "all", owner?: string): Projected<FeedSource<VideoSummary>> {
  return Result.map(projectVideos(feed.videos, keep, owner), (items) => ({
    items, hasMore: feed.has_continuation,
    next: continueFeed(async () => videoSource(await feed.getContinuation(), keep, owner)),
  }));
}

/** The Shorts in `pages` not listed yet, continued through `continuing`'s later pages. `seen` grows
 * only once a page projects in full, so a failed page can be retried. */
function shortsSource(pages: readonly SdkFeed[], continuing: SdkFeed, seen: Set<string>): Projected<FeedSource<VideoSummary>> {
  const found: VideoSummary[] = [];
  for (const page of pages) {
    const projection = projectVideos(page.videos, "shorts");
    if (Result.isFailure(projection)) return Result.fail(projection.failure);
    found.push(...projection.success);
  }
  const items: VideoSummary[] = [];
  for (const item of found) {
    if (seen.has(item.video_id)) continue;
    seen.add(item.video_id);
    items.push(item);
  }
  return Result.succeed({ items, hasMore: continuing.has_continuation,
    next: continueFeed(() => nextShorts(continuing, seen)) });
}

/** Walks on until a page brings new Shorts; a run of pages without any ends the feed, so a
 * visible "Loading more…" row can't page Home forever. */
async function nextShorts(feed: SdkFeed, seen: Set<string>): Promise<Projected<FeedSource<VideoSummary>>> {
  let current = feed;
  for (let walked = 1; ; walked++) {
    current = await current.getContinuation();
    const result = shortsSource([current], current, seen);
    if (Result.isFailure(result) || result.success.items.length > 0 || !result.success.hasMore) return result;
    if (walked >= SHORTS_DRY_PAGES) return Result.succeed({ ...result.success, hasMore: false });
  }
}

function playlistSource(feed: SdkFeed): Projected<FeedSource<PlaylistSummary>> {
  return Result.map(projectPlaylists(feed.playlists), (items) => ({
    items, hasMore: feed.has_continuation,
    next: continueFeed(async () => playlistSource(await feed.getContinuation())),
  }));
}

function channelSource(feed: Awaited<ReturnType<Innertube["getChannelsFeed"]>>): Projected<FeedSource<ChannelSummary>> {
  const nodes = [...feed.channels,
    ...feed.memo.getType(YTNodes.LockupView).filter((node) => node.content_type === "CHANNEL")];
  if (nodes.length > 1000) return Result.fail(WorkerFailure.unsupportedLayout());
  const channels: ChannelSummary[] = [];
  for (const node of nodes) {
    const candidate = node.is(YTNodes.LockupView)
      ? { channel_id: node.content_id, title: node.metadata?.title?.toString() }
      : { channel_id: node.id, title: node.author.name };
    const parsed = decodeChannel(candidate);
    if (Option.isNone(parsed)) return Result.fail(WorkerFailure.unsupportedLayout());
    channels.push(parsed.value);
  }
  return Result.succeed({ items: channels, hasMore: feed.has_continuation,
    next: continueFeed(async () => channelSource(await feed.getContinuation())) });
}

/** A following page, fetched and projected. Expected SDK-fetch failures (the session's expiry,
 * HTTP rejections) are classified here; anything else is left for the pager to report. */
function continueFeed<T>(next: () => Promise<Projected<FeedSource<T>>>): Effect.Effect<FeedSource<T>, FeedFailure | ProviderFailure> {
  return fromSdk(next).pipe(
    Effect.flatMap((projected) => Effect.fromResult(projected)),
    Effect.catchTag("ProviderFailure", (failure) => Effect.fail(continuationFailure(failure))),
  );
}

/** Preserve the HTTP category, never the SDK's URL, raw message, or response body. */
function continuationFailure(failure: ProviderFailure): ProviderUnavailable | ProviderFailure {
  const error = failure.cause;
  if (!(error instanceof Error)) return failure;
  const status = /failed with status code ([45][0-9]{2})/.exec(error.message)?.[1];
  if (status) {
    const recovery = status === "429" ? "YouTube is rate-limiting requests; wait before retrying."
      : status === "400" || status === "410" ? "Refresh the feed to obtain a new continuation."
      : status === "401" || status === "403" ? "Check account access, then refresh the feed."
      : "Check connectivity and use Load more to retry.";
    return new ProviderUnavailable({ message: `YouTube rejected the next-page request (HTTP ${status}). `
      + `Existing videos are intact. ${recovery}` });
  }
  if (error instanceof TypeError && error.message.includes("Cannot read properties")) {
    return new ProviderUnavailable({ message: "The next YouTube page could not be processed. "
      + "Existing videos are intact. Refresh the feed; the catalog adapter may need an update. "
      + `Diagnostic: ${describeYouTubeFailure(error)}.` });
  }
  return failure;
}

function channelPage(page: FeedPage<ChannelSummary>): WorkerResult {
  const { items: channels, ...position } = page;
  return { kind: "channel_page", channels, ...position };
}

function channelSortLabel(label: string): ChannelSort | undefined {
  const normalized = label.toLowerCase();
  if (/latest|newest/.test(normalized)) return "newest";
  if (/oldest/.test(normalized)) return "oldest";
  if (/popular|most viewed/.test(normalized)) return "popular";
  return undefined;
}

function videoPage(page: FeedPage<VideoSummary>, sorting?: FeedSorting): WorkerResult {
  const { items: videos, ...position } = page;
  const result: VideoPage = { kind: "video_page", videos, ...position };
  if (sorting) result.sorting = sorting;
  return result;
}

function playlistPage(page: FeedPage<PlaylistSummary>): WorkerResult {
  const { items: playlists, ...position } = page;
  return { kind: "playlist_page", playlists, ...position };
}

function lockupMetadata(item: YTNodes.LockupView) {
  const rows = item.metadata?.metadata?.metadata_rows ?? [];
  const rowText = rows.map((row) => (row.metadata_parts ?? [])
    .map((part) => part.text?.toString() ?? "").filter(Boolean).join(" · "));
  return { author: (rowText[0] ?? "").slice(0, 200), metadata: rowText.slice(1).join(" · ").slice(0, 300) };
}

function lockupThumbnail(item: YTNodes.LockupView, videoId?: string): string | null {
  const image = item.content_image;
  const thumbnails = image?.is(YTNodes.ThumbnailView) ? image.image
    : image?.is(YTNodes.CollectionThumbnailView) ? image.primary_thumbnail?.image ?? [] : [];
  return selectYouTubeThumbnail(thumbnails, videoId);
}
