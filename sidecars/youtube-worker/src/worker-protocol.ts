import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import { isYouTubeImageUrl, isYouTubeThumbnailUrl } from "./youtube-thumbnails.js";

const matching = (pattern: RegExp) => Schema.String.check(Schema.isPattern(pattern));
const RequestId = matching(/^[0-9]{1,10}$/);
const VideoId = matching(/^[A-Za-z0-9_-]{11}$/);
const PlaylistId = matching(/^[A-Za-z0-9_-]{2,100}$/);
const ChannelId = matching(/^UC[A-Za-z0-9_-]{22}$/);
const FeedCursor = matching(/^[0-9]{1,10}\.[0-9]{1,10}$/);
const ChannelSort = Schema.Literals(["newest", "oldest", "popular"]);
const ChannelTab = Schema.Literals(["videos", "shorts", "live", "playlists"]);
const SearchFilters = Schema.Struct({
  type: Schema.Literals(["video", "playlist"]),
  upload_date: Schema.Literals(["all", "today", "week", "month", "year"]),
  duration: Schema.Literals(["all", "under_three_mins", "three_to_twenty_mins", "over_twenty_mins"]),
  prioritize: Schema.Literals(["relevance", "popularity"]),
  features: Schema.Array(Schema.Literals(["live", "4k", "hd", "subtitles"])).check(Schema.isMaxLength(4)),
}).pipe(Schema.withDecodingDefaultKey(Effect.succeed({
  type: "video", upload_date: "all", duration: "all", prioritize: "relevance", features: [],
} as const)));
const SearchQuery = Schema.Trim.check(Schema.isMinLength(1), Schema.isMaxLength(200));
/**
 * An absolute folder on this platform: `/…` on Unix; on Windows `C:\…` (or `C:/…`) or UNC
 * `\\server\share\…` (`\\?\C:\…` too). Anything else is relative there: `x`, `.\x`, drive-relative
 * `C:x`, and on Windows also `\x` and `/x` (relative to the current drive).
 */
export const ABSOLUTE_PATH = process.platform === "win32" ? /^(?:[A-Za-z]:[\\/]|\\\\[^\\/]+[\\/][^\\/]+)/ : /^\//;
const AbsolutePath = Schema.String.check(Schema.isMinLength(2), Schema.isMaxLength(4096),
  Schema.isPattern(ABSOLUTE_PATH), Schema.isPattern(/^[^\0]*$/));
const CookieSite = Schema.Literals(["youtube", "twitch"]);
/** Why the app couldn't read a Chromium profile's cookie key (`browser_signin::CookieKeyError`). */
export const CookieKeyReason = Schema.Literals(["no_local_state", "bad_local_state", "no_key", "unprotect_failed"]);
/**
 * Chromium's cookie key, which the app reads itself on Windows (from `Local State`, unwrapped with
 * DPAPI), or why it couldn't. Absent on Linux, where the keyring holds the key. Secret: never
 * logged or echoed.
 */
const CookieKey = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("aes256_gcm"), key: matching(/^[0-9a-f]{64}$/) }),
  Schema.Struct({ kind: Schema.Literal("unavailable"), reason: CookieKeyReason }),
]);
export type CookieKey = typeof CookieKey.Type;

