import { createDecipheriv, createHash, pbkdf2Sync } from "node:crypto";
import { copyFileSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { basename, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

/**
 * What a session read is for. Each site names the only cookies read for it: YouTube's session is
 * every youtube.com cookie (the header YouTube.js signs in with), Twitch's is the one
 * `auth-token` cookie on twitch.tv. Rows for any other host or name are never selected.
 */
export type CookieSite = "youtube" | "twitch";

type SiteFilter = { hosts: readonly string[]; names: readonly string[] | null };

function siteFilter(site: CookieSite): SiteFilter {
  switch (site) {
    case "youtube":
      return { hosts: [".youtube.com", "youtube.com", ".www.youtube.com", "www.youtube.com"], names: null };
    case "twitch":
      return { hosts: [".twitch.tv", "twitch.tv", ".www.twitch.tv", "www.twitch.tv"], names: ["auth-token"] };
  }
}

/** A site's WHERE clause over the cookie table, and its parameters. */
type SiteClause = { sql: string; params: string[] };

/** The WHERE clause and its parameters for a site: hosts, and names when the site has them. */
function siteClause(site: CookieSite, hostColumn: string): SiteClause {
  const { hosts, names } = siteFilter(site);
  const hostList = hosts.map(() => "?").join(", ");
  const nameSql = names === null ? "" : ` AND name IN (${names.map(() => "?").join(", ")})`;
  return { sql: `${hostColumn} IN (${hostList})${nameSql}`, params: [...hosts, ...(names ?? [])] };
}

/** A cookie row as the browser stored it. `encrypted` is Chromium's, empty when the value is plain. */
export type StoredCookie = { host: string; name: string; value: string; encrypted: Uint8Array };

/** A Chromium cookie database's rows for a site, and whether values carry the host hash (DB v24+). */
export type ChromiumRows = { rows: StoredCookie[]; hashed: boolean };

/** The cookie database couldn't be copied, opened or read. Its cause can name paths and rows: it
 * never leaves the worker. */
export class CookieDatabaseUnreadable extends Schema.TaggedError<CookieDatabaseUnreadable>()("CookieDatabaseUnreadable", {
  cause: Schema.Defect(),
}) {}

/**
 * The running browser holds the cookie database locked, so it couldn't be copied. Chromium on
 * Windows keeps an exclusive lock on it while it runs; closing the browser releases it.
 */
export class CookieDatabaseLocked extends Schema.TaggedError<CookieDatabaseLocked>()("CookieDatabaseLocked", {}) {}

/** The cookie database (`file`, its name only) couldn't be copied: this account may not read it. */
export class CookieDatabaseDenied extends Schema.TaggedError<CookieDatabaseDenied>()("CookieDatabaseDenied", {
  file: Schema.String,
}) {}

/**
 * Why copying a file failed, from its error code: another process holds it locked (`EBUSY`; libuv
 * maps Windows' sharing and lock violations to it), access is denied, or anything else.
 */
export function copyFailure(cause: unknown): "locked" | "denied" | "other" {
  const code = Option.match(decodeErrnoCode(cause), { onNone: () => null, onSome: (error) => error.code });
  return code === "EBUSY" ? "locked" : code === "EPERM" || code === "EACCES" ? "denied" : "other";
}

const decodeErrnoCode = Schema.decodeUnknownOption(Schema.Struct({ code: Schema.String }));

const MetaVersionRow = Schema.UndefinedOr(Schema.Struct({ value: Schema.Union([Schema.String, Schema.Number, Schema.Null]) }));
const ChromiumRowList = Schema.Array(Schema.Struct({
  host_key: Schema.String, name: Schema.String, value: Schema.String, encrypted_value: Schema.Uint8Array,
}));
const FirefoxRowList = Schema.Array(Schema.Struct({ host: Schema.String, name: Schema.String, value: Schema.String }));
const decodeMeta = Schema.decodeUnknownEffect(MetaVersionRow);
const decodeChromiumRows = Schema.decodeUnknownEffect(ChromiumRowList);
const decodeFirefoxRows = Schema.decodeUnknownEffect(FirefoxRowList);

/** File and SQLite work, its failures as values. */
function unreadable<A>(run: () => A): Effect.Effect<A, CookieDatabaseUnreadable> {
  return Effect.try({ try: run, catch: (cause) => new CookieDatabaseUnreadable({ cause }) });
}

/** A query's rows, decoded. */
function query<I, T>(
  decode: (rows: I) => Effect.Effect<T, Schema.SchemaError>, run: () => I,
): Effect.Effect<T, CookieDatabaseUnreadable> {
  return unreadable(run).pipe(
    Effect.flatMap((rows) => decode(rows)),
    Effect.mapError((cause) => cause instanceof CookieDatabaseUnreadable ? cause : new CookieDatabaseUnreadable({ cause })),
  );
}

/**
 * Runs `read` on a private copy of the SQLite file `source` (with its WAL or journal): browsers
 * lock the live file, and the copy is opened read-write so a WAL or hot journal applies to it,
 * never to the browser's own file. The copy lives in a fresh owner-only (0700) folder in
 * `runtimeDir` and is deleted before this completes, whatever happens.
 */
export function withPrivateCopy<T>(
  runtimeDir: string, source: string, read: (db: DatabaseSync) => Effect.Effect<T, CookieDatabaseUnreadable>,
): Effect.Effect<T, CookieDatabaseUnreadable | CookieDatabaseLocked | CookieDatabaseDenied> {
  return Effect.acquireUseRelease(
    unreadable(() => mkdtempSync(join(runtimeDir, "ghost-tv-cookies-"))),
    (scratch) => Effect.acquireUseRelease(
      Effect.try({
        try: () => {
          const copy = join(scratch, "cookies.db");
          copyFileSync(source, copy);
          for (const suffix of ["-wal", "-journal"]) {
            if (existsSync(source + suffix)) copyFileSync(source + suffix, copy + suffix);
          }
          return copy;
        },
        catch: (cause) => {
          switch (copyFailure(cause)) {
            case "locked": return new CookieDatabaseLocked();
            case "denied": return new CookieDatabaseDenied({ file: basename(source) });
            case "other": return new CookieDatabaseUnreadable({ cause });
          }
        },
      }).pipe(Effect.flatMap((copy) => unreadable(() => new DatabaseSync(copy)))),
      read,
      (db) => Effect.sync(() => db.close()),
    ),
    (scratch) => Effect.sync(() => rmSync(scratch, { recursive: true, force: true })),
  );
}

/** A Chromium profile folder's cookie database: `Network/Cookies` in newer builds, else `Cookies`. */
export function chromiumCookieFile(profileDir: string): string | null {
  return [join(profileDir, "Network", "Cookies"), join(profileDir, "Cookies")].find((p) => existsSync(p)) ?? null;
}

/** The site's rows from a Chromium profile, oldest first; null when it has no cookie database. */
export function readChromiumRows(
  runtimeDir: string, profileDir: string, site: CookieSite,
): Effect.Effect<ChromiumRows | null, CookieDatabaseUnreadable | CookieDatabaseLocked | CookieDatabaseDenied> {
  return Effect.suspend(() => {
    const source = chromiumCookieFile(profileDir);
    if (source === null) return Effect.succeed(null);
    return withPrivateCopy(runtimeDir, source, (db) => Effect.gen(function* () {
      const meta = yield* query(decodeMeta, () => db.prepare("SELECT value FROM meta WHERE key = 'version'").get());
      const where = siteClause(site, "host_key");
      const rows = yield* query(decodeChromiumRows, () => db.prepare(
        `SELECT host_key, name, value, encrypted_value FROM cookies WHERE ${where.sql} ORDER BY creation_utc`,
      ).all(...where.params));
      return {
        // From cookie DB version 24 the plaintext starts with SHA-256 of the host key.
        hashed: Number(meta?.value ?? 0) >= 24,
        rows: rows.map((r) => ({ host: r.host_key, name: r.name, value: r.value, encrypted: r.encrypted_value })),
      };
    }));
  });
}

/**
 * The site's rows from a Firefox profile (`cookies.sqlite`, values in the clear), oldest first; null
 * without a database. Only the default container's cookies: other containers and partitioned
 * third-party cookies carry `originAttributes` and are separate sessions.
 */
export function readFirefoxRows(
  runtimeDir: string, profileDir: string, site: CookieSite,
): Effect.Effect<StoredCookie[] | null, CookieDatabaseUnreadable | CookieDatabaseLocked | CookieDatabaseDenied> {
  return Effect.suspend(() => {
    const source = join(profileDir, "cookies.sqlite");
    if (!existsSync(source)) return Effect.succeed(null);
    return withPrivateCopy(runtimeDir, source, (db) => {
      const where = siteClause(site, "host");
      return query(decodeFirefoxRows, () => db.prepare(
        `SELECT host, name, value FROM moz_cookies WHERE ${where.sql} AND originAttributes = '' ORDER BY creationTime`,
      ).all(...where.params)).pipe(Effect.map((rows) =>
        rows.map((r) => ({ host: r.host, name: r.name, value: r.value, encrypted: new Uint8Array() }))));
    });
  });
}

/** Chromium's AES-128 key from a password (os_crypt on Linux: PBKDF2-SHA1, "saltysalt", 1 round). */
export function chromiumKey(password: string): Buffer {
  return pbkdf2Sync(password, "saltysalt", 1, 16, "sha1");
}

/** The key for "v10" values on Linux: a fixed password, used with `--password-store=basic` or no keyring. */
export const V10_KEY = chromiumKey("peanuts");
const IV = Buffer.alloc(16, 0x20);

/**
 * The encryption a Chromium value uses: its 3-byte prefix, or "plain" for an unencrypted value.
 * "v20" is app-bound encryption (Chrome on Windows): only the browser's own elevated service can
 * unwrap its key, so it is never read.
 */
export function chromiumScheme(cookie: StoredCookie): "plain" | "v10" | "v11" | "v20" | "other" {
  if (cookie.value !== "" || cookie.encrypted.length === 0) return "plain";
  const prefix = Buffer.from(cookie.encrypted.subarray(0, 3)).toString("latin1");
  return prefix === "v10" || prefix === "v11" || prefix === "v20" ? prefix : "other";
}

/** A decrypted value's text: past the host hash (DB v24+) when `hashed`, cookie-safe, else null. */
export function plainValue(host: string, plain: Buffer, hashed: boolean): string | null {
  let rest = plain;
  if (hashed) {
    const digest = createHash("sha256").update(host).digest();
    if (rest.length < 32 || !rest.subarray(0, 32).equals(digest)) return null;
    rest = rest.subarray(32);
  }
  const value = rest.toString("utf8");
  return COOKIE_VALUE.test(value) ? value : null;
}

/**
 * A v10/v11 value decrypted with `key`, or null when the key is wrong (bad padding, or from DB v24
 * a host hash that doesn't match) or the value isn't cookie-safe text. Secret.
 */
export function decryptChromium(cookie: StoredCookie, key: Buffer, hashed: boolean): string | null {
  const bytes = Buffer.from(cookie.encrypted);
  if (bytes.length < 4) return null;
  try {
    const decipher = createDecipheriv("aes-128-cbc", key, IV);
    return plainValue(cookie.host, Buffer.concat([decipher.update(bytes.subarray(3)), decipher.final()]), hashed);
  } catch {
    return null;
  }
}

const GCM_NONCE = 12;
const GCM_TAG = 16;

/**
 * A Windows "v10" value decrypted with Chromium's AES-256 key (from `Local State`): the prefix, a
 * 12-byte nonce, the ciphertext and a 16-byte GCM tag. Null when the key or tag is wrong or the
 * value isn't cookie-safe text. Secret.
 */
export function decryptChromiumGcm(cookie: StoredCookie, key: Buffer, hashed: boolean): string | null {
  const plain = openGcm(cookie.encrypted, key);
  return plain === null ? null : plainValue(cookie.host, plain, hashed);
}

/** The plaintext of a prefixed AES-256-GCM value (`v10`, nonce, ciphertext, tag), or null when it doesn't authenticate. Secret. */
export function openGcm(encrypted: Uint8Array, key: Buffer): Buffer | null {
  const bytes = Buffer.from(encrypted);
  if (key.length !== 32 || bytes.length < 3 + GCM_NONCE + GCM_TAG) return null;
  try {
    const decipher = createDecipheriv("aes-256-gcm", key, bytes.subarray(3, 3 + GCM_NONCE));
    decipher.setAuthTag(bytes.subarray(bytes.length - GCM_TAG));
    return Buffer.concat([decipher.update(bytes.subarray(3 + GCM_NONCE, bytes.length - GCM_TAG)), decipher.final()]);
  } catch {
    return null;
  }
}

const COOKIE_VALUE = /^[\x21-\x7e]*$/;
/** Twitch's web token: letters and digits only (it goes into a Streamlink config line). */
const TWITCH_TOKEN = /^[A-Za-z0-9]{16,128}$/;

/** Plain values by name, the newest per name; names or values that aren't cookie-safe are skipped. */
export type CookieValues = Map<string, string>;

/**
 * The session a site's cookies hold, or null when they don't hold one: YouTube's cookie header
 * once signed in (SAPISID and LOGIN_INFO set), Twitch's `auth-token`. Secret: the owned pipe
 * and the native vault only, never logged.
 */
export function sessionFrom(site: CookieSite, cookies: CookieValues): string | null {
  switch (site) {
    case "youtube": {
      const signedIn = cookies.has("SAPISID") && cookies.has("LOGIN_INFO");
      return signedIn ? [...cookies].map(([name, value]) => `${name}=${value}`).join("; ") : null;
    }
    case "twitch": {
      const token = cookies.get("auth-token");
      return token !== undefined && TWITCH_TOKEN.test(token) ? token : null;
    }
  }
}

/** Adds a plain value, newest last, skipping what isn't cookie-safe. */
export function keep(cookies: CookieValues, name: string, value: string): void {
  if (value === "" || !COOKIE_VALUE.test(value) || !COOKIE_VALUE.test(name)) return;
  cookies.delete(name);
  cookies.set(name, value);
}
