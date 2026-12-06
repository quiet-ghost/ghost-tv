/**
 * Fetches the newest stable yt-dlp and Streamlink builds (or the tags `hold` names) and checks
 * them as their projects publish them, without running any of them:
 *
 * - yt-dlp: the release's `SHA2-256SUMS` must carry a valid GPG signature (`SHA2-256SUMS.sig`)
 *   by the key in `yt-dlp-signing-key.asc` with the fingerprint in tools.config.json, and each
 *   zip must match it and GitHub's asset digest.
 * - Streamlink: each file must match GitHub's asset digest.
 * - Every file: `gh release verify-asset` must find it in the release's attestation, which GitHub
 *   signs for an immutable release. (Streamlink's build repositories publish no build-provenance
 *   attestations for these files.)
 *
 * Releases must be published, not prereleases, and immutable, and at least `min_age_hours` old
 * (unless `--waive-min-age`); a younger one is skipped this run, and the version the published
 * list names (else the pinned one) is listed again. Writes `<out>/upstream.json`, with
 * `pending_hours`: how long the newest release the published list doesn't name has been listable,
 * past its minimum age (0 when the list names it, or a tool is held), for the smoke test's stall
 * warning.
 *
 * Usage: node scripts/tools/upstream.ts --config scripts/tools/tools.config.json --out <dir>
 *          [--previous <verified published tools.json>] [--waive-min-age]
 * Needs curl, gpg and gh (GH_TOKEN set).
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { type TargetName, YTDLP_ASSETS, decodeConfig, decodeList, streamlinkAsset, validVersion } from "./lib.ts";
import { Release, ageHours, checkRelease, chooseTag, listableHours, onlyAsset, sameTag, verifySums } from "./upstream-check.ts";

function fail(message: string): never {
  console.error(`upstream: ${message}`);
  process.exit(1);
}

function run(command: string, args: readonly string[]): string {
  const result = spawnSync(command, args, { encoding: "utf8", maxBuffer: 64 << 20 });
  if (result.status !== 0) fail(`${command} ${args.join(" ")} failed (${result.status ?? result.signal}): ${result.stderr.trim()}`);
  return result.stdout;
}

function release(repo: string, tag: string | undefined): Release {
  const path = tag === undefined ? `repos/${repo}/releases/latest` : `repos/${repo}/releases/tags/${encodeURIComponent(tag)}`;
  const found = Schema.decodeUnknownSync(Release)(JSON.parse(run("gh", ["api", path])));
  checkRelease(repo, found);
  return found;
}

/** `owner/name` from a release's page. */
function repoOf(rel: Release): string {
  return new URL(rel.html_url).pathname.split("/").slice(1, 3).join("/");
}

interface Downloaded {
  readonly path: string;
  readonly url: string;
  readonly size: number;
  readonly sha256: string;
}

function download(rel: Release, name: string, dir: string): Downloaded {
  const asset = onlyAsset(rel, name);
  const path = join(dir, name);
  run("curl", ["-sSfL", "--retry", "3", "--retry-all-errors", "-o", path, asset.browser_download_url]);
  const digest = createHash("sha256").update(readFileSync(path)).digest("hex");
  if (asset.digest !== `sha256:${digest}`) fail(`${name} from ${rel.html_url} has SHA-256 ${digest}, but GitHub's digest is ${asset.digest ?? "missing"}.`);
  if (statSync(path).size !== asset.size) fail(`${name} isn't ${asset.size} bytes as GitHub says.`);
  run("gh", ["release", "verify-asset", rel.tag_name, path, "--repo", repoOf(rel)]);
  return { path, url: asset.browser_download_url, size: asset.size, sha256: digest };
}

const { values } = parseArgs({ options: { config: { type: "string" }, out: { type: "string" }, previous: { type: "string" }, "waive-min-age": { type: "boolean" } } });
const here = import.meta.dirname;
const config = decodeConfig(readFileSync(values.config ?? fail("--config is required"), "utf8"));
const out = values.out ?? fail("--out is required");
const previous = values.previous !== undefined && existsSync(values.previous) ? decodeList(readFileSync(values.previous, "utf8")) : null;
const pins = readFileSync(join(here, "../appimage/pins.txt"), "utf8");
const pinned = (name: string) => pins.split("\n").find((l) => l.startsWith(`${name} `))?.split(" ")[1];
const notes: string[] = [];
const pending: number[] = [];