/** Validated stdin commands. The connect cookie is secret and must never be logged or echoed. */
export const WorkerRequest = Schema.Union([
  Schema.Struct({ id: RequestId, method: Schema.Literal("status") }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("disconnect") }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("next_page"), cursor: FeedCursor }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("history_preference"), enabled: Schema.Boolean }),
  /** The throwaway sign-in browser's profile (its --user-data-dir): has the site signed in? */
  Schema.Struct({ id: RequestId, method: Schema.Literal("browser_session"),
    profile_dir: AbsolutePath, site: CookieSite.pipe(Schema.withDecodingDefaultKey<typeof CookieSite>(Effect.succeed("youtube"))),
    cookie_key: Schema.optionalKey(CookieKey) }),
  /** A profile of a browser the person uses: read the site's session from it, once. */
  Schema.Struct({
    id: RequestId,
    method: Schema.Literal("browser_import"),
    engine: Schema.Literals(["chromium", "firefox"]),
    profile_dir: AbsolutePath,
    keyring: Schema.Array(matching(/^[A-Za-z0-9._-]{1,64}$/)).check(Schema.isMaxLength(8)),
    site: CookieSite,
    cookie_key: Schema.optionalKey(CookieKey),
  }),
  /** Stops `request` (a browser import) if it's still running: its reply says it was cancelled. */
  Schema.Struct({ id: RequestId, method: Schema.Literal("cancel"), request: RequestId }),
  Schema.Struct({
    id: RequestId,
    method: Schema.Literal("connect"),
    cookie: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(65_536),
      Schema.isPattern(/^[\x21-\x7e ]+$/), Schema.isPattern(/(?:^|; )SAPISID=[^;]+/)),
    history_sync: Schema.Boolean,
    account_index: Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 9 })),
  }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("search"), query: SearchQuery, filters: SearchFilters }),
  /** What YouTube's search box would suggest for a partly typed query. */
  Schema.Struct({ id: RequestId, method: Schema.Literal("search_suggestions"), query: SearchQuery }),
  Schema.Struct({
    id: RequestId,
    method: Schema.Literal("section"),
    section: Schema.Literals(["home", "subscriptions", "shorts", "live", "liked", "history", "watch_later", "playlists"]),
  }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("subscription_channels") }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("next_channel_page"), cursor: FeedCursor }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("channel"), channel_id: ChannelId,
    tab: ChannelTab.pipe(Schema.withDecodingDefaultKey<typeof ChannelTab>(Effect.succeed("videos"))),
    sort: ChannelSort.pipe(Schema.withDecodingDefaultKey<typeof ChannelSort>(Effect.succeed("newest"))) }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("channel_info"), channel_id: ChannelId }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("video_details"), video_id: VideoId }),
  Schema.Struct({ id: RequestId, method: Schema.Literal("playlist"), playlist_id: PlaylistId }),
  Schema.Struct({
    id: RequestId,
    method: Schema.Literal("history"),
    video_id: VideoId,
    playback_id: matching(/^[A-Za-z0-9_-]{16,64}$/),
    seconds_played: Schema.Finite.check(Schema.isBetween({ minimum: 5, maximum: 86_400 })),
  }),
]);
export type WorkerRequest = typeof WorkerRequest.Type;

/** The schema's own boundary checks reject undeclared keys, as the protocol's commands have none. */
export const STRICT = { onExcessProperty: "error" } as const;

const ThumbnailUrl = Schema.NullOr(Schema.String.check(Schema.makeFilter(isYouTubeThumbnailUrl)));
const ImageUrl = Schema.NullOr(Schema.String.check(Schema.makeFilter(isYouTubeImageUrl)));

/** Video metadata permitted to cross from the provider into the native UI. */
export const VideoSummary = Schema.Struct({
  video_id: VideoId,
  title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(500)),
  author: Schema.String.check(Schema.isMaxLength(200)),
  duration: Schema.String.check(Schema.isMaxLength(50)),
  thumbnail_url: ThumbnailUrl,
  metadata: Schema.String.check(Schema.isMaxLength(300)),
  /** The uploader's channel, when the layout names it (home-feed lockups don't). */
  channel_id: Schema.NullOr(ChannelId).pipe(Schema.withDecodingDefaultKey(Effect.succeed(null))),
  /** The uploader's avatar, on YouTube's channel-art hosts, when the layout carries one. */
  channel_avatar: ImageUrl.pipe(Schema.withDecodingDefaultKey(Effect.succeed(null))),
});
/** A validated search result; playback URLs are constructed locally from video IDs. */
export type VideoSummary = typeof VideoSummary.Type;

/** Only stable channel IDs and display names leave the subscription-directory boundary. */
export const ChannelSummary = Schema.Struct({ channel_id: ChannelId,
  title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(200)) });
export type ChannelSummary = typeof ChannelSummary.Type;
export type ChannelSort = typeof ChannelSort.Type;
export type ChannelTab = typeof ChannelTab.Type;

const ShortText = Schema.String.check(Schema.isMaxLength(300));

/** What the watch page shows under a video, and its channel. */
export const VideoDetails = Schema.Struct({
  kind: Schema.Literal("video_details"),
  video_id: VideoId,
  channel_id: Schema.NullOr(ChannelId),
  channel_name: Schema.String.check(Schema.isMaxLength(200)),
  channel_avatar: ImageUrl,
  subscribers: ShortText,
  views: ShortText,
  published: ShortText,
  likes: Schema.NullOr(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
  description: Schema.String.check(Schema.isMaxLength(10_000)),
});
export type VideoDetails = typeof VideoDetails.Type;

/** A channel page's header and which tabs it has. */
export const ChannelInfo = Schema.Struct({
  kind: Schema.Literal("channel_info"),
  channel_id: ChannelId,
  title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(200)),
  handle: Schema.String.check(Schema.isMaxLength(200)),
  avatar_url: ImageUrl,
  banner_url: ImageUrl,
  subscribers: ShortText,
  video_count: ShortText,
  description: Schema.String.check(Schema.isMaxLength(2_000)),
  tabs: Schema.Array(ChannelTab).check(Schema.isMaxLength(4)),
});
export type ChannelInfo = typeof ChannelInfo.Type;
/** Sort choices come from this channel's actual server-side filters. */
export type FeedSorting = { selected: ChannelSort; options: ChannelSort[] };

