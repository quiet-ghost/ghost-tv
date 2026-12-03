import { readFile, rm } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { build, type Plugin } from "esbuild";

/**
 * Bundles the worker into dist/ (`npm run build`): main.js, the worker, and instrument.js,
 * Sentry's preload (`node --import`), with the code they share (telemetry.ts's state) in one
 * chunk so both see the same module. @sentry/node stays a package import: it's loaded only when
 * reports are on, and its instrumentation must hook the modules Node loads, not a bundle.
 *
 * Source maps go beside the files, without sources (Node needs only the positions): development
 * builds run the worker with --enable-source-maps (apps/desktop/src/telemetry/mod.rs), and
 * youtube-failure-diagnostic.ts reads them otherwise, so both name sidecars/youtube-worker/src/*.ts
 * and the packages' dist files. For releases, scripts/appimage/build.sh gives the files debug IDs
 * and the release workflow uploads the maps to Sentry, with the sources (docs/releasing.md).
 */

/**
 * Packages' own source maps are not followed: stack frames keep naming their published dist
 * files (node_modules/youtubei.js/dist/src/…/Feed.js:123), as the diagnostics expect.
 */
const ownPositions: Plugin = {
  name: "packages-at-their-dist-positions",
  setup(plugin) {
    plugin.onLoad({ filter: /[/\\]node_modules[/\\].*\.[cm]?js$/ }, async ({ path }) => ({
      contents: (await readFile(path, "utf8")).replace(/^\/\/# sourceMappingURL=.*$/gmu, ""),
      loader: "js",
    }));
  },
};

/** dist/, or the folder given (worker-bundle.test.ts builds its own). */
const outdir = process.argv[2] ?? fileURLToPath(new URL("dist/", import.meta.url));
await rm(outdir, { recursive: true, force: true });
await build({
  entryPoints: [fileURLToPath(new URL("src/main.ts", import.meta.url)), fileURLToPath(new URL("src/instrument.ts", import.meta.url))],
  outdir,
  bundle: true,
  splitting: true,
  format: "esm",
  platform: "node",
  target: "node22.18",
  external: ["@sentry/node"],
  sourcemap: "linked",
  sourcesContent: false,
  plugins: [ownPositions],
  logLevel: "warning",
});
