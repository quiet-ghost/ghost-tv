import { tmpdir } from "node:os";
import { join } from "node:path";
import * as Config from "effect/Config";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Match from "effect/Match";
import * as Schema from "effect/Schema";
import {
  type ChromiumRows, type CookieDatabaseDenied, type CookieDatabaseLocked, type CookieDatabaseUnreadable, type CookieSite, type CookieValues, type StoredCookie,
  V10_KEY, chromiumKey, chromiumScheme, decryptChromium, keep, openGcm, plainValue, readChromiumRows, readFirefoxRows, sessionFrom,
} from "./browser-cookies.js";
import { Keyring, safeStorageLabel } from "./chromium-keyring.js";
import { type CookieKey, CookieKeyReason } from "./worker-protocol.js";

/** A profile of a browser the person uses, picked to import a session from. */
export type ImportSource = {
  engine: "chromium" | "firefox";
  /** The profile's folder (the one holding the cookie database). */
  profileDir: string;
  /** Keyring `application` names to try for a Chromium profile's key, in order. */
  keyring: readonly string[];
  site: CookieSite;
  /** Chromium's cookie key as the app read it (Windows); absent where the keyring holds it (Linux). */
  cookieKey?: CookieKey | undefined;
};

/** The profile has no cookie database yet. */
export class NoCookieDatabase extends Schema.TaggedError<NoCookieDatabase>()("NoCookieDatabase", {}) {}

/** v11 values, and no keyring entry tried decrypts them (absent, locked, or the wrong one). */
export class KeyringUnavailable extends Schema.TaggedError<KeyringUnavailable>()("KeyringUnavailable", {
  labels: Schema.Array(Schema.String),
}) {}

/** v11 values, and `secret-tool` isn't installed to ask the keyring. */
export class NoSecretTool extends Schema.TaggedError<NoSecretTool>()("NoSecretTool", {}) {}

/** v11 values, and the keyring stayed locked (its unlock prompt unanswered) for `KEYRING_UNLOCK_TIMEOUT`. */
export class KeyringTimedOut extends Schema.TaggedError<KeyringTimedOut>()("KeyringTimedOut", {}) {}

/** Values encrypted some other way (a newer scheme than v11). */
export class UnsupportedEncryption extends Schema.TaggedError<UnsupportedEncryption>()("UnsupportedEncryption", {}) {}

/**
 * The site's cookies use app-bound encryption ("v20", Chrome on Windows): only the browser's own
 * service can unwrap their key, so nothing is read.
 */
export class AppBoundEncryption extends Schema.TaggedError<AppBoundEncryption>()("AppBoundEncryption", {}) {}

/** Windows: the values need the key in `Local State`, and the app couldn't read it (`reason`). */
export class CookieKeyUnavailable extends Schema.TaggedError<CookieKeyUnavailable>()("CookieKeyUnavailable", {
  reason: CookieKeyReason,
}) {}

/**
 * Windows: a "v10" value failed its GCM check with the key from `Local State`, so the key or the
 * database is wrong. Nothing is imported rather than reading it as signed out.
 */
export class CookiesUndecryptable extends Schema.TaggedError<CookiesUndecryptable>()("CookiesUndecryptable", {}) {}

/** Why an import couldn't read the profile. Never carries a value. */
export type ImportFailure = NoCookieDatabase | KeyringUnavailable | KeyringTimedOut | NoSecretTool | UnsupportedEncryption
  | AppBoundEncryption | CookieKeyUnavailable | CookiesUndecryptable | CookieDatabaseLocked | CookieDatabaseDenied;

/** A Windows profile's values; `unsupported`: values in another scheme were skipped. */
type WindowsCookies = { cookies: CookieValues; unsupported: boolean };

/**
 * The site's values from a Windows Chromium profile's rows: "v10" decrypted with the key the app
 * read from `Local State`. Any "v20" (app-bound) value, or a "v10" one that doesn't authenticate,
 * fails the whole read, so a partial session is never taken for the real one. A value that
 * decrypts but isn't cookie-safe text (or carries another host's hash) is skipped.
 */
type WindowsFailure = AppBoundEncryption | CookieKeyUnavailable | CookiesUndecryptable;

function windowsCookies(read: ChromiumRows, cookieKey: CookieKey): Effect.Effect<WindowsCookies, WindowsFailure> {
  return Effect.suspend((): Effect.Effect<WindowsCookies, WindowsFailure> => {
    const schemes = read.rows.map(chromiumScheme);
    if (schemes.includes("v20")) return Effect.fail(new AppBoundEncryption());
    if (cookieKey.kind === "unavailable" && schemes.includes("v10")) return Effect.fail(new CookieKeyUnavailable({ reason: cookieKey.reason }));
    const key = cookieKey.kind === "aes256_gcm" ? Buffer.from(cookieKey.key, "hex") : null;
    const cookies: CookieValues = new Map();
    let unsupported = false;
    for (const row of read.rows) {
      const scheme = chromiumScheme(row);
      let value: string | null = null;
      if (scheme === "plain") value = row.value;
      else if (scheme === "v10" && key !== null) {
        const plain = openGcm(row.encrypted, key);
        if (plain === null) return Effect.fail(new CookiesUndecryptable());
        value = plainValue(row.host, plain, read.hashed);
      } else unsupported = true;
      if (value !== null) keep(cookies, row.name, value);
    }
    return Effect.succeed({ cookies, unsupported });
  });
}