/** YouTube's autocomplete for `query`, in its order: plain text, no links or markup. */
export const SearchSuggestions = Schema.Struct({
  kind: Schema.Literal("search_suggestions"),
  query: Schema.String.check(Schema.isMaxLength(200)),
  suggestions: Schema.Array(Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(200))).check(Schema.isMaxLength(20)),
});
export type SearchSuggestions = typeof SearchSuggestions.Type;

/** Secret renewal snapshot for the owned pipe/native vault only, independent of feed projection. */
export type SessionUpdate = { cookie: string; account_index: number; history_sync: boolean };

/** Playlist metadata contains IDs, not arbitrary external URLs. */
export const PlaylistSummary = Schema.Struct({
  playlist_id: PlaylistId,
  title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(500)),
  thumbnail_url: ThumbnailUrl,
  metadata: Schema.String.check(Schema.isMaxLength(300)),
});

/** Locally displayable playlist entry. */
export type PlaylistSummary = typeof PlaylistSummary.Type;

/** Connected state explicitly records the account and the user's history-write consent. */
export type AccountStatus =
  | { kind: "status"; account: "not_connected" }
  | { kind: "status"; account: "connected"; account_name: string;
      /** `@handle`, or "" when the account has no channel. */
      account_handle: string;
      /** The account photo (a YouTube image host, `isYouTubeImageUrl`), or null. */
      account_avatar: string | null;
      history_sync: boolean };

/** Feed identity and monotonic pages let the UI reject stale append replies. */
export type FeedPosition = { feed_id: string; page: number; continuation: string | null };

/** Only projected metadata and mutation acknowledgements leave the worker. */
export type WorkerResult =
  | AccountStatus
  | ({ kind: "video_page"; videos: readonly VideoSummary[]; sorting?: FeedSorting } & FeedPosition)
  | ({ kind: "channel_page"; channels: readonly ChannelSummary[] } & FeedPosition)
  | ({ kind: "playlist_page"; playlists: readonly PlaylistSummary[] } & FeedPosition)
  | { kind: "history_preference"; enabled: boolean }
  | VideoDetails
  | ChannelInfo
  | SearchSuggestions
  /**
   * A browser profile's session for the site asked: YouTube's cookie header or Twitch's auth-token
   * cookie, or null when it isn't signed in. Secret: owned pipe only.
   */
  | { kind: "browser_session"; cookie: string | null }
  | { kind: "history_accepted"; video_id: string }
  /** A cancel's answer: `running` when `request` was still running (and now replied cancelled). */
  | { kind: "cancelled"; request: string; running: boolean }
  | InterimResult;

/**
 * Said for a request before its reply (same `id`, more to come): a browser import waiting on the
 * keyring's unlock prompt.
 */
export type InterimResult = { kind: "keyring_prompt" };

/** Safe, actionable failures. Never include raw provider errors or session credentials. */
export type WorkerError = {
  code: "invalid_request" | "account_required" | "provider_unavailable" | "history_disabled" | "session_expired"
    /** A browser profile's cookies couldn't be read (keyring, encryption, no database). */
    | "browser_unreadable"
    /** A cancel stopped the request first. */
    | "cancelled";
  message: string;
};

/** Owned-pipe reply envelope. session_update is secret: native vault only, never logs or UI text. */
export type WorkerResponse =
  | {
      id: string;
      ok: true;
      result: WorkerResult;
      session_update?: SessionUpdate;
    }
  | { id: string | null; ok: false; error: WorkerError; session_update?: SessionUpdate };

/** A request line the worker refuses, with the reply that says so. Never carries the line. */
export class RejectedRequest extends Schema.TaggedError<RejectedRequest>()("RejectedRequest", {
  /** The line's `id` when it has a valid one, so the app can match the reply. */
  id: Schema.NullOr(Schema.String),
}) {
  get response(): WorkerResponse {
    return { id: this.id, ok: false, error: {
      code: "invalid_request", message: "The worker request is invalid. Rebuild the worker and restart the app.",
    } };
  }
}

const decodeJson = Schema.decodeUnknownResult(Schema.fromJsonString(Schema.Unknown));
const decodeRequest = Schema.decodeUnknownResult(WorkerRequest, STRICT);
const decodeEnvelope = Schema.decodeUnknownOption(Schema.Struct({ id: RequestId }));

/** Parse untrusted stdin without echoing invalid input into diagnostics. */
export function parseWorkerRequest(line: string): Result.Result<WorkerRequest, RejectedRequest> {
  const json = decodeJson(line);
  if (Result.isFailure(json)) return Result.fail(new RejectedRequest({ id: null }));
  const request = decodeRequest(json.success);
  if (Result.isSuccess(request)) return Result.succeed(request.success);
  const envelope = decodeEnvelope(json.success);
  return Result.fail(new RejectedRequest({ id: Option.isSome(envelope) ? envelope.value.id : null }));
}
