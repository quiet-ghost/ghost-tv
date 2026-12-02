/**
 * Packages the worker never ships. `@sentry/node` depends on `@sentry/bundler-plugins`, which
 * pulls in the Sentry CLI package `sentry` (FSL-1.1-Apache-2.0, not open source); neither is
 * loaded at run time. worker-files.ts leaves them out and notices.ts doesn't list them.
 */
export const WORKER_NOT_SHIPPED: ReadonlySet<string> = new Set(["sentry", "@sentry/bundler-plugins"]);
