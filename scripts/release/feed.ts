/**
 * Writes a channel's update feed (`stable.json`, or a dev build's `dev.json`) in the shape the
 * updater reads: the version, its notes and one target per platform. The release workflow signs
 * and attaches it, as scripts/dev-channel/publish.sh does a dev build's. A platform whose people
 * download something else than the updater does (on Windows the setup) names that file with
 * --download, which the site's download links are built from (scripts/release/site.ts).
 *
 * Usage:
 *   node scripts/release/feed.ts [--channel stable|dev] --repo <owner/name> --tag <tag> --version <version> \
 *     --target linux-x86_64=<file> [--target windows-x86_64=<file> --download windows-x86_64=<setup.exe>] \
 *     --out <feed.json>
 * Stable (the default) is vX.Y.Z and X.Y.Z; dev is dev-N and 0.0.0-dev-N.
 */
import { createHash } from "node:crypto";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
import { parseArgs } from "node:util";
import { devTag, parseDevVersion } from "../dev-channel/version.ts";
import { FEED, NEEDS_DOWNLOAD, TARGETS, type File, type Target } from "./protocol.ts";

function fail(message: string): never {
  console.error(`feed: ${message}`);
  process.exit(1);
}

const { values } = parseArgs({
  options: {
    channel: { type: "string" },
    repo: { type: "string" },
    tag: { type: "string" },
    version: { type: "string" },
    target: { type: "string", multiple: true },
    download: { type: "string", multiple: true },
    out: { type: "string" },
  },
});
const channel = values.channel ?? FEED.channel;
if (channel !== "stable" && channel !== "dev") fail(`--channel ${channel}: expected stable or dev`);
const repo = values.repo ?? fail("--repo <owner/name> is required");
const tag = values.tag ?? fail("--tag <tag> is required");
const version = values.version ?? fail("--version <version> is required");
const out = values.out ?? fail("--out <feed.json> is required");
// Each channel refuses the other's builds: an app takes what its channel's signed feed names.
if (channel === "dev") {
  const dev = parseDevVersion(version);
  if (dev === null || dev.test) fail(`--version ${version} isn't a dev channel build (0.0.0-dev-N; a test build is never published)`);
  if (tag !== devTag(dev.number)) fail(`--tag ${tag} isn't ${devTag(dev.number)}, the release of ${version}`);
} else {
  if (version.startsWith("0.0.0-dev-") || tag.startsWith("dev-")) fail(`--version ${version} with --tag ${tag} is a dev build's, which the stable feed never offers (--channel dev writes a dev feed)`);
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?$/.test(version)) fail(`--version ${version} isn't a semantic version`);
}

/** `<target>=<file>` options, by target. */
function specs(option: string, given: readonly string[] | undefined): Map<string, string> {
  const map = new Map<string, string>();
  for (const spec of given ?? []) {
    const [name = "", file = ""] = spec.split("=", 2);
    if (!TARGETS.includes(name)) fail(`--${option} ${spec}: unknown target ${name} (expected one of ${TARGETS.join(", ")})`);
    if (file === "") fail(`--${option} ${spec}: expected <target>=<file>`);
    map.set(name, file);
  }
  return map;
}

/** A file attached to this release. */
function attached(target: string, file: string): File {
  const size = (() => {
    try {
      return statSync(file).size;
    } catch (error) {
      return fail(`the ${target} file ${file} can't be read (${String(error)})`);
    }
  })();
  return {
    url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(basename(file))}`,
    size,
    sha256: createHash("sha256").update(readFileSync(file)).digest("hex"),
  };
}

const files = specs("target", values.target);
const downloads = specs("download", values.download);
const targets: Record<string, Target> = {};
for (const [name, file] of files) {
  const target: Target = { ...attached(name, file), rollout_percent: 100, required: false };
  const download = downloads.get(name);
  targets[name] = download === undefined ? target : { ...target, download: attached(name, download) };
}
if (Object.keys(targets).length === 0) fail("no --target given: the feed would offer nothing");
for (const name of downloads.keys()) {
  if (!files.has(name)) fail(`--download names ${name}, which no --target offers`);
}
for (const name of NEEDS_DOWNLOAD) {
  if (files.has(name) && !downloads.has(name)) fail(`--target ${name} needs --download ${name}=<file>: the site would have nothing to offer for it`);
}

const feed = {
  ...FEED,
  channel,
  version,
  notes_url: `https://github.com/${repo}/releases/tag/${tag}`,
  targets,
};
writeFileSync(out, `${JSON.stringify(feed, null, 2)}\n`);
console.log(`feed: ${out} offers ${version} for ${Object.keys(targets).join(", ")}`);
