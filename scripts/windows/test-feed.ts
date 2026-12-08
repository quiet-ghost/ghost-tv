/**
 * Serves an update feed on loopback for the update check's test builds, signed with their throwaway
 * key, so a person can take an update by hand (docs/releasing.md, "Checking the Windows updater").
 * Only a test build (ghost-tv-test-a.exe, from the windows-ci artifact) reads it; a shipped build
 * never does.
 *
 * Usage: node scripts/windows/test-feed.ts --builds <windows-ci folder> --zip <update zip> --version <X.Y.Z> [--port 8000]
 *   Prints the variable to set before starting the test build; runs until Ctrl+C.
 */
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { TestKey, signFile } from "./minisign.ts";

const { values } = parseArgs({ options: { builds: { type: "string" }, zip: { type: "string" }, version: { type: "string" }, port: { type: "string", default: "8000" } } });
if (values.builds === undefined || values.zip === undefined || values.version === undefined) {
  console.error("usage: node scripts/windows/test-feed.ts --builds <windows-ci folder> --zip <update zip> --version <X.Y.Z> [--port 8000]");
  process.exit(2);
}
const key = Schema.decodeUnknownSync(TestKey)(JSON.parse(readFileSync(join(resolve(values.builds), "update-test-key.json"), "utf8")));
const zip = readFileSync(resolve(values.zip));
const port = Number(values.port);
const feed = Buffer.from(JSON.stringify({
  schema: 1, app: "ghost-tv", channel: "stable", version: values.version,
  targets: { "windows-x86_64": { url: `http://127.0.0.1:${port}/update.zip`, size: zip.length, sha256: createHash("sha256").update(zip).digest("hex"), rollout_percent: 100, required: false } },
}));
const signature = signFile(key, feed);
createServer((req, res) => {
  console.log(`${req.method ?? "?"} ${req.url ?? ""}`);
  if (req.url === "/stable.json") res.writeHead(200).end(feed);
  else if (req.url === "/stable.json.minisig") res.writeHead(200).end(signature);
  else if (req.url === "/update.zip") res.writeHead(200, { "content-length": zip.length }).end(zip);
  else res.writeHead(404).end();
}).listen(port, "127.0.0.1", () => {
  console.log(`Serving ghost-tv ${values.version} (${zip.length} bytes). Before starting the test build, in the same console:`);
  console.log(`  set GHOST_TV_UPDATE_FEED=http://127.0.0.1:${port}/stable.json`);
  console.log("Ctrl+C stops it.");
});
