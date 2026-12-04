import * as Predicate from "effect/Predicate";

/**
 * What a crash or error report must never carry, removed before it leaves (the worker's Sentry
 * beforeSend, beforeBreadcrumb, beforeSendLog and beforeSendTransaction). The same rules as the
 * app's (apps/desktop/src/telemetry/scrub.rs), in the same order. Reports are scrubbed as JSON,
 * every string value and every key; a report that can't be is dropped.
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
/** Whitespace as the app's Rust (`char::is_whitespace`) has it; JavaScript's `\s` differs on U+0085 and U+FEFF. */
const SPACE = "\\t-\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
const TOKEN_END = new RegExp(`[${SPACE}&;,"'}\\])<>]`, "u");
const URL_END = new RegExp(`[${SPACE}"'<>\`]`, "u");
const WHITESPACE = new RegExp(`[${SPACE}]`, "u");
const EMAIL_LOCAL = /[A-Za-z0-9._%+-]/u;
const HANDLE = /[\p{L}\p{N}._-]/u;
const HANDLE_BOUNDARY = new RegExp(`[${SPACE}(["',:/]`, "u");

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
  return text.replace(new RegExp(`[A-Za-z]+://[^${SPACE}"'<>\`]*`, "gu"), streamUrl);
}

/** The key that ends text[from, to) (a closing quote, escaped as in JSON in a string or not, and spaces may follow it). */
function keyBefore(text: string, from: number, to: number): string | null {
  let end = to;
  while (end > from && (text.charAt(end - 1) === " " || text.charAt(end - 1) === "\t")) end--;
  if (end > from && (text.charAt(end - 1) === "\"" || text.charAt(end - 1) === "'")) {
    end--;
    while (end > from && text.charAt(end - 1) === "\\") end--;
  }
  let start = end;
  while (start > from && KEY_CHAR.test(text.charAt(start - 1))) start--;
  return start < end ? text.slice(start, end) : null;
}

/**
 * Where a value quoted at `depth` (the backslashes before its opening quote) ends: the first
 * `quote` after exactly `depth` backslashes (more escape a quote inside it).
 */
function closingQuote(text: string, from: number, quote: string, depth: number): number {
  for (let at = text.indexOf(quote, from); at >= 0; at = text.indexOf(quote, at + 1)) {
    let run = 0;
    while (at - run > from && text.charAt(at - run - 1) === "\\") run++;
    if (run % (2 * (depth + 1)) === depth) return at - depth;
  }
  return text.length;
}

