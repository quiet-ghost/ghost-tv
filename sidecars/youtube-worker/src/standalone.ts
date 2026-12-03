/**
 * The compiled worker's entry (build-exe.ts: one executable with Bun's runtime, for Windows). A
 * compiled program has no `node --import`, so the app's GHOST_TV_SENTRY picks the preload here
 * instead: Sentry's setup (instrument.ts) runs before the worker when reports are on, and isn't
 * loaded at all when they're off. Under Node the worker starts from main.ts, as before.
 */
if (process.env["GHOST_TV_SENTRY"] === "on") await import("./instrument.js");
await import("./main.js");
