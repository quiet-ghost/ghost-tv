import * as Predicate from "effect/Predicate";

/**
 * What a crash or error report must never carry, removed before it leaves (the worker's Sentry
 * beforeSend, beforeBreadcrumb, beforeSendLog and beforeSendTransaction). The same rules as the
 * app's (apps/desktop/src/telemetry/scrub.rs), in the same order. Reports are scrubbed as JSON,
 * every string value; a report that can't be is dropped.
 */

const FILTERED = "[Filtered]";
const HEADERS: ReadonlySet<string> = new Set(["cookie", "set-cookie", "authorization", "proxy-authorization"]);
const SECRETS: ReadonlySet<string> = new Set([
  "auth-token", "auth_token", "authtoken", "access_token", "access-token", "accesstoken",
  "refresh_token", "refresh-token", "refreshtoken", "id_token", "oauth_token", "token",
  "client_secret", "secret", "password", "passwd", "cookies", "sig", "signature", "persistent",
  "twilight-user",
]);
const COOKIES: ReadonlySet<string> = new Set([
  "SID", "HSID", "SSID", "APISID", "SAPISID", "SIDCC", "LOGIN_INFO", "VISITOR_INFO1_LIVE",
  "VISITOR_PRIVACY_METADATA", "YSC",
]);
const SCHEMES = ["Bearer", "OAuth", "Basic"] as const;
/** Report fields that are ours and stay as they are. */
const KEEP: ReadonlySet<string> = new Set(["release", "environment", "dist"]);
/** Report fields that are dropped: the machine's name, and who uses it. */
const DROP: ReadonlySet<string> = new Set(["server_name", "user"]);

type SecretKind = "header" | "token";

/** What a report is scrubbed against: the home folder and the accounts signed in. */
export interface ScrubContext {
  readonly home: string | undefined;
  readonly accounts: readonly string[];
}

/** A key's kind of secret; dotted span attributes go by their last part (http.request.header.cookie). */
function secretKind(dotted: string): SecretKind | null {
  const key = dotted.split(".").pop() ?? dotted;
  const lower = key.toLowerCase();
  if (HEADERS.has(lower)) return "header";
  const token = SECRETS.has(lower) || lower.endsWith("_token") || lower.endsWith("-token")
    || COOKIES.has(key) || key.startsWith("__Secure-") || key.startsWith("__Host-")
    || (key.length > 3 && key.endsWith("SID"));
  return token ? "token" : null;
}