/** The tag to list: the hold, else the latest if old enough, else what is listed now. */
function choose(tool: "yt-dlp" | "streamlink", latest: () => readonly Release[]): string | undefined {
  const held = config.hold[tool];
  const releases = held === undefined ? latest() : [];
  const hours = Math.min(...releases.map((r) => ageHours(r, Date.now())));
  const minimum = config.min_age_hours[tool];
  pending.push(listableHours(releases[0]?.tag_name, previous?.tools[tool]?.version, held, hours, minimum, values["waive-min-age"] === true));
  return chooseTag(held, hours, minimum, values["waive-min-age"] === true, () => {
    const stays = previous?.tools[tool]?.version ?? pinned(tool) ?? fail(`no version to keep listing for ${tool}`);
    notes.push(`${tool} ${releases[0]?.tag_name ?? "?"} is ${hours.toFixed(1)} h old, under ${minimum} h: ${stays} stays listed this run.`);
    return stays;
  });
}

// yt-dlp
const ytDir = join(out, "yt-dlp");
mkdirSync(ytDir, { recursive: true });
const ytTag = choose("yt-dlp", () => [release(config.ytdlp.repo, undefined)]);
const yt = release(config.ytdlp.repo, ytTag);
if (!validVersion(yt.tag_name)) fail(`yt-dlp's tag ${yt.tag_name} isn't a version the app reads.`);
const sums = (() => {
  try {
    return verifySums(download(yt, "SHA2-256SUMS", ytDir).path, download(yt, "SHA2-256SUMS.sig", ytDir).path, join(here, "yt-dlp-signing-key.asc"), config.ytdlp.fingerprint);
  } catch (error) {
    return fail(String(error));
  }
})();
const ytFiles: Partial<Record<TargetName, Downloaded & { readonly exe: string }>> = {};
for (const [target, name, exe] of YTDLP_ASSETS) {
  const file = download(yt, name, ytDir);
  if (sums.get(name) !== file.sha256) fail(`${name} doesn't match yt-dlp's signed SHA2-256SUMS.`);
  ytFiles[target] = { ...file, exe };
}

// Streamlink: the same version from both build repositories.
const slDir = join(out, "streamlink");
mkdirSync(slDir, { recursive: true });
const slTag = choose("streamlink", () => {
  const linux = release(config.streamlink.linux_repo, undefined);
  return [linux, release(config.streamlink.windows_repo, linux.tag_name)];
});
const slLinux = release(config.streamlink.linux_repo, slTag);
const slWindows = release(config.streamlink.windows_repo, slLinux.tag_name);
try {
  sameTag(slLinux, slWindows);
} catch (error) {
  fail(String(error));
}
if (!validVersion(slLinux.tag_name)) fail(`Streamlink's tag ${slLinux.tag_name} isn't a version the app reads.`);
const slFiles: Partial<Record<TargetName, Downloaded>> = {};
for (const [target, rel] of [["linux-x86_64", slLinux], ["windows-x86_64", slWindows]] as const) {
  const name = streamlinkAsset(target, rel.tag_name, rel.assets.map((a) => a.name)) ?? fail(`${rel.html_url} has no single Streamlink build for ${target}.`);
  slFiles[target] = download(rel, name, slDir);
}

const upstream = {
  pending_hours: Math.max(0, ...pending),
  "yt-dlp": { version: yt.tag_name, rollback: config.hold["yt-dlp"] !== undefined, source: yt.html_url, files: ytFiles },
  streamlink: { version: slLinux.tag_name, rollback: config.hold.streamlink !== undefined, source: slLinux.html_url, files: slFiles },
};
writeFileSync(join(out, "upstream.json"), `${JSON.stringify(upstream, null, 2)}\n`);
for (const note of notes) console.log(`upstream: ${note}`);
console.log(`upstream: yt-dlp ${yt.tag_name} (GPG-signed SHA2-256SUMS by ${config.ytdlp.fingerprint}, digests, release attestation) and Streamlink ${slLinux.tag_name} (digests, release attestations) verified.`);