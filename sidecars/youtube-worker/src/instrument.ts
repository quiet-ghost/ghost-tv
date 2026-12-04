import * as Sentry from "@sentry/node";
import { SentryRuntime } from "./sentry-runtime.js";
import { SentryScrub, type ScrubContext } from "./sentry-scrub.js";
import { Repeats, SentryVolume } from "./sentry-volume.js";
import { Telemetry } from "./telemetry.js";

/**
 * Crash and error reports for the worker (Sentry project ghost-tv-worker). Loaded before main.js
 * with `node --import <dist>/instrument.js`, Sentry's ESM setup; the app passes that only when
 * reports are on (apps/desktop/src/telemetry/mod.rs, worker_command), with GHOST_TV_SENTRY=on and the release
 * and environment. Without SENTRY_DSN_WORKER it does nothing. Every report is scrubbed
 * (sentry-scrub.ts) and kept small for the free plan's quotas (sentry-volume.ts): traces for
 * 1 in 10 requests in development and 1 in 50 in release, one span each (worker-tracing.ts)
 * with its HTTP calls. Keep Sentry's setup in this one module.
 */

const env = process.env;
const dsn = env["SENTRY_DSN_WORKER"]?.trim() ?? "";

if (env["GHOST_TV_SENTRY"] === "on" && dsn !== "") {
  const environment = env["GHOST_TV_SENTRY_ENVIRONMENT"] === "dev" ? "dev" : "release";
  const context = (): ScrubContext => ({ home: process.platform === "win32" ? env["USERPROFILE"] : env["HOME"], accounts: Telemetry.accounts() });
  const repeats = new Repeats();
  Sentry.init({
    dsn,
    release: env["GHOST_TV_SENTRY_RELEASE"] ?? "ghost-tv@unknown",
    environment,
    // Never the machine's hostname.
    serverName: "ghost-tv-worker",
    tracesSampleRate: environment === "dev" ? 0.1 : 0.02,
    // Bun's runtime (the compiled worker) reports itself as Node.
    initialScope: { tags: SentryRuntime.tags(process.versions) },
    includeLocalVariables: false,
    dataCollection: {
      userInfo: false,
      cookies: false,
      httpHeaders: false,
      httpBodies: [],
      urlQueryParams: false,
      genAI: { inputs: false, outputs: false },
    },
    // Only what a process that calls out with fetch needs: Sentry's defaults also hook some 40
    // server frameworks, databases and AI SDKs, each at a cost to the worker's start.
    defaultIntegrations: false,
    integrations: [
      Sentry.eventFiltersIntegration(),
      Sentry.functionToStringIntegration(),
      Sentry.linkedErrorsIntegration(),
      Sentry.dedupeIntegration(),
      Sentry.systemErrorIntegration(),
      Sentry.consoleIntegration(),
      Sentry.httpIntegration(),
      Sentry.nativeNodeFetchIntegration(),
      Sentry.onUncaughtExceptionIntegration(),
      Sentry.onUnhandledRejectionIntegration(),
      Sentry.contextLinesIntegration(),
      Sentry.childProcessIntegration(),
      Sentry.processSessionIntegration(),
      // Neither the device, culture, app nor cloud contexts.
      Sentry.nodeContextIntegration({ app: false, device: false, culture: false, cloudResource: false }),
    ],
    beforeSend: (event) => {
      const scrubbed = SentryScrub.report(SentryVolume.trim(SentryRuntime.markInApp(event)), context());
      if (scrubbed === null) return null;
      const admitted = repeats.admit(scrubbed, Date.now());
      if (admitted.kind === "send") return admitted.event;
      Sentry.addBreadcrumb(admitted.breadcrumb);
      return null;
    },
    // Spans stream (traceLifecycle "stream", v11's default) and can't be dropped here: one that
    // can't be scrubbed goes without its name and attributes.
    beforeSendSpan: (span) => SentryScrub.report(SentryVolume.span(span), context())
      ?? { ...span, name: "[Filtered]", attributes: {}, links: [] },
    beforeBreadcrumb: (breadcrumb) => SentryScrub.report(breadcrumb, context()),
    beforeSendLog: (log) => SentryScrub.report(log, context()),
  });
  Telemetry.attach(Sentry);
}