function pairs(text: string): string {
  let out = "";
  let copied = 0;
  for (let sep = findFrom(text, 0, /[:=]/u); sep < text.length; sep = findFrom(text, sep + 1, /[:=]/u)) {
    const previous = text.charAt(sep - 1);
    const next = text.charAt(sep + 1);
    if (sep < copied || previous === ":" || previous === "=" || next === ":" || next === "/" || next === "=") continue;
    const key = keyBefore(text, copied, sep);
    const kind = key === null ? null : secretKind(key);
    if (kind === null) continue;
    let start = sep + 1;
    while (text.charAt(start) === " " || text.charAt(start) === "\t") start++;
    // JSON inside a string quotes with `\"`, inside that with `\\\"`, and so on.
    let depth = 0;
    while (text.charAt(start + depth) === "\\") depth++;
    const opening = text.charAt(start + depth);
    if (depth > 0 && (opening === "\"" || opening === "'")) start += depth;
    else depth = 0;
    const quote = text.charAt(start) === "\"" || text.charAt(start) === "'" ? text.charAt(start) : null;
    if (quote !== null) start++;
    let end: number;
    if (quote !== null) {
      end = closingQuote(text, start, quote, depth);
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
    out = out.replace(new RegExp(`(^|[^A-Za-z0-9])${scheme} ([^${SPACE}&;,"'}\\])<>]+)`, "gu"),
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

/**
 * `path` as `~` where a path starts with it. `windows` folds ASCII letters only, and also takes
 * `path` followed by punctuation that ends a phrase, unless that turns out to be the start of a
 * longer folder name (another profile's).
 */
function replacePath(text: string, path: string, windows: boolean): string {
  const haystack = windows ? asciiLower(text) : text;
  const needle = windows ? asciiLower(path) : path;
  let out = "";
  let copied = 0;
  for (let at = haystack.indexOf(needle); at >= 0; at = haystack.indexOf(needle, at + needle.length)) {
    const end = at + needle.length;
    const next = text.charAt(end);
    const ends = windows ? endsWindowsHome(text, end) : next === "" || next === "/" || next === "\\" || URL_END.test(next);
    out += text.slice(copied, at) + (ends ? "~" : text.slice(at, end));
    copied = end;
  }
  return out + text.slice(copied);
}

/**
 * Where a Windows profile's name ends: a character Windows forbids in a file name. Spaces don't
 * end it, so `C:\Users\Sample Viewer` goes whole, even if that takes some words after it.
 */
const ENDS_PROFILE_NAME = /[\\/:*?"<>|\p{Cc}]/u;

/**
 * Whether a Windows home folder ends at text[at]: at a separator or the end, or at a space, quote
 * or punctuation (`.` only before a space or the end) when what follows, up to the next character
 * a name can't have, isn't a longer folder's name (`Sample Viewer\` after `C:\Users\Sample`).
 */
function endsWindowsHome(text: string, at: number): boolean {
  const next = text.charAt(at);
  if (next === "" || next === "/" || next === "\\") return true;
  const phrase = next === "."
    ? at + 1 >= text.length || WHITESPACE.test(text.charAt(at + 1))
    : URL_END.test(next) || ",;)]}:".includes(next);
  const terminator = text.charAt(findFrom(text, at, ENDS_PROFILE_NAME));
  return phrase && terminator !== "/" && terminator !== "\\";
}

/**
 * Where the name in a Windows profile path starting at text[i] starts: `C:\Users\` in any case
 * with either slash, doubled or not (JSON in a message), or `/c/Users/`, `/mnt/c/Users/` and
 * `/cygdrive/c/Users/` (Git Bash, WSL, Cygwin).
 */
function profileNameStart(text: string, i: number): number | null {
  if (i > 0 && /[A-Za-z0-9]/u.test(text.charAt(i - 1))) return null;
  const seps = (from: number, sep: RegExp): number => {
    let n = 0;
    while (from + n < text.length && sep.test(text.charAt(from + n))) n++;
    return n;
  };
  const letter = (at: number): boolean => /[A-Za-z]/u.test(text.charAt(at));
  let users: number;
  let sep: RegExp;
  if (letter(i) && text.charAt(i + 1) === ":") {
    // After a `/` only in a `file:` URL: elsewhere that's a URL's path (`https://x.test/a:/users/b`).
    const before = asciiLower(text.slice(Math.max(0, i - 8), i));
    if (text.charAt(i - 1) === "/" && !before.endsWith("file://") && !before.endsWith("file:///")) return null;
    sep = /[\\/]/u;
    const n = seps(i + 2, sep);
    if (n === 0) return null;
    users = i + 2 + n;
  } else if (text.charAt(i) === "/") {
    const mount = text.startsWith("mnt/", i + 1) ? 4 : text.startsWith("cygdrive/", i + 1) ? 9 : 0;
    const drive = i + 1 + mount;
    if (!letter(drive) || text.charAt(drive + 1) !== "/") return null;
    sep = /\//u;
    users = drive + 2;
  } else {
    return null;
  }
  if (asciiLower(text.slice(users, users + 5)) !== "users") return null;
  const n = seps(users + 5, sep);
  return n > 0 ? users + 5 + n : null;
}

/**
 * How long the profile name at text[from] is. Opened by a quote (`'`, `` ` ``), it ends at that
 * quote's first match followed by a space, punctuation or the end, unless a separator ends what
 * follows (then the quote is part of a folder's name).
 */
function profileNameLength(text: string, from: number, quote: string | null): number {
  const run = findFrom(text, from, ENDS_PROFILE_NAME);
  const terminator = text.charAt(run);
  if (quote === null || terminator === "/" || terminator === "\\") return run - from;
  for (let k = from; k < run; k++) {
    if (text.charAt(k) === quote && (k + 1 === run || " ,;.)]}!".includes(text.charAt(k + 1)))) return k - from;
  }
  return run - from;
}

/** Windows profile paths (see profileNameStart) as `~`. */
function windowsProfiles(text: string): string {
  let out = "";
  let copied = 0;
  let i = 0;
  while (i < text.length) {
    const name = profileNameStart(text, i);
    const before = text.charAt(i - 1);
    const len = name === null ? 0 : profileNameLength(text, name, before === "'" || before === "`" ? before : null);
    if (name === null || len === 0) {
      i++;
      continue;
    }
    out += `${text.slice(copied, i)}~`;
    copied = name + len;
    i = copied;
  }
  return out + text.slice(copied);
}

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
  out = windowsProfiles(out);
  return posixHomes(out);
}

const POSIX_NAME_END = new RegExp(`[/${SPACE}"'<>\`]`, "u");

/** `/home/<name>` and `/Users/<name>` as `~`, where no letter or digit comes before them. */
function posixHomes(text: string): string {
  let out = "";
  let copied = 0;
  let i = 0;
  while (i < text.length) {
    const base = text.startsWith("/home/", i) ? "/home/" : text.startsWith("/Users/", i) ? "/Users/" : null;
    // Right after a replaced name counts too: `/home/a/home/b` is two home folders.
    const boundary = i === copied || !/[A-Za-z0-9]/u.test(text.charAt(i - 1));
    const name = base === null ? i : i + base.length;
    const len = base !== null && boundary ? findFrom(text, name, POSIX_NAME_END) - name : 0;
    if (len === 0) {
      i++;
      continue;
    }
    out += `${text.slice(copied, i)}~`;
    copied = name + len;
    i = copied;
  }
  return out + text.slice(copied);
}

function names(text: string, accounts: readonly string[]): string {
  let out = text;
  for (const name of accounts.map((n) => n.trim()).filter((n) => [...n].length >= 3)) {
    out = out.split(name).join("[account]");
  }
  return out;
}

/** a before b, by code point (the app's key order), not by UTF-16 unit. */
function codePointsBefore(a: string, b: string): boolean {
  const x = [...a];
  const y = [...b];
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const d = (x[i]?.codePointAt(0) ?? 0) - (y[i]?.codePointAt(0) ?? 0);
    if (d !== 0) return d < 0;
  }
  return x.length < y.length;
}

/**
 * An object's entries with their keys scrubbed (their values already are). Keys that scrub to the same key keep
 * only the value of the last in code point order, as the app does; the others are dropped.
 */
function scrubKeys(entries: ReadonlyArray<readonly [string, unknown]>, context: ScrubContext): Array<[string, unknown]> {
  const kept = new Map<string, { readonly from: string; readonly value: unknown }>();
  for (const [from, value] of entries) {
    const key = SentryScrub.text(from, context);
    const other = kept.get(key);
    if (other === undefined || codePointsBefore(other.from, from)) kept.set(key, { from, value });
  }
  return [...kept].map(([key, { value }]) => [key, value]);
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
        if (Predicate.isString(value)) return SentryScrub.text(value, context);
        return Predicate.isObject(value) && !Array.isArray(value) ? Object.fromEntries(scrubKeys(Object.entries(value), context)) : value;
      });
    } catch {
      return null;
    }
  },
} as const;
