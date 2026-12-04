import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Match from "effect/Match";
import * as Result from "effect/Result";
import type { CookieDatabaseDenied } from "./browser-cookies.js";
import { BrowserSessions, type CookiesUndecryptable, cookieKeyProblem, importFailureMessage } from "./browser-session.js";
import { BrowserUnreadable, ProviderUnavailable, type WorkerFailure } from "./worker-errors.js";
import type { CookieKey, InterimResult, WorkerRequest, WorkerResponse } from "./worker-protocol.js";
import { CatalogReply, YouTubeCatalog } from "./youtube-catalog.js";

/** The requests answered with a reply of their own: everything but a cancel (`WorkerLoop` stops those). */
export type DispatchedRequest = Exclude<WorkerRequest, { method: "cancel" }>;

/** Answers validated requests: browser profiles locally, everything else through the catalog. */
export class WorkerRequests extends Context.Service<WorkerRequests, {
  /**
   * The reply for `request`, with its transport ID; never SDK objects or authentication details.
   * `interim` says something before it (a browser import waiting on the keyring's prompt).
   */
  readonly handle: (request: DispatchedRequest, interim: (result: InterimResult) => Effect.Effect<void>) => Effect.Effect<WorkerResponse>;
}>()("ghost-tv/worker/WorkerRequests") {
  static readonly layer = Layer.effect(WorkerRequests, Effect.gen(function* () {
    const catalog = yield* YouTubeCatalog;
    const browsers = yield* BrowserSessions;

    const handle = Effect.fnUntraced(function* (request: DispatchedRequest, interim: (result: InterimResult) => Effect.Effect<void>) {
      if (request.method === "browser_session") {
        if (signInKeyMissing(process.platform, request.cookie_key)) {
          return reply(request.id, Result.fail(new ProviderUnavailable({ message: SIGN_IN_NO_COOKIE_KEY })));
        }
        const cookie = yield* browsers.signInSession(request.profile_dir, request.site, request.cookie_key).pipe(
          Effect.catchTags({
            AppBoundEncryption: () => Effect.fail(new ProviderUnavailable({ message: SIGN_IN_APP_BOUND })),
            CookieKeyUnavailable: ({ reason }) => Effect.fail(new ProviderUnavailable({
              message: reason === "unprotect_failed"
                ? SIGN_IN_KEY_REFUSED
                : `The sign-in browser's cookie key couldn't be read (${cookieKeyProblem(reason)}). Close the sign-in window and try again.`,
            })),
            CookiesUndecryptable: (failure) => Effect.fail(new ProviderUnavailable({ message: signInFailureMessage(failure) })),
            CookieDatabaseUnreadable: () => Effect.fail(signInUnreadable()),
            CookieDatabaseLocked: () => Effect.fail(signInUnreadable()),
            // Windows wording only where the app read the key (Windows); Linux keeps the general one.
            CookieDatabaseDenied: (failure) => Effect.fail(request.cookie_key === undefined
              ? signInUnreadable()
              : new ProviderUnavailable({ message: signInFailureMessage(failure) })),
          }),
          Effect.catchDefect(() => Effect.fail(signInUnreadable())),
          Effect.result,
        );
        return reply(request.id, cookie);
      }
      if (request.method === "browser_import") {
        const cookie = yield* browsers.importSession({ engine: request.engine, profileDir: request.profile_dir,
          keyring: request.keyring, site: request.site, cookieKey: request.cookie_key }, interim({ kind: "keyring_prompt" })).pipe(
          Effect.catchTags({
            NoCookieDatabase: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            KeyringUnavailable: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            KeyringTimedOut: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            NoSecretTool: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            UnsupportedEncryption: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            AppBoundEncryption: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            CookieKeyUnavailable: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            CookiesUndecryptable: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            CookieDatabaseLocked: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            CookieDatabaseDenied: (failure) => Effect.fail(new BrowserUnreadable({ message: importFailureMessage(failure) })),
            // SQLite and file errors can name paths and rows: only a fixed message leaves.
            CookieDatabaseUnreadable: () => Effect.fail(databaseUnreadable()),
          }),
          Effect.catchDefect(() => Effect.fail(databaseUnreadable())),
          Effect.result,
        );
        return reply(request.id, cookie);
      }
      return CatalogReply.toResponse(request.id, yield* catalog.execute(request));
    });

    return WorkerRequests.of({ handle });
  }));
}

function reply(id: string, cookie: Result.Result<string | null, WorkerFailure>): WorkerResponse {
  return CatalogReply.toResponse(id, { outcome: Result.map(cookie, (session) => ({ kind: "browser_session", cookie: session })) });
}

/** The sign-in window's browser uses app-bound encryption, so its sign-in can't be seen. */
export const SIGN_IN_APP_BOUND = "The sign-in browser protects its cookies from other apps (app-bound encryption), so ghost-tv can't see that you signed in. "
  + "Close the sign-in window, set GHOST_TV_BROWSER to another Chromium-based browser (Edge, Brave, Vivaldi or Chromium) and sign in again.";

/**
 * The sign-in window's own failures on Windows, in the words the import dialog uses for the same
 * ones: what failed, that nothing was saved, and the other way in. Never carries a value.
 */
export function signInFailureMessage(failure: CookiesUndecryptable | CookieDatabaseDenied): string {
  return Match.valueTags(failure, {
    CookiesUndecryptable: () =>
      "The sign-in browser's cookies couldn't be decrypted with its own key, so ghost-tv can't see that you signed in and nothing was saved. "
        + "Sign in again in a new window, or import from a browser you're already signed in to instead.",
    CookieDatabaseDenied: ({ file }) =>
      `ghost-tv isn't allowed to read the sign-in browser's cookie database (${file}), so it can't see that you signed in and nothing was saved. `
        + "Check that security software isn't blocking ghost-tv's folder and sign in again, or import from a browser you're already signed in to instead.",
  });
}

/** Windows refused to unlock the sign-in browser's cookie key: the app has already closed the window. */
export const SIGN_IN_KEY_REFUSED = "Windows wouldn't unlock the sign-in browser's cookie key for this account, so ghost-tv can't see that you signed in and nothing was saved. "
  + "Import from a browser you're already signed in to instead, or set GHOST_TV_BROWSER to another Chromium-based browser (Edge, Brave, Vivaldi or Chromium) and sign in again.";

/** A sign-in window request without the cookie key the app reads on Windows: the app and worker don't match. */
export const SIGN_IN_NO_COOKIE_KEY = "ghost-tv's app didn't send the sign-in browser's cookie key, so the sign-in can't be read and nothing was saved. "
  + "Reinstall ghost-tv so the app and its YouTube worker match, or import from a browser you're already signed in to instead.";

/** On Windows the app reads the sign-in browser's cookie key; without it the database can't be read. */
export function signInKeyMissing(platform: NodeJS.Platform, cookieKey: CookieKey | undefined): boolean {
  return platform === "win32" && cookieKey === undefined;
}

function signInUnreadable(): ProviderUnavailable {
  return new ProviderUnavailable({
    message: "The sign-in browser's cookies could not be read. Close the sign-in window and try again.",
  });
}

function databaseUnreadable(): BrowserUnreadable {
  return new BrowserUnreadable({
    message: "The browser's cookie database couldn't be read. Try again, or sign in in a new window instead.",
  });
}
