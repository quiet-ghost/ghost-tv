/**
 * Writes tools.json from upstream.ts's verified files and repack.sh's zips: every target's size
 * and SHA-256 come from this run, never from the published list, which only sets the lowest
 * sequence (and must have been verified first). The sequence is also past every `tools-*` tag
 * (`--existing`), and the list's release is `tools-<sequence>`. A repack whose SHA-256 an earlier
 * release already holds (`--reusable`, from releases.sh: confirmed by GitHub's digest) points
 * there; any other is copied into `--assets` under its content-addressed name, to be uploaded to
 * the new release. Fails if the app would refuse the list or an archive. Prints
 * `changed=true|false` (false: nothing new to publish), and with GITHUB_OUTPUT also `sequence`,
 * `tag`, `targets` (every target's SHA-256), `assets` (`name=sha256` for each repack to
 * upload), `keep` and `delete` (the `tools-*` releases to keep and, with a verified previous
 * list, to delete), which the later jobs act on.
 *
 * Usage: node scripts/tools/list.ts --upstream <upstream.json> \
 *          --streamlink linux-x86_64=<zip> --streamlink windows-x86_64=<zip> --assets <dir> \
 *          [--previous <verified published tools.json>] [--existing <tags file>] \
 *          [--reusable <reusable.json>] --out <tools.json>
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, copyFileSync, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { type Artifact, type Entry, RELEASES, STREAMLINK_EXE, TARGETS, type TargetName, archiveProblems, buildList, changed, decodeList, nextSequence, problems, repackName, retention, tagOf, tagOfUrl, tagSequence } from "./lib.ts";

function fail(message: string): never {
  console.error(`list: ${message}`);
  process.exit(1);
}

const File = Schema.Struct({ path: Schema.String, url: Schema.String, size: Schema.Number, sha256: Schema.String });
const Upstream = Schema.Struct({
  pending_hours: Schema.Number,
  "yt-dlp": Schema.Struct({ version: Schema.String, rollback: Schema.Boolean, source: Schema.String, files: Schema.Record(Schema.String, Schema.Struct({ ...File.fields, exe: Schema.String })) }),
  streamlink: Schema.Struct({ version: Schema.String, rollback: Schema.Boolean, source: Schema.String, files: Schema.Record(Schema.String, File) }),
});

const isTarget = (name: string): name is TargetName => TARGETS.some((t) => t === name);
const sha256 = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex");

/** The app's unpack limits, from `unzip -l`'s last line (total bytes, file count). */
function checkArchive(path: string): string[] {
  const listed = spawnSync("unzip", ["-l", path], { encoding: "utf8", maxBuffer: 64 << 20 });
  const totals = /^\s*(\d+)\s+(\d+) files?\s*$/m.exec(listed.stdout.trim().split("\n").at(-1) ?? "");
  if (listed.status !== 0 || totals?.[1] === undefined || totals[2] === undefined) return [`${path} can't be listed as a zip`];
  return archiveProblems(path, Number(totals[2]), Number(totals[1]));
}

const Reusable = Schema.Record(Schema.String, Schema.String);

const { values } = parseArgs({
  options: {
    upstream: { type: "string" },
    streamlink: { type: "string", multiple: true },
    assets: { type: "string" },
    previous: { type: "string" },
    existing: { type: "string" },
    reusable: { type: "string" },
    out: { type: "string" },
    now: { type: "string" },
  },
});
const upstream = Schema.decodeUnknownSync(Upstream)(JSON.parse(readFileSync(values.upstream ?? fail("--upstream is required"), "utf8")));
const out = values.out ?? fail("--out is required");
const assets = values.assets ?? fail("--assets <dir> is required");
const previous = values.previous !== undefined && existsSync(values.previous) ? decodeList(readFileSync(values.previous, "utf8")) : null;
const now = Number(values.now ?? Date.now() / 1000);
const existing = values.existing === undefined ? [] : readFileSync(values.existing, "utf8").split("\n").filter((t) => tagSequence(t) !== null);
const reusable = values.reusable === undefined ? {} : Schema.decodeUnknownSync(Reusable)(JSON.parse(readFileSync(values.reusable, "utf8")));
const sequence = nextSequence(now, previous, Math.max(0, ...existing.map((t) => tagSequence(t) ?? 0)));
const tag = tagOf(sequence);
mkdirSync(assets, { recursive: true });