const KEY_CHAR = /[A-Za-z0-9_-]/u;
const TOKEN_END = /[\s&;,"'}\])<>]/u;
const URL_END = /[\s"'<>`]/u;
const EMAIL_LOCAL = /[A-Za-z0-9._%+-]/u;
const HANDLE = /[\p{L}\p{N}._-]/u;
const HANDLE_BOUNDARY = /[\s(["',:/]/u;

function findFrom(text: string, from: number, end: RegExp): number {
  for (let i = from; i < text.length; i++) {
    if (end.test(text.charAt(i))) return i;
  }
  return text.length;
}

function edl(text: string): string {
  let out = "";
  let rest = text;
  for (let at = rest.indexOf("edl://"); at >= 0; at = rest.indexOf("edl://")) {
    out += `${rest.slice(0, at)}edl://${FILTERED}`;
    const tail = rest.slice(at + "edl://".length);
    rest = tail.slice(findFrom(tail, 0, URL_END));
  }
  return out + rest;
}

function streamUrl(url: string): string {
  const match = /^(https?):\/\/([^?#]*)([?#].*)?$/iu.exec(url);
  if (match === null) return url;
  const [, scheme = "", beforeQuery = "", query] = match;
  if (query === undefined) return url;
  const host = (beforeQuery.split(/[/:]/u)[0] ?? "").toLowerCase();
  const stream = host.endsWith("googlevideo.com") || host.endsWith("ttvnw.net")
    || beforeQuery.toLowerCase().includes(".m3u8");
  return stream ? `${scheme}://${beforeQuery}?${FILTERED}` : url;
}

function streamUrls(text: string): string {
  return text.replace(/[A-Za-z]+:\/\/[^\s"'<>`]*/gu, streamUrl);
}

/** The key that ends text (a closing quote, maybe escaped as in JSON in a string, and spaces may follow it). */
function keyBefore(text: string): string | null {
  let end = text.length;
  while (end > 0 && (text.charAt(end - 1) === " " || text.charAt(end - 1) === "\t")) end--;
  if (end > 0 && (text.charAt(end - 1) === "\"" || text.charAt(end - 1) === "'")) {
    end--;
    if (text.charAt(end - 1) === "\\") end--;
  }
  let start = end;
  while (start > 0 && KEY_CHAR.test(text.charAt(start - 1))) start--;
  return start < end ? text.slice(start, end) : null;
}

function pairs(text: string): string {
  let out = "";
  let copied = 0;
  for (let sep = findFrom(text, 0, /[:=]/u); sep < text.length; sep = findFrom(text, sep + 1, /[:=]/u)) {
    const previous = text.charAt(sep - 1);
    const next = text.charAt(sep + 1);
    if (sep < copied || previous === ":" || previous === "=" || next === ":" || next === "/" || next === "=") continue;
    const key = keyBefore(text.slice(copied, sep));
    const kind = key === null ? null : secretKind(key);
    if (kind === null) continue;
    let start = sep + 1;
    while (text.charAt(start) === " " || text.charAt(start) === "\t") start++;
    const escaped = text.charAt(start) === "\\" && (text.charAt(start + 1) === "\"" || text.charAt(start + 1) === "'");
    if (escaped) start++;
    const quote = text.charAt(start) === "\"" || text.charAt(start) === "'" ? text.charAt(start) : null;
    if (quote !== null) start++;
    let end: number;
    if (quote !== null) {
      end = text.indexOf(escaped ? `\\${quote}` : quote, start);
      if (end < 0) end = text.length;
    } else if (kind === "header") {
      end = findFrom(text, start, /[\r\n]/u);
    } else {
      end = findFrom(text, start, TOKEN_END);
    }
    if (end === start || text.slice(start, end) === FILTERED) continue;
    out += text.slice(copied, start) + FILTERED;
    copied = end;
    sep = end - 1;
  }
  return out + text.slice(copied);
}

function schemes(text: string): string {
  let out = text;
  for (const scheme of SCHEMES) {
    out = out.replace(new RegExp(`(^|[^A-Za-z0-9])${scheme} ([^\\s&;,"'}\\])<>]+)`, "gu"),
      (whole: string, lead: string, token: string) => (token === FILTERED ? whole : `${lead}${scheme} ${FILTERED}`));
  }
  return out;
}

function cookieFile(text: string): string {
  if (!text.includes("\t")) return text;
  return text.split("\n").map((line) => {
    const fields = line.split("\t");
    return fields.length === 7 ? `${fields.slice(0, 6).join("\t")}\t${FILTERED}` : line;
  }).join("\n");
}

function emails(text: string): string {
  let out = "";
  let copied = 0;
  for (let at = text.indexOf("@"); at >= 0; at = text.indexOf("@", at + 1)) {
    if (at < copied) continue;
    let local = at;
    while (local > copied && EMAIL_LOCAL.test(text.charAt(local - 1))) local--;
    const domainEnd = findFrom(text, at + 1, /[^A-Za-z0-9.-]/u);
    const domain = text.slice(at + 1, domainEnd).replace(/[.-]+$/u, "");
    const tld = domain.split(".").pop() ?? "";
    if (local === at || !domain.includes(".") || !/^[A-Za-z]{2,}$/u.test(tld)) continue;
    out += `${text.slice(copied, local)}[email]`;
    copied = at + 1 + domain.length;
  }
  return out + text.slice(copied);
}

function handles(text: string): string {
  let out = "";
  let copied = 0;
  for (let at = text.indexOf("@"); at >= 0; at = text.indexOf("@", at + 1)) {
    const boundary = at === 0 || HANDLE_BOUNDARY.test(text.charAt(at - 1));
    let end = at + 1;
    while (end < text.length && HANDLE.test(text.charAt(end))) end++;
    const name = text.slice(at + 1, end).replace(/\.+$/u, "");
    if (!boundary || [...name].length < 3) continue;
    out += `${text.slice(copied, at + 1)}[handle]`;
    copied = at + 1 + name.length;
  }
  return out + text.slice(copied);
}

/** Only ASCII letters fold, so every index still lines up with the original and with the app's rules. */
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/gu, (c) => c.toLowerCase());
}

function replacePath(text: string, path: string, ignoreCase: boolean): string {
  const haystack = ignoreCase ? asciiLower(text) : text;
  const needle = ignoreCase ? asciiLower(path) : path;
  let out = "";
  let copied = 0;
  for (let at = haystack.indexOf(needle); at >= 0; at = haystack.indexOf(needle, at + needle.length)) {
    const next = text.charAt(at + needle.length);
    out += text.slice(copied, at) + (next === "" || next === "/" || next === "\\" || URL_END.test(next) ? "~" : text.slice(at, at + needle.length));
    copied = at + needle.length;
  }
  return out + text.slice(copied);
}

/**
 * `C:\Users\<name>` and the like, in any case, with either slash, doubled or not (JSON in a
 * message). The name runs to a character Windows forbids in a file name, so one with spaces goes
 * whole, even if that takes some of the words after it.
 */
const WINDOWS_PROFILE = /(^|[^A-Za-z0-9])[A-Za-z]:[\\/]+[Uu][Ss][Ee][Rr][Ss][\\/]+[^\\/:*?"<>|\p{Cc}]+/gu;

function home(text: string, folder: string | undefined): string {
  const own = folder?.replace(/[\\/]+$/u, "");
  let out = text;
  if (own !== undefined && /^(?:[A-Za-z]:|\\\\)/u.test(own)) {
    // Windows paths aren't case-sensitive, and come with either slash.
    if (own.length > 3) {
      const back = own.replaceAll("/", "\\");
      for (const path of [back.replaceAll("\\", "\\\\"), back, back.replaceAll("\\", "/")]) out = replacePath(out, path, true);
    }
  } else if (own !== undefined && own.length > 1) {
    out = replacePath(out, own, false);
  }
  out = out.replace(WINDOWS_PROFILE, "$1~");
  return out.replace(/(^|[^A-Za-z0-9])\/(?:home|Users)\/[^/\s"'<>`]+/gu, "$1~");
}

function names(text: string, accounts: readonly string[]): string {
  let out = text;
  for (const name of accounts.map((n) => n.trim()).filter((n) => [...n].length >= 3)) {
    out = out.split(name).join("[account]");
  }
  return out;
}

export const SentryScrub = {
  /** One string, every rule applied. */
  text(text: string, context: ScrubContext): string {
    const scrubbed = handles(emails(cookieFile(schemes(pairs(streamUrls(edl(text)))))));
    return home(names(scrubbed, context.accounts), context.home);
  },

  /** A report (event, breadcrumb, log), scrubbed as JSON; null when it can't be. */
  report<T>(report: T, context: ScrubContext): T | null {
    try {
      return JSON.parse(JSON.stringify(report), (key, value) => {
        if (DROP.has(key)) return undefined;
        if (KEEP.has(key) || value === null) return value;
        if (secretKind(key) !== null) return FILTERED;
        return Predicate.isString(value) ? SentryScrub.text(value, context) : value;
      });
    } catch {
      return null;
    }
  },
} as const;
