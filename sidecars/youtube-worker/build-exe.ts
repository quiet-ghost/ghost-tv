import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

/**
 * Compiles the worker into one executable with Bun's runtime (`npm run build:exe`), so a Windows
 * install needs neither Node nor Bun: `build/ghost-tv-youtube-worker.exe`, which the Windows app
 * runs from beside its own executable (modules/youtube/src/worker.rs). Runs under Node and needs
 * `bun` on PATH (the version the sidecars pin); Bun cross-compiles, so this works from Linux too,
 * fetching the Windows runtime once.
 *
 * The entry is src/standalone.ts, which loads instrument.ts first when reports are on. Bun maps
 * stack traces itself with the embedded source map, so frames name src/*.ts and the packages'
 * dist files: crash reports and failure diagnostics read without uploaded maps.
 *
 * Usage: node build-exe.ts [--target bun-windows-x64-baseline] [--outfile <path>]
 * Other targets (bun-linux-x64, …) are for trying the compiled worker locally; Linux ships dist/.
 */

const { values } = parseArgs({
  options: {
    // Baseline: the default x64 build needs AVX2, which some PCs that run Windows 10 lack.
    target: { type: "string", default: "bun-windows-x64-baseline" },
    outfile: { type: "string" },
  },
});
const here = fileURLToPath(new URL(".", import.meta.url));
const windows = values.target.startsWith("bun-windows-");
const outfile = resolve(values.outfile ?? join(here, "build", windows ? "ghost-tv-youtube-worker.exe" : "ghost-tv-youtube-worker"));
mkdirSync(dirname(outfile), { recursive: true });

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
if (bun.error !== undefined || bun.status !== 0) {
  console.error(`build-exe: couldn't run \`bun\` (${bun.error?.message ?? bun.stderr.trim()}). Install the Bun version sidecars/package.json pins (packageManager) and try again; nothing was built.`);
  process.exit(1);
}

const compile = spawnSync("bun", [
  "build", "--compile", `--target=${values.target}`,
  "--sourcemap",
  // The worker reads its settings from the app, never from files where it happens to start.
  "--no-compile-autoload-dotenv", "--no-compile-autoload-bunfig",
  join("src", "standalone.ts"),
  "--outfile", outfile,
], { cwd: here, stdio: "inherit" });
if (compile.error !== undefined || compile.status !== 0) {
  console.error(`build-exe: \`bun build --compile\` failed (${compile.error?.message ?? `exit ${String(compile.status)}`}); see its output above.`);
  process.exit(1);
}
// The executable has the map built in; the copy Bun writes beside it isn't shipped.
rmSync(`${outfile}.map`, { force: true });
const mib = (statSync(outfile).size / 2 ** 20).toFixed(1);
console.log(`build-exe: ${outfile} (${mib} MiB, Bun ${bun.stdout.trim()}, ${values.target})`);
