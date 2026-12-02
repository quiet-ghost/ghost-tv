import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { Innertube } from "youtubei.js";
import { AccountRequired, HistoryDisabled, WorkerFailure, type ProviderFailure, type ProviderUnavailable, type SessionExpired } from "./worker-errors.js";
import type { AccountStatus, SessionUpdate, WorkerRequest } from "./worker-protocol.js";
import { NetworkFetch, createYouTubeFetch, fromSdk } from "./youtube-fetch.js";
import { createYouTubeHistory, type HistoryAccepted } from "./youtube-history.js";
import { YouTubeSessionCookies } from "./youtube-session-cookies.js";
import { youTubeImageOrNull } from "./youtube-thumbnails.js";

type ConnectedStatus = Extract<AccountStatus, { account: "connected" }>;
export type ConnectRequest = Extract<WorkerRequest, { method: "connect" }>;

/** The account menu's fields `accountProfile` derives from the account switcher. */
export type AccountProfile = Pick<ConnectedStatus, "account_handle" | "account_avatar">;

type SignedIn = { readonly session: Innertube; readonly cookies: YouTubeSessionCookies; status: ConnectedStatus };

/**
 * The YouTube.js sessions: the signed-in one (its cookie jar stays memory-only; verified renewals
 * cross the owned pipe to native OS-vault storage) or a guest one for public pages, and the
 * signed-in session's watch-history writes.
 */
export class YouTubeSession extends Context.Service<YouTubeSession, {
  /** The signed-in session, or a guest one (created on first use) without it. */
  readonly forPublicPages: Effect.Effect<Innertube, ProviderFailure | SessionExpired>;
  readonly signedIn: Effect.Effect<Innertube, AccountRequired>;
  readonly status: Effect.Effect<AccountStatus>;
  /** Verifies the cookie with YouTube before signing in with it; a failure keeps the current session. */
  readonly connect: (request: ConnectRequest) => Effect.Effect<ConnectedStatus, AccountRequired | ProviderFailure | SessionExpired>;
  /** Forgets the signed-in session and its history writes. */
  readonly signOut: Effect.Effect<void>;
  readonly setHistorySync: (enabled: boolean) => Effect.Effect<void, AccountRequired>;
  readonly recordHistory: (videoId: string, playbackId: string) =>
    Effect.Effect<HistoryAccepted, AccountRequired | HistoryDisabled | ProviderUnavailable>;
  /** The signed-in session's cookie header (secret), to tell later whether YouTube renewed it. */
  readonly cookieHeader: Effect.Effect<string | undefined>;
  /** The signed-in session to save when its cookie header is no longer `before`. Secret. */
  readonly renewal: (before: string | undefined) => Effect.Effect<SessionUpdate | undefined>;
}>()("ghost-tv/worker/YouTubeSession") {
  static readonly layer = Layer.effect(YouTubeSession, Effect.gen(function* () {
    const network = yield* NetworkFetch;
    const fetchYouTube = createYouTubeFetch(network.fetch);
    let guest: Innertube | undefined;
    let signedIn: SignedIn | undefined;
    const history = createYouTubeHistory((videoId) => Effect.suspend(() => {
      const session = signedIn?.session;
      return session === undefined
        ? Effect.die(new Error("History writer was invoked without an authenticated session."))
        : fromSdk(async () => (await session.getBasicInfo(videoId)).addToWatchHistory());
    }));

    const signedInSession = Effect.suspend(() => signedIn === undefined
      ? Effect.fail(WorkerFailure.accountRequired()) : Effect.succeed(signedIn));

    const forPublicPages = Effect.suspend(() => {
      const current = signedIn?.session ?? guest;
      if (current !== undefined) return Effect.succeed(current);
      return fromSdk(() => Innertube.create({ retrieve_player: false, generate_session_locally: true, fetch: fetchYouTube }))
        .pipe(Effect.tap((created) => Effect.sync(() => { guest = created; })));
    });

    const connect = Effect.fn("YouTubeSession.connect")(function* (request: ConnectRequest) {
      const cookies = yield* fromSdk(() => new YouTubeSessionCookies(request.cookie, network.fetch));
      const candidate = yield* fromSdk(() => Innertube.create({
        cookie: request.cookie, account_index: request.account_index,
        retrieve_player: false, generate_session_locally: true, fetch: cookies.fetch,
      }));
      // logged_in alone only means a cookie was supplied. Verify the session with YouTube.
      const accounts = yield* fromSdk(() => candidate.account.getInfo(true));
      const selected = accounts.find((item) => item.is_selected && !item.is_disabled);
      if (!selected) {
        return yield* new AccountRequired({
          message: "YouTube did not confirm an active account. Re-export the session or check the account index.",
        });
      }
      const accountName = selected.account_name.toString().trim();
      if (!accountName) return yield* new AccountRequired({ message: "YouTube returned no active account name." });
      const status: ConnectedStatus = {
        kind: "status", account: "connected", account_name: accountName.slice(0, 200),
        ...accountProfile(selected), history_sync: request.history_sync,
      };
      signedIn = { session: candidate, cookies, status };
      history.clear();
      return status;
    });

    const signOut = Effect.sync(() => {
      signedIn = undefined;
      history.clear();
    });

    const setHistorySync = (enabled: boolean) => Effect.map(signedInSession, (current) => {
      current.status = { ...current.status, history_sync: enabled };
    });

    const recordHistory = (videoId: string, playbackId: string) => Effect.flatMap(signedInSession,
      (current): Effect.Effect<HistoryAccepted, HistoryDisabled | ProviderUnavailable> =>
        current.status.history_sync ? history.record(videoId, playbackId) : Effect.fail(new HistoryDisabled()));

    const renewal = (before: string | undefined) => Effect.sync((): SessionUpdate | undefined => {
      if (signedIn === undefined) return undefined;
      const cookie = signedIn.cookies.header();
      return cookie === before ? undefined
        : { cookie, account_index: signedIn.session.session.account_index, history_sync: signedIn.status.history_sync };
    });

    return YouTubeSession.of({
      forPublicPages,
      signedIn: Effect.map(signedInSession, (current) => current.session),
      status: Effect.sync((): AccountStatus => signedIn?.status ?? { kind: "status", account: "not_connected" }),
      connect,
      signOut,
      setHistorySync,
      recordHistory,
      cookieHeader: Effect.sync(() => signedIn?.cookies.header()),
      renewal,
    });
  }));
}

/** The account menu's handle and avatar, from the account switcher's entry `connect` already
 * fetched. YouTube sends a 40 px photo; its image server scales on request (`=s120`), so it stays
 * sharp on dense displays. */
export function accountProfile(item: { channel_handle?: { toString(): string }; account_photo: readonly { url: string; width: number }[] }):
  AccountProfile {
  const handle = item.channel_handle?.toString().trim() ?? "";
  const photo = item.account_photo.toSorted((a, b) => b.width - a.width)[0]?.url;
  const avatar = youTubeImageOrNull(photo);
  return {
    account_handle: handle.startsWith("@") ? handle.slice(0, 200) : "",
    account_avatar: avatar && avatar.replace(/=s\d+(?=-|$)/, "=s120"),
  };
}
