import * as Match from "effect/Match";
import * as Schema from "effect/Schema";
import type { WorkerError } from "./worker-protocol.js";

/**
 * The worker's expected failures, one per protocol error code. Each carries only a fixed,
 * actionable message (never raw provider errors or credentials) and becomes a `WorkerError`
 * reply through `WorkerFailure.toWire`.
 */

export class InvalidRequest extends Schema.TaggedError<InvalidRequest>()("InvalidRequest", {
  message: Schema.String,
}) {}

export class AccountRequired extends Schema.TaggedError<AccountRequired>()("AccountRequired", {
  message: Schema.String,
}) {}

export class ProviderUnavailable extends Schema.TaggedError<ProviderUnavailable>()("ProviderUnavailable", {
  message: Schema.String,
}) {}

export class HistoryDisabled extends Schema.TaggedError<HistoryDisabled>()("HistoryDisabled", {}) {}

/**
 * YouTube no longer accepts the signed-in session. Thrown by the session's fetch (YouTube.js
 * only sees thrown errors) and caught at the SDK boundary as this same value.
 */
export class SessionExpired extends Schema.TaggedError<SessionExpired>()("SessionExpired", {}) {}

/** A browser profile's cookies couldn't be read (keyring, encryption, no database). */
export class BrowserUnreadable extends Schema.TaggedError<BrowserUnreadable>()("BrowserUnreadable", {
  message: Schema.String,
}) {}

/** A cancel request stopped this one before it finished. */
export class RequestCancelled extends Schema.TaggedError<RequestCancelled>()("RequestCancelled", {}) {}

/**
 * A YouTube.js call (or the projection of what it returned) failed. Its cause can contain
 * cookies, headers or URLs: it never leaves the worker, only `describeYouTubeFailure` of it.
 */
export class ProviderFailure extends Schema.TaggedError<ProviderFailure>()("ProviderFailure", {
  cause: Schema.Defect(),
}) {}

export type WorkerFailure =
  | InvalidRequest | AccountRequired | ProviderUnavailable | HistoryDisabled | SessionExpired | BrowserUnreadable
  | RequestCancelled;

const SESSION_EXPIRED_MESSAGE = "YouTube no longer accepts this session. Your saved login "
  + "and queue were not deleted. Import a fresh session through Account setup.";

export const WorkerFailure = {
  /** The reply's error: the protocol code for the failure and its fixed message. */
  toWire(failure: WorkerFailure): WorkerError {
    return Match.valueTags(failure, {
      InvalidRequest: ({ message }): WorkerError => ({ code: "invalid_request", message }),
      AccountRequired: ({ message }): WorkerError => ({ code: "account_required", message }),
      ProviderUnavailable: ({ message }): WorkerError => ({ code: "provider_unavailable", message }),
      HistoryDisabled: (): WorkerError => ({ code: "history_disabled", message: "History sync is disabled for this session." }),
      SessionExpired: (): WorkerError => ({ code: "session_expired", message: SESSION_EXPIRED_MESSAGE }),
      BrowserUnreadable: ({ message }): WorkerError => ({ code: "browser_unreadable", message }),
      RequestCancelled: (): WorkerError => ({ code: "cancelled", message: "The browser import was cancelled. Nothing was imported." }),
    });
  },

  accountRequired(): AccountRequired {
    return new AccountRequired({ message: "Connect your YouTube session using Account setup first." });
  },

  unsupportedLayout(): ProviderUnavailable {
    return new ProviderUnavailable({ message: "YouTube returned an unsupported layout. The catalog adapter needs an update." });
  },
} as const;
