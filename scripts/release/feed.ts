/**
 * Writes the stable update feed, `stable.json`, in the shape the updater reads: the version, its
 * notes and one target per platform. The release workflow signs and attaches it.
 *
 * Usage:
 *   node scripts/release/feed.ts --repo <owner/name> --tag <vX.Y.Z> --version <X.Y.Z> \
 *     --target linux-x86_64=<file> [--target windows-x86_64=<file>] --out <stable.json>
 */
import { createHash } from "node:crypto";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
import { parseArgs } from "node:util";
import { FEED, TARGETS, type Target } from "./protocol.ts";

function fail(message: string): never {
  console.error(`feed: ${message}`);
  process.exit(1);
}

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    tag: { type: "string" },
    version: { type: "string" },
    target: { type: "string", multiple: true },
    out: { type: "string" },
  },
});
const repo = values.repo ?? fail("--repo <owner/name> is required");
const tag = values.tag ?? fail("--tag <vX.Y.Z> is required");
const version = values.version ?? fail("--version <X.Y.Z> is required");
const out = values.out ?? fail("--out <stable.json> is required");
if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?$/.test(version)) fail(`--version ${version} isn't a semantic version`);

const targets: Record<string, Target> = {};
for (const spec of values.target ?? []) {
  const [name = "", file = ""] = spec.split("=", 2);
  if (!TARGETS.includes(name)) fail(`unknown target ${name} (expected one of ${TARGETS.join(", ")})`);
  const size = (() => {
    try {
      return statSync(file).size;
    } catch (error) {
      return fail(`the ${name} file ${file} can't be read (${String(error)})`);
    }
  })();
  targets[name] = {
    url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(basename(file))}`,
    size,
    sha256: createHash("sha256").update(readFileSync(file)).digest("hex"),
    rollout_percent: 100,
    required: false,
  };
}
if (Object.keys(targets).length === 0) fail("no --target given: the feed would offer nothing");

const feed = {
  ...FEED,
  version,
  notes_url: `https://github.com/${repo}/releases/tag/${tag}`,
  targets,
};
writeFileSync(out, `${JSON.stringify(feed, null, 2)}\n`);
console.log(`feed: ${out} offers ${version} for ${Object.keys(targets).join(", ")}`);
