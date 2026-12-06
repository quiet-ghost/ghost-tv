/**
 * Fetches the newest stable yt-dlp and Streamlink builds (or the tags `hold` names) and checks
 * them as their projects publish them, before anything else runs them:
 *
 * - yt-dlp: the release's `SHA2-256SUMS` must carry a valid GPG signature (`SHA2-256SUMS.sig`)
 *   by the key in `yt-dlp-signing-key.asc` with the fingerprint in tools.config.json, and each
 *   zip must match it and GitHub's asset digest.
 * - Streamlink: each file must match GitHub's asset digest.
 * - Every file: `gh release verify-asset` must find it in the release's attestation, which GitHub
 *   signs for an immutable release, so the file is the one published under that tag. (Streamlink's
 *   build repositories publish no build-provenance attestations for these files.)
 *
 * Releases must be published, not prereleases, and immutable. Writes `<out>/upstream.json`.
 *
 * Usage: node scripts/tools/upstream.ts --config scripts/tools/tools.config.json --out <dir>
 * Needs curl, gpg and gh (GH_TOKEN set).
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { type TargetName, YTDLP_ASSETS, decodeConfig, parseSums, streamlinkAsset, validVersion } from "./lib.ts";

function fail(message: string): never {
  console.error(`upstream: ${message}`);
  process.exit(1);
}

const Release = Schema.Struct({
  tag_name: Schema.String,
  html_url: Schema.String,
  draft: Schema.Boolean,
  prerelease: Schema.Boolean,
  immutable: Schema.optionalKey(Schema.Boolean),
  assets: Schema.Array(Schema.Struct({ name: Schema.String, size: Schema.Number, digest: Schema.NullOr(Schema.String), browser_download_url: Schema.String })),
});
type Release = typeof Release.Type;

function run(command: string, args: readonly string[], env?: NodeJS.ProcessEnv): string {
  const result = spawnSync(command, args, { encoding: "utf8", env: env ?? process.env, maxBuffer: 64 << 20 });
  if (result.status !== 0) fail(`${command} ${args.join(" ")} failed (${result.status ?? result.signal}): ${result.stderr.trim()}`);
  return result.stdout;
}

function release(repo: string, tag: string | undefined): Release {
  const path = tag === undefined ? `repos/${repo}/releases/latest` : `repos/${repo}/releases/tags/${encodeURIComponent(tag)}`;
  const found = Schema.decodeUnknownSync(Release)(JSON.parse(run("gh", ["api", path])));
  if (found.draft || found.prerelease) fail(`${repo} ${found.tag_name} is a draft or a prerelease; only stable releases are listed.`);
  if (found.immutable !== true) fail(`${repo} ${found.tag_name} isn't an immutable release, so its files could change after this check.`);
  return found;
}

/** `owner/name` from a release's page. */
function repoOf(rel: Release): string {
  return new URL(rel.html_url).pathname.split("/").slice(1, 3).join("/");
}

