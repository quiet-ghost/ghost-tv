/**
 * Writes the site's release.json from the update feed, so the download page and the updater offer
 * the same files.
 *
 * Usage: node scripts/release/site.ts <stable.json> <release.json>
 */
import { readFileSync, writeFileSync } from "node:fs";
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

const [input, output] = process.argv.slice(2);
if (input === undefined || output === undefined) fail("usage: node scripts/release/site.ts <stable.json> <release.json>");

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
const downloads = Object.entries(feed.targets).map(([target, file]) => {
  const platform = PLATFORMS.get(target) ?? fail(`the feed has a target the site doesn't show: ${target}`);
  return { platform, file: decodeURIComponent(file.url.slice(file.url.lastIndexOf("/") + 1)), url: file.url, sha256: file.sha256, bytes: file.size };
});

const release = { version: feed.version, notes: feed.notes_url, downloads };
writeFileSync(output, `${JSON.stringify(release, null, 2)}\n`);
console.log(`site: ${output} offers ${release.version} for ${downloads.map((d) => d.platform).join(", ")}`);
