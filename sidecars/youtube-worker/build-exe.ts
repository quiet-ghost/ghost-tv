import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import {
  adviceFor, checkHost, hostBunPath, hostZips, parsePins, pinFor, pinnedBunVersion, PINS_FILE, sha256Of, verifiedRuntime,
} from "./bun-runtime.ts";

/**
 * Compiles the worker into one executable with Bun's runtime (`npm run build:exe`), so a Windows
 * install needs neither Node nor Bun: `build/ghost-tv-youtube-worker.exe`, which the Windows app
 * runs from beside its own executable (modules/youtube/src/worker.rs). Runs under Node and needs
 * `bun` on PATH, at the version `sidecars/package.json` pins (`packageManager`); Bun cross-compiles,
 * so this works from Linux too.
 *
 * Both Bun executables are checked against bun-runtime-pins.txt (bun-runtime.ts): the one that runs
 * the build, an official release build of that version; and the runtime built in, the target's npm
 * package (`@oven/bun-<target>`), downloaded here once into build/bun-runtime/, checked on every
 * build and handed to Bun, never Bun's own unchecked download or cache. Only pinned targets build.
 * Any failure leaves nothing at the output path.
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
// A failed build must not leave an earlier one where this one would be.
rmSync(outfile, { force: true });
rmSync(`${outfile}.map`, { force: true });

function read(path: string): string {
  try {
    return readFileSync(path, "utf8");
  } catch (error) {
    return fail(`couldn't read ${path}: ${String(error)}.`);
  }
}

const packageFile = join(here, "..", "package.json");
const version = pinnedBunVersion(read(packageFile));
if (!version.ok) fail(`couldn't read the pinned Bun version from ${packageFile}: ${version.problem}.`);
const pinned = version.value;
const pins = parsePins(read(join(here, PINS_FILE)));
if (!pins.ok) fail(pins.problem);
const pin = pinFor(pins.value, values.target, pinned);
if (!pin.ok) fail(pin.problem);

// The Bun that runs the build bundles the worker's code into the executable: an official build only.
const bunPath = hostBunPath();
if (!bunPath.ok) fail(`${bunPath.problem} Install Bun ${pinned} (sidecars/package.json) and try again.`);
const bun = bunPath.value;
const bunSha256 = sha256Of(readFileSync(bun));
const host = checkHost(pins.value, hostZips(process.platform, process.arch), pinned, bun, bunSha256);
if (!host.ok) fail(host.problem);
const reported = spawnSync(bun, ["--version"], { encoding: "utf8" });
if (reported.error !== undefined || reported.status !== 0) {
  fail(`couldn't run ${bun} (${reported.error?.message ?? reported.stderr.trim()}).`);
}
const found = reported.stdout.trim();
if (found !== pinned) fail(`${bun} says it is Bun ${found}, though its hash is ${host.value.zip} ${pinned}'s.`);

const runtime = await verifiedRuntime(pin.value, join(here, "build", "bun-runtime"), (message) => { console.warn(`build-exe: ${message}`); });
if (!runtime.ok) fail(`${runtime.problem} ${adviceFor(runtime.kind)}`);

// Bun would download from this address instead, were it ever to fetch the runtime itself.
const childEnv = Object.fromEntries(Object.entries(process.env).filter(([name]) => name.toUpperCase() !== "BUN_COMPILE_TARGET_TARBALL_URL"));
mkdirSync(dirname(outfile), { recursive: true });
const compile = spawnSync(bun, [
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
  rmSync(outfile, { force: true });
  fail(`\`bun build --compile\` failed (${compile.error?.message ?? `exit ${String(compile.status)}`}); see its output above.`);
}
// The executable has the map built in; the copy Bun writes beside it isn't shipped.
rmSync(`${outfile}.map`, { force: true });
const mib = (statSync(outfile).size / 2 ** 20).toFixed(1);
console.log(`build-exe: ${outfile} (${mib} MiB, ${values.target}, runtime ${pin.value.integrity})`);
console.log(`build-exe: built by Bun ${found}, ${bun} (${host.value.zip}, sha256 ${bunSha256})`);
