import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkHost, hostBunPath, hostZips, parsePins, pinnedBunVersion, PINS_FILE, sha256Of } from "./bun-runtime.ts";

/**
 * Checks that `bun` on PATH is the official Bun that sidecars/package.json pins, by its hash in
 * bun-runtime-pins.txt (`host` lines), as build-exe.ts does before it builds. For the jobs that run
 * Bun before or without build-exe.ts: `node sidecars/youtube-worker/check-bun.ts`.
 */

function fail(message: string): never {
  console.error(`check-bun: ${message} Nothing ran with this Bun.`);
  process.exit(1);
}

function read(path: string): string {
  try {
    return readFileSync(path, "utf8");
  } catch (error) {
    return fail(`couldn't read ${path}: ${String(error)}.`);
  }
}

const here = fileURLToPath(new URL(".", import.meta.url));
const packageFile = join(here, "..", "package.json");
const version = pinnedBunVersion(read(packageFile));
if (!version.ok) fail(`couldn't read the pinned Bun version from ${packageFile}: ${version.problem}.`);
const pins = parsePins(read(join(here, PINS_FILE)));
if (!pins.ok) fail(pins.problem);
const bun = hostBunPath();
if (!bun.ok) fail(`${bun.problem} Install Bun ${version.value} (sidecars/package.json) and try again.`);
const sha256 = sha256Of(readFileSync(bun.value));
const host = checkHost(pins.value, hostZips(process.platform, process.arch), version.value, bun.value, sha256);
if (!host.ok) fail(host.problem);
console.log(`check-bun: ${bun.value} is Bun ${version.value} from ${host.value.zip}.zip (SHA-256 ${sha256}), as ${PINS_FILE} pins`);