/** How long an import waits for the keyring (its unlock prompt) before giving up, importing nothing. */
export const KEYRING_UNLOCK_TIMEOUT = Duration.seconds(60);
/** A keyring lookup still unanswered this long is waiting on its unlock prompt: the person is told. */
export const KEYRING_PROMPT_NOTICE = Duration.seconds(1);

/** Sessions held by browser profiles' cookie databases. Every result is secret. */
export class BrowserSessions extends Context.Service<BrowserSessions, {
  /**
   * The session a throwaway sign-in profile holds, or null while it isn't signed in (or hasn't
   * flushed its cookies to disk yet): YouTube's cookie header, or Twitch's `auth-token`. The native
   * app launches that browser with `--password-store=basic`, so on Linux its values are "v10" with
   * the fixed key and no keyring is involved; on Windows the app passes the profile's `cookieKey`.
   * `userDataDir` is the browser's `--user-data-dir`.
   */
  readonly signInSession: (
    userDataDir: string, site: CookieSite, cookieKey?: CookieKey,
  ) => Effect.Effect<string | null, CookieDatabaseUnreadable | CookieDatabaseLocked | CookieDatabaseDenied | WindowsFailure>;
  /**
   * Reads the site's session from a browser profile once: only the site's cookies (see
   * `CookieSite`), from a private copy of the database deleted right after. Chromium's v11 values
   * need the key in the keyring, asked for only when such a value is there; `onKeyringPrompt`
   * runs once the keyring is slow to answer (`KEYRING_PROMPT_NOTICE`: its unlock prompt is up),
   * and it's given up on after `KEYRING_UNLOCK_TIMEOUT`.
   */
  readonly importSession: (
    source: ImportSource, onKeyringPrompt: Effect.Effect<void>,
  ) => Effect.Effect<string | null, ImportFailure | CookieDatabaseUnreadable>;
}>()("ghost-tv/worker/BrowserSessions") {
  static readonly layer = Layer.effect(BrowserSessions, Effect.gen(function* () {
    const keyring = yield* Keyring;
    /** Private database copies go to the session's runtime folder, owner-only. */
    const runtimeDir = yield* Config.String("XDG_RUNTIME_DIR").pipe(Config.withDefault(tmpdir()));

    const signInSession = Effect.fn("BrowserSessions.signInSession")(function* (userDataDir: string, site: CookieSite, cookieKey?: CookieKey) {
      if (cookieKey !== undefined) {
        // The running browser holds its database locked on Windows: not signed in as far as this
        // read can tell. The read after the window closes decides.
        const read = yield* readChromiumRows(runtimeDir, join(userDataDir, "Default"), site).pipe(
          Effect.catchTag("CookieDatabaseLocked", () => Effect.succeed(null)));
        if (read === null) return null;
        return sessionFrom(site, (yield* windowsCookies(read, cookieKey)).cookies);
      }
      const read = yield* readChromiumRows(runtimeDir, join(userDataDir, "Default"), site);
      if (read === null) return null;
      const cookies: CookieValues = new Map();
      for (const row of read.rows) {
        const scheme = chromiumScheme(row);
        const value = scheme === "plain" ? row.value : scheme === "v10" ? decryptChromium(row, V10_KEY, read.hashed) : null;
        if (value !== null) keep(cookies, row.name, value);
      }
      return sessionFrom(site, cookies);
    });

    /** The key that decrypts the profile's v11 values: each keyring entry in turn, then the empty
     * password (Chromium's choice when the keyring gave it none). */
    const findV11Key = Effect.fnUntraced(function* (rows: StoredCookie[], hashed: boolean, applications: readonly string[]) {
      const [probe] = rows;
      if (probe === undefined) return yield* new KeyringUnavailable({ labels: [] });
      let anyTool = applications.length === 0;
      for (const application of applications) {
        const answer = yield* keyring.lookup(application);
        if (answer.kind === "no_tool") continue;
        anyTool = true;
        if (answer.kind !== "found") continue;
        const key = chromiumKey(answer.password);
        if (decryptChromium(probe, key, hashed) !== null) return key;
      }
      const empty = chromiumKey("");
      if (decryptChromium(probe, empty, hashed) !== null) return empty;
      return yield* (anyTool ? new KeyringUnavailable({ labels: applications.map(safeStorageLabel) }) : new NoSecretTool());
    });

    /** The v11 key, telling `onKeyringPrompt` while the keyring is slow, within the unlock timeout. */
    const awaitV11Key = Effect.fnUntraced(function* (
      rows: StoredCookie[], hashed: boolean, applications: readonly string[], onKeyringPrompt: Effect.Effect<void>,
    ) {
      const notice = yield* Effect.forkChild(Effect.delay(onKeyringPrompt, KEYRING_PROMPT_NOTICE));
      return yield* findV11Key(rows, hashed, applications).pipe(
        // Interrupting the lookup stops its secret-tool process.
        Effect.timeoutOrElse({ duration: KEYRING_UNLOCK_TIMEOUT, orElse: () => Effect.fail(new KeyringTimedOut()) }),
        Effect.ensuring(Fiber.interrupt(notice)),
      );
    });

    const importSession = Effect.fn("BrowserSessions.importSession")(function* (source: ImportSource, onKeyringPrompt: Effect.Effect<void>) {
      if (source.engine === "firefox") {
        const rows = yield* readFirefoxRows(runtimeDir, source.profileDir, source.site);
        if (rows === null) return yield* new NoCookieDatabase();
        const cookies: CookieValues = new Map();
        for (const row of rows) keep(cookies, row.name, row.value);
        return sessionFrom(source.site, cookies);
      }
      const read = yield* readChromiumRows(runtimeDir, source.profileDir, source.site);
      if (read === null) return yield* new NoCookieDatabase();
      if (source.cookieKey !== undefined) {
        const { cookies, unsupported } = yield* windowsCookies(read, source.cookieKey);
        const session = sessionFrom(source.site, cookies);
        if (session === null && unsupported) return yield* new UnsupportedEncryption();
        return session;
      }
      const v11 = read.rows.filter((r) => chromiumScheme(r) === "v11");
      const v11Key = v11.length === 0 ? null : yield* awaitV11Key(v11, read.hashed, source.keyring, onKeyringPrompt);
      const cookies: CookieValues = new Map();
      let unsupported = false;
      for (const row of read.rows) {
        const scheme = chromiumScheme(row);
        if (scheme === "other" || scheme === "v20") unsupported = true;
        const value = scheme === "plain" ? row.value
          : scheme === "v10" ? decryptChromium(row, V10_KEY, read.hashed)
          : scheme === "v11" && v11Key !== null ? decryptChromium(row, v11Key, read.hashed)
          : null;
        if (value !== null) keep(cookies, row.name, value);
      }
      const session = sessionFrom(source.site, cookies);
      if (session === null && unsupported) return yield* new UnsupportedEncryption();
      return session;
    });

    return BrowserSessions.of({ signInSession, importSession });
  }));
}

