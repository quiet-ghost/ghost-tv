import type { WorkerResponse } from "./worker-protocol.js";

/**
 * The worker's side of crash reports, for code that runs after startup. Sentry itself is set up
 * in instrument.ts, preloaded only when reports are on; until it attaches here, every call is a
 * no-op and @sentry/node isn't loaded at all. Request spans reach it through the Effect tracer
 * in worker-tracing.ts.
 */

/** A Sentry span, as far as the worker uses one. */
export interface SentrySpan {
  end(): void;
  setStatus(status: { code: 0 | 1 | 2; message?: string }): void;
}

/** The part of @sentry/node the worker calls, over its span type `S`. */
export interface SentryApi<S extends SentrySpan = SentrySpan> {
  /** A request's span: a root span (`parentSpan: null`), started in a trace of its own. */
  startInactiveSpan(options: { name: string; op: string; parentSpan: null }): S;
  /**
   * Runs `callback` in a new trace. Without it every request would share the process's one
   * trace, and with it a single sampling decision.
   */
  startNewTrace<T>(callback: () => T): T;
  withActiveSpan<T>(span: S | null, callback: () => T): T;
  readonly logger: { warn(message: string, attributes: { method: string; code: string }): void };
}

let sentry: SentryApi | null = null;
/** The accounts signed in, kept out of reports. */
const accounts = new Set<string>();

export const Telemetry = {
  attach<S extends SentrySpan>(module: SentryApi<S>): void {
    sentry = module;
  },

  /** Sentry, once instrument.ts attached it. */
  sentry(): SentryApi | null {
    return sentry;
  },

  accounts(): readonly string[] {
    return [...accounts];
  },

  /** Notes what a response says: a failure becomes a log line (its code only, never its text). */
  observe(method: string, response: WorkerResponse): void {
    if (sentry === null) return;
    if (!response.ok) {
      sentry.logger.warn(`${method} failed: ${response.error.code}`, { method, code: response.error.code });
      return;
    }
    if (response.result.kind === "status" && response.result.account === "connected") {
      const { account_name: name, account_handle: handle } = response.result;
      for (const known of [name, handle, handle.replace(/^@/u, "")]) {
        if (known.trim().length >= 3) accounts.add(known.trim());
      }
    }
  },
} as const;