const found: string[] = [];
const yt = upstream["yt-dlp"];
const ytTargets: Record<string, Artifact> = {};
for (const [target, f] of Object.entries(yt.files)) {
  if (existsSync(f.path)) found.push(...checkArchive(f.path));
  ytTargets[target] = { url: f.url, size: f.size, sha256: f.sha256, exe: f.exe };
}

const sl = upstream.streamlink;
const slTargets: Record<string, Artifact> = {};
const published: string[] = [];
for (const spec of values.streamlink ?? []) {
  const [target = "", zip = ""] = spec.split("=", 2);
  if (!isTarget(target)) fail(`unknown target ${target}`);
  const upstreamFile = sl.files[target] ?? fail(`upstream.json has no Streamlink build for ${target}`);
  found.push(...checkArchive(zip));
  const sha = sha256(zip);
  const name = repackName(target, sl.version, sha);
  // Only an earlier release's file of the same name: the URL then names exactly this repack.
  const earlier = reusable[sha];
  const reuse = earlier !== undefined && tagOfUrl(earlier) !== null && earlier.endsWith(`/${name}`) ? earlier : undefined;
  if (reuse === undefined) {
    copyFileSync(zip, join(assets, name));
    published.push(`${name}=${sha}`);
  }
  slTargets[target] = { url: reuse ?? `${RELEASES}${tag}/${name}`, size: statSync(zip).size, sha256: sha, exe: STREAMLINK_EXE[target], upstream_sha256: upstreamFile.sha256 };
}
for (const target of TARGETS) {
  if (ytTargets[target] === undefined || slTargets[target] === undefined) fail(`both tools need a ${target} build`);
}

const tools = {
  "yt-dlp": { version: yt.version, rollback: yt.rollback, source: yt.source, targets: ytTargets },
  streamlink: { version: sl.version, rollback: sl.rollback, source: sl.source, targets: slTargets },
} satisfies Record<string, Entry>;
const list = buildList(sequence, tools, now);
found.push(...problems(list));
if (found.length > 0) fail(`the app would refuse this:\n  ${found.join("\n  ")}`);
const isNew = changed(previous, list);
writeFileSync(out, `${JSON.stringify(list, null, 2)}\n`);
const targets = Object.values(list.tools).flatMap((e) => Object.values(e.targets).map((t) => t.sha256));
const kept = retention(list, previous, existing);
const reused = Object.values(slTargets).filter((t) => !t.url.startsWith(`${RELEASES}${tag}/`)).map((t) => t.url);
console.log(`list: ${out}, sequence ${list.sequence} (release ${tag}): yt-dlp ${yt.version}${yt.rollback ? " (rollback)" : ""}, Streamlink ${sl.version}${sl.rollback ? " (rollback)" : ""}; ${isNew ? "new" : "nothing new since the published list"}`);
console.log(`list: uploads ${published.length === 0 ? "no repack" : published.map((p) => p.split("=")[0]).join(", ")}${reused.length > 0 ? `; reuses ${reused.join(", ")}` : ""}`);
console.log(`list: keeps ${kept.keep.join(" ")}; deletes ${kept.delete.length > 0 ? kept.delete.join(" ") : "nothing"}${previous === null ? " (no verified previous list)" : ""}`);
console.log(`changed=${isNew}`);
if (process.env["GITHUB_OUTPUT"]) {
  const lines = [`changed=${isNew}`, `sequence=${list.sequence}`, `tag=${tag}`, `targets=${targets.toSorted().join(" ")}`, `assets=${published.toSorted().join(" ")}`, `keep=${kept.keep.join(" ")}`, `delete=${kept.delete.join(" ")}`];
  appendFileSync(process.env["GITHUB_OUTPUT"], `${lines.join("\n")}\n`);
}