/**
 * Serves an update feed on loopback for the update check's test builds, signed with their throwaway
 * key, so a person can take an update by hand (docs/releasing.md, "Checking the Windows updater").
 * Only a test build (ghost-tv-test-a.exe, from the windows-ci artifact) reads it; a shipped build
 * never does. For a stable version it serves `stable.json`; for a development one (0.0.0-dev-N) the
 * dev channel's pointer and the build's feed.
 *
 * Usage: node scripts/windows/test-feed.ts --builds <windows-ci folder> --zip <update zip> --version <version> [--port 8000]
 *   Prints the variable to set before starting the test build; runs until Ctrl+C.
 */
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { artifact, startFeed } from "../release/update-feed.ts";
import { TestKey } from "./minisign.ts";

const { values } = parseArgs({ options: { builds: { type: "string" }, zip: { type: "string" }, version: { type: "string" }, port: { type: "string", default: "8000" } } });
if (values.builds === undefined || values.zip === undefined || values.version === undefined) {
  console.error("usage: node scripts/windows/test-feed.ts --builds <windows-ci folder> --zip <update zip> --version <version> [--port 8000]");
  process.exit(2);
}
const key = Schema.decodeUnknownSync(TestKey)(JSON.parse(readFileSync(join(resolve(values.builds), "update-test-key.json"), "utf8")));
const zip = artifact(resolve(values.zip));
const feed = await startFeed({
  version: values.version, key, target: "windows-x86_64", file: zip, port: Number(values.port),
  onRequest: (path) => console.log(`GET ${path}`),
});
console.log(`Serving ghost-tv ${values.version} (${zip.size} bytes). Before starting the test build, in the same console:`);
console.log(`  set GHOST_TV_UPDATE_FEED=${feed.address}`);
console.log("Ctrl+C stops it.");
