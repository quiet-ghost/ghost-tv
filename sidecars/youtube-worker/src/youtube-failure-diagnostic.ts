import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { BundlePositions } from "./bundle-positions.js";

const sdkSources = new Set(["Feed", "FilterableFeed", "HomeFeed", "NavigationEndpoint",
  "ContinuationCommand", "LockupView", "Text", "ThumbnailView", "ThumbnailBadgeView", "HTTPClient"]);

/**
 * Codes of a fetch that failed on the network: on the error itself (Bun's fetch, in the compiled
 * worker) or on its cause (Node's, whose own message is only "fetch failed").
 */
const NETWORK_CODES: ReadonlySet<string> = new Set([
  "ECONNREFUSED", "ECONNRESET", "ECONNABORTED", "ENOTFOUND", "EAI_AGAIN", "ETIMEDOUT", "EHOSTUNREACH", "ENETUNREACH",
  "EPIPE", "UND_ERR_SOCKET", "UND_ERR_CONNECT_TIMEOUT", "UnexpectedRedirect", "FailedToOpenSocket", "ConnectionRefused",
  "ConnectionClosed",
]);
const decodeCode = Schema.decodeUnknownOption(Schema.Struct({ code: Schema.String }));

function networkCode(error: Error): boolean {
  return [error, error.cause].some((value) => Option.match(decodeCode(value), {
    onNone: () => false,
    onSome: ({ code }) => NETWORK_CODES.has(code),
  }));
}

/** Fixed failure categories and allowlisted source locations only; never raw messages, URLs or stacks. */
export function describeYouTubeFailure(cause: unknown): string {
  if (!(cause instanceof Error)) return "unknown";
  const error = cause;
  const message = error.message;
  const category = /Cookie has __(?:Secure|Host) prefix/.test(message) ? "cookie_prefix"
    : /Cookie not in this host|public suffix/.test(message) ? "cookie_domain"
    : /cookie/i.test(message) ? "cookie_update"
    : error.name === "TimeoutError" || error.name === "AbortError" ? "timeout"
    // The text, for errors without a code: Node's fetch says "fetch failed", Bun's "Unable to connect" and the like.
    : networkCode(error) || /fetch failed|network|unable to connect|connection was closed/i.test(message) ? "network"
    : /No memo found in feed/.test(message) ? "missing_feed_memo"
    : /continuation|api_url/i.test(message) ? "continuation"
    : error instanceof TypeError ? "type_error"
    : error instanceof SyntaxError ? "invalid_json" : "provider_error";
  for (const line of (error.stack ?? "").split("\n").slice(1)) {
    if (!/^\s+at /.test(line)) continue;
    const frame = BundlePositions.frame(line);
    const cookie = /[/\\]node_modules[/\\]tough-cookie[/\\]dist[/\\]index\.js:([0-9]{1,7}):[0-9]+/.exec(frame);
    if (cookie) return `${category}/tough-cookie:${Number(cookie[1])}`;
    const sdk = /[/\\]node_modules[/\\]youtubei\.js[/\\]dist[/\\]src[/\\](?:[A-Za-z0-9_-]+[/\\])*([A-Za-z0-9_-]+)\.js:([0-9]{1,7}):[0-9]+/.exec(frame);
    if (sdk) return `${category}/${sdkSources.has(sdk[1] ?? "") ? sdk[1] : "youtubei"}:${Number(sdk[2])}`;
    // The compiled worker's frames name its sources relative to the package: `(src/…ts:L:C)`.
    const adapter = /(?:[/\\](?:youtube-)?worker[/\\]|\()(?:src|dist)[/\\](youtube-catalog|youtube-session-cookies|youtube-session|youtube-search-suggestions|youtube-fetch|youtube-live|youtube-thumbnails|feed-pagination)\.(?:js|ts):([0-9]{1,7}):[0-9]+/.exec(frame);
    if (adapter) return `${category}/${adapter[1]}:${Number(adapter[2])}`;
  }
  return category;
}
