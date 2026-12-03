import { BundlePositions } from "./bundle-positions.js";

const sdkSources = new Set(["Feed", "FilterableFeed", "HomeFeed", "NavigationEndpoint",
  "ContinuationCommand", "LockupView", "Text", "ThumbnailView", "ThumbnailBadgeView", "HTTPClient"]);

/** Fixed failure categories and allowlisted source locations only; never raw messages, URLs or stacks. */
export function describeYouTubeFailure(cause: unknown): string {
  if (!(cause instanceof Error)) return "unknown";
  const error = cause;
  const message = error.message;
  const category = /Cookie has __(?:Secure|Host) prefix/.test(message) ? "cookie_prefix"
    : /Cookie not in this host|public suffix/.test(message) ? "cookie_domain"
    : /cookie/i.test(message) ? "cookie_update"
    : error.name === "TimeoutError" || error.name === "AbortError" ? "timeout"
    // Node's fetch says "fetch failed"; Bun's (the compiled worker) "Unable to connect" and the like.
    : /fetch failed|network|unable to connect|connection was closed/i.test(message) ? "network"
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