/** What the person reads when an import fails: what happened and what to do. No values. */
export function importFailureMessage(failure: ImportFailure): string {
  return Match.valueTags(failure, {
    NoCookieDatabase: () =>
      "That browser profile has no cookie database yet. Open the browser once and sign in there, or sign in in a new window instead.",
    KeyringUnavailable: ({ labels }) => `The browser's cookies are encrypted with a key kept in the system keyring ${labels.length === 0 ? "" : ` (${labels.join(" or ")})`}, and it couldn't be read: the entry is missing or the keyring stayed locked. Unlock the keyring and try again, or sign in in a new window instead.`,
    KeyringTimedOut: () => `The system keyring didn't unlock within ${Duration.toSeconds(KEYRING_UNLOCK_TIMEOUT)} seconds, so nothing was imported. Unlock the keyring (answer its password prompt) and import again, or sign in in a new window instead.`,
    NoSecretTool: () =>
      "The browser's cookies are encrypted with a key kept in the system keyring, and reading it needs secret-tool (from libsecret), which isn't installed. Install it, or sign in in a new window instead.",
    UnsupportedEncryption: () =>
      "The browser encrypts its cookies in a way ghost-tv can't read yet. Sign in in a new window instead.",
    AppBoundEncryption: () => APP_BOUND_MESSAGE,
    CookieKeyUnavailable: ({ reason }) => reason === "unprotect_failed"
      ? "Windows can only unlock this browser profile's cookie key for the account that created it, so nothing was imported. Sign in in a new window instead."
      : `The browser's cookie key couldn't be read from its Local State file (${cookieKeyProblem(reason)}), so nothing was imported. Open the browser once, close it, and import again, or sign in in a new window instead.`,
    CookiesUndecryptable: () =>
      "The browser's cookies couldn't be decrypted with this profile's key, so nothing was imported. Sign in in a new window instead.",
    CookieDatabaseDenied: ({ file }) =>
      `ghost-tv isn't allowed to read the browser's cookie database (${file}), so nothing was imported. Check that the profile belongs to your account, or sign in in a new window instead.`,
    CookieDatabaseLocked: () =>
      "The browser is open and keeps its cookie database locked, so nothing was imported. Close the browser completely (check the system tray too) and import again, or sign in in a new window instead.",
  });
}

/** What the person reads when a profile's cookies use app-bound encryption. */
export const APP_BOUND_MESSAGE = "This browser protects its cookies from other apps (app-bound encryption), so ghost-tv can't read them and nothing was imported. Sign in in a new window instead.";

/** Why the app couldn't read a profile's cookie key, in the person's words. */
export function cookieKeyProblem(reason: CookieKeyUnavailable["reason"]): string {
  switch (reason) {
    case "no_local_state": return "the file is missing";
    case "bad_local_state": return "the file isn't valid";
    case "no_key": return "it holds no key";
    case "unprotect_failed": return "Windows wouldn't unlock it for this user";
  }
}
