/**
 * Copies the worker's bundle (dist/, with build.sh's debug IDs) with the sources inlined in each
 * source map (`sourcesContent`), for the release's Sentry upload: Sentry then shows the code
 * around a frame. The maps that ship leave the sources out (build.ts), as Node needs only the
 * positions.
 *
 * Usage: node scripts/release/sourcemaps.ts <dist> <out-dir>
 */
import { cpSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { Schema } from "effect";

function fail(message: string): never {
  console.error(`sourcemaps: ${message}`);
  process.exit(1);
}

/** A map as esbuild writes it, with the debug ID `sentry-cli sourcemaps inject` adds: Sentry matches by it. */
const SourceMap = Schema.Struct({
  version: Schema.Literal(3),
  file: Schema.optional(Schema.String),
  sourceRoot: Schema.optional(Schema.String),
  sources: Schema.Array(Schema.String),
  names: Schema.Array(Schema.String),
  mappings: Schema.String,
  debugId: Schema.String,
});

const [dist, out] = process.argv.slice(2);
if (dist === undefined || out === undefined) fail("usage: node scripts/release/sourcemaps.ts <dist> <out-dir>");

rmSync(out, { recursive: true, force: true });
cpSync(dist, out, { recursive: true });
const names = readdirSync(out).filter((name) => name.endsWith(".js.map"));
if (names.length === 0) fail(`${dist} has no source maps. Build the worker first (npm run build --workspace @ghost-tv/youtube-worker).`);

let inlined = 0;
for (const name of names) {
  const raw = (() => {
    try {
      return JSON.parse(readFileSync(join(dist, name), "utf8"));
    } catch (error) {
      return fail(`${dist}/${name} isn't JSON (${String(error)}). Rebuild the worker.`);
    }
  })();
  const map = (() => {
    try {
      return Schema.decodeUnknownSync(SourceMap)(raw);
    } catch (error) {
      return fail(`${dist}/${name} isn't a version 3 source map with a debug ID (${String(error)}). Rebuild the worker and run \`sentry-cli sourcemaps inject\` on it (scripts/appimage/build.sh).`);
    }
  })();
  // A map's sources are relative to its own folder, dist/, not to the copy.
  const sourcesContent = map.sources.map((source) => {
    try {
      return readFileSync(resolve(dist, map.sourceRoot ?? "", source), "utf8");
    } catch (error) {
      return fail(`${name} names ${source}, which can't be read here (${String(error)}). Run this in the checkout that built ${dist}, after npm ci.`);
    }
  });
  writeFileSync(join(out, name), JSON.stringify({ ...map, sourcesContent }));
  inlined += sourcesContent.length;
}
console.log(`sourcemaps: ${names.length} maps with ${inlined} sources in ${out}`);
