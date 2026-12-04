import type { Event } from "@sentry/node";

/**
 * What Sentry can't tell by itself about the compiled worker (build-exe.ts, Bun's runtime): Bun
 * reports itself as Node, and names our frames relative to the package (`src/…ts`), which
 * Sentry's in-app guess takes for someone else's. Under Node neither applies: frames are
 * absolute, and only a `node_modules` one is set, as Sentry already sets it.
 */

const OWN_SOURCE = /^src[/\\]/u;
const PACKAGE = /(?:^|[/\\])node_modules[/\\]/u;

export const SentryRuntime = {
  /** `{ runtime: "bun" }` under Bun, else none: Sentry's runtime context says "node" either way. */
  tags(versions: Readonly<Record<string, string | undefined>>): Record<string, string> {
    return versions["bun"] === undefined ? {} : { runtime: "bun" };
  },

  /** `event` with each frame of ours marked in-app and each package's not; other frames as they are. */
  markInApp<E extends Event>(event: E): E {
    for (const value of event.exception?.values ?? []) {
      for (const frame of value.stacktrace?.frames ?? []) {
        const file = frame.filename ?? "";
        if (PACKAGE.test(file)) frame.in_app = false;
        else if (OWN_SOURCE.test(file)) frame.in_app = true;
      }
    }
    return event;
  },
} as const;
