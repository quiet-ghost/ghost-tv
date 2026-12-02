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
  type CookieDatabaseUnreadable, type CookieSite, type CookieValues, type StoredCookie, V10_KEY, chromiumKey, chromiumScheme,
  decryptChromium, keep, readChromiumRows, readFirefoxRows, sessionFrom,
} from "./browser-cookies.js";
import { Keyring, safeStorageLabel } from "./chromium-keyring.js";

/** A profile of a browser the person uses, picked to import a session from. */
export type ImportSource = {
  engine: "chromium" | "firefox";
  /** The profile's folder (the one holding the cookie database). */
  profileDir: string;
  /** Keyring `application` names to try for a Chromium profile's key, in order. */
  keyring: readonly string[];
  site: CookieSite;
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

/** Why an import couldn't read the profile. Never carries a value. */
export type ImportFailure = NoCookieDatabase | KeyringUnavailable | KeyringTimedOut | NoSecretTool | UnsupportedEncryption;

/** How long an import waits for the keyring (its unlock prompt) before giving up, importing nothing. */
export const KEYRING_UNLOCK_TIMEOUT = Duration.seconds(60);
/** A keyring lookup still unanswered this long is waiting on its unlock prompt: the person is told. */
export const KEYRING_PROMPT_NOTICE = Duration.seconds(1);

/** Sessions held by browser profiles' cookie databases. Every result is secret. */
export class BrowserSessions extends Context.Service<BrowserSessions, {
  /**
   * The session a throwaway sign-in profile holds, or null while it isn't signed in (or hasn't
   * flushed its cookies to disk yet): YouTube's cookie header, or Twitch's `auth-token`. The native
   * app launches that browser with `--password-store=basic`, so its values are "v10" with the fixed
   * key and no keyring is involved. `userDataDir` is the browser's `--user-data-dir`.
   */
  readonly signInSession: (userDataDir: string, site: CookieSite) => Effect.Effect<string | null, CookieDatabaseUnreadable>;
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

    const signInSession = Effect.fn("BrowserSessions.signInSession")(function* (userDataDir: string, site: CookieSite) {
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
      const v11 = read.rows.filter((r) => chromiumScheme(r) === "v11");
      const v11Key = v11.length === 0 ? null : yield* awaitV11Key(v11, read.hashed, source.keyring, onKeyringPrompt);
      const cookies: CookieValues = new Map();
      let unsupported = false;
      for (const row of read.rows) {
        const scheme = chromiumScheme(row);
        if (scheme === "other") unsupported = true;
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
  });
}
