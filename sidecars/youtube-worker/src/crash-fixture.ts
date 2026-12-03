/**
 * exe-smoke.ts compiles this with Bun to check crash reports under the compiled worker's runtime:
 * the worker's own Sentry setup, then an uncaught error. Never shipped.
 */
await import("./instrument.js");
setTimeout(() => {
  throw new RangeError("synthetic crash");
}, 0);
// Stays up for its report to go, and ends by itself if the smoke test doesn't end it.
setTimeout(() => {}, 20_000);
