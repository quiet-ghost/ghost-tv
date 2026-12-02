import type { Breadcrumb, ErrorEvent, NodeOptions } from "@sentry/node";

/** A span as Sentry streams it (what beforeSendSpan gets). */
type StreamedSpan = Parameters<NonNullable<NodeOptions["beforeSendSpan"]>>[0];

/**
 * How much the worker sends to Sentry, for the free plan's small monthly quotas. The same rules as
 * the app's (apps/desktop/src/telemetry/mod.rs): events carry only the OS, the runtime and the
 * trace, and the same error goes once per `REPEAT_WINDOW_MS`, its repeats counted in breadcrumbs.
 */

/** How long the same error stays one event. */
export const REPEAT_WINDOW_MS = 10 * 60 * 1000;
const CONTEXTS: ReadonlySet<string> = new Set(["os", "runtime", "trace"]);
const SPAN_ATTRIBUTES_DROPPED = /^(?:device|culture|cloud|app)\.|^os\.(?:kernel_version|build)$/u;

/** Whether an error goes as an event or only as a breadcrumb. */
export type Repeat =
  /** Send it: new, or last sent a window ago; `suppressed` repeats were breadcrumbs since. */
  | { readonly kind: "report"; readonly suppressed: number }
  /** A breadcrumb only: the `count`th repeat since it was last sent. */
  | { readonly kind: "suppress"; readonly count: number };

/** An event as it may go: itself, or a breadcrumb for a repeat. */
export type Admitted =
  | { readonly kind: "send"; readonly event: ErrorEvent }
  | { readonly kind: "breadcrumb"; readonly breadcrumb: Breadcrumb };

/** When each error was last sent, and how often it repeated since. */
export class Repeats {
  readonly #seen = new Map<string, { sent: number; count: number }>();

  check(key: string, now: number): Repeat {
    const fresh = (sent: number): boolean => now - sent < REPEAT_WINDOW_MS;
    const seen = this.#seen.get(key);
    if (seen !== undefined && fresh(seen.sent)) {
      seen.count += 1;
      return { kind: "suppress", count: seen.count };
    }
    // Errors not seen for a while are forgotten, so the map stays small.
    for (const [known, { sent }] of this.#seen) {
      if (!fresh(sent)) this.#seen.delete(known);
    }
    this.#seen.set(key, { sent: now, count: 0 });
    return { kind: "report", suppressed: seen?.count ?? 0 };
  }

  /**
   * The event to send (with its repeats since the last one in `extra.repeats`), or, for a
   * repeat within the window, the breadcrumb that counts it instead.
   */
  admit(event: ErrorEvent, now: number): Admitted {
    const key = SentryVolume.key(event);
    if (key === null) return { kind: "send", event };
    const repeat = this.check(key, now);
    if (repeat.kind === "suppress") {
      return { kind: "breadcrumb", breadcrumb: { category: "repeat", level: "error",
        message: `${key} (again, ${repeat.count}× since it was reported)`, data: { repeats: repeat.count } } };
    }
    return { kind: "send", event: repeat.suppressed === 0 ? event : { ...event, extra: { ...event.extra, repeats: repeat.suppressed } } };
  }

  /** The keys remembered, oldest first. */
  keys(): readonly string[] {
    return [...this.#seen.keys()];
  }
}

export const SentryVolume = {
  /** The event with only the contexts kept (see above) and no package list. */
  trim(event: ErrorEvent): ErrorEvent {
    const contexts: NonNullable<ErrorEvent["contexts"]> = {};
    for (const [name, context] of Object.entries(event.contexts ?? {})) {
      if (context === undefined || !CONTEXTS.has(name)) continue;
      contexts[name] = name === "os" ? { name: context["name"], version: context["version"] } : context;
    }
    const trimmed: ErrorEvent = { ...event, contexts };
    delete trimmed.modules;
    return trimmed;
  },

  /** The span without device, culture, app, cloud or kernel attributes. */
  span(span: StreamedSpan): StreamedSpan {
    const attributes = Object.fromEntries(Object.entries(span.attributes).filter(([key]) => !SPAN_ATTRIBUTES_DROPPED.test(key)));
    return { ...span, attributes };
  },

  /** What makes two events the same error: their exceptions' types and messages, or their message. */
  key(event: ErrorEvent): string | null {
    const exceptions = (event.exception?.values ?? []).map(({ type, value }) => `${type ?? ""}: ${value ?? ""}`);
    const key = exceptions.length > 0 ? exceptions.join("\n") : event.message ?? "";
    return key === "" ? null : key;
  },
} as const;
