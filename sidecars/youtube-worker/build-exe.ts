import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import * as Schema from "effect/Schema";
import { parsePins, pinFor, PINS_FILE, verifiedRuntime } from "./bun-runtime.ts";

/**
 * Compiles the worker into one executable with Bun's runtime (`npm run build:exe`), so a Windows
 * install needs neither Node nor Bun: `build/ghost-tv-youtube-worker.exe`, which the Windows app
 * runs from beside its own executable (modules/youtube/src/worker.rs). Runs under Node and needs
 * `bun` on PATH, at the version `sidecars/package.json` pins (`packageManager`); Bun cross-compiles,
 * so this works from Linux too.
 *
 * The runtime built in is the target's npm package (`@oven/bun-<target>`), downloaded here once into
 * build/bun-runtime/, checked against bun-runtime-pins.txt on every build and handed to Bun, never
 * Bun's own unchecked download or cache (bun-runtime.ts). Only pinned targets build.
 *
 * The entry is src/standalone.ts, which loads instrument.ts first when reports are on. Bun maps
 * stack traces itself with the embedded source map, so frames name src/*.ts and the packages'
 * dist files: crash reports and failure diagnostics read without uploaded maps.
 *
 * Usage: node build-exe.ts [--target bun-windows-x64-baseline] [--outfile <path>] [--entry src/<file>.ts]
 * Other targets (bun-linux-x64-baseline, …) are for trying the compiled worker locally; Linux ships
 * dist/. Another entry is for exe-smoke.ts's crash fixture, built exactly as the worker is.
 */

/** The target the Windows package ships. */
const SHIPPED_TARGET = "bun-windows-x64-baseline";

function fail(message: string): never {
  console.error(`build-exe: ${message} Nothing was built.`);
  process.exit(1);
}

const here = fileURLToPath(new URL(".", import.meta.url));
const { values } = parseArgs({
  options: {
    // Baseline: the default x64 build needs AVX2, which some PCs that run Windows 10 lack.
    target: { type: "string", default: SHIPPED_TARGET },
    outfile: { type: "string" },
    entry: { type: "string", default: join("src", "standalone.ts") },
  },
});
const windows = values.target.startsWith("bun-windows-");
const outfile = resolve(values.outfile ?? join(here, "build", windows ? "ghost-tv-youtube-worker.exe" : "ghost-tv-youtube-worker"));

const SidecarsPackage = Schema.Struct({ packageManager: Schema.String.check(Schema.isPattern(/^bun@\d+\.\d+\.\d+$/)) });
const pinsFile = join(here, "..", "package.json");
const pinned = (() => {
  try {
    return Schema.decodeUnknownSync(SidecarsPackage)(JSON.parse(readFileSync(pinsFile, "utf8"))).packageManager.slice("bun@".length);
  } catch (error) {
    return fail(`couldn't read the pinned Bun version (packageManager "bun@X.Y.Z") from ${pinsFile}: ${String(error)}.`);
  }
})();
const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
if (bun.error !== undefined || bun.status !== 0) {
  fail(`couldn't run \`bun\` (${bun.error?.message ?? bun.stderr.trim()}). Install Bun ${pinned} (sidecars/package.json) and try again.`);
}
const found = bun.stdout.trim();
if (found !== pinned) {
  fail(`\`bun\` on PATH is ${found}, but sidecars/package.json pins ${pinned}, and the executable carries that runtime. Install Bun ${pinned} (or change the pin there) and try again.`);
}

const pinsPath = join(here, PINS_FILE);
const pins = (() => {
  try {
    return parsePins(readFileSync(pinsPath, "utf8"));
  } catch (error) {
    return { ok: false, problem: `couldn't read ${pinsPath}: ${String(error)}.` } as const;
  }
})();
if (!pins.ok) fail(pins.problem);
const pin = pinFor(pins.value, values.target, pinned);
if (!pin.ok) fail(pin.problem);
const runtime = await verifiedRuntime(pin.value, join(here, "build", "bun-runtime"), (message) => { console.warn(`build-exe: ${message}`); });
if (!runtime.ok) {
  fail(`${runtime.problem} Re-run to try again; if it still fails, check the Bun release before changing ${PINS_FILE} (docs/releasing.md, "Windows").`);
}

// Bun would download from this address instead, were it ever to fetch the runtime itself.
const childEnv = Object.fromEntries(Object.entries(process.env).filter(([name]) => name.toUpperCase() !== "BUN_COMPILE_TARGET_TARBALL_URL"));
mkdirSync(dirname(outfile), { recursive: true });
const compile = spawnSync("bun", [
  "build", "--compile", `--target=${values.target}`,
  // The checked runtime: with it, Bun neither downloads nor reads its cache or the working folder.
  `--compile-executable-path=${runtime.value.path}`,
  "--sourcemap",
  // The worker reads its settings from the app, never from files where it happens to start.
  "--no-compile-autoload-dotenv", "--no-compile-autoload-bunfig",
  values.entry,
  "--outfile", outfile,
], { cwd: here, stdio: "inherit", env: childEnv });
runtime.value.dispose();
if (compile.error !== undefined || compile.status !== 0) {
  fail(`\`bun build --compile\` failed (${compile.error?.message ?? `exit ${String(compile.status)}`}); see its output above.`);
}
// The executable has the map built in; the copy Bun writes beside it isn't shipped.
rmSync(`${outfile}.map`, { force: true });
const mib = (statSync(outfile).size / 2 ** 20).toFixed(1);
console.log(`build-exe: ${outfile} (${mib} MiB, Bun ${found}, ${values.target}, runtime ${pin.value.integrity})`);
