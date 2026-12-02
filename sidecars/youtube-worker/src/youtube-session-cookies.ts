import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { Cookie, CookieJar } from "tough-cookie";
import { Utils } from "youtubei.js";
import { SessionExpired } from "./worker-errors.js";
import { createYouTubeFetch } from "./youtube-fetch.js";

const origin = "https://www.youtube.com";
const ResponseContext = Schema.Struct({ responseContext: Schema.optionalKey(Schema.Struct({
  mainAppWebResponseContext: Schema.optionalKey(Schema.Struct({ loggedOut: Schema.optionalKey(Schema.Boolean) })),
})) });
const decodeResponseContext = Schema.decodeUnknownOption(ResponseContext);

/**
 * Memory-only RFC cookie jar. Only verified snapshots may be sent to native credential storage.
 * Its `fetch` is YouTube.js's, so it reports an expired session by throwing `SessionExpired`.
 */
export class YouTubeSessionCookies {
  private readonly jar = new CookieJar(undefined, { prefixSecurity: "strict" });
  private readonly versions = new Map<string, number>();
  private version = 0;
  readonly fetch: typeof fetch;

  constructor(header: string, fetchRequest: typeof fetch = fetch) {
    for (const part of header.split(";")) {
      const cookie = Cookie.parse(part.trim());
      if (!cookie) throw new Error("Invalid YouTube cookie header.");
      cookie.path = "/";
      cookie.secure = true;
      if (!cookie.key.startsWith("__Host-")) cookie.domain = "youtube.com";
      this.store(cookie);
    }
    const guarded = createYouTubeFetch(fetchRequest);
    this.fetch = async (input, init) => {
      const request = new Request(input, init);
      const credentialed = request.headers.has("Cookie") || request.headers.has("Authorization");
      if (!credentialed || new URL(request.url).origin !== origin) return guarded(request);
      const current = this.header(request.url);
      const sapisid = Utils.getCookie(current, "SAPISID");
      if (!sapisid) throw new SessionExpired();
      request.headers.set("Cookie", current);
      request.headers.set("Authorization", await Utils.generateSidAuth(sapisid));
      const response = await guarded(request);
      if (response.status === 401) throw new SessionExpired();
      if (response.headers.get("content-type")?.includes("json")) {
        const body: unknown = await response.clone().json();
        const parsed = decodeResponseContext(body);
        if (Option.isSome(parsed) && parsed.value.responseContext?.mainAppWebResponseContext?.loggedOut === true) {
          throw new SessionExpired();
        }
      }
      for (const value of response.headers.getSetCookie()) this.store(value, request.url);
      if (!Utils.getCookie(this.header(), "SAPISID")) throw new SessionExpired();
      return response;
    };
  }

  private store(cookie: Cookie | string, url = `${origin}/`): void {
    const stored = this.jar.setCookieSync(cookie, url);
    if (!stored) throw new Error("YouTube returned an invalid cookie update.");
    this.versions.set(this.key(stored), ++this.version);
  }

  private key(cookie: Cookie): string {
    return JSON.stringify([cookie.domain, cookie.path, cookie.key]);
  }

  /** Root-path header only. Keep the newest server-set value when an imported header lost domain metadata. */
  header(url = `${origin}/`): string {
    const selected = new Map<string, { cookie: Cookie; version: number }>();
    for (const cookie of this.jar.getCookiesSync(url)) {
      const version = this.versions.get(this.key(cookie)) ?? 0;
      if (version >= (selected.get(cookie.key)?.version ?? -1)) selected.set(cookie.key, { cookie, version });
    }
    const value = [...selected.values()].map((item) => item.cookie.cookieString()).join("; ");
    if (value.length > 65_536) throw new Error("YouTube session exceeds the supported size.");
    return value;
  }
}
