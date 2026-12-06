/**
 * Writes tools.json from upstream.ts's verified files and repack.sh's zips. A tool whose version
 * didn't change keeps the artifacts the published list has. Prints `changed=true|false`: false
 * when the list would offer nothing new, so nothing needs publishing.
 *
 * Usage: node scripts/tools/list.ts --upstream <upstream.json> --repo <owner/name> \
 *          --streamlink linux-x86_64=<zip> --streamlink windows-x86_64=<zip> \
 *          [--previous <published tools.json>] --out <tools.json>
 */
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { type Artifact, type Entry, STREAMLINK_EXE, TARGETS, type TargetName, buildList, changed, decodeList, repackName } from "./lib.ts";

function fail(message: string): never {
  console.error(`list: ${message}`);
  process.exit(1);
}

const File = Schema.Struct({ path: Schema.String, url: Schema.String, size: Schema.Number, sha256: Schema.String });
const Upstream = Schema.Struct({
  "yt-dlp": Schema.Struct({ version: Schema.String, rollback: Schema.Boolean, source: Schema.String, files: Schema.Record(Schema.String, Schema.Struct({ ...File.fields, exe: Schema.String })) }),
  streamlink: Schema.Struct({ version: Schema.String, rollback: Schema.Boolean, source: Schema.String, files: Schema.Record(Schema.String, File) }),
});

const isTarget = (name: string): name is TargetName => TARGETS.some((t) => t === name);

const { values } = parseArgs({ options: { upstream: { type: "string" }, repo: { type: "string" }, streamlink: { type: "string", multiple: true }, previous: { type: "string" }, out: { type: "string" }, now: { type: "string" } } });
const upstream = Schema.decodeUnknownSync(Upstream)(JSON.parse(readFileSync(values.upstream ?? fail("--upstream is required"), "utf8")));
const repo = values.repo ?? fail("--repo <owner/name> is required");
const out = values.out ?? fail("--out is required");
const previous = values.previous !== undefined && existsSync(values.previous) ? decodeList(readFileSync(values.previous, "utf8")) : null;
const now = Number(values.now ?? Date.now() / 1000);

const yt = upstream["yt-dlp"];
const ytTargets: Record<string, Artifact> = {};
for (const [target, f] of Object.entries(yt.files)) ytTargets[target] = { url: f.url, size: f.size, sha256: f.sha256, exe: f.exe };

const sl = upstream.streamlink;
const slTargets: Record<string, Artifact> = {};
for (const spec of values.streamlink ?? []) {
  const [target = "", zip = ""] = spec.split("=", 2);
  if (!isTarget(target)) fail(`unknown target ${target}`);
  const name = repackName(target, sl.version);
  if (basename(zip) !== name) fail(`${zip} should be named ${name}, the asset it's published as`);
  const upstreamFile = sl.files[target] ?? fail(`upstream.json has no Streamlink build for ${target}`);
  slTargets[target] = {
    url: `https://github.com/${repo}/releases/download/tools/${name}`,
    size: statSync(zip).size,
    sha256: createHash("sha256").update(readFileSync(zip)).digest("hex"),
    exe: STREAMLINK_EXE[target],
    upstream_sha256: upstreamFile.sha256,
  };
}
for (const target of TARGETS) {
  if (ytTargets[target] === undefined || slTargets[target] === undefined) fail(`both tools need a ${target} build`);
}

const tools = {
  "yt-dlp": { version: yt.version, rollback: yt.rollback, source: yt.source, targets: ytTargets },
  streamlink: { version: sl.version, rollback: sl.rollback, source: sl.source, targets: slTargets },
} satisfies Record<string, Entry>;
const list = buildList(previous, tools, now);
const isNew = changed(previous, list);
writeFileSync(out, `${JSON.stringify(list, null, 2)}\n`);
console.log(`list: ${out}, sequence ${list.sequence}: yt-dlp ${yt.version}${yt.rollback ? " (rollback)" : ""}, Streamlink ${sl.version}${sl.rollback ? " (rollback)" : ""}; ${isNew ? "new" : "nothing new since the published list"}`);
console.log(`changed=${isNew}`);
if (process.env["GITHUB_OUTPUT"]) appendFileSync(process.env["GITHUB_OUTPUT"], `changed=${isNew}\nsequence=${list.sequence}\n`);