function sha256(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

interface Downloaded {
  readonly path: string;
  readonly url: string;
  readonly size: number;
  readonly sha256: string;
}

function download(rel: Release, name: string, dir: string): Downloaded {
  const asset = rel.assets.find((a) => a.name === name) ?? fail(`${rel.html_url} has no ${name}.`);
  const path = join(dir, name);
  run("curl", ["-sSfL", "--retry", "3", "--retry-all-errors", "-o", path, asset.browser_download_url]);
  const digest = sha256(path);
  if (asset.digest !== `sha256:${digest}`) fail(`${name} from ${rel.html_url} has SHA-256 ${digest}, but GitHub's digest is ${asset.digest ?? "missing"}.`);
  if (statSync(path).size !== asset.size) fail(`${name} isn't ${asset.size} bytes as GitHub says.`);
  run("gh", ["release", "verify-asset", rel.tag_name, path, "--repo", repoOf(rel)]);
  return { path, url: asset.browser_download_url, size: asset.size, sha256: digest };
}

/** yt-dlp's `SHA2-256SUMS` is signed by the key we keep; returns the checked sums. */
function verifySums(sums: string, signature: string, key: string, fingerprint: string): Map<string, string> {
  const home = mkdtempSync(join(tmpdir(), "ghost-tv-gpg-"));
  try {
    const env = { ...process.env, GNUPGHOME: home };
    run("gpg", ["--batch", "--quiet", "--import", key], env);
    const result = spawnSync("gpg", ["--batch", "--status-fd", "1", "--verify", signature, sums], { encoding: "utf8", env });
    const valid = result.stdout.split("\n").find((l) => l.startsWith("[GNUPG:] VALIDSIG "));
    const primary = valid?.split(" ").at(-1);
    if (result.status !== 0 || primary !== fingerprint) fail(`SHA2-256SUMS isn't signed by yt-dlp's key ${fingerprint} (gpg: ${result.stderr.trim() || "no valid signature"}).`);
    return parseSums(readFileSync(sums, "utf8"));
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}

const { values } = parseArgs({ options: { config: { type: "string" }, out: { type: "string" } } });
const config = decodeConfig(readFileSync(values.config ?? fail("--config is required"), "utf8"));
const out = values.out ?? fail("--out is required");
const here = import.meta.dirname;

// yt-dlp
const ytDir = join(out, "yt-dlp");
mkdirSync(ytDir, { recursive: true });
const yt = release(config.ytdlp.repo, config.hold["yt-dlp"]);
if (!validVersion(yt.tag_name)) fail(`yt-dlp's tag ${yt.tag_name} isn't a version the app reads.`);
const sumsFile = download(yt, "SHA2-256SUMS", ytDir).path;
const sigFile = download(yt, "SHA2-256SUMS.sig", ytDir).path;
const sums = verifySums(sumsFile, sigFile, join(here, "yt-dlp-signing-key.asc"), config.ytdlp.fingerprint);
const ytFiles: Partial<Record<TargetName, Downloaded & { readonly exe: string }>> = {};
for (const [target, name, exe] of YTDLP_ASSETS) {
  const file = download(yt, name, ytDir);
  if (sums.get(name) !== file.sha256) fail(`${name} doesn't match yt-dlp's signed SHA2-256SUMS.`);
  ytFiles[target] = { ...file, exe };
}

// Streamlink: the same version from both build repositories.
const slDir = join(out, "streamlink");
mkdirSync(slDir, { recursive: true });
const slLinux = release(config.streamlink.linux_repo, config.hold.streamlink);
const slWindows = release(config.streamlink.windows_repo, config.hold.streamlink ?? slLinux.tag_name);
if (slLinux.tag_name !== slWindows.tag_name) fail(`Streamlink's builds differ: ${slLinux.tag_name} (Linux) and ${slWindows.tag_name} (Windows).`);
if (!validVersion(slLinux.tag_name)) fail(`Streamlink's tag ${slLinux.tag_name} isn't a version the app reads.`);
const slFiles: Partial<Record<TargetName, Downloaded>> = {};
for (const [target, rel] of [["linux-x86_64", slLinux], ["windows-x86_64", slWindows]] as const) {
  const name = streamlinkAsset(target, rel.tag_name, rel.assets.map((a) => a.name)) ?? fail(`${rel.html_url} has no single Streamlink build for ${target}.`);
  slFiles[target] = download(rel, name, slDir);
}

const upstream = {
  "yt-dlp": { version: yt.tag_name, rollback: config.hold["yt-dlp"] !== undefined, source: yt.html_url, files: ytFiles },
  streamlink: { version: slLinux.tag_name, rollback: config.hold.streamlink !== undefined, source: slLinux.html_url, files: slFiles },
};
writeFileSync(join(out, "upstream.json"), `${JSON.stringify(upstream, null, 2)}\n`);
console.log(`upstream: yt-dlp ${yt.tag_name} (GPG-signed SHA2-256SUMS by ${config.ytdlp.fingerprint}, digests, release attestation) and Streamlink ${slLinux.tag_name} (digests, release attestations) verified.`);