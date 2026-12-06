/**
 * Writes the site's release.json from the update feed, so the download page and the updater offer
 * the same release. A platform whose people download something else than the updater does (on
 * Windows the setup, not the update zip) names that file with --download.
 *
 * Usage: node scripts/release/site.ts <stable.json> <release.json> [--download windows-x86_64=<setup.exe>]
 */
import { createHash } from "node:crypto";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
import { parseArgs } from "node:util";
import { Schema } from "effect";
import { FEED } from "./protocol.ts";

function fail(message: string): never {
  console.error(`site: ${message}`);
  process.exit(1);
}

/** What this reads of the feed (scripts/release/feed.ts writes it). */
const Feed = Schema.Struct({
  schema: Schema.Literal(FEED.schema),
  app: Schema.Literal(FEED.app),
  version: Schema.String,
  notes_url: Schema.String,
  targets: Schema.Record(Schema.String, Schema.Struct({ url: Schema.String, size: Schema.Number, sha256: Schema.String })),
});

const { positionals, values } = parseArgs({ allowPositionals: true, options: { download: { type: "string", multiple: true } } });
const [input, output] = positionals;
if (input === undefined || output === undefined) fail("usage: node scripts/release/site.ts <stable.json> <release.json> [--download <target>=<file>]");
/** The file people download for a target, when it isn't the updater's. */
const instead = new Map((values.download ?? []).map((spec) => {
  const [target = "", file = ""] = spec.split("=", 2);
  if (target === "" || file === "") fail(`--download ${spec}: expected <target>=<file>`);
  return [target, file] as const;
}));

const feed = (() => {
  try {
    return Schema.decodeUnknownSync(Feed)(JSON.parse(readFileSync(input, "utf8")));
  } catch (error) {
    return fail(`${input} isn't a ghost-tv update feed (${String(error)}); release.json was not written.`);
  }
})();

const PLATFORMS = new Map([
  ["linux-x86_64", "linux"],
  ["windows-x86_64", "windows"],
]);
/** Targets whose download isn't the updater's file: Windows offers its setup, never the update zip. */
const NEEDS_DOWNLOAD = ["windows-x86_64"];
for (const target of NEEDS_DOWNLOAD) {
  if (feed.targets[target] !== undefined && !instead.has(target)) {
    fail(`the feed offers ${target}, but no --download ${target}=<setup.exe> was given; the site would offer the update zip. release.json was not written.`);
  }
}
const downloads = Object.entries(feed.targets).map(([target, file]) => {
  const platform = PLATFORMS.get(target) ?? fail(`the feed has a target the site doesn't show: ${target}`);
  const other = instead.get(target);
  if (other === undefined) {
    return { platform, file: decodeURIComponent(file.url.slice(file.url.lastIndexOf("/") + 1)), url: file.url, sha256: file.sha256, bytes: file.size };
  }
  // Attached to the same release as the feed's file, so it's in the same folder.
  const name = basename(other);
  const bytes = (() => {
    try {
      return statSync(other).size;
    } catch (error) {
      return fail(`the ${target} download ${other} can't be read (${String(error)})`);
    }
  })();
  const url = `${file.url.slice(0, file.url.lastIndexOf("/") + 1)}${encodeURIComponent(name)}`;
  return { platform, file: name, url, sha256: createHash("sha256").update(readFileSync(other)).digest("hex"), bytes };
});
for (const target of instead.keys()) {
  if (feed.targets[target] === undefined) fail(`--download names ${target}, which the feed doesn't offer`);
}

const release = { version: feed.version, notes: feed.notes_url, downloads };
writeFileSync(output, `${JSON.stringify(release, null, 2)}\n`);
console.log(`site: ${output} offers ${release.version} for ${downloads.map((d) => d.platform).join(", ")}`);
